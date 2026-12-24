//! Updating the app from GitHub Releases (ADR 0021). The page asks for a check at start (and from
//! the menu), offers the new version, and starts the update only when the user says so.
//! The endpoint and the public key are in tauri.conf.json; the plugin refuses a download whose
//! signature does not match.

use crate::AppState;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};

const RELEASES: &str = "https://github.com/hisaboh/hdr-jpeg-tuner/releases";

#[derive(Default)]
pub struct UpdateState {
    /// The newer version found by the last check.
    found: Mutex<Option<Update>>,
    /// Stops the running download.
    abort: Mutex<Option<Box<dyn Fn() + Send>>>,
}

#[derive(Serialize)]
pub struct Versions {
    current: String,
    /// None: the current version is the latest.
    newer: Option<String>,
}

#[derive(Clone, Serialize)]
struct Progress {
    done: u64,
    total: Option<u64>,
}

/// Whether this is the installed app. The updater replaces the whole folder around the executable
/// when it is not inside an .app, which would be target/release for a build without a bundle.
fn installed() -> bool {
    use tauri::utils::{config::BundleType, platform};
    if cfg!(target_os = "macos") {
        platform::current_exe().is_ok_and(|p| p.parent().is_some_and(|d| d.ends_with("Contents/MacOS")))
    } else {
        matches!(platform::bundle_type(), Some(BundleType::Nsis))
    }
}

/// Look for a newer version. `auto`: the check at start, which development builds skip.
#[tauri::command]
pub async fn update_check(app: AppHandle, state: State<'_, UpdateState>, auto: bool) -> Result<Versions, String> {
    let current = app.package_info().version.to_string();
    if auto && (cfg!(debug_assertions) || !installed()) {
        return Ok(Versions { current, newer: None });
    }
    let updater = app.updater_builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    let newer = found.as_ref().map(|u| u.version.clone());
    *state.found.lock().unwrap() = found;
    Ok(Versions { current, newer })
}

/// Download the version found by the last check (`update-progress` events), install it and start it.
/// Returns false when the download was cancelled; does not return after a successful update.
#[tauri::command]
pub async fn update_install(app: AppHandle, state: State<'_, UpdateState>, main: State<'_, AppState>) -> Result<bool, String> {
    if !installed() {
        return Err("インストールしたアプリではないため、更新できません。".into());
    }
    if main.exporting() {
        return Err("書き出し中は更新できません。".into());
    }
    let update = state.found.lock().unwrap().clone().ok_or("新しいバージョンが見つかっていません。")?;

    let (dl, emitter) = (update.clone(), app.clone());
    let task = tauri::async_runtime::spawn(async move {
        let (mut done, mut sent) = (0u64, 0u64);
        dl.download(
            |n, total| {
                done += n as u64;
                // an event per 256 KB is plenty for a progress bar
                if done - sent >= 256 * 1024 || Some(done) == total {
                    sent = done;
                    let _ = emitter.emit("update-progress", Progress { done, total });
                }
            },
            || {},
        )
        .await
    });
    let handle = task.inner().abort_handle();
    *state.abort.lock().unwrap() = Some(Box::new(move || handle.abort()));
    let result = task.await;
    // from here on it can no longer be cancelled
    *state.abort.lock().unwrap() = None;
    let Ok(downloaded) = result else { return Ok(false) };
    let bytes = downloaded.map_err(|e| e.to_string())?;

    let _ = app.emit("update-installing", ());
    // on Windows this starts the installer and ends the app; the installer starts the new version
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    // an exit with a code: does not ask about changes not exported yet (the choices are saved)
    app.restart()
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
