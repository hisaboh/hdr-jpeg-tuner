// Spike: check whether Ultra HDR (gain map) JPEGs render as HDR in Tauri's webview.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
