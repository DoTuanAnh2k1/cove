//! The embedded WhatsApp Web window a Shuttle call runs in.
//!
//! GOWA carries messages, not call media, so a WhatsApp call is placed in WhatsApp's own web
//! client. The window is created on demand and destroyed when it closes, which keeps idle RSS
//! at zero for a feature most sessions never touch. Each WhatsApp account gets its own browser
//! profile, because the linked-device session must never leak between accounts (and cannot be
//! shared with GOWA, which is a separate linked device). The label is not in
//! `capabilities/default.json`, so the remote page gets no Tauri IPC at all.

use crate::commands::AppState;
use crate::permissions;
use std::path::PathBuf;
use tauri::webview::WebviewWindowBuilder;
use tauri::{AppHandle, Manager, State, WebviewUrl};

/// Prefix of the call window label. One window per account, so a second account's call does
/// not land in the first account's linked session.
const WINDOW_LABEL: &str = "whatsapp-call";

/// A current desktop Chrome user agent. WhatsApp Web answers a WebKitGTK user agent with
/// "update your browser"; the engine underneath is still WebKit, which is why the media grant
/// below and the voice-note workaround in ThreadView.svelte both matter.
#[cfg(target_os = "linux")]
const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
#[cfg(windows)]
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
#[cfg(target_os = "macos")]
const USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

/// Whether a window label belongs to a call window. Used by the permission policy, so it must
/// accept exactly the labels this module hands Tauri.
pub fn is_call_window(label: &str) -> bool {
    label == WINDOW_LABEL || label.strip_prefix(WINDOW_LABEL).is_some_and(|rest| rest.starts_with('-'))
}

fn label_for(account_id: &str) -> String {
    format!("{WINDOW_LABEL}-{}", crate::media_store::safe_dir_name(account_id))
}

/// The per-account browser profile: cookies, localStorage and the linked-device session.
///
/// Windows and Linux take this through `data_directory`. WKWebView has no such directory, so
/// macOS uses a data store identifier instead. macOS 13 and older cannot isolate a WKWebView
/// data store at all; there the accounts share the default store, and a code comment is the
/// only place that gap can live.
fn profile_dir(app: &AppHandle, account_id: &str) -> Result<PathBuf, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "the app is not ready".to_string())?;
    Ok(state
        .db
        .data_dir()
        .join("whatsapp-web")
        .join(crate::media_store::safe_dir_name(account_id)))
}

#[cfg(target_os = "macos")]
fn data_store_id(account_id: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(account_id.as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id
}

/// WKWebView data store identifiers exist from macOS 14. Older systems would share one
/// WhatsApp Web session between every account, so calls stay off there.
#[cfg(target_os = "macos")]
fn macos_isolates_profiles() -> bool {
    std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|v| v.trim().split('.').next().and_then(|m| m.parse::<u32>().ok()))
        .is_some_and(|major| major >= 14)
}

/// A phone number that is compared by digits and mode, never by a value that could break the
/// URL. An empty number is allowed: an inbound call from a group or an unknown caller opens
/// WhatsApp Web as it is, and the person picks up there.
fn clean_phone(phone: &str) -> Result<Option<&str>, String> {
    let digits = phone.trim();
    if digits.is_empty() {
        return Ok(None);
    }
    if digits.len() < 7 || digits.len() > 15 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err("that contact has no phone number to call".into());
    }
    Ok(Some(digits))
}

/// `audio` and `video` also press the call button; `none` only opens the chat, which is what an
/// inbound call needs (a `call.offer` says nothing about the media kind).
fn call_mode(mode: &str) -> Result<&'static str, String> {
    match mode {
        "audio" => Ok("audio"),
        "video" => Ok("video"),
        "none" => Ok("none"),
        other => Err(format!("unknown call mode: {other}")),
    }
}

