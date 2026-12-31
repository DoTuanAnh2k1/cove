//! Starting hidden with the system, on macOS and Windows. Linux writes its own desktop entries
//! (`autostart.rs`).

use std::path::Path;
use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

/// The first start turns it on. Later starts leave it alone, so switching it off in Settings sticks.
pub fn prepare(app: &AppHandle, data_dir: &Path) {
    let marker = data_dir.join("autostart-offered");
    if marker.exists() {
        return;
    }
    match app.autolaunch().enable() {
        Ok(()) => drop(std::fs::write(marker, "")),
        Err(e) => tracing::warn!("could not set up starting with the system: {e}"),
    }
}

#[tauri::command]
pub async fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub async fn set_autostart(app: AppHandle, on: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    if on { launcher.enable() } else { launcher.disable() }.map_err(|e| e.to_string())
}
