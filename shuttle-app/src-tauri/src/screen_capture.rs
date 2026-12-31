//! Screen capture for native call screen sharing.
//!
//! The webview's `getDisplayMedia` is preferred where the engine provides a picker
//! (WebView2 on Windows, portal-backed WebKitGTK). Some Linux desktops have no
//! ScreenCast portal backend, and WKWebView has no display capture, so this module
//! supplies a frame stream from `ffmpeg` for the call media session. Frames arrive
//! as JPEGs on the `screen-capture-frame` Tauri event; the webview re-encodes them
//! with the same H.264 video path it uses for the camera.

use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
};

use base64::Engine;
use tauri::Emitter;

struct ScreenCapture {
    child: Arc<Mutex<Child>>,
    stop: Arc<AtomicBool>,
}

static CAPTURES: OnceLock<Mutex<HashMap<String, ScreenCapture>>> = OnceLock::new();

fn captures() -> &'static Mutex<HashMap<String, ScreenCapture>> {
    CAPTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("SHUTTLE_FFMPEG_BIN") {
        let path = PathBuf::from(raw.trim());
        if !raw.trim().is_empty() && is_executable(&path) {
            return Some(path);
        }
    }
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(exe);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    let mut extras = vec![
        PathBuf::from("/usr/bin").join(exe),
        PathBuf::from("/opt/homebrew/bin").join(exe),
        PathBuf::from("/usr/local/bin").join(exe),
    ];
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            extras.push(PathBuf::from(local).join("Microsoft/WinGet/Links").join(exe));
        }
    }
    extras
        .into_iter()
        .find(|candidate| is_executable(candidate))
}

/// The display to grab, in physical desktop pixels.
#[derive(Clone, Copy)]
struct Area {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// ffmpeg's input arguments for one display. X11 and Windows treat all monitors as one desktop,
/// so without the area the other screens would be shared too.
fn grab_args(os: &str, x11_display: &str, area: Option<Area>) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |values: &[&str]| args.extend(values.iter().map(|v| v.to_string()));
    let size = area.map(|a| format!("{}x{}", a.width, a.height));
    match os {
        "windows" => {
            push(&["-f", "gdigrab", "-framerate", "8"]);
            if let (Some(a), Some(size)) = (area, &size) {
                push(&["-offset_x", &a.x.to_string(), "-offset_y", &a.y.to_string()]);
                push(&["-video_size", size]);
            }
            push(&["-i", "desktop"]);
        }
        "macos" => push(&["-f", "avfoundation", "-framerate", "8", "-i", "Capture screen 0"]),
        _ => {
            push(&["-f", "x11grab", "-framerate", "8"]);
            match (area, &size) {
                (Some(a), Some(size)) => {
                    push(&["-video_size", size]);
                    push(&["-i", &format!("{x11_display}+{},{}", a.x, a.y)]);
                }
                _ => push(&["-i", x11_display]),
            }
        }
    }
    args
}

fn find_jpeg_start(data: &[u8]) -> Option<usize> {
    data.windows(3).position(|w| w == [0xff, 0xd8, 0xff])
}

fn find_jpeg_end(data: &[u8]) -> Option<usize> {
    if data.len() < 4 {
        return None;
    }
    data[2..]
        .windows(2)
        .position(|w| w == [0xff, 0xd9])
        .map(|at| at + 2 + 2)
}

fn read_frames(
    app: tauri::AppHandle,
    capture_id: String,
    mut stdout: impl Read,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Child>>,
) {
    let mut buffer = Vec::with_capacity(256 * 1024);
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let read = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buffer.extend_from_slice(&chunk[..read]);
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Some(start) = find_jpeg_start(&buffer) else {
                // Keep only a possible split SOI prefix.
                if buffer.len() > 2 {
                    let keep = buffer[buffer.len() - 2..].to_vec();
                    buffer = keep;
                }
                break;
            };
            if start > 0 {
                buffer.drain(..start);
            }
            let Some(end) = find_jpeg_end(&buffer) else {
                break;
            };
            let frame = buffer[..end].to_vec();
            buffer.drain(..end);
            let encoded = base64::engine::general_purpose::STANDARD.encode(&frame);
            let _ = app.emit(
                "screen-capture-frame",
                serde_json::json!({ "capture_id": capture_id, "jpeg": encoded }),
            );
        }
        if buffer.len() > 8 << 20 {
            buffer.clear();
        }
    }
    if let Ok(mut child) = child.lock() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !stop.load(Ordering::Relaxed) {
        // ffmpeg stopped by itself; the call must not keep showing a frozen screen.
        captures().lock().unwrap().remove(&capture_id);
        let _ = app.emit(
            "screen-capture-ended",
            serde_json::json!({ "capture_id": capture_id }),
        );
    }
}

