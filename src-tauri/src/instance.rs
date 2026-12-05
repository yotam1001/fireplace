//! One running Fireplace per data folder.
//!
//! Closing the window while a game runs hides Fireplace instead of ending it. Without
//! this guard, starting it again from the Start menu would bring up a second process
//! working on the same library, the same queue and the same running game. Instead the
//! second start asks the first to show its window, and exits.
//!
//! A start from a game's shortcut (`--play <id>`) hands the game over instead, through a
//! named pipe that only this machine's processes can reach, and the running copy starts
//! it without bringing its window up.
//!
//! The guard is keyed by data folder, so a copy started with `FIREPLACE_DATA_DIR`
//! (tests, the development build) is a separate instance and is never blocked by, or
//! mistaken for, the real app.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::core::HRESULT;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};

/// Held by the one running instance for as long as it lives.
pub struct Instance {
    _mutex: Option<OwnedHandle>,
    show: Option<OwnedHandle>,
    key: String,
}

pub enum Acquired {
    /// No other instance uses this data folder: carry on starting.
    First(Instance),
    /// Another instance does. It has been asked to show its window; this one should exit.
    AlreadyRunning,
    /// Another instance does, and it cannot even be reached (it runs with higher
    /// rights). This one must not start; the text says why.
    Blocked(String),
}

/// What Windows said when the instance mutex was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mutex {
    /// It did not exist: we are the first.
    Created,
    /// It existed and we were let in: another instance is running.
    Existing,
    /// It exists but belongs to an instance running with higher rights (as
    /// administrator), which a normal start may not open.
    Denied,
    /// Windows could not create one at all.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Run,
    /// No guard could be had and nobody else is known to be running.
    RunUnguarded,
    StandDown,
    Refuse,
}

/// The whole policy in one place. `signalled`: the other instance was told to show its window.
fn decide(mutex: Mutex, signalled: bool) -> Decision {
    match mutex {
        Mutex::Created => Decision::Run,
        Mutex::Existing => Decision::StandDown,
        // Another copy is certainly running. Starting anyway would mean two copies
        // sharing the library, the upload queue and the restore journals.
        Mutex::Denied if signalled => Decision::StandDown,
        Mutex::Denied => Decision::Refuse,
        Mutex::Unavailable => Decision::RunUnguarded,
    }
}

pub const ELEVATED_INSTANCE: &str = "Fireplace is already running with administrator rights, and this start is not allowed to bring its window up.\n\nSwitch to the running Fireplace (look for its icon in the notification area), or close it and start Fireplace again.";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The name instances of one data folder share: `standard` for the normal data
/// folder, otherwise a digest of the override path (however it is spelled).
pub fn key_for(data_dir_override: Option<&str>) -> String {
    match data_dir_override {
        None => "standard".to_string(),
        Some(dir) => fireplace_core::archive::hash_text(&fireplace_core::paths::compare_key(dir))[..16].to_string(),
    }
}

fn open_show_event(key: &str) -> Option<OwnedHandle> {
    let name = wide(&format!("Local\\Fireplace.Show.{key}"));
    // SAFETY: valid, NUL-terminated name; creates the event or opens the existing one.
    // Auto-reset and initially unset: one "show yourself" is consumed by one wait.
    let event = unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: the call succeeded, so the handle is valid and ours to close.
    Some(unsafe { OwnedHandle::from_raw_handle(event.0) })
}

/// Ask an instance we may not open fully to show its window. False if that is refused too.
fn signal_only(key: &str) -> bool {
    let name = wide(&format!("Local\\Fireplace.Show.{key}"));
    // SAFETY: valid, NUL-terminated name; only the right to set the event is asked for.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }) else { return false };
    // SAFETY: the call succeeded, so the handle is valid and ours to close.
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    // SAFETY: valid event handle.
    unsafe { SetEvent(HANDLE(event.as_raw_handle())) }.is_ok()
}

fn pipe_name(key: &str) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\Fireplace.Play.{key}"))
}

/// Hand a game to play to the running instance. False if it cannot be reached.
fn send_play(key: &str, id: &str) -> bool {
    let name = pipe_name(key);
    let message = format!("play {id}");
    // The running instance may still be starting and not listening yet: wait a moment.
    for _ in 0..20 {
        // SAFETY: valid, NUL-terminated name; the handle is closed when dropped.
        match unsafe { CreateFileW(PCWSTR(name.as_ptr()), FILE_GENERIC_WRITE.0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) } {
            Ok(handle) => {
                // SAFETY: the call succeeded, so the handle is valid and ours to close.
                let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                let mut written = 0u32;
                // SAFETY: valid pipe handle; the buffer outlives the call.
                let sent = unsafe { WriteFile(HANDLE(handle.as_raw_handle()), Some(message.as_bytes()), Some(&mut written), None) };
                return sent.is_ok() && written as usize == message.len();
            }
            Err(e) if e.code() == HRESULT::from_win32(ERROR_PIPE_BUSY.0) => {
                // SAFETY: valid, NUL-terminated name.
                let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), 500) };
            }
            Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => std::thread::sleep(Duration::from_millis(150)),
            Err(_) => return false,
        }
    }
    false
}