/// Open (or focus) the call window for one account and one contact.
pub fn open(app: &AppHandle, account_id: &str, phone: &str, mode: &str) -> Result<(), String> {
    let phone = clean_phone(phone)?;
    let mode = call_mode(mode)?;
    #[cfg(target_os = "macos")]
    if !macos_isolates_profiles() {
        return Err(
            "Calls in Fedchat need macOS 14 or newer to keep each account's WhatsApp Web login separate. Use Open in WhatsApp instead."
                .into(),
        );
    }
    let label = label_for(account_id);
    if let Some(existing) = app.get_webview_window(&label) {
        // One window per account: a second call reuses it, so send it to the new chat. The
        // window's own script then presses the call button again on the new page.
        if let Some(phone) = phone {
            // The window's init script reads this override, so it dials with the new request's
            // mode instead of the one the window was created with.
            let _ = existing.eval(format!(
                "sessionStorage.setItem('shuttleCallMode','{mode}');sessionStorage.setItem('shuttleCallTarget','https://web.whatsapp.com/send?phone={phone}');sessionStorage.removeItem('shuttleCallHops');window.__shuttleCall=undefined;location.assign('https://web.whatsapp.com/send?phone={phone}')"
            ));
        }
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }
    let profile = profile_dir(app, account_id)?;
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("could not create the call profile: {e}"))?;
    let url = match phone {
        Some(phone) => format!("https://web.whatsapp.com/send?phone={phone}"),
        None => "https://web.whatsapp.com/".to_string(),
    };
    let url = url
        .parse()
        .map_err(|e| format!("bad call url: {e}"))?;
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title("WhatsApp call")
        .inner_size(430.0, 760.0)
        .min_inner_size(360.0, 560.0)
        .user_agent(USER_AGENT)
        // The window may only ever show WhatsApp Web. Without this a link inside a chat could
        // navigate it elsewhere while it still holds the camera and microphone grant.
        .on_navigation(|url| {
            url.scheme() == "https" && url.host_str() == Some("web.whatsapp.com")
                || url.as_str() == "about:blank"
        })
        .initialization_script(call_script(phone, mode))
        .data_directory(profile);
    #[cfg(target_os = "macos")]
    let builder = builder.data_store_identifier(data_store_id(account_id));
    let window = builder
        .build()
        .map_err(|e| format!("could not open the call window: {e}"))?;
    permissions::install(&window)
        .map_err(|e| format!("could not answer the call window's capture requests: {e}"))?;
    Ok(())
}

