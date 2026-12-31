//! Lifecycle of the main window, plus the WebView unload that keeps a tray-hidden Shuttle cheap.
//!
//! Closing the window hides it to the tray, so the window and its WebView would otherwise stay
//! alive all day for a UI nobody is looking at. After `performance.unload_hidden_after_secs`
//! hidden, the window is destroyed and its renderer process exits; showing it again rebuilds it
//! from the app config. Everything the user relies on while hidden (notifications, sync,
//! reminders, scheduled messages, the tray tooltip) runs in Rust and keeps running.

use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalSize, Runtime, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::connectors::AppEvent;
use crate::models::CallState;

/// Where the main window is right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// A window exists and the user may be looking at it.
    Visible,
    /// Hidden to the tray.
    Hidden { since: Instant },
    /// The window is gone and its renderer exited. Showing it rebuilds it.
    Unloaded,
}

/// Window size and position captured before the window is destroyed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    /// A maximized window reports the screen size, which would become its restored size.
    maximized: bool,
    size: Option<LogicalSize<f64>>,
    position: Option<LogicalPosition<f64>>,
}

/// The settings the unload decision reads.
#[derive(Clone, Copy, Debug)]
pub struct UnloadPolicy {
    pub enabled: bool,
    pub delay: Duration,
}

impl Default for UnloadPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            delay: Duration::from_secs(600),
        }
    }
}

/// Every input to the unload decision, so it can be decided without a running app.
#[derive(Clone, Copy, Debug)]
pub struct UnloadCheck {
    pub policy: UnloadPolicy,
    /// The phase the timer found when it fired.
    pub phase: Phase,
    /// The hide generation the timer was armed with.
    pub fired_generation: u64,
    /// The current generation.
    pub generation: u64,
    pub in_call: bool,
    /// The page holds something a rebuild would lose.
    pub held: bool,
}

/// Whether the armed timer may still destroy the window.
///
/// A call is the one thing the user watches the app for while it is hidden, so it holds the
/// window open. A different generation means the window was shown again or hidden again since,
/// which leaves the armed timer stale.
pub fn should_unload(check: UnloadCheck) -> bool {
    check.policy.enabled
        && !check.in_call
        && !check.held
        && matches!(check.phase, Phase::Hidden { .. })
        && check.generation == check.fired_generation
}

/// Whether an exit request is the last window closing rather than a quit the user asked for.
///
/// Tray Quit and `restart_app` go through `AppHandle::exit`/`request_restart` and carry a code.
/// Only the last window going away arrives with none, and that must not end the app.
pub fn keeps_app_alive(code: Option<i32>) -> bool {
    code.is_none()
}

struct State {
    phase: Phase,
    /// Bumped on every show and hide, so an armed timer can tell it went stale.
    generation: u64,
    geometry: Option<Geometry>,
    /// Last unread total, so a rebuilt window's badge agrees with what the tray showed meanwhile.
    unread: i64,
    /// Every ringing or running call: an account can ring while another is in a call, and the
    /// window must outlive the last of them.
    calls: Vec<CallState>,
}

impl State {
    const fn new() -> Self {
        Self {
            phase: Phase::Visible,
            generation: 0,
            geometry: None,
            unread: 0,
            calls: Vec::new(),
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());

/// Set by the page while it holds something a rebuild would lose.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn hold(hold: bool) {
    HELD.store(hold, std::sync::atomic::Ordering::Relaxed);
}

fn policy<R: Runtime>(app: &AppHandle<R>) -> UnloadPolicy {
    let performance = crate::commands::performance_config(app);
    // For the live checks, which cannot wait ten minutes.
    if let Some(secs) = std::env::var("SHUTTLE_UNLOAD_SECS").ok().and_then(|v| v.parse().ok()) {
        return UnloadPolicy { enabled: true, delay: Duration::from_secs(secs) };
    }
    UnloadPolicy {
        enabled: performance.unload_hidden_window,
        delay: Duration::from_secs(u64::from(performance.unload_hidden_after_secs.max(5))),
    }
}

/// Width of the panel in logical pixels. Its height is the whole work area.
const PANEL_WIDTH: f64 = 420.0;

/// Whether the panel is spread over the whole work area to show a picture or video.
static WIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Give the picture viewer the whole screen, and the panel its own width back afterwards.
#[tauri::command]
pub fn set_viewer_wide(window: WebviewWindow, wide: bool) {
    WIDE.store(wide, std::sync::atomic::Ordering::Relaxed);
    dock(&window);
}

/// Put the panel against the left edge of the main screen, clear of the desktop's own bars.
pub fn dock<R: Runtime>(win: &WebviewWindow<R>) {
    let monitor = win
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| win.current_monitor().ok().flatten())
        .or_else(|| win.available_monitors().ok()?.into_iter().next());
    let Some(monitor) = monitor else {
        return;
    };
    let area = monitor.work_area();
    let width = if WIDE.load(std::sync::atomic::Ordering::Relaxed) {
        area.size.width
    } else {
        (PANEL_WIDTH * monitor.scale_factor()).round() as u32
    };
    let size = PhysicalSize::new(width.min(area.size.width), area.size.height);
    let _ = win.set_size(size);
    let _ = win.set_position(area.position);
}