/// Take play requests from later starts, one at a time, for as long as the process lives.
/// The pipe refuses other machines, and is only made if no other process holds its name.
fn serve_plays(key: &str, on_play: impl Fn(String)) {
    let name = pipe_name(key);
    loop {
        // SAFETY: valid, NUL-terminated name; the handle is checked, then owned.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                512,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            return;
        }
        // SAFETY: a valid handle, ours to close.
        let pipe = unsafe { OwnedHandle::from_raw_handle(pipe.0) };
        let raw = HANDLE(pipe.as_raw_handle());
        // SAFETY: valid pipe handle, waited on synchronously.
        let connected = match unsafe { ConnectNamedPipe(raw, None) } {
            Ok(()) => true,
            Err(e) => e.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0),
        };
        let mut buf = [0u8; 512];
        let mut read = 0u32;
        // SAFETY: valid pipe handle; the buffer and its length are passed together.
        let got = connected && unsafe { ReadFile(raw, Some(&mut buf), Some(&mut read), None) }.is_ok();
        // SAFETY: valid pipe handle.
        let _ = unsafe { DisconnectNamedPipe(raw) };
        drop(pipe);
        let text = if got { String::from_utf8_lossy(&buf[..read as usize]).into_owned() } else { String::new() };
        if let Some(id) = text.strip_prefix("play ").filter(|id| crate::shortcuts::is_game_id(id)) {
            on_play(id.to_string());
        }
    }
}

/// Become the instance for `key`, or hand the existing one the game to play (`play`) or
/// tell it to show itself. Must be called before any other start-up work.
pub fn acquire(key: &str, play: Option<&str>) -> Acquired {
    let name = wide(&format!("Local\\Fireplace.Instance.{key}"));
    // SAFETY: valid, NUL-terminated name. The error code is read immediately after.
    let (created, already) = unsafe {
        let created = CreateMutexW(None, false, PCWSTR(name.as_ptr()));
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        (created, already)
    };
    let (mutex, state) = match created {
        // SAFETY: on success the handle is valid and ours to close.
        Ok(handle) => (Some(unsafe { OwnedHandle::from_raw_handle(handle.0) }), if already { Mutex::Existing } else { Mutex::Created }),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => (None, Mutex::Denied),
        Err(_) => (None, Mutex::Unavailable),
    };
    let (show, signalled) = match state {
        Mutex::Existing if play.is_some_and(|id| send_play(key, id)) => (None, true),
        Mutex::Existing => {
            let show = open_show_event(key);
            // SAFETY: valid event handle.
            let signalled = show.as_ref().is_some_and(|show| unsafe { SetEvent(HANDLE(show.as_raw_handle())) }.is_ok());
            (show, signalled)
        }
        Mutex::Denied => (None, play.is_some_and(|id| send_play(key, id)) || signal_only(key)),
        Mutex::Created | Mutex::Unavailable => (open_show_event(key), false),
    };
    match decide(state, signalled) {
        Decision::Run | Decision::RunUnguarded => Acquired::First(Instance { _mutex: mutex, show, key: key.to_string() }),
        Decision::StandDown => Acquired::AlreadyRunning,
        Decision::Refuse => Acquired::Blocked(ELEVATED_INSTANCE.to_string()),
    }
}

impl Instance {
    /// Wait for another start of the app to ask for the window. `false` on timeout.
    pub fn wait_for_show(&self, timeout: Option<Duration>) -> bool {
        let Some(show) = &self.show else { return false };
        let millis = timeout.map_or(INFINITE, |t| t.as_millis().min(u128::from(u32::MAX - 1)) as u32);
        // SAFETY: valid event handle owned by `self`.
        let state = unsafe { WaitForSingleObject(HANDLE(show.as_raw_handle()), millis) };
        state == WAIT_OBJECT_0
    }

