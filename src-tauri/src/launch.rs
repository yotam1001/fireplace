//! Start a game and wait for it (and anything it spawned) to exit.
//!
//! The game is created suspended, put into a job object, and only then allowed to run.
//! That order matters: a small launcher stub that starts the real game and exits within
//! milliseconds would otherwise be gone before it could be tracked, and the play
//! session would appear to end at once.
//!
//! The job object is used for counting processes only. It carries no limits, and in
//! particular not `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so closing Fireplace (which
//! closes the job handle) leaves a running game alone.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    QueryInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, ResumeThread, TerminateProcess,
    WaitForSingleObject, PROCESS_NAME_WIN32,
    CREATE_SUSPENDED, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    STARTUPINFOW,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const ERROR_ELEVATION_REQUIRED: u32 = 740;

/// A running game we can wait on.
pub enum Running {
    /// Started directly. The job object (when it could be set up) also covers child
    /// processes, so a small launcher stub handing over to the real game is still tracked.
    Child { process: OwnedHandle, job: Option<OwnedHandle> },
    /// Started through the shell because it needs elevation.
    Elevated(OwnedHandle),
    /// Picked up again after a restart of Fireplace. The survivors are gathered into
    /// a new job where Windows allows (`job`), so that what they start is followed
    /// too; otherwise each is followed by its own handle. `stoppable` is false when
    /// Fireplace may only watch them (see [`reattach`]).
    Adopted { processes: Vec<OwnedHandle>, job: Option<OwnedHandle>, stoppable: bool },
}

/// What a process must look like to be taken for part of a game after a restart.
#[derive(Debug, Clone, Copy)]
pub struct GameIdentity<'a> {
    /// The game's executable, as the library has it.
    pub exe: &'a str,
    /// The Windows folder. Nothing running from inside it is ever adopted.
    pub windows_dir: Option<&'a str>,
}

/// One process of a game: its id and creation time (see [`process_created`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRef {
    pub pid: u32,
    pub created: u64,
}

/// The ids of every process currently in a job.
fn job_process_ids(job: &OwnedHandle) -> Vec<u32> {
    #[repr(C)]
    struct IdList {
        assigned: u32,
        in_list: u32,
        ids: [usize; 1024],
    }
    let mut list = IdList { assigned: 0, in_list: 0, ids: [0; 1024] };
    // SAFETY: `list` is a writable buffer laid out as JOBOBJECT_BASIC_PROCESS_ID_LIST
    // with room for 1024 ids, and its true size is passed. If a job ever held more,
    // the call fails with "more data" after filling what fits, which is still usable.
    let _ = unsafe {
        QueryInformationJobObject(
            Some(HANDLE(job.as_raw_handle())),
            JobObjectBasicProcessIdList,
            &mut list as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<IdList>() as u32,
            None,
        )
    };
    list.ids.iter().take((list.in_list as usize).min(1024)).map(|id| *id as u32).filter(|id| *id != 0).collect()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A job object holding `process`, or `None` if Windows would not set one up.
fn job_for(process: &OwnedHandle) -> Option<OwnedHandle> {
    // SAFETY: plain Win32 calls with valid arguments; the job handle is owned by the
    // returned OwnedHandle. No limits are set on the job (see the module comment).
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let job = OwnedHandle::from_raw_handle(job.0);
        AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process.as_raw_handle())).ok()?;
        Some(job)
    }
}

fn active_processes(job: &OwnedHandle) -> Option<u32> {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: `info` is a correctly sized, writable buffer for this information class.
    unsafe {
        QueryInformationJobObject(
            Some(HANDLE(job.as_raw_handle())),
            JobObjectBasicAccountingInformation,
            &mut info as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            None,
        )
        .ok()?;
    }
    Some(info.ActiveProcesses)
}

fn launch_elevated(exe: &str, args: &str, cwd: &str) -> Result<Running, String> {
    let (file, params, dir) = (wide(exe), wide(args), wide(cwd));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised and the wide strings outlive the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("Windows could not start the game: {}", e.message()))?;
    if info.hProcess.is_invalid() {
        return Err("The game was started, but Windows did not provide a handle to track it.".into());
    }
    // SAFETY: SEE_MASK_NOCLOSEPROCESS makes us the owner of this process handle.
    Ok(Running::Elevated(unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) }))
}