/// Show the window with the keyboard in it.
///
/// GNOME refuses the keyboard to a window that asks with an old timestamp, taking it for one that
/// popped up by itself, and GTK asks with the last time this app was touched. The shortcut was
/// pressed just now, so the window has to say so.
#[cfg(target_os = "linux")]
fn take_keyboard<R: Runtime>(win: &WebviewWindow<R>) {
    use gtk::prelude::*;
    let target = win.clone();
    let _ = win.run_on_main_thread(move || {
        let Ok(window) = target.gtk_window() else {
            return;
        };
        let Some(surface) = window.window().and_then(|w| w.downcast::<gdkx11::X11Window>().ok())
        else {
            return window.present();
        };
        let now = gdkx11::functions::x11_get_server_time(&surface);
        surface.set_user_time(now);
        window.present_with_time(now);
        let _ = target.with_webview(|view| view.inner().grab_focus());
    });
}

static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// Remember the app for [`on_screen`], which connectors call without a handle.
pub fn remember(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// Whether the user has the panel in front of them. It stays above other windows, so while it is
/// shown a new message is already in view and needs no notification.
pub fn on_screen() -> bool {
    let phase = STATE.lock().phase;
    let window = || APP.get()?.get_webview_window("main");
    in_view(phase, false)
        && window().is_some_and(|win| in_view(phase, win.is_minimized().unwrap_or(false)))
}

fn in_view(phase: Phase, minimized: bool) -> bool {
    matches!(phase, Phase::Visible) && !minimized
}

/// The hotkey: hide the panel when it is on screen, else bring it up.
pub fn toggle<R: Runtime>(app: &AppHandle<R>) {
    let visible = matches!(STATE.lock().phase, Phase::Visible)
        && app
            .get_webview_window("main")
            .is_some_and(|win| win.is_visible().unwrap_or(true) && !win.is_minimized().unwrap_or(false));
    if visible {
        hide(app);
    } else {
        show(app);
    }
}

/// Show the main window, rebuilding its webview if it was unloaded.
pub fn show<R: Runtime>(app: &AppHandle<R>) {
    let (needs_rebuild, geometry) = {
        let mut state = STATE.lock();
        state.generation += 1;
        let needs_rebuild = matches!(state.phase, Phase::Unloaded);
        state.phase = Phase::Visible;
        (needs_rebuild, state.geometry)
    };
    if needs_rebuild {
        WIDE.store(false, std::sync::atomic::Ordering::Relaxed);
        if rebuild(app, geometry).is_none() {
            STATE.lock().phase = Phase::Unloaded;
            return;
        }
        // The window was not there to carry the badge while it was gone.
        let unread = STATE.lock().unread;
        crate::tray::set_unread(app, unread);
        return;
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        dock(&win);
        #[cfg(target_os = "linux")]
        take_keyboard(&win);
        let _ = win.show();
        // A window manager may place a window anew when it appears.
        dock(&win);
        let _ = win.set_focus();
    }
}

/// Hide the main window to the tray and arm the unload timer.
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    let unload = policy(app);
    let generation = {
        let mut state = STATE.lock();
        if matches!(state.phase, Phase::Unloaded) {
            return;
        }
        state.generation += 1;
        state.phase = Phase::Hidden {
            since: Instant::now(),
        };
        state.generation
    };
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    arm_unload(app, unload, generation);
}

