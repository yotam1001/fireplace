//! The small window that pops up in the corner of the screen, over the game, when an
//! achievement is earned. It exists only while it has something to show: it is made
//! when the first pop-up is queued and closed when the last one has gone.
//!
//! It can never take focus or a click from the game: it is made unfocusable (it does
//! not activate when shown), ignores the mouse, and stays out of the taskbar and
//! Alt+Tab. It shows over windowed and borderless games; a game in exclusive
//! full-screen mode owns the screen, and nothing can be drawn over it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::logging;

pub const LABEL: &str = "achievement-popup";
/// Tells an open pop-up window that more pop-ups are waiting.
const WAKE_EVENT: &str = "popups-waiting";
/// The window's size and its distance from the screen's corner, in logical pixels.
const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 150.0;
const MARGIN: f64 = 12.0;

/// Held while the window is looked for and made, so that two pop-ups queued together
/// never try to make two windows.
static MAKING: Mutex<()> = Mutex::new(());
/// Set from the moment the window is told to close until a new one may be made: a
/// window on its way out would never show what it is told about.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// Make sure the pop-up window is there and knows that pop-ups are waiting.
pub fn wake(app: &AppHandle) {
    if !CLOSING.load(Ordering::SeqCst) {
        if let Some(window) = app.get_webview_window(LABEL) {
            raise(&window);
            let _ = app.emit_to(LABEL, WAKE_EVENT, ());
            return;
        }
    }
    // Made on a thread of its own: making a window waits for the main thread.
    let app = app.clone();
    std::thread::spawn(move || {
        let _making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        if CLOSING.load(Ordering::SeqCst) {
            let since = Instant::now();
            while app.get_webview_window(LABEL).is_some() && since.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(30));
            }
            CLOSING.store(false, Ordering::SeqCst);
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = app.emit_to(LABEL, WAKE_EVENT, ());
            raise(&window);
            return;
        }
        if let Err(e) = open(&app) {
            logging::warn(format!("The achievement pop-up window could not be opened: {e}"));
        }
    });
}

/// Close the pop-up window (nothing is left to show). The caller holds the pop-up
/// queue's lock, so nothing can be queued between its check and this.
pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        CLOSING.store(true, Ordering::SeqCst);
        if window.destroy().is_err() {
            CLOSING.store(false, Ordering::SeqCst);
        }
    }
}

fn open(app: &AppHandle) -> tauri::Result<()> {
    // The page asks for what is waiting once it has loaded, so nothing queued while
    // it loads is missed.
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("overlay.html".into()))
        .title("Fireplace")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()?;
    let _ = window.set_ignore_cursor_events(true);
    place(app, &window);
    raise(&window);
    Ok(())
}

/// Bottom-right corner of the screen the game is on (the one holding the window in
/// front), above the taskbar.
fn place(app: &AppHandle, window: &WebviewWindow) {
    let monitors = app.available_monitors().unwrap_or_default();
    let (x, y) = foreground_centre().unwrap_or((0, 0));
    let monitor = monitors
        .iter()
        .find(|m| {
            let (p, s) = (m.position(), m.size());
            x >= p.x && y >= p.y && x < p.x + s.width as i32 && y < p.y + s.height as i32
        })
        .cloned()
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let (w, h, m) = ((WIDTH * scale).round() as i32, (HEIGHT * scale).round() as i32, (MARGIN * scale).round() as i32);
    let _ = window.set_size(PhysicalSize::new(w as u32, h as u32));
    let _ = window.set_position(PhysicalPosition::new(area.position.x + area.size.width as i32 - w - m, area.position.y + area.size.height as i32 - h - m));
}

/// The centre of the window in front (normally the game), in screen pixels.
fn foreground_centre() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};
    // SAFETY: plain queries about a window handle; a stale handle only makes them fail.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(front, &mut rect).ok()?;
        Some(((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2))
    }
}

/// Show the window on top of everything without activating it. Games that keep
/// themselves on top are passed again each time a pop-up comes.
fn raise(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW};
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: the handle is this app's own live window.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}
