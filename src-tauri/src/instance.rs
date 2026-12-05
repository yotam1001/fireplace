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
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE,
    HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenEventW, OpenProcessToken, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::logging;

/// The longest one side of a hand-over waits for the other to write or read.
const PIPE_IO_LIMIT: Duration = Duration::from_secs(3);
/// A start whose game was refused (the running copy is exiting) waits this long for that
/// copy to go, then runs as the first instance itself.
const TAKE_OVER_WAIT: Duration = Duration::from_secs(5);

/// What the running copy does with a game handed to it: `None` refuses it (it is
/// exiting), otherwise the work to run once the start that asked has been answered.
pub type OnPlay = dyn Fn(String) -> Option<Box<dyn FnOnce() + Send>> + Send + Sync;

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

/// This Windows user's SID ("S-1-5-21-..."), when Windows says.
fn user_sid() -> Option<String> {
    // SAFETY: the token handle is owned and closed on drop; the buffer is u64-aligned,
    // sized as Windows asked (capped) and outlives the TOKEN_USER read from it; the SID
    // text Windows allocates is copied and then freed with LocalFree, as documented.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let token = OwnedHandle::from_raw_handle(token.0);
        let mut len = 0u32;
        let _ = GetTokenInformation(HANDLE(token.as_raw_handle()), TokenUser, None, 0, &mut len);
        if len == 0 || len > 4096 {
            return None;
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        GetTokenInformation(HANDLE(token.as_raw_handle()), TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len).ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let out = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        out
    }
}

/// The pipe's name. Like the `Local\` mutex it is per Windows session, and per user:
/// another user signed in on this PC (or this user in another session) has their own.
fn pipe_name(key: &str) -> Vec<u16> {
    static SCOPE: OnceLock<String> = OnceLock::new();
    let scope = SCOPE.get_or_init(|| {
        let mut session = 0u32;
        // SAFETY: a plain query about this process.
        let session = if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_ok() { session.to_string() } else { "unknown".into() };
        format!("{}.{session}", user_sid().unwrap_or_else(|| "unknown".into()))
    });
    wide(&format!(r"\\.\pipe\Fireplace.Play.{scope}.{key}"))
}

/// Run one overlapped operation on `handle` (`start` begins it with the OVERLAPPED it is
/// given) and wait for it at most `limit` (`None`: for ever). The bytes it moved, or
/// `None` if it failed or ran out of time; a late one is cancelled and waited for, so
/// whatever buffer `start` handed to Windows is free again when this returns.
fn overlapped(handle: HANDLE, limit: Option<Duration>, start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>) -> Option<u32> {
    // SAFETY: a manual-reset event without a name, owned and closed on drop.
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
    // SAFETY: the call succeeded, so the handle is valid and ours to close.
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    let mut ov = OVERLAPPED { hEvent: HANDLE(event.as_raw_handle()), ..Default::default() };
    match start(&mut ov) {
        Ok(()) => {}
        Err(e) if e.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) => {
            let millis = limit.map_or(INFINITE, |t| t.as_millis().min(u128::from(u32::MAX - 1)) as u32);
            // SAFETY: `ov` and the event live until the operation is over, which the
            // cancel-then-wait below guarantees before returning.
            unsafe {
                if WaitForSingleObject(ov.hEvent, millis) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(handle, Some(&ov));
                    let mut moved = 0u32;
                    let _ = GetOverlappedResult(handle, &ov, &mut moved, true);
                    return None;
                }
            }
        }
        Err(_) => return None,
    }
    let mut moved = 0u32;
    // SAFETY: the operation is over; `ov` is still alive.
    unsafe { GetOverlappedResult(handle, &ov, &mut moved, false) }.ok()?;
    Some(moved)
}

