//! Updating the app from GitHub Releases (ADR 0021). The page asks for a check at start (and from
//! the menu), offers the new version, and starts the update only when the user says so.
//! The endpoint and the public key are in tauri.conf.json; the plugin refuses a download whose
//! signature does not match.
//!
//! An update and an export never run together: both are started under the same lock
//! (`AppState::export_cancel`), and each refuses while the other runs.

use crate::AppState;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

const RELEASES: &str = "https://github.com/hisaboh/hdr-jpeg-tuner/releases";

#[derive(Default)]
pub struct UpdateState {
    /// The newer version found by the last check.
    found: Mutex<Option<Update>>,
    /// Stops the running download (None once it can no longer be cancelled).
    abort: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// The running update, for the page (also after it was reloaded).
    progress: Mutex<Option<Progress>>,
}

#[derive(Serialize)]
pub struct Versions {
    current: String,
    /// None: the current version is the latest.
    newer: Option<String>,
    /// Why this copy of the app cannot update itself, if so.
    blocked: Option<&'static str>,
}

#[derive(Clone, Default, Serialize)]
pub struct Progress {
    done: u64,
    total: Option<u64>,
    installing: bool,
}

/// Whether this is the packaged app. The updater replaces the whole folder around the executable
/// when it is not inside an .app, which would be target/release for a build without a bundle.
fn packaged() -> bool {
    use tauri::utils::{config::BundleType, platform};
    if cfg!(target_os = "macos") {
        platform::current_exe().is_ok_and(|p| p.parent().is_some_and(|d| d.ends_with("Contents/MacOS")))
    } else {
        matches!(platform::bundle_type(), Some(BundleType::Nsis))
    }
}

/// Opened from the .dmg, or by macOS from a hidden read-only copy (an app that was downloaded and
/// not moved to another folder): it cannot be replaced.
#[cfg(target_os = "macos")]
fn read_only() -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Some(path) = tauri::utils::platform::current_exe().ok().and_then(|p| std::ffi::CString::new(p.as_os_str().as_bytes()).ok()) else {
        return false;
    };
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is NUL-terminated, and `fs` is only read after statfs filled it in (0)
    unsafe { libc::statfs(path.as_ptr(), fs.as_mut_ptr()) == 0 && fs.assume_init().f_flags & libc::MNT_RDONLY as u32 != 0 }
}
#[cfg(not(target_os = "macos"))]
fn read_only() -> bool {
    false
}

fn blocked() -> Option<&'static str> {
    if !packaged() {
        Some("インストールしたアプリではないため、アプリの中からは更新できません。")
    } else if read_only() {
        Some("このアプリは、書き換えられない場所から開かれているため更新できません。アプリを終了し、「アプリケーション」フォルダに移してから開き直してください。")
    } else {
        None
    }
}

fn explain(e: Error) -> String {
    let what = match &e {
        Error::ReleaseNotFound => "更新の情報を取得できませんでした。",
        Error::Reqwest(_) | Error::Network(_) => "通信に失敗しました。インターネットの接続を確かめて、時間をおいてもう一度試してください。",
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) | Error::SignedVersionMismatch { .. } | Error::MissingSignedVersion => {
            "ダウンロードしたファイルが正しいものか確かめられなかったため、更新を中止しました。"
        }
        Error::TargetNotFound(_) | Error::TargetsNotFound(_) => "このパソコン向けの更新が見つかりませんでした。",
        _ => "更新の途中で問題が起きました。",
    };
    format!("{what}（{e}）")
}

/// Look for a newer version. `auto`: the check at start, which development builds skip.
#[tauri::command]
pub async fn update_check(app: AppHandle, state: State<'_, UpdateState>, auto: bool) -> Result<Versions, String> {
    let current = app.package_info().version.to_string();
    let blocked = blocked();
    if auto && (cfg!(debug_assertions) || !packaged()) {
        return Ok(Versions { current, newer: None, blocked });
    }
    let updater = app.updater_builder().timeout(Duration::from_secs(20)).build().map_err(explain)?;
    let found = updater.check().await.map_err(explain)?;
    let newer = found.as_ref().map(|u| u.version.clone());
    *state.found.lock().unwrap() = found;
    Ok(Versions { current, newer, blocked })
}