/// Create the process suspended, put it in a job, then let it run.
fn launch_tracked(exe: &str, args: &str, cwd: &str) -> windows::core::Result<Running> {
    // The executable is named explicitly; the command line repeats it quoted as argv[0]
    // and then carries the user's argument string untouched, exactly as a shortcut would.
    let application = wide(exe);
    let mut command_line = wide(&if args.is_empty() { format!("\"{exe}\"") } else { format!("\"{exe}\" {args}") });
    let directory = wide(cwd);
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: every pointer refers to a live, NUL-terminated buffer or a properly
    // initialised struct that outlives the call; the command line buffer is mutable as
    // CreateProcessW requires. No handles are inherited.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED,
            None,
            PCWSTR(directory.as_ptr()),
            &startup,
            &mut info,
        )?;
    }
    // SAFETY: on success both handles are valid and ours to close.
    let (process, thread) = unsafe { (OwnedHandle::from_raw_handle(info.hProcess.0), OwnedHandle::from_raw_handle(info.hThread.0)) };
    // Nothing has run yet, so whatever the game starts will be born inside the job.
    let job = job_for(&process);
    // SAFETY: `thread` is the suspended main thread of the process just created.
    if unsafe { ResumeThread(HANDLE(thread.as_raw_handle())) } == u32::MAX {
        let error = windows::core::Error::from_thread();
        // A process that cannot be started must not be left behind frozen.
        // SAFETY: `process` is a valid handle with terminate rights (we created it).
        let _ = unsafe { TerminateProcess(HANDLE(process.as_raw_handle()), 1) };
        return Err(error);
    }
    Ok(Running::Child { process, job })
}

/// Start `exe` with the raw argument string and working directory.
pub fn launch(exe: &str, args: &str, cwd: &str) -> Result<Running, String> {
    if !Path::new(exe).is_file() {
        return Err(format!("The game's executable was not found: {exe}"));
    }
    if !Path::new(cwd).is_dir() {
        return Err(format!("The working directory does not exist: {cwd}"));
    }
    match launch_tracked(exe, args.trim(), cwd) {
        Ok(running) => Ok(running),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ELEVATION_REQUIRED) => launch_elevated(exe, args.trim(), cwd),
        Err(e) => Err(format!("Could not start the game: {}", e.message())),
    }
}