    /// Call `on_show` every time another start of the app asks for the window, and
    /// `on_play` with the game id each time one hands over a game, for as long as this
    /// instance lives.
    pub fn listen(self, on_show: impl Fn() + Send + 'static, on_play: impl Fn(String) + Send + 'static) {
        let key = self.key.clone();
        std::thread::spawn(move || serve_plays(&key, on_play));
        std::thread::spawn(move || {
            while self.wait_for_show(None) {
                on_show();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(tag: &str) -> String {
        format!("test-{tag}-{}", fireplace_core::fsutil::random_hex(6))
    }

    #[test]
    fn a_second_start_on_the_same_data_folder_wakes_the_first_and_stands_down() {
        let key = unique("same");
        let Acquired::First(first) = acquire(&key, None) else { panic!("the first start must win") };
        assert!(!first.wait_for_show(Some(Duration::from_millis(50))), "nobody has asked yet");

        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))), "the first instance is told to show its window");
        assert!(!first.wait_for_show(Some(Duration::from_millis(50))), "once per request");
        // Two more starts in a row: at least one request arrives (they may merge).
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))));

        // When the first instance is gone, the next start is the first again.
        drop(first);
        assert!(matches!(acquire(&key, None), Acquired::First(_)));
    }

    #[test]
    fn an_instance_that_cannot_be_opened_still_counts_as_running() {
        // The normal cases.
        assert_eq!(decide(Mutex::Created, false), Decision::Run);
        assert_eq!(decide(Mutex::Existing, true), Decision::StandDown);
        assert_eq!(decide(Mutex::Existing, false), Decision::StandDown);
        // An elevated Fireplace owns the mutex and a normal start is denied access to
        // it: that is another copy running, never a reason to start a second one.
        assert_eq!(decide(Mutex::Denied, true), Decision::StandDown, "it was told to show its window");
        assert_eq!(decide(Mutex::Denied, false), Decision::Refuse, "it could not even be told: say so and do not start");
        for signalled in [true, false] {
            assert!(!matches!(decide(Mutex::Denied, signalled), Decision::Run | Decision::RunUnguarded));
        }
        // Only when Windows cannot provide a mutex at all, and so nobody is known to
        // be running, does the app start without the guard.
        assert_eq!(decide(Mutex::Unavailable, false), Decision::RunUnguarded);
        assert!(ELEVATED_INSTANCE.contains("already running") && ELEVATED_INSTANCE.contains("administrator"));

        // Signalling with only the right to set the event reaches a running instance.
        let key = unique("signal");
        let Acquired::First(first) = acquire(&key, None) else { panic!() };
        assert!(signal_only(&key));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))));
        assert!(!signal_only(&unique("nobody")), "no instance, nothing to signal");
    }

    #[test]
    fn a_different_data_folder_is_a_separate_instance() {
        let (real, trial) = (unique("real"), unique("trial"));
        let Acquired::First(first) = acquire(&real, None) else { panic!() };
        let Acquired::First(second) = acquire(&trial, None) else { panic!("an overridden data folder must not be blocked by the real app") };
        assert!(!first.wait_for_show(Some(Duration::from_millis(50))), "and must not poke the real app's window");
        assert!(!second.wait_for_show(Some(Duration::from_millis(50))));

        assert_eq!(key_for(None), "standard");
        let a = key_for(Some("C:/Temp/fireplace-try-a"));
        assert_eq!(a, key_for(Some("c:\\temp\\Fireplace-Try-A\\")), "the same folder, however it is spelled");
        assert_ne!(a, key_for(Some("C:/Temp/fireplace-try-b")));
        assert_ne!(a, key_for(None));
    }

    #[test]
    fn listening_runs_the_callback_for_each_request() {
        let key = unique("listen");
        let Acquired::First(first) = acquire(&key, None) else { panic!() };
        let (shown, seen) = std::sync::mpsc::channel();
        first.listen(
            move || {
                let _ = shown.send(());
            },
            |_| {},
        );
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        seen.recv_timeout(Duration::from_secs(5)).expect("the window was asked for");
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        seen.recv_timeout(Duration::from_secs(5)).expect("and again");
    }

    #[test]
    fn a_start_with_a_game_hands_it_over_without_showing_the_window() {
        let key = unique("play");
        let Acquired::First(first) = acquire(&key, None) else { panic!() };
        let (shown, shown_seen) = std::sync::mpsc::channel();
        let (played, played_seen) = std::sync::mpsc::channel();
        first.listen(
            move || {
                let _ = shown.send(());
            },
            move |id| {
                let _ = played.send(id);
            },
        );
        assert!(matches!(acquire(&key, Some("abc-123")), Acquired::AlreadyRunning));
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "abc-123");
        assert!(shown_seen.recv_timeout(Duration::from_millis(200)).is_err(), "no window for a game started from a shortcut");
        // A malformed id is dropped by the receiving side too.
        assert!(send_play(&key, "../x"));
        assert!(send_play(&key, "def"));
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "def");
        // A plain second start still brings the window up.
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        shown_seen.recv_timeout(Duration::from_secs(5)).expect("the window was asked for");
        // Nobody listening: a request cannot be handed over.
        assert!(!send_play(&unique("nobody"), "abc"));
    }
}
