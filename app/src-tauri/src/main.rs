//! HDR JPEG Tuner desktop app: thumbnail grid + detail view + batch export (ADR 0016, 0017, 0018).
//! All image processing happens here in Rust (ADR 0004); the web view only shows images
//! served through the `h2s://` protocol.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod menu;
mod preview;
mod store;
mod update;

use h2s_core::{Method, Source};
use preview::{Preview, PreviewCache, RankItem};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use store::{Choice, Store};
use tauri::http::Response;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

// --------------------------------------------------------------------------- state

struct FileEntry {
    name: String,
    size: u64,
    mtime: i64,
}

#[derive(Clone, Serialize)]
struct FileStatus {
    ok: bool,
    error: Option<String>,
    /// HDR headroom in stops.
    headroom: f32,
}

struct Session {
    id: u64,
    input: PathBuf,
    /// Chosen in the export dialog; may change during the session.
    output: Mutex<PathBuf>,
    files: Vec<FileEntry>,
    /// JPEGs left out at opening (not Ultra HDR), with the reason.
    excluded: Vec<(String, String)>,
    status: Mutex<Vec<Option<FileStatus>>>,
    thumbs: Mutex<Vec<Option<Arc<Vec<u8>>>>>,
    store: Mutex<Store>,
    previews: PreviewCache,
    /// Last full-resolution SDR (key "i/method/t"); made one at a time (memory).
    full_sdr: Mutex<Option<(String, Arc<Vec<u8>>)>>,
    closed: AtomicBool,
}

impl Session {
    fn src_path(&self, i: usize) -> PathBuf {
        self.input.join(&self.files[i].name)
    }
    fn read(&self, i: usize) -> Result<Vec<u8>, String> {
        std::fs::read(self.src_path(i)).map_err(|e| format!("{} を読めません: {e}", self.files[i].name))
    }
    fn preview(&self, i: usize) -> Result<Arc<Preview>, String> {
        self.previews.get(i, || Preview::load(&self.read(i)?))
    }
    fn save(&self) -> Result<(), String> {
        self.store.lock().unwrap().save(&self.input)
    }

    fn output(&self) -> PathBuf {
        self.output.lock().unwrap().clone()
    }
}

#[derive(Default)]
struct AppState {
    session: Mutex<Option<Arc<Session>>>,
    next_id: AtomicU64,
    /// Some while exporting. Its lock also guards the start of an update (`updating`).
    export_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// The app is being updated (update.rs); no export may start, as it would be cut off.
    updating: AtomicBool,
    allow_close: AtomicBool,
}

impl AppState {
    fn session(&self) -> Result<Arc<Session>, String> {
        self.session.lock().unwrap().clone().ok_or_else(|| "フォルダが開かれていません".into())
    }
    fn exporting(&self) -> bool {
        self.export_cancel.lock().unwrap().is_some()
    }
}

// --------------------------------------------------------------------------- folder

#[derive(Serialize)]
struct FileView {
    name: String,
    choice: Choice,
    /// Effects whose strength was set by hand (plain name -> %); the others are automatic.
    manual: store::Manual,
    trashed: bool,
    exported: Option<Choice>,
    exported_gainmap: Option<String>,
    exported_sdr: bool,
    status: Option<FileStatus>,
}

#[derive(Serialize)]
struct SessionView {
    id: u64,
    input: String,
    output: String,
    only_changed: bool,
    exact_hdr: bool,
    export_sdr: bool,
    files: Vec<FileView>,
    /// Images whose saved choice was dropped because the input file changed (ADR 0013).
    invalidated: Vec<String>,
    /// Problems reading the settings file.
    warning: Option<String>,
    /// JPEG files left out because they are not supported Ultra HDR files (name, reason).
    excluded: Vec<(String, String)>,
}

