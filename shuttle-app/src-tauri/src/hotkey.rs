//! The desktop shortcut that shows and hides the panel.
//!
//! GNOME on Wayland gives an app no global hotkeys, so the shortcut is one of GNOME's own custom
//! shortcuts. It runs this program with `--toggle`, and the single-instance plugin hands that to
//! the app already running. The first start registers Ctrl+Space; Settings changes or removes it.

use std::process::Command;

const LIST_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const LIST_KEY: &str = "custom-keybindings";
const OWN_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/shuttle-panel/";

fn gsettings(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gsettings")
        .args(args)
        .output()
        .map_err(|_| "This desktop is not GNOME, so the shortcut cannot be set automatically".to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn entry(path: &str) -> String {
    format!("{LIST_SCHEMA}.custom-keybinding:{path}")
}

/// The quoted strings of a GVariant string array such as `['/a/', '/b/']` or `@as []`.
fn parse_list(raw: &str) -> Vec<String> {
    raw.split('\'').skip(1).step_by(2).map(str::to_string).collect()
}

fn format_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|item| format!("'{item}'")).collect();
    format!("[{}]", quoted.join(", "))
}

/// A GVariant string literal. gsettings parses its value argument, so it must be quoted.
fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// GNOME's spelling of a shortcut: at least one modifier, then one key name.
fn is_binding(binding: &str) -> bool {
    let mut rest = binding;
    let mut modifiers = 0;
    while let Some(after) = rest.strip_prefix('<') {
        let Some((name, tail)) = after.split_once('>') else {
            return false;
        };
        if !matches!(name, "Control" | "Alt" | "Super" | "Shift") {
            return false;
        }
        modifiers += usize::from(name != "Shift");
        rest = tail;
    }
    modifiers > 0 && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// This program's own path, or the AppImage it was started from.
pub fn program() -> Result<String, String> {
    let program = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .ok_or("could not find this program's own path")?;
    // Linux appends this to the path of a running program whose file was replaced by an update.
    let program = program.to_string_lossy();
    Ok(program.strip_suffix(" (deleted)").unwrap_or(&program).to_string())
}

/// What GNOME should run.
fn toggle_command() -> Result<String, String> {
    let program = program()?.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{program}\" --toggle"))
}

/// Shortcuts to try on the first start, best first.
const DEFAULTS: [&str; 3] = ["<Control>space", "<Control>grave", "<Alt>space"];

/// Register the default shortcut on the first start only, so removing it in Settings sticks.
/// Later starts repair the command when the program has moved.
pub fn prepare(data_dir: &std::path::Path) {
    let marker = data_dir.join("panel-hotkey");
    match current() {
        Ok(binding) if !binding.is_empty() => {
            if let Err(e) = apply(&binding) {
                tracing::warn!("the panel shortcut could not be refreshed: {e}");
            }
        }
        Ok(_) if !marker.exists() => {
            if !DEFAULTS.iter().any(|binding| apply(binding).is_ok()) {
                tracing::warn!("no default panel shortcut was free");
                return;
            }
        }
        Ok(_) => return,
        Err(e) => {
            tracing::info!("no panel shortcut: {e}");
            return;
        }
    }
    let _ = std::fs::write(marker, "");
}

/// The shortcut in use, or an empty string.
#[tauri::command]
pub async fn get_panel_hotkey() -> Result<String, String> {
    current()
}

fn current() -> Result<String, String> {
    if !parse_list(&gsettings(&["get", LIST_SCHEMA, LIST_KEY])?).iter().any(|p| p == OWN_PATH) {
        return Ok(String::new());
    }
    let raw = gsettings(&["get", &entry(OWN_PATH), "binding"])?;
    Ok(raw.trim_matches('\'').to_string())
}

/// Set the shortcut, or remove it with an empty `binding`. Other custom shortcuts stay as they are.
#[tauri::command]
pub async fn set_panel_hotkey(binding: String) -> Result<(), String> {
    apply(&binding)
}

fn apply(binding: &str) -> Result<(), String> {
    let mut list = parse_list(&gsettings(&["get", LIST_SCHEMA, LIST_KEY])?);
    if binding.is_empty() {
        list.retain(|path| path != OWN_PATH);
        gsettings(&["set", LIST_SCHEMA, LIST_KEY, &format_list(&list)])?;
        for key in ["name", "command", "binding"] {
            gsettings(&["reset", &entry(OWN_PATH), key])?;
        }
        return Ok(());
    }
    if !is_binding(binding) {
        return Err("A shortcut needs Ctrl, Alt or Super with another key".into());
    }
    for path in list.iter().filter(|path| *path != OWN_PATH) {
        let taken = gsettings(&["get", &entry(path), "binding"]).unwrap_or_default();
        if taken.trim_matches('\'').eq_ignore_ascii_case(binding) {
            let name = gsettings(&["get", &entry(path), "name"]).unwrap_or_default();
            return Err(format!("This shortcut is already used for {name}"));
        }
    }
    let own = entry(OWN_PATH);
    gsettings(&["set", &own, "name", &literal("Show or hide Fedchat")])?;
    gsettings(&["set", &own, "command", &literal(&toggle_command()?)])?;
    gsettings(&["set", &own, "binding", &literal(binding)])?;
    if !list.iter().any(|path| path == OWN_PATH) {
        list.push(OWN_PATH.to_string());
        gsettings(&["set", LIST_SCHEMA, LIST_KEY, &format_list(&list)])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_other_shortcuts_survives_a_round_trip() {
        assert!(parse_list("@as []").is_empty());
        let list = parse_list("['/a/custom0/', '/a/custom1/']");
        assert_eq!(list, ["/a/custom0/", "/a/custom1/"]);
        assert_eq!(format_list(&list), "['/a/custom0/', '/a/custom1/']");
        assert_eq!(format_list(&[]), "[]");
    }

    #[test]
    fn a_shortcut_needs_a_real_modifier_and_one_key() {
        for good in ["<Control>grave", "<Alt>space", "<Control><Shift>m", "<Super>F9"] {
            assert!(is_binding(good), "{good}");
        }
        for bad in ["", "a", "<Shift>a", "<Control>", "<Control", "<Hyper>a", "<Alt>a'b", "<Alt>a b"] {
            assert!(!is_binding(bad), "{bad}");
        }
    }

    #[test]
    fn the_defaults_are_shortcuts_settings_would_accept() {
        assert!(DEFAULTS.iter().all(|binding| is_binding(binding)));
    }

    #[test]
    fn quotes_in_a_path_cannot_end_the_literal() {
        assert_eq!(literal(r"a'b\c"), r"'a\'b\\c'");
    }
}