fn arm_unload<R: Runtime>(app: &AppHandle<R>, unload: UnloadPolicy, generation: u64) {
    if !unload.enabled {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(unload.delay).await;
        try_unload(&handle, generation);
    });
}

/// A call that held a hidden window open has ended: start its grace period again, since the
/// timer armed at hide time already fired and gave up.
fn rearm_after_call<R: Runtime>(app: &AppHandle<R>) {
    let generation = {
        let mut state = STATE.lock();
        if !matches!(state.phase, Phase::Hidden { .. }) {
            return;
        }
        state.generation += 1;
        state.generation
    };
    arm_unload(app, policy(app), generation);
}

fn try_unload<R: Runtime>(app: &AppHandle<R>, fired_generation: u64) {
    let policy = policy(app);
    let check = {
        let state = STATE.lock();
        UnloadCheck {
            policy,
            phase: state.phase,
            fired_generation,
            generation: state.generation,
            in_call: !state.calls.is_empty(),
            held: HELD.load(std::sync::atomic::Ordering::Relaxed),
        }
    };
    if !should_unload(check) {
        if should_unload(UnloadCheck { held: false, ..check }) {
            arm_unload(app, policy, fired_generation);
        }
        return;
    }
    let Some(win) = app.get_webview_window("main") else {
        STATE.lock().phase = Phase::Unloaded;
        return;
    };
    let geometry = read_geometry(&win);
    {
        let mut state = STATE.lock();
        state.geometry = geometry.or(state.geometry);
        state.phase = Phase::Unloaded;
        state.generation += 1;
    }
    let hidden_for = match check.phase {
        Phase::Hidden { since } => since.elapsed(),
        _ => Duration::ZERO,
    };
    // WebKitGTK leaves the WebProcess running once its window is destroyed, which would keep the
    // memory this feature exists to free. Ending the process is the only way to get it back.
    #[cfg(target_os = "linux")]
    let _ = win.with_webview(|platform| {
        use webkit2gtk::WebViewExt;
        platform.inner().terminate_web_process();
    });
    // Skips the close handler, so this destroys the window instead of hiding it again.
    if let Err(e) = win.destroy() {
        tracing::warn!("could not unload the hidden main window: {e}");
        STATE.lock().phase = Phase::Hidden {
            since: Instant::now() - hidden_for,
        };
        return;
    }
    // The allocator keeps what the page's traffic used until it is asked to give it back.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(2));
        // SAFETY: `malloc_trim` has no preconditions and is safe to call from any thread.
        unsafe { libc::malloc_trim(0) };
    });
    tracing::debug!(
        "unloaded the main window after {}s hidden",
        hidden_for.as_secs()
    );
}

fn read_geometry<R: Runtime>(win: &WebviewWindow<R>) -> Option<Geometry> {
    let maximized = win.is_maximized().unwrap_or(false);
    if maximized {
        return Some(Geometry {
            maximized,
            size: None,
            position: None,
        });
    }
    let scale = win.scale_factor().unwrap_or(1.0);
    Some(Geometry {
        maximized,
        size: win
            .inner_size()
            .ok()
            .map(|size| size.to_logical::<f64>(scale)),
        position: win
            .outer_position()
            .ok()
            .map(|position| position.to_logical::<f64>(scale)),
    })
}

/// Build the main window again from the app config and run the per-window setup once more.
fn rebuild<R: Runtime>(app: &AppHandle<R>, geometry: Option<Geometry>) -> Option<WebviewWindow<R>> {
    let window_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .cloned()?;
    let mut builder = match WebviewWindowBuilder::from_config(app, &window_config) {
        Ok(builder) => builder,
        Err(e) => {
            tracing::error!("could not rebuild the main window: {e}");
            return None;
        }
    };
    if let Some(Geometry {
        size: Some(size), ..
    }) = geometry
    {
        builder = builder.inner_size(size.width, size.height);
    }
    if let Some(Geometry {
        position: Some(position),
        ..
    }) = geometry
    {
        builder = builder.position(position.x, position.y);
    }
    let win = match builder.build() {
        Ok(win) => win,
        Err(e) => {
            tracing::error!("could not rebuild the main window: {e}");
            return None;
        }
    };
    #[cfg(target_os = "linux")]
    let _ = crate::prepare_main_window(&win)
        .inspect_err(|e| tracing::warn!("could not finish the rebuilt window: {e}"));
    #[cfg(not(target_os = "linux"))]
    if let Err(e) = crate::prepare_main_window(&win) {
        tracing::warn!("could not finish the rebuilt window: {e}");
    }
    if geometry.is_some_and(|geometry| geometry.maximized) {
        let _ = win.maximize();
    }
    let _ = win.unminimize();
    dock(&win);
    #[cfg(target_os = "linux")]
    take_keyboard(&win);
    let _ = win.show();
    dock(&win);
    let _ = win.set_focus();
    // X11 can drop an icon set before the window is mapped, as at startup.
    #[cfg(not(target_os = "macos"))]
    let _ = crate::apply_window_icon(&win);
    Some(win)
}