/// Start downloading the version found by the last check. It is then installed and started. The
/// page follows it by events: `update-progress`, and `update-ended` (with the error, or null when
/// cancelled) if the app goes on running as it is.
#[tauri::command]
pub fn update_install(app: AppHandle, state: State<'_, UpdateState>, main: State<'_, AppState>) -> Result<(), String> {
    if let Some(why) = blocked() {
        return Err(why.into());
    }
    let update = state.found.lock().unwrap().clone().ok_or("新しいバージョンが見つかっていません。")?;
    {
        let export = main.export_cancel.lock().unwrap();
        if export.is_some() {
            return Err("書き出し中は更新できません。".into());
        }
        if main.updating.swap(true, Ordering::SeqCst) {
            return Err("すでに更新しています。".into());
        }
    }
    report(&app, Progress::default());

    let (dl, emitter) = (update.clone(), app.clone());
    let download = tauri::async_runtime::spawn(async move {
        let (mut done, mut sent) = (0u64, 0u64);
        dl.download(
            |n, total| {
                done += n as u64;
                // an event per 256 KB is plenty for a progress bar
                if done - sent >= 256 * 1024 || Some(done) == total {
                    sent = done;
                    report(&emitter, Progress { done, total, installing: false });
                }
            },
            || {},
        )
        .await
    });
    let handle = download.inner().abort_handle();
    *state.abort.lock().unwrap() = Some(Box::new(move || handle.abort()));

    tauri::async_runtime::spawn(async move {
        let result = finish(&app, update, download).await;
        if let Ok(true) = result {
            // an exit with a code: does not ask about changes not exported yet (the choices are saved)
            app.restart();
        }
        let state = app.state::<UpdateState>();
        *state.abort.lock().unwrap() = None;
        *state.progress.lock().unwrap() = None;
        app.state::<AppState>().updating.store(false, Ordering::SeqCst);
        let _ = app.emit("update-ended", result.err());
    });
    Ok(())
}

type Download = tauri::async_runtime::JoinHandle<Result<Vec<u8>, Error>>;

/// Wait for the download and install it. True: installed; false: cancelled.
async fn finish(app: &AppHandle, update: Update, download: Download) -> Result<bool, String> {
    let bytes = match download.await {
        Ok(downloaded) => downloaded.map_err(explain)?,
        Err(tauri::Error::JoinError(e)) if e.is_cancelled() => return Ok(false),
        Err(e) => return Err(format!("更新の途中で問題が起きました。（{e}）")),
    };
    // from here on it can no longer be cancelled
    *app.state::<UpdateState>().abort.lock().unwrap() = None;
    let size = bytes.len() as u64;
    report(app, Progress { done: size, total: Some(size), installing: true });
    // on Windows this starts the installer and ends the app; the installer starts the new version
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| format!("更新の途中で問題が起きました。（{e}）"))?
        .map_err(explain)?;
    Ok(true)
}

fn report(app: &AppHandle, p: Progress) {
    *app.state::<UpdateState>().progress.lock().unwrap() = Some(p.clone());
    let _ = app.emit("update-progress", p);
}

/// The running update, if any (asked by the page when it is loaded).
#[tauri::command]
pub fn update_status(state: State<'_, UpdateState>) -> Option<Progress> {
    state.progress.lock().unwrap().clone()
}

#[tauri::command]
pub fn update_cancel(state: State<'_, UpdateState>) {
    if let Some(abort) = &*state.abort.lock().unwrap() {
        abort();
    }
}

/// Open the release page in the browser: of the version found by the last check, or the latest.
#[tauri::command]
pub fn update_page(state: State<'_, UpdateState>) -> Result<(), String> {
    let page = match &*state.found.lock().unwrap() {
        Some(u) => format!("{RELEASES}/tag/v{}", u.version),
        None => format!("{RELEASES}/latest"),
    };
    tauri_plugin_opener::open_url(page, None::<&str>).map_err(|e| e.to_string())
}
