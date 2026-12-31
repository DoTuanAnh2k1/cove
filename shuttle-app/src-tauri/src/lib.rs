#[cfg_attr(not(target_os = "linux"), path = "autostart_plugin.rs")]
mod autostart;
mod calendar;
mod clipboard;
mod commands;
mod components;
mod config;
mod connectors;
mod crypto;
mod db;
mod diagnostics;
mod email_auth;
mod env;
#[cfg_attr(not(target_os = "linux"), path = "hotkey_global.rs")]
mod hotkey;
mod link_preview;
mod main_window;
mod media_store;
mod models;
mod notifications;
mod permissions;
mod screen_capture;
mod secrets;
mod telemetry;
mod translate;
mod tray;
mod updates;
mod web_login;
mod whatsapp_call;

use commands::{init_state, AppState, APP_HANDLE};
use tauri::{Manager, RunEvent, WindowEvent};

#[cfg(not(target_os = "macos"))]
fn apply_window_icon<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon-128.png"))
        .ok()
        .or_else(|| win.app_handle().default_window_icon().cloned());
    #[cfg(not(target_os = "linux"))]
    let icon = win.app_handle().default_window_icon().cloned();
    match icon {
        Some(icon) => win.set_icon(icon),
        None => Ok(()),
    }
}

/// Everything the main window needs that the config file alone cannot give it: engine tuning, its
/// window icon, and the microphone grant. Runs at startup and again whenever the tray rebuilds
/// the window after an unload.
pub(crate) fn prepare_main_window<R: tauri::Runtime>(
    win: &tauri::WebviewWindow<R>,
) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    if commands::performance_config(win.app_handle()).low_memory_webview {
        apply_low_memory_webview(win);
    }
    #[cfg(target_os = "linux")]
    {
        show_composed_text_inline(win);
        draw_without_waiting(win);
    }
    #[cfg(not(target_os = "macos"))]
    apply_window_icon(win)?;
    permissions::install(win)
}

/// Draw the word being composed inside the text field. wry turns this off, and then a Vietnamese
/// input method such as Bamboo shows each word in a popup until it is finished.
#[cfg(target_os = "linux")]
pub(crate) fn show_composed_text_inline<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    use webkit2gtk::{InputMethodContextExt, WebViewExt};

    let _ = win.with_webview(|platform| {
        if let Some(context) = platform.inner().input_method_context() {
            context.set_enable_preedit(true);
        }
    });
}

/// GTK draws no further frame until the compositor reports the last one as shown. GNOME can skip
/// that report for a window that was covered or hidden at that moment, and the window then stays
/// frozen for good while it still takes clicks. So GTK is told not to wait.
#[cfg(target_os = "linux")]
pub(crate) fn draw_without_waiting<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    use gtk::prelude::*;

    fn apply(window: &gtk::ApplicationWindow) {
        if let Some(surface) = window.window().and_then(|w| w.downcast::<gdkx11::X11Window>().ok()) {
            surface.set_frame_sync_enabled(false);
        }
    }
    let target = win.clone();
    let _ = win.run_on_main_thread(move || {
        if let Ok(window) = target.gtk_window() {
            window.connect_realize(apply);
            apply(&window);
        }
    });
}

/// Shrink WebKit's memory footprint for a local messaging UI: the smallest cache model, no
/// page cache, and no WebGL (the frontend draws 2D canvas only). See docs/platforms.md.
#[cfg(target_os = "linux")]
fn apply_low_memory_webview<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    use webkit2gtk::{CacheModel, SettingsExt, WebContextExt, WebViewExt};

    let _ = win.with_webview(|platform| {
        let view = platform.inner();
        if let Some(settings) = view.settings() {
            settings.set_enable_page_cache(false);
            settings.set_enable_webgl(false);
        }
        if let Some(context) = view.web_context() {
            context.set_cache_model(CacheModel::DocumentViewer);
        }
    });
}

/// Shuttle cannot run without its chat store: say why and quit, leaving every file as it is.
fn report_startup_failure(app: &tauri::AppHandle, err: &str) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    tracing::error!("Fedchat could not open its data: {err}");
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    let handle = app.clone();
    app.dialog()
        .message(format!(
            "Fedchat could not open your data, so it will close without changing anything.\n\n{err}"
        ))
        .title("Fedchat cannot start")
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

