//! One running Fireplace per data folder.
//!
//! Closing the window while a game runs hides Fireplace instead of ending it. Without
//! this guard, starting it again from the Start menu would bring up a second process
//! working on the same library, the same queue and the same running game. Instead the
//! second start asks the first to show its window, and exits.
//!
//! The guard is keyed by data folder, so a copy started with `FIREPLACE_DATA_DIR`
//! (tests, the development build) is a separate instance and is never blocked by, or
//! mistaken for, the real app.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::core::HRESULT;
use windows::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};

/// Held by the one running instance for as long as it lives.
pub struct Instance {
    _mutex: Option<OwnedHandle>,
    show: Option<OwnedHandle>,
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

/// Become the instance for `key`, or tell the existing one to show itself.
/// Must be called before any other start-up work.
pub fn acquire(key: &str) -> Acquired {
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
        Mutex::Existing => {
            let show = open_show_event(key);
            // SAFETY: valid event handle.
            let signalled = show.as_ref().is_some_and(|show| unsafe { SetEvent(HANDLE(show.as_raw_handle())) }.is_ok());
            (show, signalled)
        }
        Mutex::Denied => (None, signal_only(key)),
        Mutex::Created | Mutex::Unavailable => (open_show_event(key), false),
    };
    match decide(state, signalled) {
        Decision::Run | Decision::RunUnguarded => Acquired::First(Instance { _mutex: mutex, show }),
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

    /// Call `on_show` every time another start of the app asks for the window, for as
    /// long as this instance lives.
    pub fn listen(self, on_show: impl Fn() + Send + 'static) {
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
        let Acquired::First(first) = acquire(&key) else { panic!("the first start must win") };
        assert!(!first.wait_for_show(Some(Duration::from_millis(50))), "nobody has asked yet");

        assert!(matches!(acquire(&key), Acquired::AlreadyRunning));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))), "the first instance is told to show its window");
        assert!(!first.wait_for_show(Some(Duration::from_millis(50))), "once per request");
        // Two more starts in a row: at least one request arrives (they may merge).
        assert!(matches!(acquire(&key), Acquired::AlreadyRunning));
        assert!(matches!(acquire(&key), Acquired::AlreadyRunning));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))));

        // When the first instance is gone, the next start is the first again.
        drop(first);
        assert!(matches!(acquire(&key), Acquired::First(_)));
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
        let Acquired::First(first) = acquire(&key) else { panic!() };
        assert!(signal_only(&key));
        assert!(first.wait_for_show(Some(Duration::from_secs(5))));
        assert!(!signal_only(&unique("nobody")), "no instance, nothing to signal");
    }

    #[test]
    fn a_different_data_folder_is_a_separate_instance() {
        let (real, trial) = (unique("real"), unique("trial"));
        let Acquired::First(first) = acquire(&real) else { panic!() };
        let Acquired::First(second) = acquire(&trial) else { panic!("an overridden data folder must not be blocked by the real app") };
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
        let Acquired::First(first) = acquire(&key) else { panic!() };
        let (shown, seen) = std::sync::mpsc::channel();
        first.listen(move || {
            let _ = shown.send(());
        });
        assert!(matches!(acquire(&key), Acquired::AlreadyRunning));
        seen.recv_timeout(Duration::from_secs(5)).expect("the window was asked for");
        assert!(matches!(acquire(&key), Acquired::AlreadyRunning));
        seen.recv_timeout(Duration::from_secs(5)).expect("and again");
    }
}
