//! The small window that pops up in the corner of the screen, over the game, when an
//! achievement is earned. It exists only while it has something to show: it is made
//! when the first pop-up is queued and closed when the last one has gone.
//!
//! It can never take focus or a click from the game: it is made unfocusable (it does
//! not activate when shown), ignores the mouse, and stays out of the taskbar and
//! Alt+Tab. It shows over windowed and borderless games; a game in exclusive
//! full-screen mode owns the screen, and nothing can be drawn over it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use fireplace_core::model::PopupCorner;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::logging;

pub const LABEL: &str = "achievement-popup";
/// Tells an open pop-up window that more pop-ups are waiting.
const WAKE_EVENT: &str = "popups-waiting";
/// The window's size in logical pixels: exactly the toast, which rises into it from the
/// screen's edge (the window sits flush in the corner of the work area).
const WIDTH: f64 = 280.0;
const HEIGHT: f64 = 76.0;

/// Held for every change to the window (made, kept, destroyed), so that two pop-ups
/// queued together never try to make two windows and a close never crosses a make.
static MAKING: Mutex<()> = Mutex::new(());
/// Where the window is between being open and gone.
static PHASE: Mutex<Phase> = Mutex::new(Phase::Open);
/// The corner the window is in, while there is one.
static CORNER: Mutex<Option<PopupCorner>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Open (or not made yet): told about pop-ups directly.
    Open,
    /// To be closed, not yet destroyed: a pop-up arriving now keeps it instead.
    CloseWanted,
    /// Destroyed and on its way out: it would never show what it is told about, so a
    /// new one is made once it has gone.
    Destroying,
}

fn phase() -> Phase {
    *PHASE.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_phase(phase: Phase) {
    *PHASE.lock().unwrap_or_else(|e| e.into_inner()) = phase;
}

/// The corner the pop-up window sits in, if it is open.
pub fn window_corner() -> Option<PopupCorner> {
    *CORNER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Make sure the pop-up window is there and knows that pop-ups are waiting. A new
/// window goes in `corner` of the game's screen; an open one moves there only when
/// `reposition` says nothing is on screen (moving it under a toast would jump it).
pub fn wake(app: &AppHandle, corner: PopupCorner, reposition: bool) {
    if phase() == Phase::Open {
        if let Some(window) = app.get_webview_window(LABEL) {
            show_more(app, &window, corner, reposition);
            return;
        }
    }
    // Made on a thread of its own: making a window waits for the main thread.
    let app = app.clone();
    std::thread::spawn(move || {
        let _making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        match phase() {
            Phase::Open => {}
            // Not destroyed yet: it stays for this pop-up.
            Phase::CloseWanted => set_phase(Phase::Open),
            Phase::Destroying => {
                let since = Instant::now();
                while app.get_webview_window(LABEL).is_some() && since.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(30));
                }
                set_phase(Phase::Open);
            }
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            show_more(&app, &window, corner, reposition);
            return;
        }
        if let Err(e) = open(&app, corner) {
            logging::warn(format!("The achievement pop-up window could not be opened: {e}"));
        }
    });
}

fn show_more(app: &AppHandle, window: &WebviewWindow, corner: PopupCorner, reposition: bool) {
    if reposition {
        place(app, window, corner);
    }
    raise(window);
    let _ = app.emit_to(LABEL, WAKE_EVENT, ());
}

/// Close the pop-up window (nothing is left to show). The caller holds the pop-up
/// queue's lock, so nothing can be queued between its check and the close being
/// wanted; this only notes it and returns. The window is destroyed on a thread of its
/// own, in turn with any window being made, unless a pop-up queued meanwhile kept it.
pub fn close(app: &AppHandle) {
    // Already on its way out: a second request must not turn it back into "wanted".
    if app.get_webview_window(LABEL).is_none() || phase() == Phase::Destroying {
        return;
    }
    set_phase(Phase::CloseWanted);
    let app = app.clone();
    std::thread::spawn(move || {
        let _making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        if phase() != Phase::CloseWanted {
            return;
        }
        let Some(window) = app.get_webview_window(LABEL) else {
            set_phase(Phase::Open);
            return;
        };
        set_phase(Phase::Destroying);
        if window.destroy().is_err() {
            set_phase(Phase::Open);
        } else {
            *CORNER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    });
}

fn open(app: &AppHandle, corner: PopupCorner) -> tauri::Result<()> {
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
    place(app, &window, corner);
    raise(&window);
    Ok(())
}

/// The chosen corner of the screen the game is on (the one holding the window in
/// front), inside its work area (so never over the taskbar).
fn place(app: &AppHandle, window: &WebviewWindow, corner: PopupCorner) {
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
    let size = PhysicalSize::new((WIDTH * scale).round() as u32, (HEIGHT * scale).round() as u32);
    let (x, y) = corner_origin((area.position.x, area.position.y), (area.size.width, area.size.height), (size.width, size.height), corner);
    // Moved onto the target screen first, then sized, then put in place again. Sized
    // first, a move across screens of different scaling would rescale the new size a
    // second time, and the window would end up too big or small and off its corner.
    let at = PhysicalPosition::new(x, y);
    let _ = window.set_position(at);
    let _ = window.set_size(size);
    let _ = window.set_position(at);
    *CORNER.lock().unwrap_or_else(|e| e.into_inner()) = Some(corner);
}

/// Where a window of `size` goes to sit flush in `corner` of a work area.
fn corner_origin((x, y): (i32, i32), (width, height): (u32, u32), (w, h): (u32, u32), corner: PopupCorner) -> (i32, i32) {
    let left = if corner.is_left() { x } else { x + width as i32 - w as i32 };
    let top = if corner.is_top() { y } else { y + height as i32 - h as i32 };
    (left, top)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sits_flush_in_the_chosen_corner_of_the_work_area() {
        // A second screen to the left of the first, with its taskbar at the bottom.
        let (area, size, toast) = ((-1920, 0), (1920, 1032), (420, 114));
        assert_eq!(corner_origin(area, size, toast, PopupCorner::BottomRight), (-420, 918));
        assert_eq!(corner_origin(area, size, toast, PopupCorner::BottomLeft), (-1920, 918));
        assert_eq!(corner_origin(area, size, toast, PopupCorner::TopRight), (-420, 0));
        assert_eq!(corner_origin(area, size, toast, PopupCorner::TopLeft), (-1920, 0));
    }
}
