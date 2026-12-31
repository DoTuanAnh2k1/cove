// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // A Wayland window cannot choose its own place, and GNOME offers no other way to pin one to
    // the screen edge. Through XWayland the panel can. `GDK_BACKEND` set by the user wins.
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() && std::env::var_os("DISPLAY").is_some() {
        std::env::set_var("GDK_BACKEND", "x11");
    }
    shuttle_lib::run()
}
