//! The menu bar (macOS only; on Windows the window has no menu bar and the same keys work in
//! the page). Items of our own are sent to the page as a `menu` event with the item id; the page
//! does the action and keeps the items' enabled state up to date (`menu_state`).

use std::collections::HashMap;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, Runtime, Window};

pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let item = |id: &str, text: &str, accel: Option<&str>| MenuItem::with_id(app, id, text, false, accel);
    let sep = || PredefinedMenuItem::separator(app);
    let name = app.package_info().name.clone();

    let app_menu = Submenu::with_items(
        app,
        &name,
        true,
        &[
            &PredefinedMenuItem::about(app, Some(&format!("{name}について")), None)?,
            &MenuItem::with_id(app, "update", "アップデートを確認…", true, None::<&str>)?,
            &sep()?,
            &PredefinedMenuItem::services(app, Some("サービス"))?,
            &sep()?,
            &PredefinedMenuItem::hide(app, Some(&format!("{name}を隠す")))?,
            &PredefinedMenuItem::hide_others(app, Some("ほかを隠す"))?,
            &PredefinedMenuItem::show_all(app, Some("すべてを表示"))?,
            &sep()?,
            // our own: asks first when there are changes not exported yet, or an export is running
            &MenuItem::with_id(app, "quit", format!("{name}を終了"), true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "ファイル",
        true,
        &[
            &MenuItem::with_id(app, "open", "フォルダを開く…", true, Some("CmdOrCtrl+O"))?,
            &sep()?,
            &item("export", "書き出し…", Some("CmdOrCtrl+E"))?,
            &sep()?,
            &PredefinedMenuItem::close_window(app, Some("ウインドウを閉じる"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "編集",
        true,
        &[
            &item("undo", "取り消す", Some("CmdOrCtrl+Z"))?,
            &item("redo", "やり直す", Some("CmdOrCtrl+Shift+Z"))?,
            &sep()?,
            // the settings of the shown photo, to paste on the selected photos (not text)
            &item("copy", "設定をコピー", Some("CmdOrCtrl+C"))?,
            &item("paste", "設定をペースト", Some("CmdOrCtrl+V"))?,
            &sep()?,
            &item("trash", "ゴミ箱に移動", Some("CmdOrCtrl+Backspace"))?,
            &item("restore", "ゴミ箱から戻す", None)?,
            &sep()?,
            &item("select-all", "すべてを選択", Some("CmdOrCtrl+A"))?,
            &item("select-one", "選択を1枚に戻す", None)?,
            &sep()?,
            &item("reset", "初期値に戻す", None)?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "表示",
        true,
        &[
            // ticked while shown; hiding the only one shown brings up the other (the page decides)
            &CheckMenuItem::with_id(app, "panel-grid", "サムネイル一覧", false, true, Some("CmdOrCtrl+Alt+1"))?,
            &CheckMenuItem::with_id(app, "panel-detail", "メインパネル", false, true, Some("CmdOrCtrl+Alt+2"))?,
            &sep()?,
            &item("mode-overlay", "重ねる", Some("CmdOrCtrl+1"))?,
            &item("mode-side", "並べる", Some("CmdOrCtrl+2"))?,
            &item("mode-hdr", "HDRだけ", Some("CmdOrCtrl+3"))?,
            &item("mode-sdr", "SDRだけ", Some("CmdOrCtrl+4"))?,
            &sep()?,
            &item("zoom-fit", "全体を表示", Some("CmdOrCtrl+0"))?,
            &item("zoom-100", "100%で表示", None)?,
            &item("zoom-in", "拡大", None)?,
            &item("zoom-out", "縮小", None)?,
            &sep()?,
            // a switch here; the D key and the toolbar button show it only while held
            &CheckMenuItem::with_id(app, "default", "デフォルトを表示（D キーを押している間も）", false, false, None::<&str>)?,
            &sep()?,
            &PredefinedMenuItem::fullscreen(app, Some("フルスクリーンにする"))?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "ウインドウ",
        true,
        &[&PredefinedMenuItem::minimize(app, Some("しまう"))?, &PredefinedMenuItem::maximize(app, Some("拡大/縮小"))?],
    )?;
    Menu::with_items(app, &[&app_menu, &file, &edit, &view, &window])
}

/// The right-click menu of a thumbnail (both platforms). Its items send the same `menu` events
/// as the menu bar's. The counts: photos each item goes to (shown when more than one); the trash
/// items appear only when there is something to move that way.
pub fn popup_tile<R: Runtime>(window: &Window<R>, copy: bool, paste: bool, paste_count: usize, trash_count: usize, restore_count: usize) -> tauri::Result<()> {
    let app = window.app_handle();
    let counted = |text: &str, n: usize| if n > 1 { format!("{text}（{n}枚）") } else { text.to_string() };
    let paste_text = counted("設定をペースト", paste_count);
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "copy", "設定をコピー", copy, Some("CmdOrCtrl+C"))?,
            &MenuItem::with_id(app, "paste", paste_text, paste, Some("CmdOrCtrl+V"))?,
            &PredefinedMenuItem::separator(app)?,
        ],
    )?;
    if trash_count > 0 {
        let key = if cfg!(target_os = "macos") { "CmdOrCtrl+Backspace" } else { "Delete" };
        menu.append(&MenuItem::with_id(app, "trash", counted("ゴミ箱に移動", trash_count), true, Some(key))?)?;
    }
    if restore_count > 0 {
        menu.append(&MenuItem::with_id(app, "restore", counted("ゴミ箱から戻す", restore_count), true, None::<&str>)?)?;
    }
    window.popup_menu(&menu)
}

/// Enable or disable our items, and tick check items, by id (unknown ids are ignored).
pub fn set_state<R: Runtime>(app: &AppHandle<R>, enabled: &HashMap<String, bool>, checked: &HashMap<String, bool>) {
    let Some(menu) = app.menu() else { return };
    let find = |id: &str| {
        menu.items().unwrap_or_default().into_iter().find_map(|sub| match sub {
            MenuItemKind::Submenu(s) => s.get(id),
            _ => None,
        })
    };
    for (id, on) in enabled {
        match find(id) {
            Some(MenuItemKind::MenuItem(m)) => drop(m.set_enabled(*on)),
            Some(MenuItemKind::Check(m)) => drop(m.set_enabled(*on)),
            _ => {}
        }
    }
    for (id, on) in checked {
        if let Some(MenuItemKind::Check(m)) = find(id) {
            let _ = m.set_checked(*on);
        }
    }
}