/// Fold one connector event into the lifecycle: the unread total the tray shows while the window
/// is unloaded, and the call that holds the window open.
pub fn note_event<R: Runtime>(app: &AppHandle<R>, event: &AppEvent) {
    if let Some(total) = event.payload.get("unread_total").and_then(|v| v.as_i64()) {
        STATE.lock().unread = total;
        crate::tray::set_unread(app, total);
    }
    match event.kind.as_str() {
        "call.ringing" => {
            if let Ok(call) = serde_json::from_value::<CallState>(event.payload.clone()) {
                let inbound = call.direction == "inbound";
                note_call(&mut STATE.lock().calls, call);
                // The Answer and Reject buttons live in the main window, so an incoming call
                // brings it back even after the tray unloaded it.
                if inbound {
                    show(app);
                }
            }
        }
        "call.connected" => {
            if let Ok(call) = serde_json::from_value::<CallState>(event.payload.clone()) {
                note_call(&mut STATE.lock().calls, call);
            }
        }
        "call.ended" | "call.error" => {
            let Ok(ended) = serde_json::from_value::<CallState>(event.payload.clone()) else {
                return;
            };
            let cleared = {
                let mut state = STATE.lock();
                let before = state.calls.len();
                state.calls.retain(|call| !ends_call(call, &ended));
                before > 0 && state.calls.is_empty()
            };
            if cleared {
                rearm_after_call(app);
            }
        }
        _ => {}
    }
}

/// The call in progress, so a rebuilt window puts its call panel back.
pub fn current_call() -> Option<CallState> {
    call_to_restore(&STATE.lock().calls)
}

/// Keeps the newest facts about a call, without the media address or name an update left out.
fn note_call(calls: &mut Vec<CallState>, mut call: CallState) {
    if let Some(at) = calls.iter().position(|known| ends_call(known, &call)) {
        let known = calls.remove(at);
        call.media_url = call.media_url.or(known.media_url);
        call.remote_name = call.remote_name.or(known.remote_name);
    }
    calls.push(call);
}

/// A call the person is in comes before one that is only ringing.
fn call_to_restore(calls: &[CallState]) -> Option<CallState> {
    let waiting = |call: &CallState| call.direction == "inbound" && call.status == "ringing";
    let in_it = calls.iter().rfind(|call| !waiting(call));
    in_it.or(calls.last()).cloned()
}

/// Whether an end event is about the call in progress: the same account and the same call id.
/// One account's reject must never take another account's ringing call off the screen. An event
/// that carries no call id (a start that failed before it became a call) only ends the attempt
/// in the same chat it named.
fn ends_call(current: &CallState, ended: &CallState) -> bool {
    if current.account_id != ended.account_id {
        return false;
    }
    if !ended.call_id.is_empty() {
        return current.call_id == ended.call_id;
    }
    !ended.conversation_id.is_empty() && current.conversation_id == ended.conversation_id
}

#[cfg(test)]
mod tests {
    use super::{
        call_to_restore, ends_call, keeps_app_alive, note_call, should_unload, Phase, UnloadCheck,
        UnloadPolicy,
    };
    use crate::models::CallState;
    use std::time::{Duration, Instant};

    fn policy(enabled: bool) -> UnloadPolicy {
        UnloadPolicy {
            enabled,
            delay: Duration::from_secs(120),
        }
    }