/// When the process was created, as Windows counts it (100 ns ticks since 1601).
/// Together with the process id this identifies one particular run of a program:
/// ids are reused, creation times are not.
fn creation_time(process: &OwnedHandle) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: four valid, writable FILETIMEs and a live process handle.
    unsafe { GetProcessTimes(HANDLE(process.as_raw_handle()), &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// The creation time of the process with this id, if there is one we may look at.
pub fn process_created(pid: u32) -> Option<u64> {
    // SAFETY: plain call; a failure is reported as an error and no handle is returned.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: OpenProcess succeeded, so the handle is valid and ours to close.
    creation_time(&unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn still_running(process: &OwnedHandle) -> bool {
    // SAFETY: the handle is valid; a zero timeout only asks whether it has already exited.
    let state = unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) };
    state == WAIT_TIMEOUT
}

/// Where a process's program file is.
fn image_path(process: &OwnedHandle) -> Option<String> {
    let mut buffer = vec![0u16; 4096];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` is writable for `len` UTF-16 units, and `len` is updated to the length written.
    unsafe { QueryFullProcessImageNameW(HANDLE(process.as_raw_handle()), PROCESS_NAME_WIN32, windows::core::PWSTR(buffer.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

struct Reopened {
    handle: OwnedHandle,
    /// Windows let us open it with the rights needed to end it and to put it in a job.
    full_rights: bool,
    /// Its program file is the game's executable or lives in the game's folder.
    belongs_to_game: bool,
}

/// Open one process of an earlier session, if it is still the same process, still
/// running, and plausibly part of this game.
///
/// The session file is only a file: anyone who can write to the data folder could
/// name any process in it. So nothing is taken on trust. Fireplace itself and
/// anything running from the Windows folder are never adopted, and a process is only
/// treated as the game's own (one Fireplace may end on request) when its program
/// file is the game's executable or sits in the game's folder.
fn reopen(process: ProcessRef, game: &GameIdentity, allow_full_rights: bool) -> Option<Reopened> {
    if process.pid == 0 || process.created == 0 || process.pid == std::process::id() {
        return None;
    }
    let watch = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let full = watch | PROCESS_TERMINATE | PROCESS_SET_QUOTA;
    // SAFETY: plain calls; on failure no handle is returned.
    let opened = allow_full_rights.then(|| unsafe { OpenProcess(full, false, process.pid) }.ok()).flatten();
    let (handle, full_rights) = match opened {
        Some(handle) => (handle, true),
        // A game that runs elevated will not grant a normal Fireplace the right to
        // end it. It can still be watched, which is all that playtime and the exit
        // backup need.
        None => (unsafe { OpenProcess(watch, false, process.pid) }.ok()?, false),
    };
    // SAFETY: OpenProcess succeeded, so the handle is valid and ours to close.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    // Process ids are reused; the creation time tells whether it is the same process.
    if creation_time(&handle)? != process.created || !still_running(&handle) {
        return None;
    }
    let image = image_path(&handle)?;
    if game.windows_dir.is_some_and(|windows| fireplace_core::paths::is_inside(windows, &image)) {
        return None;
    }
    let in_game_folder = fireplace_core::paths::parent_dir(game.exe).is_some_and(|folder| fireplace_core::paths::is_inside(&folder, &image));
    let belongs_to_game = fireplace_core::paths::same_path(game.exe, &image) || in_game_folder;
    Some(Reopened { handle, full_rights, belongs_to_game })
}

/// Pick a game up again after Fireplace itself was restarted while the game kept
/// running. `processes` is everything the game was made of when last seen (a launcher
/// stub may be long gone; the real game is one of the others). `None` when none of
/// them is still running and acceptable (see [`reopen`]).
///
/// If every survivor is the game's own and may be controlled, they are gathered into
/// a fresh job, so that whatever they start from now on is followed too and the game
/// can be stopped on request. Otherwise they are only watched.
pub fn reattach(processes: &[ProcessRef], game: &GameIdentity) -> Option<Running> {
    reattach_with(processes, game, true)
}

fn reattach_with(processes: &[ProcessRef], game: &GameIdentity, allow_full_rights: bool) -> Option<Running> {
    let alive: Vec<Reopened> = processes.iter().filter_map(|p| reopen(*p, game, allow_full_rights)).collect();
    if alive.is_empty() {
        return None;
    }
    // Two separate questions. Following what the survivors start next only needs
    // them in a job, and a job with no limits changes nothing for the processes in
    // it, so that is done whenever Windows allows it. Being able to END them is
    // another matter: only when every one of them is the game's own.
    let trackable = alive.iter().all(|p| p.full_rights);
    let stoppable = trackable && alive.iter().all(|p| p.belongs_to_game);
    let processes: Vec<OwnedHandle> = alive.into_iter().map(|p| p.handle).collect();
    let job = if trackable {
        // SAFETY: plain Win32 calls with valid handles; the job is owned by the OwnedHandle.
        unsafe {
            CreateJobObjectW(None, PCWSTR::null()).ok().map(|job| OwnedHandle::from_raw_handle(job.0)).filter(|job| {
                processes.iter().all(|p| AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(p.as_raw_handle())).is_ok())
            })
        }
    } else {
        None
    };
    Some(Running::Adopted { processes, job, stoppable })
}

/// Ends a running game on request.
pub struct Stopper {
    job: Option<OwnedHandle>,
    processes: Vec<OwnedHandle>,
}

impl Stopper {
    /// Terminate the game and everything it started. The thread waiting on the game
    /// then sees it exit and runs the usual end-of-session steps.
    pub fn stop(&self) -> Result<(), String> {
        let ended = match &self.job {
            // SAFETY: valid job handle; this ends every process in the job.
            Some(job) => unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) },
            None => {
                let mut result = Ok(());
                for process in &self.processes {
                    // SAFETY: valid process handle.
                    if let Err(e) = unsafe { TerminateProcess(HANDLE(process.as_raw_handle()), 1) } {
                        if still_running(process) {
                            result = Err(e);
                        }
                    }
                }
                result
            }
        };
        ended.map_err(|e| format!("Windows would not end the game: {}", e.message()))
    }
}

fn process_ref(process: &OwnedHandle) -> Option<ProcessRef> {
    // SAFETY: valid process handle.
    let pid = unsafe { GetProcessId(HANDLE(process.as_raw_handle())) };
    Some(ProcessRef { pid, created: creation_time(process)? }).filter(|p| p.pid != 0)
}

impl Running {
    fn job(&self) -> Option<&OwnedHandle> {
        match self {
            Running::Child { job, .. } | Running::Adopted { job, .. } => job.as_ref(),
            Running::Elevated(_) => None,
        }
    }

    fn handles(&self) -> Vec<&OwnedHandle> {
        match self {
            Running::Child { process, .. } => vec![process],
            Running::Elevated(process) => vec![process],
            Running::Adopted { processes, .. } => processes.iter().collect(),
        }
    }

    /// Every process the game currently consists of: all the members of its job, or
    /// (without a job) the processes still running of those being followed. This is
    /// what has to be written down for the game to be found again after a restart.
    pub fn processes(&self) -> Vec<ProcessRef> {
        if let Some(job) = self.job() {
            let members: Vec<ProcessRef> =
                job_process_ids(job).into_iter().filter_map(|pid| Some(ProcessRef { pid, created: process_created(pid)? })).collect();
            if !members.is_empty() {
                return members;
            }
        }
        self.handles().into_iter().filter(|p| still_running(p)).filter_map(process_ref).collect()
    }

    /// A handle for ending the game later, from another thread. `None` when the game
    /// may only be watched.
    pub fn stopper(&self) -> Option<Stopper> {
        if matches!(self, Running::Adopted { stoppable: false, .. }) {
            return None;
        }
        let processes: Vec<OwnedHandle> = self.handles().into_iter().filter_map(|p| p.try_clone().ok()).collect();
        let job = match self.job() {
            Some(job) => Some(job.try_clone().ok()?),
            None => None,
        };
        (!processes.is_empty()).then_some(Stopper { job, processes })
    }

    /// Block until the game has exited.
    #[cfg(test)]
    pub fn wait(self) {
        self.wait_ticking(Duration::from_secs(30), |_| {});
    }

    /// True while any process being followed runs, or anything is left in the job.
    pub fn is_running(&self) -> bool {
        self.handles().into_iter().any(still_running) || self.job().is_some_and(|j| active_processes(j).is_some_and(|n| n > 0))
    }

    /// Block until everything has exited or `limit` has passed. True when it exited.
    /// Used for the program run before a game, which must never hold the game up forever.
    pub fn wait_at_most(&self, limit: Duration) -> bool {
        const STEP: Duration = Duration::from_millis(100);
        let started = std::time::Instant::now();
        while self.is_running() {
            if started.elapsed() >= limit {
                return false;
            }
            match self.handles().into_iter().find(|p| still_running(p)) {
                // SAFETY: the handle is valid for the lifetime of `self`.
                Some(process) => unsafe {
                    WaitForSingleObject(HANDLE(process.as_raw_handle()), STEP.as_millis() as u32);
                },
                None => std::thread::sleep(STEP),
            }
        }
        true
    }

    /// Block until the game (every process of it) has exited. `tick` is called shortly
    /// after the start and then every `every` while it runs, with the game's current
    /// processes.
    pub fn wait_ticking(self, every: Duration, mut tick: impl FnMut(Vec<ProcessRef>)) {
        const STEP: Duration = Duration::from_millis(250);
        // The first tick comes early: a launcher stub is usually gone within seconds,
        // and what it started has to be on record before anything can go wrong.
        let mut next_tick = Duration::from_secs(2).min(every);
        let mut since_tick = Duration::ZERO;
        loop {
            // Running while any process being followed is, or anything is left in the job.
            let running = self.handles().into_iter().any(still_running) || self.job().is_some_and(|j| active_processes(j).is_some_and(|n| n > 0));
            if !running {
                return;
            }
            // Sleep on the first handle still running, so an exit is noticed at once.
            match self.handles().into_iter().find(|p| still_running(p)) {
                // SAFETY: the handle is valid for the lifetime of `self`.
                Some(process) => unsafe {
                    WaitForSingleObject(HANDLE(process.as_raw_handle()), STEP.as_millis() as u32);
                },
                None => std::thread::sleep(STEP),
            }
            since_tick += STEP;
            if since_tick >= next_tick {
                since_tick = Duration::ZERO;
                next_tick = every;
                tick(self.processes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn cmd_exe() -> String {
        // Resolve cmd.exe from the system directory rather than assuming a drive letter.
        std::env::var("ComSpec").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into())
    }

    #[test]
    fn missing_exe_or_cwd_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        assert!(launch(&format!("{cwd}\\nope.exe"), "", &cwd).is_err());
        assert!(launch(&cmd_exe(), "", &format!("{cwd}\\missing")).is_err());
    }

    #[test]
    fn runs_with_cwd_and_raw_args_and_waits_for_exit() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        // Writes into the *working directory*, proving cwd and the raw argument string are honoured.
        let running = launch(&cmd_exe(), "/c echo hello world> \"out file.txt\"", &cwd).unwrap();
        running.wait();
        let text = std::fs::read_to_string(dir.path().join("out file.txt")).unwrap();
        assert_eq!(text.trim(), "hello world");
    }

    #[test]
    fn a_bounded_wait_gives_up_at_its_limit_and_sees_an_exit() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let slow = launch(&cmd_exe(), "/c ping -n 6 127.0.0.1 >nul", &cwd).unwrap();
        let started = Instant::now();
        assert!(!slow.wait_at_most(Duration::from_millis(500)), "still running at the limit");
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(slow.is_running());
        slow.stopper().unwrap().stop().unwrap();
        let quick = launch(&cmd_exe(), "/c exit 0", &cwd).unwrap();
        assert!(quick.wait_at_most(Duration::from_secs(10)));
        assert!(!quick.is_running());
    }

    #[test]
    fn waits_for_processes_the_game_started() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        // The first cmd starts a detached second one and exits at once; the second lives ~2s.
        let running = launch(&cmd_exe(), "/c start \"\" /b cmd /c \"ping -n 3 127.0.0.1 >nul\"", &cwd).unwrap();
        assert!(matches!(&running, Running::Child { job: Some(_), .. }), "the job object could not be set up");
        let started = Instant::now();
        running.wait();
        assert!(started.elapsed() >= Duration::from_millis(1200), "returned before the child process ended: {:?}", started.elapsed());
    }

    #[test]
    fn a_stub_that_exits_at_once_cannot_escape_tracking() {
        // The first process hands over and is gone within milliseconds, every time.
        // Because it is in the job before it runs a single instruction, what it starts
        // is always counted, however the scheduler orders things.
        for _ in 0..5 {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().to_string_lossy().into_owned();
            let running = launch(&cmd_exe(), "/c start \"\" /b cmd /c \"ping -n 2 127.0.0.1 >nul & echo done> finished.txt\"", &cwd).unwrap();
            running.wait();
            assert!(dir.path().join("finished.txt").exists(), "the session ended while the real game was still running");
        }
    }

    #[test]
    fn a_game_can_be_stopped_children_included() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        // A stub that hands over to a long-running child, as launchers do.
        let running = launch(&cmd_exe(), "/c start \"\" /b cmd /c \"ping -n 60 127.0.0.1 >nul\" & ping -n 60 127.0.0.1 >nul", &cwd).unwrap();
        let stopper = running.stopper().unwrap();
        let ticks = std::sync::atomic::AtomicUsize::new(0);
        let most = std::sync::atomic::AtomicUsize::new(0);
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(1500));
                stopper.stop().unwrap();
            });
            running.wait_ticking(Duration::from_millis(300), |processes| {
                most.fetch_max(processes.len(), std::sync::atomic::Ordering::SeqCst);
                ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
        });
        assert!(started.elapsed() < Duration::from_secs(20), "stop did not end the whole process tree: {:?}", started.elapsed());
        assert!(ticks.load(std::sync::atomic::Ordering::SeqCst) >= 2, "the heartbeat ran while the game did");
        assert!(most.load(std::sync::atomic::Ordering::SeqCst) >= 2, "the heartbeat saw the stub's child as well as the stub");
    }

    /// A stand-in game: a copy of cmd.exe in a folder of its own, outside Windows.
    fn game_copy(dir: &Path) -> String {
        let folder = dir.join("Some Game");
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("game.exe");
        std::fs::copy(cmd_exe(), &exe).unwrap();
        exe.to_string_lossy().into_owned()
    }

    fn windows_dir() -> String {
        std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())
    }

    #[test]
    fn a_running_process_is_recognised_again_only_by_id_and_creation_time() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let exe = game_copy(dir.path());
        let windows = windows_dir();
        let game = GameIdentity { exe: &exe, windows_dir: Some(&windows) };
        let running = launch(&exe, "/c ping -n 4 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &running else { panic!() };
        let me = process_ref(process).unwrap();
        assert!(reattach(&[ProcessRef { pid: me.pid, created: me.created + 1 }], &game).is_none(), "same id, different process");
        assert!(reattach(&[ProcessRef { pid: 0, created: me.created }, ProcessRef { pid: me.pid, created: 0 }], &game).is_none());
        assert!(reattach(&[], &game).is_none());

        let again = reattach(&[me], &game).expect("still running");
        assert!(again.stopper().is_some(), "the game's own process, opened with full rights");
        let started = Instant::now();
        again.wait();
        assert!(started.elapsed() >= Duration::from_millis(1000), "the re-attached game is followed to its real exit");
        running.wait();
        assert!(reattach(&[me], &game).is_none(), "an exited process is not picked up");
    }

    #[test]
    fn a_game_whose_launcher_stub_has_exited_is_still_found_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let exe = game_copy(dir.path());
        let windows = windows_dir();
        let game = GameIdentity { exe: &exe, windows_dir: Some(&windows) };
        // The stub starts the real game and exits at once; the real game runs ~5 s.
        let args = format!("/c start \"\" /b \"{exe}\" /c \"ping -n 6 127.0.0.1 >nul & echo done> finished.txt\"");
        let running = launch(&exe, &args, &cwd).unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        // What a heartbeat writes down: the stub is gone, its child is there.
        let recorded = running.processes();
        assert!(!recorded.is_empty(), "the job's surviving members are listed");
        assert!(recorded.iter().all(|p| process_created(p.pid) == Some(p.created)));
        let Running::Child { process: stub, .. } = &running else { panic!() };
        assert!(!still_running(stub), "the first process really has exited");

        // Fireplace "restarts": every handle of the first run is gone.
        drop(running);
        let again = reattach(&recorded, &game).expect("the real game is found by the recorded list");
        // Stale entries alongside live ones do no harm.
        assert!(reattach(&[ProcessRef { pid: 4, created: 1 }], &game).is_none());
        let started = Instant::now();
        again.wait();
        assert!(dir.path().join("finished.txt").exists(), "treated as running until the real game ended");
        assert!(started.elapsed() >= Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn a_tampered_session_cannot_make_fireplace_adopt_or_end_other_programs() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let exe = game_copy(dir.path());
        let windows = windows_dir();
        let game = GameIdentity { exe: &exe, windows_dir: Some(&windows) };

        // Fireplace itself.
        let own = ProcessRef { pid: std::process::id(), created: process_created(std::process::id()).unwrap() };
        assert!(reattach(&[own], &game).is_none(), "never its own process");

        // A Windows program (here: the real cmd.exe), however the session file names it.
        let system = launch(&cmd_exe(), "/c ping -n 4 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &system else { panic!() };
        let system_ref = process_ref(process).unwrap();
        assert!(reattach(&[system_ref], &game).is_none(), "nothing from the Windows folder is adopted");
        assert!(still_running(process), "and it was not touched");

        // Some other program of the user's, outside the game's folder: it may be
        // watched (a game can start helpers elsewhere), but never ended on request.
        let elsewhere = dir.path().join("Other Program");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let other_exe = elsewhere.join("other.exe");
        std::fs::copy(cmd_exe(), &other_exe).unwrap();
        let other = launch(&other_exe.to_string_lossy(), "/c ping -n 4 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &other else { panic!() };
        let other_ref = process_ref(process).unwrap();
        let watched = reattach(&[other_ref], &game).expect("watched");
        assert!(matches!(&watched, Running::Adopted { stoppable: false, .. }));
        assert!(watched.stopper().is_none(), "no way to end a process that is not the game's own");
        // Mixed with a genuine game process, the whole set is watch-only.
        let genuine = launch(&exe, "/c ping -n 4 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &genuine else { panic!() };
        let mixed = reattach(&[process_ref(process).unwrap(), other_ref], &game).unwrap();
        assert!(mixed.stopper().is_none());
        // The game's own process by itself can be stopped.
        assert!(reattach(&[process_ref(process).unwrap()], &game).unwrap().stopper().is_some());
        // A program in the game's folder counts as the game's.
        let helper = std::path::Path::new(&exe).with_file_name("helper.exe");
        std::fs::copy(cmd_exe(), &helper).unwrap();
        let helper_run = launch(&helper.to_string_lossy(), "/c ping -n 3 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &helper_run else { panic!() };
        assert!(reattach(&[process_ref(process).unwrap()], &game).unwrap().stopper().is_some());
        for run in [system, other, genuine, helper_run] {
            run.wait();
        }
    }

    #[test]
    fn a_survivor_outside_the_game_folder_is_job_tracked_but_cannot_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        // The library entry is a launcher in one folder...
        let exe = game_copy(dir.path());
        let windows = windows_dir();
        let game = GameIdentity { exe: &exe, windows_dir: Some(&windows) };
        // ...and the real game lives in another (X\Launcher\launch.exe starting X\Bin\game.exe).
        let bin = dir.path().join("Bin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = bin.join("real-game.exe");
        std::fs::copy(cmd_exe(), &real).unwrap();
        let real = real.to_string_lossy().into_owned();
        // The real game runs a few seconds, then starts a new process of its own and
        // exits (a relaunch, or a level loader): only that new process finishes the job.
        let args = format!("/c ping -n 3 127.0.0.1 >nul & start \"\" /b \"{real}\" /c \"ping -n 4 127.0.0.1 >nul & echo done> finished.txt\"");
        let first_run = launch(&real, &args, &cwd).unwrap();
        let Running::Child { process, .. } = &first_run else { panic!() };
        let survivor = process_ref(process).unwrap();
        // Fireplace "restarts" while the real game is still in its first process.
        drop(first_run);

        let again = reattach(&[survivor], &game).expect("the survivor is running");
        assert!(matches!(&again, Running::Adopted { job: Some(_), stoppable: false, .. }), "in a job for tracking, although it is not the game's own program");
        assert!(again.stopper().is_none(), "but never something Stop may end");
        let started = Instant::now();
        again.wait();
        // The survivor itself exited after ~2 s. The session only ended when the
        // process it started afterwards did, because the job followed it.
        assert!(dir.path().join("finished.txt").exists(), "the session ended while a newly started process was still running");
        assert!(started.elapsed() >= Duration::from_secs(4), "{:?}", started.elapsed());
    }

    #[test]
    fn a_game_that_will_not_grant_control_is_still_followed_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let exe = game_copy(dir.path());
        let windows = windows_dir();
        let game = GameIdentity { exe: &exe, windows_dir: Some(&windows) };
        let running = launch(&exe, "/c ping -n 4 127.0.0.1 >nul", &cwd).unwrap();
        let Running::Child { process, .. } = &running else { panic!() };
        let me = process_ref(process).unwrap();
        // As when the game runs elevated and Fireplace does not: the request for the
        // rights to end it is refused, and only the right to watch is granted.
        let watched = reattach_with(&[me], &game, false).expect("the game is still running, so it is still followed");
        assert!(matches!(&watched, Running::Adopted { stoppable: false, .. }));
        assert!(watched.stopper().is_none());
        assert_eq!(watched.processes(), vec![me], "and its heartbeat still knows what it consists of");
        let started = Instant::now();
        watched.wait();
        assert!(started.elapsed() >= Duration::from_millis(1000), "followed to its real exit, not treated as ended");
        running.wait();
    }

    #[test]
    fn closing_the_launcher_does_not_kill_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let running = launch(&cmd_exe(), "/c ping -n 3 127.0.0.1 >nul & echo still alive> survived.txt", &cwd).unwrap();
        assert!(matches!(&running, Running::Child { job: Some(_), .. }));
        // What happens when Fireplace exits mid-game: every handle, the job's included, is closed.
        drop(running);
        let deadline = Instant::now() + Duration::from_secs(15);
        while !dir.path().join("survived.txt").exists() {
            assert!(Instant::now() < deadline, "the game was killed when its job handle was closed");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