fn stop_capture(capture_id: &str) {
    let Some(capture) = captures().lock().unwrap().remove(capture_id) else {
        return;
    };
    capture.stop.store(true, Ordering::Relaxed);
    if let Ok(mut child) = capture.child.lock() {
        let _ = child.kill();
        let _ = child.wait();
    };
}

/// Start capturing the primary display for one call media session.
#[tauri::command]
pub fn start_screen_capture(app: tauri::AppHandle, capture_id: String) -> Result<(), String> {
    let capture_id = capture_id.trim().to_string();
    if capture_id.is_empty() {
        return Err("screen capture needs an id".into());
    }
    stop_capture(&capture_id);
    if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    {
        // Wayland hides other windows from X11 grabbing; the result would be a black picture.
        return Err("On Wayland, screen sharing needs a desktop portal (xdg-desktop-portal) with screen capture support.".into());
    }
    let ffmpeg = find_ffmpeg().ok_or_else(|| {
        "Screen sharing needs ffmpeg on this system. Install ffmpeg (or set SHUTTLE_FFMPEG_BIN) and restart Fedchat.".to_string()
    })?;
    let mut command = Command::new(&ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);

    let display = std::env::var("DISPLAY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ":0".into());
    let area = app.primary_monitor().ok().flatten().map(|m| Area {
        x: m.position().x,
        y: m.position().y,
        width: m.size().width,
        height: m.size().height,
    });
    command.args(grab_args(std::env::consts::OS, &display, area));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command.args([
        "-vf",
        "scale=1280:-2:flags=bilinear",
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "-q:v",
        "5",
        "pipe:1",
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    // A crashed Shuttle must not leave ffmpeg capturing the screen.
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start screen capture: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Screen capture produced no output stream".to_string())?;
    let child = Arc::new(Mutex::new(child));
    let stop = Arc::new(AtomicBool::new(false));
    captures().lock().unwrap().insert(
        capture_id.clone(),
        ScreenCapture {
            child: child.clone(),
            stop: stop.clone(),
        },
    );
    let thread_id = capture_id;
    thread::spawn(move || read_frames(app, thread_id, stdout, stop, child));
    Ok(())
}

/// Stop the display capture started with the same id.
#[tauri::command]
pub fn stop_screen_capture(capture_id: String) -> Result<(), String> {
    stop_capture(capture_id.trim());
    Ok(())
}

/// Kill every capture child; used when Shuttle exits.
pub fn stop_all_screen_captures() {
    let ids: Vec<String> = captures().lock().unwrap().keys().cloned().collect();
    for id in ids {
        stop_capture(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::{find_jpeg_end, find_jpeg_start, grab_args, Area};

    #[test]
    fn only_the_chosen_display_is_grabbed() {
        let area = Some(Area {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        });
        let linux = grab_args("linux", ":0", area).join(" ");
        assert_eq!(
            linux,
            "-f x11grab -framerate 8 -video_size 1920x1080 -i :0+1920,0"
        );
        let windows = grab_args("windows", "", area).join(" ");
        assert_eq!(
            windows,
            "-f gdigrab -framerate 8 -offset_x 1920 -offset_y 0 -video_size 1920x1080 -i desktop"
        );
        assert!(grab_args("linux", ":0", None).ends_with(&["-i".into(), ":0".into()]));
    }

    #[test]
    fn extracts_back_to_back_jpeg_frames() {
        let first = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x11, 0xff, 0xd9];
        let second = [0xff, 0xd8, 0xff, 0xdb, 0x01, 0xff, 0xd9];
        let mut stream = vec![0x12, 0x34];
        stream.extend_from_slice(&first);
        stream.extend_from_slice(&second);
        let start = find_jpeg_start(&stream).unwrap();
        assert_eq!(start, 2);
        let end = find_jpeg_end(&stream[start..]).unwrap();
        assert_eq!(&stream[start..start + end], &first);
        let rest = &stream[start + end..];
        let start2 = find_jpeg_start(rest).unwrap();
        assert_eq!(start2, 0);
        let end2 = find_jpeg_end(&rest[start2..]).unwrap();
        assert_eq!(&rest[start2..start2 + end2], &second);
    }

    #[test]
    fn incomplete_frames_wait_for_more_bytes() {
        let partial = [0xff, 0xd8, 0xff, 0xe0, 0x00];
        assert_eq!(find_jpeg_start(&partial), Some(0));
        assert_eq!(find_jpeg_end(&partial), None);
        assert_eq!(find_jpeg_start(&[0x00, 0xff, 0xd8]), None);
    }
}