fn session_view(s: &Session, invalidated: Vec<String>, warning: Option<String>) -> SessionView {
    let store = s.store.lock().unwrap();
    let status = s.status.lock().unwrap();
    SessionView {
        id: s.id,
        input: s.input.to_string_lossy().into_owned(),
        output: s.output().to_string_lossy().into_owned(),
        only_changed: store.only_changed,
        exact_hdr: store.exact_hdr,
        export_sdr: store.export_sdr,
        files: s
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| FileView {
                name: f.name.clone(),
                choice: store.choice(&f.name),
                manual: store.manual(&f.name),
                trashed: store.trashed(&f.name),
                exported: store.exported(&f.name),
                exported_gainmap: store.exported_gainmap(&f.name),
                exported_sdr: store.exported_sdr(&f.name),
                status: status[i].clone(),
            })
            .collect(),
        invalidated,
        warning,
        excluded: s.excluded.clone(),
    }
}

/// JPEGs in `dir` and all its subfolders (ADR 0010). Names are paths relative to `dir` with `/`
/// ("2024/trip/BF_0001.JPG"). Hidden files and folders, symbolic links and the output folder
/// (when it lies inside) are skipped.
fn list_jpegs(dir: &Path, skip: &Path) -> Result<Vec<FileEntry>, String> {
    let mut files = vec![];
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    let mut first = true;
    while let Some((path, rel)) = stack.pop() {
        let rd = match std::fs::read_dir(&path) {
            Ok(rd) => rd,
            Err(e) if first => return Err(format!("{} を開けません: {e}", path.display())),
            Err(_) => continue,  // an unreadable subfolder is left out
        };
        first = false;
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let rel_name = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() {
                if e.path() != skip {
                    stack.push((e.path(), rel_name));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let ext = Path::new(&name).extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !(ext == "jpg" || ext == "jpeg") {
                continue;
            }
            let Ok(md) = e.metadata() else { continue };
            files.push(FileEntry { name: rel_name, size: md.len(), mtime: mtime_of(&md) });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

fn mtime_of(md: &std::fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Default output folder: `<input>_hdr2sdr` next to the input (ADR 0011).
fn default_output(input: &Path) -> PathBuf {
    let name = input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
    input.with_file_name(format!("{name}_hdr2sdr"))
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    app.dialog().file().blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned())
}

/// Open a photo folder. Its settings are in `hdr-jpeg-tuner.json` inside it (ADR 0013; older
/// versions named it `hdr2sdr.json`, which is still read and saved again under the new name). Older versions
/// kept that file in the output folder: opening such an output folder opens its input folder, and
/// a file left in the default output folder is picked up; both are then saved in the input folder.
#[tauri::command]
async fn open_folder(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<SessionView, String> {
    if state.exporting() {
        return Err("書き出し中は開けません".into());
    }
    if state.updating.load(Ordering::SeqCst) {
        return Err("アプリの更新中は開けません".into());
    }
    let mut path = PathBuf::from(path);
    // a dropped file opens the folder it is in
    if path.is_file() {
        path = path.parent().map(Path::to_path_buf).ok_or("フォルダが分かりません")?;
    }
    if !path.is_dir() {
        return Err(format!("{} はフォルダではありません", path.display()));
    }
    let here = Store::load(&path);
    let (input, mut loaded, migrated) = match here {
        // an output folder of an older version
        Ok(Some(st)) if st.output_dir.is_none() && Path::new(&st.input_dir) != path && Path::new(&st.input_dir).is_dir() => {
            let input = PathBuf::from(&st.input_dir);
            match Store::load(&input) {
                Ok(Some(newer)) => (input, Ok(Some(newer)), false),
                _ => {
                    let mut st = st;
                    st.output_dir = Some(path.to_string_lossy().into_owned());
                    (input, Ok(Some(st)), true)
                }
            }
        }
        Ok(None) => {
            // settings left by an older version in the default output folder
            let out = default_output(&path);
            match Store::load(&out) {
                Ok(Some(mut st)) if st.output_dir.is_none() => {
                    st.output_dir = Some(out.to_string_lossy().into_owned());
                    (path.clone(), Ok(Some(st)), true)
                }
                _ => (path.clone(), Ok(None), false),
            }
        }
        other => (path.clone(), other, false),
    };
    if let Ok(Some(st)) = &mut loaded {
        if st.output_dir.is_none() {
            st.output_dir = Some(default_output(&input).to_string_lossy().into_owned());
        }
    }
    let output = match &loaded {
        Ok(Some(st)) => PathBuf::from(st.output_dir.clone().unwrap_or_default()),
        _ => default_output(&input),
    };
    let all = list_jpegs(&input, &output)?;
    // keep only supported Ultra HDR files: the others are not shown nor exported (ADR 0010)
    let dir = input.clone();
    let checked = tauri::async_runtime::spawn_blocking(move || {
        all.into_par_iter()
            .map(|f| {
                let r = std::fs::read(dir.join(&f.name))
                    .map_err(|e| e.to_string())
                    .and_then(|d| h2s_core::uhdr::Container::parse(d).map(|_| ()).map_err(|e| e.to_string()));
                (f, r)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    let mut files = vec![];
    let mut excluded = vec![];
    for (f, r) in checked {
        match r {
            Ok(()) => files.push(f),
            Err(e) => excluded.push((f.name, e)),
        }
    }
    let migrated = migrated || matches!(&loaded, Ok(Some(st)) if st.legacy_name);
    let (mut store, warning) = match loaded {
        Ok(Some(s)) => (s, None),
        Ok(None) => (Store::new(&input), None),
        Err(e) => (Store::new(&input), Some(e)),
    };
    if store.output_dir.is_none() {
        store.output_dir = Some(output.to_string_lossy().into_owned());
    }
    store.input_dir = input.to_string_lossy().into_owned();
    // drop choices of files that were replaced or removed (ADR 0013)
    let mut invalidated = vec![];
    store.images.retain(|name, e| match files.iter().find(|f| &f.name == name) {
        Some(f) if f.size == e.size && f.mtime == e.mtime => true,
        Some(_) => {
            invalidated.push(name.clone());
            false
        }
        None => false,
    });

    let n = files.len();
    let sess = Arc::new(Session {
        id: state.next_id.fetch_add(1, Ordering::SeqCst) + 1,
        input,
        output: Mutex::new(output),
        files,
        excluded,
        status: Mutex::new(vec![None; n]),
        thumbs: Mutex::new(vec![None; n]),
        store: Mutex::new(store),
        previews: PreviewCache::default(),
        full_sdr: Mutex::new(None),
        closed: AtomicBool::new(false),
    });
    if !invalidated.is_empty() || migrated {
        sess.save()?;
    }
    if let Some(old) = state.session.lock().unwrap().replace(sess.clone()) {
        old.closed.store(true, Ordering::SeqCst);
    }
    let view = session_view(&sess, invalidated, warning);
    std::thread::spawn(move || scan(app, sess));
    Ok(view)
}

#[derive(Clone, Serialize)]
struct FileInfoEvent {
    session: u64,
    index: usize,
    status: FileStatus,
}

/// Read every file once: check it is a supported Ultra HDR (ADR 0010) and make its thumbnail.
fn scan(app: AppHandle, sess: Arc<Session>) {
    (0..sess.files.len()).into_par_iter().for_each(|i| {
        if sess.closed.load(Ordering::SeqCst) {
            return;
        }
        let status = match sess.read(i).and_then(|d| Source::from_bytes(d).map_err(|e| e.to_string())) {
            Ok(src) => {
                let thumb = preview::thumbnail(&src).ok().map(Arc::new);
                sess.thumbs.lock().unwrap()[i] = thumb;
                FileStatus { ok: true, error: None, headroom: src.meta().cap_max }
            }
            Err(e) => FileStatus { ok: false, error: Some(e), headroom: 0.0 },
        };
        sess.status.lock().unwrap()[i] = Some(status.clone());
        let _ = app.emit("file-info", FileInfoEvent { session: sess.id, index: i, status });
    });
}

/// Statuses known so far (events sent before the UI was listening are not lost).
#[tauri::command]
fn statuses(state: State<'_, AppState>, session: u64) -> Result<Vec<Option<FileStatus>>, String> {
    let s = state.session()?;
    if s.id != session {
        return Err("old session".into());
    }
    let v = s.status.lock().unwrap().clone();
    Ok(v)
}

// --------------------------------------------------------------------------- choices

#[tauri::command]
fn set_choice(state: State<'_, AppState>, index: usize, choice: Choice, manual: store::Manual) -> Result<(), String> {
    set_choices(state, vec![index], choice, manual)
}

/// Give several images the same choice (moving a multi-selection to a group); saved once.
#[tauri::command]
fn set_choices(state: State<'_, AppState>, indices: Vec<usize>, mut choice: Choice, manual: store::Manual) -> Result<(), String> {
    let s = state.session()?;
    {
        let status = s.status.lock().unwrap();
        if indices.iter().any(|&i| !matches!(status.get(i), Some(Some(st)) if st.ok)) {
            return Err("変換できない画像が含まれています".into());
        }
    }
    // the UI sends plain method names; store them with the method revision (ADR 0013)
    if let Some(m) = &choice.method {
        if !m.contains('@') {
            choice.method = Some(store::method_id(m.parse::<Method>()?));
        }
    }
    if choice.method.is_none() {
        choice.sdr = 0;
    }
    choice.settings()?;
    let manual = manual.into_iter().map(|(m, t)| Ok((store::method_id(m.parse::<Method>()?), t))).collect::<Result<store::Manual, String>>()?;
    {
        let mut store = s.store.lock().unwrap();
        for &i in &indices {
            let f = &s.files[i];
            store.set(&f.name, f.size, f.mtime, choice.clone(), manual.clone());
        }
    }
    s.save()
}

/// Put images in the trash group, or take them out. Only a mark in the settings file: the photo
/// files stay where they are (ADR 0016). Also for images that cannot be converted.
#[tauri::command]
fn set_trashed(state: State<'_, AppState>, indices: Vec<usize>, trashed: bool) -> Result<(), String> {
    let s = state.session()?;
    {
        let mut store = s.store.lock().unwrap();
        for &i in &indices {
            let f = s.files.get(i).ok_or("bad index")?;
            store.set_trashed(&f.name, f.size, f.mtime, trashed);
        }
    }
    s.save()
}

/// Long side used to choose the effect strength. The same for every photo, shown or not, so the
/// result does not depend on which previews happen to be loaded.
const AUTO_SIDE: usize = 800;

/// The strengths (%) that suit a photo, one for each given effect (automatic strength, ADR 0006).
/// Only computed here; the page saves them with the choice.
#[tauri::command]
async fn auto_strengths(state: State<'_, AppState>, index: usize, methods: Vec<String>) -> Result<Vec<u32>, String> {
    let s = state.session()?;
    let ms = methods.iter().map(|m| m.parse::<Method>()).collect::<Result<Vec<_>, _>>()?;
    tauri::async_runtime::spawn_blocking(move || {
        let src = Source::from_bytes(s.read(index)?).map_err(|e| e.to_string())?;
        let d = src.decode(Some(AUTO_SIDE)).map_err(|e| e.to_string())?;
        Ok(ms.into_iter().map(|m| d.auto_strength(m)).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What the GPU viewer needs to rebuild the HDR from the base and the gain map (ADR 0004).
#[derive(Serialize)]
struct GainInfo {
    width: usize,
    height: usize,
    gain_min: [f32; 3],
    gain_max: [f32; 3],
    gamma: [f32; 3],
    offset_sdr: [f32; 3],
    offset_hdr: [f32; 3],
    cap_max: f32,
}

#[tauri::command]
fn gain_info(state: State<'_, AppState>, index: usize) -> Result<GainInfo, String> {
    let s = state.session()?;
    let src = Source::from_bytes(s.read(index)?).map_err(|e| e.to_string())?;
    let (mut width, mut height) = h2s_core::jpeg::dimensions(src.container.primary_bytes()).ok_or("画像の大きさが分かりません")?;
    // the size as shown: a portrait photo stored sideways (Exif orientation 5–8) is turned
    if preview::orientation(src.container.primary_bytes()) >= 5 {
        std::mem::swap(&mut width, &mut height);
    }
    let m = src.meta();
    Ok(GainInfo {
        width,
        height,
        gain_min: m.gain_min,
        gain_max: m.gain_max,
        gamma: m.gamma,
        offset_sdr: m.offset_sdr,
        offset_hdr: m.offset_hdr,
        cap_max: m.cap_max,
    })
}

#[derive(Serialize)]
struct Prepared {
    ranking: Vec<RankItem>,
    width: usize,
    height: usize,
}

/// The candidates ranked by the given order: "similar" (like the HDR, the default) or "structure"
/// (keeps the HDR's structure).
fn rank(p: &Preview, hdr: u32, sort: Option<&str>) -> Vec<RankItem> {
    match sort {
        Some("structure") => p.structure(hdr),
        _ => p.ranking(hdr),
    }
}

/// Build the previews of an image and rank its candidates; then warm up the next image.
#[tauri::command]
async fn prepare(state: State<'_, AppState>, index: usize, hdr: u32, sort: Option<String>) -> Result<Prepared, String> {
    let s = state.session()?;
    let s2 = s.clone();
    let r = tauri::async_runtime::spawn_blocking(move || {
        let p = s2.preview(index)?;
        Ok::<_, String>(Prepared { ranking: rank(&p, hdr, sort.as_deref()), width: p.decoded.base.w, height: p.decoded.base.h })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(r)
}

/// Get an image ready while the user looks at another: preview, ranking and every effect's
/// thumbnail. The UI asks for it only once the shown image is complete, so it never competes.
#[tauri::command]
fn prefetch(state: State<'_, AppState>, index: usize, hdr: u32, sort: Option<String>) -> Result<(), String> {
    let s = state.session()?;
    if index >= s.files.len() {
        return Ok(());
    }
    std::thread::spawn(move || {
        if s.closed.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(p) = s.preview(index) {
            if sort.as_deref() != Some("none") {
                rank(&p, hdr, sort.as_deref());
            }
            let _ = p.sdr_jpeg(None, 0);
            for m in Method::DEFAULTS {
                if s.closed.load(Ordering::SeqCst) {
                    return;
                }
                let _ = p.sdr_jpeg(Some(m), 100);
            }
        }
    });
    Ok(())
}

// --------------------------------------------------------------------------- h2s:// protocol

fn respond(status: u16, mime: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "max-age=3600")
        .body(body)
        .unwrap()
}

/// GET /thumb/<session>/<i>, /hdr/<session>/<i>/<hdr%>, /sdr/<session>/<i>/<method|camera>/<sdr%>,
/// /preview/<session>/<i> (camera SDR for the GPU view)
fn serve(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let res = (|| -> Result<Vec<u8>, String> {
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let s = app.state::<AppState>().session()?;
        let id: u64 = parts.get(1).and_then(|v| v.parse().ok()).ok_or("bad path")?;
        if id != s.id {
            return Err("old session".into());
        }
        let i: usize = parts.get(2).and_then(|v| v.parse().ok()).filter(|&i| i < s.files.len()).ok_or("bad index")?;
        match parts[0] {
            "thumb" => s.thumbs.lock().unwrap()[i].as_ref().map(|t| t.to_vec()).ok_or_else(|| "no thumbnail".into()),
            "hdr" => {
                // the original (or its gain-rescaled copy) shows the HDR exactly (ADR 0005)
                let k: u32 = parts.get(3).and_then(|v| v.parse().ok()).ok_or("bad strength")?;
                let data = s.read(i)?;
                if k == 100 {
                    return Ok(data);
                }
                let src = Source::from_bytes(data).map_err(|e| e.to_string())?;
                src.container.with_scaled_gain(k as f32 / 100.0).map_err(|e| e.to_string())
            }
            "sdr" => {
                let m = parts.get(3).ok_or("bad method")?;
                let t: u32 = parts.get(4).and_then(|v| v.parse().ok()).ok_or("bad strength")?;
                let method = if *m == "camera" { None } else { Some(m.parse::<Method>()?) };
                Ok(s.preview(i)?.sdr_jpeg(method, t)?.to_vec())
            }
            // for the GPU viewer: the camera SDR (the preview stored in the file when there is a
            // fitting one: no decoding), the gain map image and the full-size camera SDR, as stored
            "preview" => {
                let src = Source::from_bytes(s.read(i)?).map_err(|e| e.to_string())?;
                match preview::embedded_preview(&src) {
                    Some(j) => Ok(j),
                    None => Ok(s.preview(i)?.sdr_jpeg(None, 0)?.to_vec()),
                }
            }
            "gainmap" => {
                let src = Source::from_bytes(s.read(i)?).map_err(|e| e.to_string())?;
                preview::gainmap_with_exif(src.container.primary_bytes(), src.container.gainmap_bytes())
            }
            "base" => h2s_core::uhdr::sdr_only(&s.read(i)?).map_err(|e| e.to_string()),
            "sdrfull" => {
                let m = parts.get(3).ok_or("bad method")?;
                let t: u32 = parts.get(4).and_then(|v| v.parse().ok()).ok_or("bad strength")?;
                let method = if *m == "camera" { None } else { Some(m.parse::<Method>()?) };
                let key = format!("{i}/{m}/{t}");
                // holding the lock while rendering keeps it to one full-size render at a time
                let mut slot = s.full_sdr.lock().unwrap();
                if let Some((k, j)) = slot.as_ref() {
                    if *k == key {
                        return Ok(j.to_vec());
                    }
                }
                *slot = None;
                let jpg = Arc::new(preview::full_sdr_jpeg(&s.read(i)?, method, t)?);
                *slot = Some((key, jpg.clone()));
                Ok(jpg.to_vec())
            }
            _ => Err("unknown".into()),
        }
    })();
    match res {
        Ok(b) => respond(200, "image/jpeg", b),
        Err(e) => respond(404, "text/plain", e.into_bytes()),
    }
}

// --------------------------------------------------------------------------- export (ADR 0018)

fn needs_export(s: &Session, store: &Store, i: usize) -> bool {
    let name = &s.files[i].name;
    if store.trashed(name) {
        return false;
    }
    let choice = store.choice(name);
    if store.only_changed && choice.is_default() && store.exported(name).is_none() {
        return false;
    }
    store.exported(name).as_ref() != Some(&choice)
        || store.stale(name)
        || !s.output().join(name).exists()
        || (store.export_sdr && (!store.exported_sdr(name) || !s.output().join(SDR_DIR).join(name).exists()))
}

#[derive(Deserialize)]
struct ExportOptions {
    output: String,
    only_changed: bool,
    export_sdr: bool,
    exact_hdr: bool,
    overwrite: bool,
}

#[derive(Serialize)]
struct ExportStart {
    started: bool,
    total: usize,
    /// Files in the output folder that this app did not write (ask before overwriting, ADR 0011).
    conflicts: Vec<String>,
}

#[tauri::command]
fn export_start(app: AppHandle, state: State<'_, AppState>, opts: ExportOptions) -> Result<ExportStart, String> {
    let s = state.session()?;
    let mut cancel_slot = state.export_cancel.lock().unwrap();
    if cancel_slot.is_some() {
        return Err("書き出し中です".into());
    }
    if state.updating.load(Ordering::SeqCst) {
        return Err("アプリの更新中は書き出せません".into());
    }
    // the export dialog's choices (ADR 0011): kept for the next time
    let output = PathBuf::from(&opts.output);
    if !output.is_absolute() {
        return Err("書き出し先のフォルダを選んでください".into());
    }
    if output == s.input {
        return Err("書き出し先に、写真と同じフォルダは選べません".into());
    }
    {
        let mut store = s.store.lock().unwrap();
        store.only_changed = opts.only_changed;
        store.export_sdr = opts.export_sdr;
        store.exact_hdr = opts.exact_hdr;
        store.output_dir = Some(opts.output.clone());
    }
    *s.output.lock().unwrap() = output;
    s.save()?;
    let overwrite = opts.overwrite;
    let targets: Vec<usize> = {
        let store = s.store.lock().unwrap();
        (0..s.files.len()).filter(|&i| needs_export(&s, &store, i)).collect()
    };
    let conflicts: Vec<String> = {
        let store = s.store.lock().unwrap();
        targets
            .iter()
            .map(|&i| &s.files[i].name)
            .filter(|n| store.exported(n).is_none() && s.output().join(n).exists())
            .cloned()
            .collect()
    };
    if !conflicts.is_empty() && !overwrite {
        return Ok(ExportStart { started: false, total: targets.len(), conflicts });
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *cancel_slot = Some(cancel.clone());
    let total = targets.len();
    std::thread::spawn(move || {
        let report = run_export(&app, &s, &targets, &cancel);
        *app.state::<AppState>().export_cancel.lock().unwrap() = None;
        // show the result in Finder / Explorer when something was written
        if !report.cancelled && report.converted + report.rewritten + report.copied > 0 {
            reveal(&s.output());
        }
        let _ = app.emit("export-done", report);
    });
    Ok(ExportStart { started: true, total, conflicts })
}

/// Open a folder in the platform file manager (Finder / Explorer); failures are ignored.
fn reveal(dir: &Path) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

#[tauri::command]
fn export_cancel(state: State<'_, AppState>) {
    if let Some(c) = state.export_cancel.lock().unwrap().as_ref() {
        c.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone, Serialize)]
struct Progress {
    done: usize,
    total: usize,
    current: Option<String>,
    /// Index of the file just written, with the choice it was written with.
    exported: Option<(usize, Choice)>,
}

#[derive(Clone, Serialize, Default)]
struct Report {
    converted: usize,
    rewritten: usize,
    copied: usize,
    /// Not convertible (ADR 0010): copied unchanged, with the reason.
    unsupported: Vec<(String, String)>,
    failed: Vec<(String, String)>,
    cancelled: bool,
}

fn run_export(app: &AppHandle, s: &Session, targets: &[usize], cancel: &AtomicBool) -> Report {
    let mut report = Report::default();
    let out = s.output();
    if let Err(e) = std::fs::create_dir_all(&out) {
        report.failed.push((out.display().to_string(), e.to_string()));
        return report;
    }
    let total = targets.len();
    for (n, &i) in targets.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let name = s.files[i].name.clone();
        let _ = app.emit("export-progress", Progress { done: n, total, current: Some(name.clone()), exported: None });
        let choice = s.store.lock().unwrap().choice(&name);
        let (gainmap, with_sdr) = {
            let st = s.store.lock().unwrap();
            (st.gainmap(), st.export_sdr)
        };
        match export_one(s, i, &choice, gainmap, with_sdr) {
            Ok(kind) => {
                match kind {
                    h2s_core::ExportKind::Copy => report.copied += 1,
                    h2s_core::ExportKind::Metadata => report.rewritten += 1,
                    h2s_core::ExportKind::Reencode => report.converted += 1,
                }
                if let Some(Some(st)) = s.status.lock().unwrap().get(i) {
                    if !st.ok {
                        report.unsupported.push((name.clone(), st.error.clone().unwrap_or_default()));
                    }
                }
                let f = &s.files[i];
                s.store.lock().unwrap().mark_exported(&name, f.size, f.mtime, choice.clone());
                if let Err(e) = s.save() {
                    report.failed.push((name.clone(), e));
                }
                let _ = app.emit("export-progress", Progress { done: n + 1, total, current: None, exported: Some((i, choice)) });
            }
            Err(e) => report.failed.push((name, e)),
        }
    }
    report
}

/// Write one output through a temporary file, so a cancelled or failed export leaves nothing half-written.
/// Subfolder of the output folder for the plain SDR copies.
const SDR_DIR: &str = "SDR";

fn export_one(s: &Session, i: usize, choice: &Choice, gainmap: h2s_core::uhdr::GainmapFormat, with_sdr: bool) -> Result<h2s_core::ExportKind, String> {
    let name = &s.files[i].name;
    let settings = choice.settings()?;
    let kind = settings.export_kind();
    let bytes = if kind == h2s_core::ExportKind::Copy {
        None
    } else {
        let src = Source::from_bytes(s.read(i)?).map_err(|e| e.to_string())?;
        Some(src.export(&settings, gainmap).map_err(|e| e.to_string())?)
    };
    let write = |dst: PathBuf, data: Option<&[u8]>| -> Result<(), String> {
        // subfolders of the input are recreated in the output
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{} を作れません: {e}", parent.display()))?;
        }
        let file = dst.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = dst.with_file_name(format!(".{file}.h2s-tmp"));
        let res = match data {
            Some(d) => std::fs::write(&tmp, d),
            None => std::fs::copy(s.src_path(i), &tmp).map(|_| ()),
        }
        .and_then(|_| std::fs::rename(&tmp, &dst))
        .map_err(|e| e.to_string());
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res
    };
    write(s.output().join(name), bytes.as_deref())?;
    if with_sdr {
        // the base image of the written file, without its gain map
        let full = match &bytes {
            Some(b) => std::borrow::Cow::Borrowed(b.as_slice()),
            None => std::borrow::Cow::Owned(s.read(i)?),
        };
        let sdr = h2s_core::uhdr::sdr_only(&full).map_err(|e| e.to_string())?;
        write(s.output().join(SDR_DIR).join(name), Some(&sdr))?;
    }
    Ok(kind)
}

// --------------------------------------------------------------------------- closing

/// Images whose current choice has not been written yet (changes the user would lose).
fn pending_changes(s: &Session) -> usize {
    let store = s.store.lock().unwrap();
    s.files.iter().filter(|f| !store.trashed(&f.name)).filter(|f| store.choice(&f.name) != store.exported(&f.name).unwrap_or_default() || store.stale(&f.name)).count()
}

/// A folder given on the command line (`h2s-app <folder>`) is opened at start.
/// The folder already open, as it is (no new scan): the page was reloaded.
#[tauri::command]
fn current_session(state: State<'_, AppState>) -> Option<SessionView> {
    let s = state.session.lock().unwrap().clone()?;
    Some(session_view(&s, vec![], None))
}

#[tauri::command]
fn startup_path() -> Option<String> {
    std::env::args().nth(1).filter(|a| Path::new(a).is_dir())
}

/// Leaving would lose something: changes not exported yet, or an export still running.
/// Then the page is asked to confirm (`close-requested`) and true is returned.
fn ask_before_leaving(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    if state.allow_close.load(Ordering::SeqCst) {
        return false;
    }
    let pending = state.session.lock().unwrap().as_ref().map(|s| pending_changes(s)).unwrap_or(0);
    let exporting = state.exporting();
    if pending == 0 && !exporting {
        return false;
    }
    let _ = app.emit("close-requested", (pending, exporting));
    true
}

#[tauri::command]
fn menu_state(app: AppHandle, states: std::collections::HashMap<String, bool>, checked: Option<std::collections::HashMap<String, bool>>) {
    menu::set_state(&app, &states, &checked.unwrap_or_default());
}

#[tauri::command]
fn tile_menu(window: tauri::Window, copy: bool, paste: bool, paste_count: usize, trash_count: usize, restore_count: usize) -> Result<(), String> {
    menu::popup_tile(&window, copy, paste, paste_count, trash_count, restore_count).map_err(|e| e.to_string())
}

#[tauri::command]
fn quit(app: AppHandle, state: State<'_, AppState>) {
    state.allow_close.store(true, Ordering::SeqCst);
    export_cancel(state);
    app.exit(0);
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .manage(update::UpdateState::default())
        .register_asynchronous_uri_scheme_protocol("h2s", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let path = request.uri().path().to_string();
            std::thread::spawn(move || responder.respond(serve(&app, &path)));
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if ask_before_leaving(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        // the menu bar is macOS only (Windows windows would get one inside them)
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_menu(menu::build(app.handle())?)?;
            Ok(())
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quit" => {
                if !ask_before_leaving(app) {
                    app.exit(0);
                }
            }
            id => {
                let _ = app.emit("menu", id.to_string());
            }
        })
        .invoke_handler(tauri::generate_handler![startup_path, current_session, statuses, pick_folder, open_folder, gain_info, auto_strengths, prefetch, set_choice, set_choices, set_trashed, prepare, export_start, export_cancel, menu_state, tile_menu, quit, update::update_check, update::update_install, update::update_status, update::update_cancel, update::update_page])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // quitting from the Dock or the system (not through our menu item) asks the same way
            if let RunEvent::ExitRequested { api, code: None, .. } = event {
                if ask_before_leaving(app) {
                    api.prevent_exit();
                }
            }
        });
}
