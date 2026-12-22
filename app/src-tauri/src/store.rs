//! Per-image choices, saved as one JSON file in the input folder (ADR 0013, 0018).
//! Older versions kept it in the output folder; such a file is still read once and moved.

use h2s_core::{Method, Settings};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "hdr-jpeg-tuner.json";
/// Name used before 2026-12-22; still read (and saved again under FILE_NAME) when it is the only one.
pub const LEGACY_FILE_NAME: &str = "hdr2sdr.json";
pub const VERSION: u32 = 1;
/// Bumped when a method's look changes, so old choices are not silently re-rendered (ADR 0013).
pub const METHOD_REVISION: u32 = 1;

/// One image's choice. Percentages as shown in the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// HDR strength in % (0..125).
    pub hdr: u32,
    /// None = camera SDR; Some("mertens@1") etc.
    pub method: Option<String>,
    /// SDR strength in % (0..125); 0 when method is None.
    pub sdr: u32,
}

impl Default for Choice {
    /// HDR 100 %, camera SDR (ADR 0008).
    fn default() -> Self {
        Self { hdr: 100, method: None, sdr: 0 }
    }
}

impl Choice {
    pub fn is_default(&self) -> bool {
        self.hdr == 100 && (self.method.is_none() || self.sdr == 0)
    }

    /// Whether exporting re-encodes the image (only then the gain map format matters).
    pub fn reencodes(&self) -> bool {
        self.method.is_some() && self.sdr > 0
    }

    pub fn settings(&self) -> Result<Settings, String> {
        let sdr = match &self.method {
            None => None,
            Some(id) => Some((parse_method(id)?, self.sdr as f32 / 100.0)),
        };
        Ok(Settings { hdr_strength: self.hdr as f32 / 100.0, sdr })
    }
}

pub fn method_id(m: Method) -> String {
    format!("{}@{}", m.id(), METHOD_REVISION)
}

pub fn parse_method(id: &str) -> Result<Method, String> {
    let (name, rev) = id.split_once('@').unwrap_or((id, "1"));
    if rev.parse::<u32>().ok() != Some(METHOD_REVISION) {
        return Err(format!("手法 {id} はこのバージョンでは使えません"));
    }
    name.parse()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    /// Size and modification time of the input, to notice replaced files.
    pub size: u64,
    pub mtime: i64,
    #[serde(flatten)]
    pub choice: Choice,
    /// Choice at the last export (None = not exported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported: Option<Choice>,
    /// Gain map format of the last export, when it was re-encoded ("original" / "full").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_gainmap: Option<String>,
    /// The SDR copy (`SDR/<name>`) was written at the last export.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exported_sdr: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Store {
    pub version: u32,
    pub input_dir: String,
    /// Output folder chosen in the export dialog. None in files of older versions, which were
    /// kept in the output folder itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub only_changed: bool,
    /// Store gain maps at full resolution to reproduce the HDR exactly (ADR 0007).
    /// false = same format as the original gain map (default).
    #[serde(default)]
    pub exact_hdr: bool,
    /// Also write a plain SDR JPEG (no gain map) of every image into `SDR/`.
    #[serde(default)]
    pub export_sdr: bool,
    #[serde(default)]
    pub images: BTreeMap<String, Entry>,
    /// Read from LEGACY_FILE_NAME: save it again under the current name.
    #[serde(skip)]
    pub legacy_name: bool,
}