    fn hidden() -> Phase {
        Phase::Hidden {
            since: Instant::now(),
        }
    }

    fn check(phase: Phase, generation: u64) -> UnloadCheck {
        UnloadCheck {
            policy: policy(true),
            phase,
            fired_generation: generation,
            generation,
            in_call: false,
            held: false,
        }
    }

    #[test]
    fn a_hidden_window_past_its_grace_period_is_unloaded() {
        assert!(should_unload(check(hidden(), 3)));
    }

    #[test]
    fn showing_the_window_again_cancels_the_armed_timer() {
        let mut shown = check(hidden(), 3);
        shown.generation = 4;
        assert!(!should_unload(shown));
        assert!(!should_unload(check(Phase::Visible, 3)));
    }

    #[test]
    fn only_a_panel_on_the_screen_replaces_notifications() {
        assert!(super::in_view(Phase::Visible, false));
        assert!(!super::in_view(Phase::Visible, true));
        assert!(!super::in_view(hidden(), false));
        assert!(!super::in_view(Phase::Unloaded, false));
    }

    #[test]
    fn a_rebuilt_window_is_not_unloaded_again() {
        assert!(!should_unload(check(Phase::Unloaded, 5)));
    }

    #[test]
    fn a_call_holds_the_window_open() {
        let mut in_call = check(hidden(), 3);
        in_call.in_call = true;
        assert!(!should_unload(in_call));
    }

    #[test]
    fn unsent_work_holds_the_window_open() {
        let mut held = check(hidden(), 3);
        held.held = true;
        assert!(!should_unload(held));
    }

    #[test]
    fn the_setting_off_never_unloads() {
        let mut off = check(hidden(), 3);
        off.policy = policy(false);
        assert!(!should_unload(off));
    }

    #[test]
    fn only_a_quit_the_user_asked_for_exits() {
        assert!(keeps_app_alive(None));
        assert!(!keeps_app_alive(Some(0)));
        assert!(!keeps_app_alive(Some(tauri::RESTART_EXIT_CODE)));
    }

    #[test]
    fn only_the_call_that_ended_leaves_its_slot() {
        fn call(account: &str, call_id: &str, conversation: &str) -> CallState {
            CallState {
                call_id: call_id.into(),
                conversation_id: conversation.into(),
                account_id: account.into(),
                direction: "inbound".into(),
                mode: "none".into(),
                status: "ringing".into(),
                remote_name: None,
                message: None,
                media_url: None,
            }
        }
        let current = call("acc-a", "CALL1", "");
        assert!(ends_call(&current, &call("acc-a", "CALL1", "")));
        // Another call on the same account, and the same call id on another account.
        assert!(!ends_call(&current, &call("acc-a", "CALL2", "")));
        assert!(!ends_call(&current, &call("acc-b", "CALL1", "")));
        // A failed start names its chat and no call id.
        let outbound = call("acc-a", "", "chat-1");
        assert!(ends_call(&outbound, &call("acc-a", "", "chat-1")));
        assert!(!ends_call(&outbound, &call("acc-a", "", "chat-2")));
        assert!(!ends_call(&outbound, &call("acc-b", "", "chat-1")));
    }

    #[test]
    fn a_missed_ring_does_not_forget_the_call_the_person_is_in() {
        let call = |account: &str, id: &str, direction: &str, status: &str| CallState {
            call_id: id.into(),
            account_id: account.into(),
            direction: direction.into(),
            status: status.into(),
            ..CallState::default()
        };
        let mut calls = Vec::new();
        let mut placed = call("acc-a", "CALL1", "outbound", "ringing");
        placed.media_url = Some("ws://127.0.0.1:1/media".into());
        note_call(&mut calls, placed);
        note_call(&mut calls, call("acc-a", "CALL1", "outbound", "connected"));
        note_call(&mut calls, call("acc-b", "CALL2", "inbound", "ringing"));
        assert_eq!(calls.len(), 2);
        let restored = call_to_restore(&calls).unwrap();
        assert_eq!(restored.call_id, "CALL1");
        assert!(restored.media_url.is_some());

        let missed = call("acc-b", "CALL2", "inbound", "missed");
        calls.retain(|known| !ends_call(known, &missed));
        assert_eq!(call_to_restore(&calls).unwrap().status, "connected");
    }
}
