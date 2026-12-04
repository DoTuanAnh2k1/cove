use crate::commands::APP_HANDLE;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Runtime,
};

const TRAY_ID: &str = "main-tray";

fn show_main<R: Runtime>(app: &AppHandle<R>) {
    crate::main_window::show(app);
}

pub fn setup_tray<R: Runtime>(app: &tauri::App<R>) -> Result<(), Box<dyn std::error::Error>> {
    let show_i = MenuItem::with_id(app, "tray-show", "Show Shuttle", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_i = MenuItem::with_id(app, "tray-quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_i, &separator, &quit_i])?;

    let icon = app
        .default_window_icon()
        .cloned()
        .or_else(|| Image::from_bytes(include_bytes!("../icons/icon.png")).ok());

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Shuttle")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray-show" => show_main(app),
            "tray-quit" => {
                if let Some(state) = app.try_state::<crate::commands::AppState>() {
                    state.connectors.shutdown_all();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });

    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }

    let _tray = builder.build(app)?;
    Ok(())
}

#[tauri::command]
pub fn update_tray_unread(count: i64) -> Result<(), String> {
    let app = APP_HANDLE
        .lock()
        .clone()
        .ok_or_else(|| "app not ready".to_string())?;
    set_unread(&app, count);
    Ok(())
}

/// The unread count the app shows without the UI: the tray tooltip always, plus the window's
/// badge or overlay while a window exists to carry it.
pub fn set_unread<R: Runtime>(app: &AppHandle<R>, count: i64) {
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(target_os = "windows")]
        let _ = window.set_overlay_icon(if count > 0 {
            Some(unread_overlay(count))
        } else {
            None
        });
        #[cfg(target_os = "macos")]
        let _ = window.set_badge_count(if count > 0 { Some(count) } else { None });
        #[cfg(target_os = "linux")]
        {
            let _ = window.set_badge_count(if count > 0 { Some(count) } else { None });
            if let Ok(base) = Image::from_bytes(include_bytes!("../icons/icon-128.png")) {
                let _ = window.set_icon(badged_icon(&base, count));
            }
        }
    }
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let tooltip = if count > 0 {
        format!("Shuttle ({count} unread)")
    } else {
        "Shuttle".to_string()
    };
    let _ = tray.set_tooltip(Some(tooltip));
    #[cfg(target_os = "linux")]
    if let Ok(base) = Image::from_bytes(include_bytes!("../icons/icon-128.png")) {
        let _ = tray.set_icon(Some(badged_icon(&base, count)));
    }
}

const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

/// Paint a red disc holding `count` (capped at "99+") into the RGBA buffer `px` (`w`x`h`),
/// centred at `(cx, cy)` with radius `r`.
fn paint_badge(px: &mut [u8], w: i32, h: i32, cx: i32, cy: i32, r: i32, count: i64) {
    let label = if count > 99 { "99+".to_string() } else { count.to_string() };
    for y in (cy - r).max(0)..(cy + r + 1).min(h) {
        for x in (cx - r).max(0)..(cx + r + 1).min(w) {
            if (x - cx).pow(2) + (y - cy).pow(2) <= r * r {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[220, 38, 38, 255]);
            }
        }
    }
    // Glyphs are 3x5 cells with a 1-cell gap; pick the largest cell that fits the disc.
    let cols = label.len() as i32 * 4 - 1;
    let cell = ((r * 2 * 8 / 10) / cols).max(1).min((r * 2 * 6 / 10) / 5).max(1);
    let left = cx - cols * cell / 2;
    let top = cy - 5 * cell / 2;
    for (n, c) in label.chars().enumerate() {
        let glyph = if c == '+' { [0, 2, 7, 2, 0] } else { DIGITS[c.to_digit(10).unwrap() as usize] };
        for (gy, row) in glyph.iter().enumerate() {
            for gx in 0..3 {
                if row & (1 << (2 - gx)) == 0 {
                    continue;
                }
                for dy in 0..cell {
                    for dx in 0..cell {
                        let x = left + (n as i32 * 4 + gx) * cell + dx;
                        let y = top + gy as i32 * cell + dy;
                        if x >= 0 && y >= 0 && x < w && y < h {
                            let i = ((y * w + x) * 4) as usize;
                            px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
}

// Windows taskbars support an overlay image rather than a native count badge.
#[cfg(target_os = "windows")]
fn unread_overlay(count: i64) -> Image<'static> {
    let mut pixels = vec![0u8; 32 * 32 * 4];
    paint_badge(&mut pixels, 32, 32, 16, 16, 15, count);
    Image::new_owned(pixels, 32, 32)
}

/// `base` with the unread badge in its top-left corner. Linux desktops other than Unity
/// have no badge API, so the count is drawn into the window and tray icons themselves.
#[cfg(target_os = "linux")]
pub(crate) fn badged_icon(base: &Image<'_>, count: i64) -> Image<'static> {
    let (w, h) = (base.width() as i32, base.height() as i32);
    let mut px = base.rgba().to_vec();
    if count > 0 {
        let r = w.min(h) * 3 / 10;
        paint_badge(&mut px, w, h, r + 1, r + 1, r, count);
    }
    Image::new_owned(px, w as u32, h as u32)
}