/// Hand a game to play to the running instance. False if it cannot be reached, or
/// refuses (it is on its way out).
fn send_play(key: &str, id: &str) -> bool {
    let name = pipe_name(key);
    let message = format!("play {id}");
    // The running instance may still be starting and not listening yet: wait a moment.
    for _ in 0..20 {
        // SAFETY: valid, NUL-terminated name; the handle is closed when dropped.
        let opened = unsafe {
            CreateFileW(PCWSTR(name.as_ptr()), (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None)
        };
        match opened {
            Ok(handle) => {
                // SAFETY: the call succeeded, so the handle is valid and ours to close.
                let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                let raw = HANDLE(handle.as_raw_handle());
                // SAFETY: valid pipe handle; `message` outlives the operation, which
                // `overlapped` sees finished (or cancelled) before returning.
                let sent = overlapped(raw, Some(PIPE_IO_LIMIT), |ov| unsafe { WriteFile(raw, Some(message.as_bytes()), None, Some(ov)) });
                if sent != Some(message.len() as u32) {
                    return false;
                }
                let mut reply = [0u8; 16];
                // SAFETY: as above, for `reply`.
                let got = overlapped(raw, Some(PIPE_IO_LIMIT), |ov| unsafe { ReadFile(raw, Some(&mut reply), None, Some(ov)) });
                return got.is_some_and(|n| &reply[..n as usize] == b"ok");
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

/// One instance of the play pipe. Only the first may be made while no other process
/// holds the name, so nobody can sit on it before Fireplace does.
fn create_pipe(name: &[u16], first: bool) -> Result<OwnedHandle, String> {
    let open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
    // SAFETY: valid, NUL-terminated name; the handle is checked, then owned.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            open_mode,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64,
            512,
            0,
            None,
        )
    };
    if pipe.is_invalid() {
        // SAFETY: read right after the failed call.
        return Err(format!("{:?}", unsafe { GetLastError() }));
    }
    // SAFETY: a valid handle, ours to close.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe.0) })
}

/// Answer one start that connected: read its request (for a short while at most), say
/// whether the game is taken on, wait for it to hang up, then run the work.
fn answer(pipe: OwnedHandle, on_play: &OnPlay) {
    let raw = HANDLE(pipe.as_raw_handle());
    let mut buf = [0u8; 512];
    // SAFETY: valid pipe handle; `buf` outlives the operation (see `overlapped`).
    let read = overlapped(raw, Some(PIPE_IO_LIMIT), |ov| unsafe { ReadFile(raw, Some(&mut buf), None, Some(ov)) });
    let id = read
        .and_then(|n| std::str::from_utf8(&buf[..n as usize]).ok())
        .and_then(|text| text.strip_prefix("play "))
        .filter(|id| crate::shortcuts::is_game_id(id))
        .map(str::to_string);
    let work = id.and_then(on_play);
    let reply: &[u8] = if work.is_some() { b"ok" } else { b"no" };
    // SAFETY: as above, for `reply`.
    let _ = overlapped(raw, Some(PIPE_IO_LIMIT), |ov| unsafe { WriteFile(raw, Some(reply), None, Some(ov)) });
    // The reply must be read before this end goes: disconnecting throws away whatever
    // the other side has not read yet. It reads, then closes, which ends this read.
    let mut rest = [0u8; 16];
    // SAFETY: as above, for `rest`.
    let _ = overlapped(raw, Some(PIPE_IO_LIMIT), |ov| unsafe { ReadFile(raw, Some(&mut rest), None, Some(ov)) });
    // SAFETY: valid pipe handle.
    let _ = unsafe { DisconnectNamedPipe(raw) };
    drop(pipe);
    if let Some(work) = work {
        work();
    }
}

/// Wait for a start to connect to `pipe` (for as long as it takes).
fn wait_for_client(pipe: HANDLE) -> bool {
    let mut already = false;
    // SAFETY: valid pipe handle; the OVERLAPPED is owned by `overlapped`, which waits.
    let connected = overlapped(pipe, None, |ov| {
        let started = unsafe { ConnectNamedPipe(pipe, Some(ov)) };
        // A start that connected between the pipe being made and this call. Nothing was
        // queued, so there is nothing to wait for either.
        already = started.as_ref().is_err_and(|e| e.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0));
        started
    });
    already || connected.is_some()
}

/// Take play requests from later starts for as long as the process lives. A new pipe
/// instance is listening before each request is answered (on a thread of its own), so a
/// start that connects and says nothing, or a game that takes a while to start, never
/// keeps the next one waiting. The pipe refuses other machines.
fn serve_plays(name: Vec<u16>, on_play: Arc<OnPlay>) {
    let mut next = match create_pipe(&name, true) {
        Ok(pipe) => pipe,
        Err(why) => {
            logging::warn(format!("Games started from shortcuts cannot be handed to this Fireplace: its pipe could not be made ({why})."));
            return;
        }
    };
    let mut warned = false;
    loop {
        let raw = HANDLE(next.as_raw_handle());
        if !wait_for_client(raw) {
            // SAFETY: valid pipe handle; ready it for the next start.
            let _ = unsafe { DisconnectNamedPipe(raw) };
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let replacement = loop {
            match create_pipe(&name, false) {
                Ok(pipe) => break pipe,
                Err(why) => {
                    if !warned {
                        logging::warn(format!("Another instance of Fireplace's play pipe could not be made ({why}); trying again."));
                        warned = true;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        };
        let connection = std::mem::replace(&mut next, replacement);
        let on_play = Arc::clone(&on_play);
        std::thread::spawn(move || answer(connection, &*on_play));
    }
}

fn create_mutex(name: &[u16]) -> (Option<OwnedHandle>, Mutex) {
    // SAFETY: valid, NUL-terminated name. The error code is read immediately after.
    let (created, already) = unsafe {
        let created = CreateMutexW(None, false, PCWSTR(name.as_ptr()));
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        (created, already)
    };
    match created {
        // SAFETY: on success the handle is valid and ours to close.
        Ok(handle) => (Some(unsafe { OwnedHandle::from_raw_handle(handle.0) }), if already { Mutex::Existing } else { Mutex::Created }),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => (None, Mutex::Denied),
        Err(_) => (None, Mutex::Unavailable),
    }
}

/// Become the instance for `key`, or hand the existing one the game to play (`play`) or
/// tell it to show itself. Must be called before any other start-up work.
pub fn acquire(key: &str, play: Option<&str>) -> Acquired {
    let name = wide(&format!("Local\\Fireplace.Instance.{key}"));
    let (mut mutex, mut state) = create_mutex(&name);
    let mut handed = false;
    if let (Mutex::Existing, Some(id)) = (state, play) {
        handed = send_play(key, id);
        if !handed {
            // Refused (that copy is on its way out) or not answering: once it has gone,
            // this start runs the game itself.
            let deadline = Instant::now() + TAKE_OVER_WAIT;
            while state == Mutex::Existing && Instant::now() < deadline {
                drop(mutex.take());
                std::thread::sleep(Duration::from_millis(100));
                (mutex, state) = create_mutex(&name);
            }
        }
    }
    let (show, signalled) = match state {
        Mutex::Existing if handed => (None, true),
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
    pub fn listen(self, on_show: impl Fn() + Send + 'static, on_play: impl Fn(String) -> Option<Box<dyn FnOnce() + Send>> + Send + Sync + 'static) {
        self.serve_plays(on_play);
        std::thread::spawn(move || {
            while self.wait_for_show(None) {
                on_show();
            }
        });
    }

    fn serve_plays(&self, on_play: impl Fn(String) -> Option<Box<dyn FnOnce() + Send>> + Send + Sync + 'static) {
        let name = pipe_name(&self.key);
        let on_play: Arc<OnPlay> = Arc::new(on_play);
        std::thread::spawn(move || serve_plays(name, on_play));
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
            |_| None,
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
                Some(Box::new(|| {}) as Box<dyn FnOnce() + Send>)
            },
        );
        assert!(matches!(acquire(&key, Some("abc-123")), Acquired::AlreadyRunning));
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "abc-123");
        assert!(shown_seen.recv_timeout(Duration::from_millis(200)).is_err(), "no window for a game started from a shortcut");
        // A malformed id is refused by the receiving side too.
        assert!(!send_play(&key, "../x"));
        assert!(send_play(&key, "def"));
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "def");
        // A plain second start still brings the window up.
        assert!(matches!(acquire(&key, None), Acquired::AlreadyRunning));
        shown_seen.recv_timeout(Duration::from_secs(5)).expect("the window was asked for");
        // Nobody listening: a request cannot be handed over.
        assert!(!send_play(&unique("nobody"), "abc"));
    }

    #[test]
    fn the_pipe_belongs_to_this_user_and_session() {
        let name = String::from_utf16_lossy(&pipe_name("k"));
        let mut session = 0u32;
        // SAFETY: a plain query about this process.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.unwrap();
        let sid = user_sid().expect("this user's SID");
        assert!(sid.starts_with("S-1-"), "{sid}");
        assert_eq!(name.trim_end_matches(char::from(0)), format!(r"\\.\pipe\Fireplace.Play.{sid}.{session}.k"));
    }

    #[test]
    fn a_start_that_says_nothing_does_not_hold_up_the_next_and_work_runs_after_the_answer() {
        let key = unique("stall");
        let Acquired::First(first) = acquire(&key, None) else { panic!() };
        let (played, played_seen) = std::sync::mpsc::channel();
        first.serve_plays(move |id| {
            let played = played.clone();
            Some(Box::new(move || {
                let _ = played.send(id);
            }) as Box<dyn FnOnce() + Send>)
        });
        // Wait for the pipe, then connect and never write.
        let name = pipe_name(&key);
        let silent = (0..50)
            .find_map(|_| {
                // SAFETY: valid, NUL-terminated name.
                let opened = unsafe { CreateFileW(PCWSTR(name.as_ptr()), (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None) };
                // SAFETY: on success the handle is ours.
                let opened = opened.ok().map(|h| unsafe { OwnedHandle::from_raw_handle(h.0) });
                if opened.is_none() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                opened
            })
            .expect("the pipe is there");
        let started = Instant::now();
        assert!(send_play(&key, "next-one"), "answered while the silent start still holds its connection");
        assert!(started.elapsed() < PIPE_IO_LIMIT, "{:?}", started.elapsed());
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "next-one");
        drop(silent);
        assert!(send_play(&key, "and-again"));
        assert_eq!(played_seen.recv_timeout(Duration::from_secs(5)).unwrap(), "and-again");
    }

    #[test]
    fn a_game_refused_by_a_copy_on_its_way_out_is_run_by_the_start_that_asked() {
        let key = unique("exiting");
        let Acquired::First(first) = acquire(&key, None) else { panic!() };
        // Exiting: every play is refused.
        first.serve_plays(|_| None);
        assert!(!send_play(&key, "abc"));
        let asking = std::thread::spawn({
            let key = key.clone();
            move || matches!(acquire(&key, Some("abc")), Acquired::First(_))
        });
        std::thread::sleep(Duration::from_millis(800));
        // The exiting copy goes.
        drop(first);
        assert!(asking.join().unwrap(), "the start that asked takes over");
    }
}
