//! Running without a terminal: an entry in the applications menu, and one that starts the app
//! hidden when the desktop session starts. Both are plain desktop entry files.

use std::path::{Path, PathBuf};

const FILE: &str = "hop-thu.desktop";

fn home(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(fallback)))
}

fn autostart_file() -> Option<PathBuf> {
    Some(home("XDG_CONFIG_HOME", ".config")?.join("autostart").join(FILE))
}

fn menu_file() -> Option<PathBuf> {
    Some(home("XDG_DATA_HOME", ".local/share")?.join("applications").join(FILE))
}

/// A quoted argument of an `Exec` line. The key is itself an escaped string, so a backslash is
/// written four times and `%`, which starts a field code, twice.
fn quoted(program: &str) -> String {
    let mut out = String::from("\"");
    for c in program.chars() {
        match c {
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry(program: &str, icon: &str, hidden: bool) -> String {
    let exec = quoted(program) + if hidden { " --hidden" } else { "" };
    format!(
        "[Desktop Entry]\nType=Application\nName=Fedchat\nComment=Messenger, WhatsApp, Telegram, Zalo, Instagram and WorkAI in one place\nExec={exec}\nIcon={icon}\nTerminal=false\nCategories=Network;InstantMessaging;\nStartupNotify=false\n"
    )
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

fn install(path: Option<PathBuf>, data_dir: &Path, hidden: bool) -> Result<(), String> {
    let path = path.ok_or("could not find your home folder")?;
    let program = crate::hotkey::program()?;
    let icon = data_dir.join("fedchat-icon.png");
    for old in ["gom-icon.png", "cove-icon.png"] {
        let _ = std::fs::remove_file(data_dir.join(old)); // names it had before
    }
    let bytes: &[u8] = include_bytes!("../icons/icon-256.png");
    if std::fs::read(&icon).ok().as_deref() != Some(bytes) {
        std::fs::write(&icon, bytes).map_err(|e| e.to_string())?;
    }
    write(&path, &entry(&program, &icon.to_string_lossy(), hidden)).map_err(|e| e.to_string())
}

/// The first start turns both on. Later starts only follow a program that moved, so switching
/// autostart off in Settings sticks.
pub fn prepare(data_dir: &Path) {
    let marker = data_dir.join("autostart-offered");
    let wanted = !marker.exists() || autostart_file().is_some_and(|path| path.exists());
    let result = install(menu_file(), data_dir, false)
        .and_then(|()| if wanted { install(autostart_file(), data_dir, true) } else { Ok(()) });
    match result {
        Ok(()) => drop(std::fs::write(marker, "")),
        Err(e) => tracing::warn!("could not set up starting with the desktop: {e}"),
    }
}

#[tauri::command]
pub async fn get_autostart() -> bool {
    autostart_file().is_some_and(|path| path.exists())
}

#[tauri::command]
pub async fn set_autostart(
    state: tauri::State<'_, crate::commands::AppState>,
    on: bool,
) -> Result<(), String> {
    if on {
        return install(autostart_file(), state.db.data_dir(), true);
    }
    match autostart_file().map(std::fs::remove_file) {
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_autostart_entry_starts_hidden() {
        let text = entry("/home/me/my apps/hop-thu", "/i.png", true);
        assert!(text.contains("\nExec=\"/home/me/my apps/hop-thu\" --hidden\n"));
        assert!(!entry("/a", "/i.png", false).contains("--hidden"));
    }

    #[test]
    fn special_characters_in_the_path_are_escaped() {
        assert_eq!(quoted("/a$b%c"), "\"/a\\\\$b%%c\"");
    }
}
