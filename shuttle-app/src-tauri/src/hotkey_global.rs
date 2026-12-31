//! The shortcut that shows and hides the panel, on macOS and Windows.
//!
//! These systems let an app register a global shortcut itself. Linux goes through GNOME instead
//! (`hotkey.rs`). Both spell a shortcut the way GNOME does, such as `<Control>space`.

use crate::commands::AppState;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// Shortcuts to try on the first start, best first. macOS keeps Control+Space for switching
/// between keyboard layouts.
#[cfg(target_os = "macos")]
const DEFAULTS: [&str; 2] = ["<Alt>space", "<Control>grave"];
#[cfg(not(target_os = "macos"))]
const DEFAULTS: [&str; 2] = ["<Control>space", "<Control>grave"];

/// Holds the shortcut in use. An empty file means it was removed in Settings.
fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("panel-hotkey")
}

/// `<Control><Shift>grave` as the shortcut library writes it, `Control+Shift+Backquote`.
fn accelerator(binding: &str) -> Option<String> {
    let mut rest = binding;
    let mut parts: Vec<String> = Vec::new();
    let mut held = false;
    while let Some((name, tail)) = rest.strip_prefix('<').and_then(|r| r.split_once('>')) {
        if !matches!(name, "Control" | "Alt" | "Super" | "Shift") {
            return None;
        }
        held |= name != "Shift";
        parts.push(name.to_string());
        rest = tail;
    }
    let key = match rest {
        "space" => "Space".to_string(),
        "grave" => "Backquote".to_string(),
        "minus" => "Minus".to_string(),
        "equal" => "Equal".to_string(),
        "bracketleft" => "BracketLeft".to_string(),
        "bracketright" => "BracketRight".to_string(),
        "backslash" => "Backslash".to_string(),
        "semicolon" => "Semicolon".to_string(),
        "apostrophe" => "Quote".to_string(),
        "comma" => "Comma".to_string(),
        "period" => "Period".to_string(),
        "slash" => "Slash".to_string(),
        key if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric()) => key.to_uppercase(),
        _ => return None,
    };
    parts.push(key);
    held.then(|| parts.join("+"))
}

fn register(app: &AppHandle, binding: &str) -> Result<(), String> {
    let keys = accelerator(binding).ok_or("A shortcut needs Ctrl, Alt or Super with another key")?;
    app.global_shortcut()
        .on_shortcut(keys.as_str(), |app, _, event| {
            if event.state == ShortcutState::Pressed {
                crate::main_window::toggle(app);
            }
        })
        .map_err(|_| "Another app already uses this shortcut".to_string())
}

/// Turn the shortcut on: the saved one, or on the first start the first default that is free.
pub fn prepare(app: &AppHandle, data_dir: &Path) {
    match std::fs::read_to_string(file(data_dir)) {
        Ok(saved) if saved.is_empty() => {}
        Ok(saved) => {
            if let Err(e) = register(app, &saved) {
                tracing::warn!("the panel shortcut is not available: {e}");
            }
        }
        Err(_) => match DEFAULTS.iter().find(|binding| register(app, binding).is_ok()) {
            Some(binding) => drop(std::fs::write(file(data_dir), binding)),
            None => tracing::warn!("no default panel shortcut was free"),
        },
    }
}

/// The shortcut in use, or an empty string.
#[tauri::command]
pub async fn get_panel_hotkey(state: State<'_, AppState>) -> Result<String, String> {
    Ok(std::fs::read_to_string(file(state.db.data_dir())).unwrap_or_default())
}

/// Set the shortcut, or remove it with an empty `binding`.
#[tauri::command]
pub async fn set_panel_hotkey(
    app: AppHandle,
    state: State<'_, AppState>,
    binding: String,
) -> Result<(), String> {
    let path = file(state.db.data_dir());
    let before = std::fs::read_to_string(&path).unwrap_or_default();
    app.global_shortcut().unregister_all().map_err(|e| e.to_string())?;
    if !binding.is_empty() {
        if let Err(e) = register(&app, &binding) {
            if !before.is_empty() {
                let _ = register(&app, &before);
            }
            return Err(e);
        }
    }
    std::fs::write(path, binding).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri_plugin_global_shortcut::Shortcut;

    #[test]
    fn every_shortcut_the_settings_can_record_is_understood() {
        for key in [
            "space", "grave", "minus", "equal", "bracketleft", "bracketright", "backslash",
            "semicolon", "apostrophe", "comma", "period", "slash", "a", "z", "0", "9", "F1", "F12",
        ] {
            let keys = accelerator(&format!("<Control><Alt><Super><Shift>{key}")).unwrap();
            assert!(keys.parse::<Shortcut>().is_ok(), "{keys}");
        }
        for binding in DEFAULTS {
            assert!(accelerator(binding).unwrap().parse::<Shortcut>().is_ok());
        }
    }

    #[test]
    fn a_shortcut_needs_a_modifier_and_a_key() {
        for bad in ["", "a", "<Shift>a", "<Control>", "<Hyper>a", "<Control>a b"] {
            assert_eq!(accelerator(bad), None, "{bad}");
        }
    }
}