/// Email housekeeping that must not hold up the window: sends a previous run never heard back
/// about become "uncertain", and the recipient index is filled from older mail.
fn prepare_mail(db: std::sync::Arc<db::Database>) {
    let started = chrono::Utc::now();
    std::thread::spawn(move || {
        let accounts = match db.list_accounts() {
            Ok(accounts) => accounts,
            Err(e) => return tracing::warn!("could not prepare mail accounts: {e}"),
        };
        for account in accounts.iter().filter(|a| a.connector_id == "email") {
            if let Err(e) = db.settle_interrupted_email_sends(&account.id, started) {
                tracing::warn!("could not settle interrupted sends: {e}");
            }
            if let Err(e) = db.backfill_email_contacts(&account.id) {
                tracing::warn!("could not index mail recipients: {e}");
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    crate::env::load_dotenv();
    crate::diagnostics::init_logging();

    let mut builder = tauri::Builder::default();

    #[cfg(desktop)]
    {
        // Must be registered first so a second launch focuses the existing window.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // The desktop shortcut starts a second copy with this flag.
            if args.iter().any(|arg| arg == "--toggle") {
                main_window::toggle(app);
            } else {
                main_window::show(app);
            }
        }));
    }

    #[cfg(not(target_os = "linux"))]
    {
        builder = builder
            .plugin(tauri_plugin_global_shortcut::Builder::new().build())
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                Some(vec!["--hidden"]),
            ));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let state = match init_state(app.handle()) {
                Ok(state) => state,
                Err(err) => {
                    report_startup_failure(app.handle(), &err);
                    return Ok(());
                }
            };
            notifications::register_app_identity(state.db.data_dir());
            // Downloads live in the app-private cache; older builds wrote to Documents, and
            // those files stay viewable.
            let cache = media_store::media_cache_root(state.db.data_dir());
            std::fs::create_dir_all(&cache)?;
            // Staged "Copy media" links from earlier runs would otherwise pile up.
            clipboard::prune_staging(
                &media_store::clipboard_stage_dir(state.db.data_dir()),
                clipboard::KEEP_STAGED_AT_STARTUP,
            );
            app.asset_protocol_scope().allow_directory(&cache, true)?;
            app.asset_protocol_scope()
                .allow_directory(media_store::backgrounds_root(state.db.data_dir()), true)?;
            app.asset_protocol_scope()
                .allow_directory(media_store::shuttle_documents_root(), true)?;
            prepare_mail(state.db.clone());
            #[cfg(target_os = "linux")]
            {
                let data_dir = state.db.data_dir().to_path_buf();
                std::thread::spawn(move || {
                    hotkey::prepare(&data_dir);
                    autostart::prepare(&data_dir);
                });
            }
            #[cfg(not(target_os = "linux"))]
            {
                hotkey::prepare(app.handle(), state.db.data_dir());
                autostart::prepare(app.handle(), state.db.data_dir());
            }
            app.manage(state);
            *APP_HANDLE.lock() = Some(app.handle().clone());
            // macOS uses the application bundle icon (.icns, up to 1024 px) for the Dock. On
            // Windows and Linux, also apply a large icon to the native window: alt-tab
            // switchers read it (X11 `_NET_WM_ICON`) and a 32 px one looks pixelated.
            // Linux sets the 128 px PNG explicitly (GDK on X11 drops 512 px icons); Windows uses `default_window_icon()`,
            // which is the first `.ico` entry (256 px, see `bundle.icon` in tauri.conf.json).
            if let Some(win) = app.get_webview_window("main") {
                prepare_main_window(&win)?;
                main_window::remember(app.handle());
                // `--hidden` is for starting with the desktop: ready, but out of the way.
                if std::env::args().any(|arg| arg == "--hidden") {
                    main_window::hide(app.handle());
                } else {
                    main_window::show(app.handle());
                }
            }
            tray::setup_tray(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            // On X11 the icon set during setup (window still hidden/unrealized) can be dropped,
            // leaving no `_NET_WM_ICON`; re-apply once the window is actually shown and focused.
            #[cfg(not(target_os = "macos"))]
            if let WindowEvent::Focused(true) = event {
                static APPLIED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !APPLIED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    if let Some(win) = window.app_handle().get_webview_window("main") {
                        let _ = apply_window_icon(&win);
                    }
                }
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                main_window::hide(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_accounts,
            commands::get_link_preview,
            commands::get_map_tile,
            commands::get_embed_host,
            commands::list_connectors,
            commands::create_account,
            commands::delete_account,
            commands::discard_pending_account,
            commands::update_account,
            commands::reorder_accounts,
            commands::list_conversations,
            commands::count_conversations,
            commands::set_chat_background,
            commands::hold_window,
            commands::list_contacts,
            commands::start_conversation,
            commands::check_whatsapp_number,
            commands::create_group,
            commands::download_message_media,
            commands::download_status_media,
            commands::media_social,
            commands::read_message_media,
            commands::read_inline_message_media,
            commands::read_dropped_file,
            commands::read_pasted_files,
            commands::unlock_history,
            commands::save_media_file,
            commands::copy_media_to_clipboard,
            commands::reveal_in_file_manager,
            commands::media_cache_info,
            commands::clear_media_cache,
            commands::fetch_conversation_avatar,
            commands::sync_conversation,
            commands::get_messages,
            commands::send_message,
            commands::send_email_message,
            commands::find_sent_message,
            commands::apply_mail_action,
            commands::save_email_draft,
            commands::delete_email_draft,
            commands::discard_email_compose,
            commands::email_contacts,
            commands::load_compose_drafts,
            commands::save_compose_drafts,
            commands::set_aside_compose_drafts,
            commands::get_email_account_settings,
            commands::set_email_account_settings,
            commands::respond_email_invite,
            commands::unsubscribe_email,
            commands::save_attachment_data,
            commands::send_attachment,
            commands::retry_message,
            commands::apply_message_op,
            commands::translate_text,
            commands::mark_read,
            commands::mark_unread,
            commands::update_conversation,
            commands::search_conversations,
            commands::search_messages,
            commands::search_inbox,
            commands::stop_inbox_search,
            commands::star_message,
            commands::pin_message,
            commands::fetch_contact_profile,
            commands::sender_contact,
            commands::start_call,
            commands::accept_call,
            commands::reject_call,
            commands::hangup_call,
            commands::set_call_muted,
            commands::set_call_video,
            commands::set_call_screen_share,
            screen_capture::start_screen_capture,
            screen_capture::stop_screen_capture,
            whatsapp_call::open_whatsapp_call,
            commands::total_unread,
            commands::current_call,
            commands::unread_by_account,
            commands::connect_account,
            commands::get_email_shared_mailbox,
            commands::submit_auth,
            main_window::set_viewer_wide,
            autostart::get_autostart,
            autostart::set_autostart,
            hotkey::get_panel_hotkey,
            hotkey::set_panel_hotkey,
            commands::get_app_config,
            commands::save_app_config,
            commands::set_api_key,
            commands::get_giphy_key,
            commands::list_workspaces,
            commands::create_workspace,
            commands::rename_workspace,
            commands::delete_workspace,
            commands::list_priority_groups,
            commands::create_priority_group,
            commands::rename_priority_group,
            commands::delete_priority_group,
            commands::list_todos,
            commands::add_todo,
            commands::set_todo_done,
            commands::delete_todo,
            commands::list_notes,
            commands::add_note,
            commands::update_note,
            commands::delete_note,
            commands::list_forward_rules,
            commands::create_forward_rule,
            commands::update_forward_rule,
            commands::delete_forward_rule,
            commands::list_scheduled_messages,
            commands::schedule_message,
            commands::delete_scheduled_message,
            commands::update_scheduled_message,
            commands::export_backup,
            commands::restore_backup,
            commands::restart_app,
            commands::open_external,
            commands::open_devtools,
            commands::forward_messages,
            commands::fetch_url_bytes,
            commands::telemetry_track,
            commands::telemetry_error,
            commands::telemetry_performance,
            commands::telemetry_set_foreground,
            commands::telemetry_installation_id,
            calendar::commands::calendar_setup,
            calendar::commands::calendar_accounts,
            calendar::commands::calendar_connect_google,
            calendar::commands::calendar_cancel_connect,
            calendar::commands::calendar_update_account,
            calendar::commands::calendar_remove_account,
            calendar::commands::calendar_set_prefs,
            calendar::commands::calendar_sync_now,
            calendar::commands::calendar_set_view_open,
            calendar::commands::calendar_items,
            calendar::commands::calendar_event,
            calendar::commands::calendar_conversation,
            calendar::commands::calendar_entry,
            calendar::commands::calendar_save_entry,
            calendar::commands::calendar_delete_entry,
            calendar::commands::calendar_mark_done,
            commands::wake_account,
            commands::revoke_account_session,
            commands::set_active_account,
            commands::fetch_tweakcn_theme,
            commands::get_connector_requirements,
            commands::get_installed_components,
            commands::app_info,
            commands::components_overview,
            commands::check_for_update,
            commands::download_update,
            commands::run_update_installer,
            commands::ensure_connector_components,
            commands::cancel_component_install,
            diagnostics::diagnostics_report,
            diagnostics::diagnostics_logs,
            diagnostics::diagnostics_report_text,
            tray::update_tray_unread,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            RunEvent::ExitRequested { code, api, .. } => {
                // The last window closing is not a quit the user asked for: the tray is.
                if main_window::keeps_app_alive(code) {
                    api.prevent_exit();
                }
            }
            RunEvent::Exit => {
                screen_capture::stop_all_screen_captures();
                if let Some(state) = app.try_state::<AppState>() {
                    state.connectors.shutdown_all();
                }
            }
            // macOS sends this when the Dock icon is clicked with no window open.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => main_window::show(app),
            _ => {}
        });
}