/// The script every frame of the call window starts with.
///
/// It shows whatever WhatsApp Web shows (the QR code on a first run) and waits. Once the chat
/// list is on screen the account is linked, so it navigates to the contact's chat, waits for
/// the conversation to open, and then clicks the audio or video call button. Every step is
/// optional: a failure leaves the chat open for the person to press call themselves.
fn call_script(phone: Option<&str>, mode: &str) -> String {
    let target = phone
        .map(|phone| format!("https://web.whatsapp.com/send?phone={phone}"))
        .unwrap_or_default();
    let icon = if mode == "video" {
        "video-call"
    } else {
        "audio-call"
    };
    let labels = if mode == "video" {
        r#"["Video call", "Video"]"#
    } else {
        r#"["Voice call", "Audio call", "Audio"]"#
    };
    format!(
        r#"(() => {{
  const target = sessionStorage.getItem('shuttleCallTarget') || {target:?};
  const mode = sessionStorage.getItem('shuttleCallMode') || {mode:?};
  const icon = {icon:?};
  const labels = {labels};
  const STATE = '__shuttleCall';
  const state = (window[STATE] = window[STATE] || {{ clicked: false }});
  // Navigations reset `window`, so the retry count has to outlive the document.
  const hops = () => Number(sessionStorage.getItem('shuttleCallHops') || 0);
  const started = Date.now();
  const chatList = () =>
    document.querySelector('#pane-side, [data-testid="chat-list"], [aria-label="Chat list"]');
  const openChat = () => document.querySelector('#main');
  const buttonFor = () => {{
    const glyph = document.querySelector('[data-icon="' + icon + '"]');
    const fromGlyph = glyph && (glyph.closest('button') || glyph.closest('[role="button"]'));
    if (fromGlyph) return fromGlyph;
    const named = labels
      .map((label) => document.querySelector('[aria-label="' + label + '"], [title="' + label + '"]'))
      .find(Boolean);
    if (named) return named.closest('button') || named.closest('[role="button"]') || named;
    // The UI language is the account's, so fall back to any header button that names the mode.
    const wanted = {pattern};
    return Array.from(document.querySelectorAll('#main header [aria-label], #main header [role="button"]'))
      .find((node) => wanted.test(node.getAttribute('aria-label') || node.getAttribute('title') || ''));
  }};
  const tick = () => {{
    if (Date.now() - started > 300000 || !target) return clearInterval(timer);
    if (openChat()) {{
      if (mode === 'none' || state.clicked) return clearInterval(timer);
      const button = buttonFor();
      if (!button) return;
      state.clicked = true;
      sessionStorage.removeItem('shuttleCallHops');
      sessionStorage.removeItem('shuttleCallMode');
      sessionStorage.removeItem('shuttleCallTarget');
      button.click();
      return clearInterval(timer);
    }}
    if (!chatList()) return; // the QR code, a spinner, or a stalled load: leave it alone
    if (hops() >= 3) return clearInterval(timer);
    sessionStorage.setItem('shuttleCallHops', String(hops() + 1));
    location.replace(target);
    clearInterval(timer);
  }};
  const timer = setInterval(tick, 1000);
  tick();
}})();"#,
        pattern = if mode == "video" {
            "/video/i"
        } else {
            "/voice|audio/i"
        }
    )
}

/// Open the WhatsApp Web call window for one contact of one WhatsApp account.
#[tauri::command]
pub fn open_whatsapp_call(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    phone: String,
    mode: String,
) -> Result<(), String> {
    let account = state
        .db
        .get_account(&account_id)
        .map_err(|e| e.to_string())?;
    if account.connector_id != "whatsapp" {
        return Err("only WhatsApp calls go through WhatsApp Web".into());
    }
    open(&app, &account_id, &phone, &mode)
}

#[cfg(test)]
mod tests {
    use super::{call_mode, clean_phone, is_call_window, label_for};

    #[test]
    fn only_call_labels_are_call_windows() {
        assert!(is_call_window("whatsapp-call"));
        assert!(is_call_window("whatsapp-call-5f2a7c1e"));
        assert!(!is_call_window("main"));
        assert!(!is_call_window("whatsapp-calling"));
        assert!(!is_call_window("whatsapp-callx"));
        assert!(!is_call_window(""));
    }

    #[test]
    fn each_account_gets_its_own_profile_label() {
        assert_ne!(label_for("account-a"), label_for("account-b"));
        assert!(is_call_window(&label_for("account-a")));
        // A label Tauri can carry: no separators beyond alphanumerics, dash and underscore.
        assert!(label_for("a/b:c").chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn a_phone_number_is_digits_only() {
        assert_eq!(clean_phone(" 15551234567 "), Ok(Some("15551234567")));
        assert_eq!(clean_phone(""), Ok(None));
        assert_eq!(clean_phone("   "), Ok(None));
        assert!(clean_phone("1555123456").is_ok());
        assert!(clean_phone("123456").is_err());
        assert!(clean_phone("1555123456789012").is_err());
        assert!(clean_phone("+15551234567").is_err());
        assert!(clean_phone("1555-123-4567").is_err());
    }

    #[test]
    fn only_the_known_call_modes_are_accepted() {
        assert_eq!(call_mode("audio"), Ok("audio"));
        assert_eq!(call_mode("video"), Ok("video"));
        assert_eq!(call_mode("none"), Ok("none"));
        assert!(call_mode("screen").is_err());
    }
}