impl Store {
    pub fn new(input: &Path) -> Self {
        Self { version: VERSION, input_dir: input.to_string_lossy().into_owned(), output_dir: None, only_changed: false, exact_hdr: false, export_sdr: false, images: BTreeMap::new(), legacy_name: false }
    }

    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FILE_NAME)
    }

    /// The settings in `dir`: the current file, else one with the old name (the old file is kept).
    pub fn load(dir: &Path) -> Result<Option<Self>, String> {
        match Self::load_file(&Self::path(dir))? {
            Some(st) => Ok(Some(st)),
            None => Ok(Self::load_file(&dir.join(LEGACY_FILE_NAME))?.map(|st| Self { legacy_name: true, ..st })),
        }
    }

    fn load_file(p: &Path) -> Result<Option<Self>, String> {
        match std::fs::read(p) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{} を読めません: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{} を読めません: {e}", p.display())),
        }
    }

    /// Write atomically (temporary file + rename) into `dir` (the input folder).
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let tmp = dir.join(format!(".{FILE_NAME}.tmp"));
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, json).map_err(|e| format!("設定を保存できません（{}）: {e}", dir.display()))?;
        std::fs::rename(&tmp, Self::path(dir)).map_err(|e| format!("設定を保存できません: {e}"))
    }

    pub fn choice(&self, name: &str) -> Choice {
        self.images.get(name).map(|e| e.choice.clone()).unwrap_or_default()
    }

    pub fn gainmap(&self) -> h2s_core::uhdr::GainmapFormat {
        if self.exact_hdr { h2s_core::uhdr::GainmapFormat::Full } else { h2s_core::uhdr::GainmapFormat::MatchOriginal }
    }

    pub fn gainmap_id(&self) -> &'static str {
        if self.exact_hdr { "full" } else { "original" }
    }

    /// The output of this image no longer matches its choice (or the gain map setting).
    pub fn stale(&self, name: &str) -> bool {
        let choice = self.choice(name);
        let Some(e) = self.images.get(name) else { return false };
        match &e.exported {
            None => false,
            Some(x) if *x != choice => true,
            Some(_) => choice.reencodes() && e.exported_gainmap.as_deref() != Some(self.gainmap_id()),
        }
    }

    pub fn exported_gainmap(&self, name: &str) -> Option<String> {
        self.images.get(name).and_then(|e| e.exported_gainmap.clone())
    }

    pub fn exported(&self, name: &str) -> Option<Choice> {
        self.images.get(name).and_then(|e| e.exported.clone())
    }

    /// Set a choice; entries that are default and never exported are dropped.
    pub fn set(&mut self, name: &str, size: u64, mtime: i64, choice: Choice) {
        let e = self.images.entry(name.to_string()).or_insert(Entry { size, mtime, choice: Choice::default(), exported: None, exported_gainmap: None, exported_sdr: false });
        e.size = size;
        e.mtime = mtime;
        e.choice = choice;
        if e.choice.is_default() && e.exported.is_none() {
            self.images.remove(name);
        }
    }

    pub fn mark_exported(&mut self, name: &str, size: u64, mtime: i64, choice: Choice) {
        let gm = choice.reencodes().then(|| self.gainmap_id().to_string());
        let sdr = self.export_sdr;
        let e = self.images.entry(name.to_string()).or_insert(Entry { size, mtime, choice: choice.clone(), exported: None, exported_gainmap: None, exported_sdr: false });
        e.size = size;
        e.mtime = mtime;
        e.exported = Some(choice);
        e.exported_gainmap = gm;
        e.exported_sdr = sdr;
    }

    pub fn exported_sdr(&self, name: &str) -> bool {
        self.images.get(name).is_some_and(|e| e.exported_sdr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_old_name_and_saves_under_the_new_one() {
        let dir = std::env::temp_dir().join(format!("h2s-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = Store::new(&dir);
        old.only_changed = true;
        std::fs::write(dir.join(LEGACY_FILE_NAME), serde_json::to_vec(&old).unwrap()).unwrap();

        let st = Store::load(&dir).unwrap().expect("old file read");
        assert!(st.legacy_name && st.only_changed);
        st.save(&dir).unwrap();
        assert!(dir.join(FILE_NAME).is_file());
        assert!(dir.join(LEGACY_FILE_NAME).is_file(), "the old file is kept");

        // the new file wins once it exists
        let mut newer = Store::load(&dir).unwrap().unwrap();
        assert!(!newer.legacy_name);
        newer.only_changed = false;
        newer.save(&dir).unwrap();
        assert!(!Store::load(&dir).unwrap().unwrap().only_changed);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
