//! Application state and the operations behind the Tauri commands. Everything here is
//! blocking code; the command layer runs it off the UI thread.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use fireplace_core::archive::{self, Recovery};
use fireplace_core::artwork::{self, SteamClient};
use fireplace_core::backup::{self, BackupContext, BackupOutcome, Caches, FlushReport, Prepared, Repair, RepairHeld, Replacement, RestoreOutcome, Stage, ViewCache};
use fireplace_core::drive::DriveProvider;
use fireplace_core::fsutil::random_hex;
use fireplace_core::http::HttpClient;
use fireplace_core::library::{iso, LibraryStore, SettingsStore};
use fireplace_core::model::{
    Artwork, BackupKind, BackupState, BackupStatus, BackupSummary, Destination, Game, GameInput, GamePatch, QueueReason,
    SaveSuggestion, ScanCandidate, Settings, SettingsPatch,
};
use fireplace_core::oauth::{
    self, DriveAuth, LoopbackServer, Pkce, SecretStore, CLIENT_SECRET_HINT, SECRET_CLIENT_SECRET, SECRET_REFRESH_TOKEN,
};
use fireplace_core::paths::{self, KnownDirs};
use fireplace_core::provider::{BackupMeta, BackupProvider, LocalFolderProvider, PendingQueue, StoredBackup, StoredBlob, Unconfigured};
use fireplace_core::suggest::{default_search_roots, suggest_save_folders, SuggestInput};
use fireplace_core::{scan, Error, Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::history::{PlaySession, SessionHistory};
use crate::sessions::{Session, SessionLog, SessionProcess};
use crate::{art, launch};

/// Carries a [`ProgressEvent`] while a backup, restore or upload is under way.
pub const PROGRESS_EVENT: &str = "progress";
/// The name the `fireplace-art` protocol's responses are counted under in tests.
#[cfg(test)]
pub const MEDIA_IPC: &str = "fireplace-art";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    pub has_client_id: bool,
    pub has_client_secret: bool,
    /// A sign-in is stored. It may still need reconnecting; see `needs_reconnect`.
    pub connected: bool,
    pub needs_reconnect: bool,
    pub problem: Option<String>,
    pub account_email: String,
    /// The browser sign-in is in progress.
    pub connecting: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub games: Vec<Game>,
    pub running: Vec<String>,
    /// When each running game was started (ISO time), by game id.
    pub running_since: BTreeMap<String, String>,
    /// Ids of games with a backup or restore in progress.
    pub busy: Vec<String>,
    /// Ids of games with an upload in flight (after an exit or manual backup, or from
    /// the queue). Uploading does not hold the game: it can be played meanwhile.
    pub uploading: Vec<String>,
    pub settings: Settings,
    pub drive: DriveStatus,
    /// Backups waiting on this PC for the destination to become reachable.
    pub pending_uploads: usize,
    /// Their total size in bytes.
    pub queue_bytes: u64,
    /// Set when a lot is waiting on this PC and there is nowhere to send it.
    pub queue_warning: Option<String>,
    /// Things the app did by itself that the user should be told once.
    pub notices: Vec<Notice>,
    /// True when backups have somewhere to go (Drive connected, or a local folder chosen).
    /// While false, backups are still made; they wait on this PC (see `pending_uploads`).
    pub destination_ready: bool,
    /// The number of the last state event this state includes (see `app_deltas.rs`).
    /// Only meaningful in the answer to `get_state`.
    pub seq: u64,
    /// Folders a game with no save folder wrote to while it ran, by game id (`app_spotted.rs`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub spotted_saves: BTreeMap<String, Vec<SaveSuggestion>>,
    /// New games in watched folders and missing executables (`app_watch.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_check: Option<watch::LibraryCheck>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupList {
    pub backups: Vec<BackupSummary>,
    /// Set when the destination could not be listed; `backups` then holds only queued ones.
    pub error: Option<String>,
    /// Space the game's backups take at the destination, files shared between backups
    /// counted once. `None` when it could not be found out.
    pub storage_bytes: Option<u64>,
}

struct DriveHandle {
    client_id: String,
    root_folder: String,
    auth: Arc<DriveAuth>,
    provider: Arc<DriveProvider>,
}

struct RunningGame {
    started_at: DateTime<Utc>,
    /// For ending the game on request. `None` if Windows gave no handle to do it with.
    stopper: Option<Arc<launch::Stopper>>,
}

/// What is going on right now, per game. Everything lives under one lock so that
/// checks and claims are a single step: a game cannot be started in the gap while a
/// restore is beginning, nor started twice by two quick clicks.
#[derive(Default)]
struct Activity {
    running: HashMap<String, RunningGame>,
    /// A backup is being zipped, or a restore or delete is in progress. Blocks launching.
    busy: HashSet<String>,
    /// A finished backup of this game is being uploaded. Does not block launching.
    uploading: HashSet<String>,
    /// Games that have just exited and whose end-of-session work is still under way.
    settling: usize,
}

/// Something the app did or found by itself that the user should be told once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub id: String,
    /// `restoreRecovered`, `restoreLeftovers`, `restoreRecoveryFailed` or `sessionRecovered`.
    pub kind: &'static str,
    pub game_id: Option<String>,
    pub message: String,
    /// A technical detail shown under the message, smaller (a file's path, say).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub game_id: String,
    /// `backup`, `restore` or `upload`.
    pub op: &'static str,
    pub stage: Stage,
    /// Bytes done and bytes in all; `total` 0 means the size is not known.
    pub done: u64,
    pub total: u64,
}

/// What the shell around the app state (the updater) is told about.
pub trait AppHooks: Send + Sync {
    /// The state the interface sees has changed (a game started, a backup finished...).
    fn state_changed(&self);
    /// The window was closed earlier and the last pending work has just finished, so
    /// the app is about to exit. `true` if the hook has taken over (it is installing an
    /// update, which ends the process); `false` to exit as usual.
    fn exiting_when_idle(&self) -> bool;
}

/// Said when a game set up from its backups alone (no executable yet) is played.
pub const EXE_NOT_SET: &str = "This game's executable is not set yet. Choose it with Edit, then play.";

/// How often, at most, progress is sent to the interface for one operation.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Above this much waiting on this PC with nowhere to send it, the user is warned.
const QUEUE_WARNING_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How often a running game's session record is refreshed on disk.
const SESSION_HEARTBEAT: Duration = Duration::from_secs(30);

pub struct AppCtx {
    data_dir: PathBuf,
    known: KnownDirs,
    library: Mutex<LibraryStore>,
    settings: Mutex<SettingsStore>,
    activity: Mutex<Activity>,
    /// Signalled whenever a game stops being busy, uploading or running.
    activity_changed: Condvar,
    sessions: SessionLog,
    /// Every finished play session, per game. Read only when a history is asked for.
    history: SessionHistory,
    /// The queue feeding the one thread that refreshes achievement summaries.
    achievement_queue: Mutex<Option<mpsc::Sender<String>>>,
    achievement_pending: AtomicUsize,
    /// Pop-ups waiting for the window shown over the game (`app_achievements.rs`).
    popups: Mutex<std::collections::VecDeque<achievements::Popup>>,
    popup_seq: std::sync::atomic::AtomicU64,
    /// The newest pop-up handed to the window so far (changed only with `popups` held).
    popups_handed: AtomicU64,
    notices: Mutex<Vec<Notice>>,
    /// Set when the window was closed while work was pending: exit once it is done.
    close_requested: AtomicBool,
    /// Held while the close flag and whether the tray icon is wanted change together (see
    /// `app_launch.rs`). Never held across a call into the window or the tray: those may
    /// wait for the main thread, which takes this lock itself.
    presence: Mutex<()>,
    /// Whether the notification-area icon should show (changed only with `presence` held;
    /// the shell brings the icon in line, see `tray::sync`).
    tray_wanted: AtomicBool,
    /// Set once Fireplace has decided to exit: no more plays are taken on from shortcuts.
    exiting: AtomicBool,
    http: Arc<dyn HttpClient>,
    steam: SteamClient,
    /// Held by the artwork worker while it looks one game up.
    artwork_jobs: Mutex<()>,
    /// Held while a game's artwork files and its library entry are changed together.
    artwork_files: Mutex<()>,
    /// The queue feeding the single artwork worker thread (started on first use).
    artwork_queue: Mutex<Option<mpsc::Sender<String>>>,
    /// Lookups queued or in progress.
    artwork_pending: AtomicUsize,
    /// Steam could not be reached or was limiting requests: try the rest again later.
    artwork_retry: AtomicBool,
    /// Bumped whenever the user sets or clears a game's artwork by hand.
    artwork_epoch: Mutex<HashMap<String, u64>>,
    secrets: Arc<dyn SecretStore>,
    /// `(client secret stored, sign-in stored)`, remembered so that reporting state
    /// does not query Windows Credential Manager every time.
    secret_flags: Mutex<Option<(bool, bool)>>,
    drive: Mutex<Option<DriveHandle>>,
    drive_problem: Mutex<Option<String>>,
    connecting: AtomicBool,
    connect_cancel: Arc<AtomicBool>,
    flushing: AtomicBool,
    queue: PendingQueue,
    /// File hashes and manifests kept to move fewer bytes (`<data>\cache`).
    caches: Caches,
    /// What the destination listed lately, per game, for showing backups again.
    views: ViewCache,
    /// `(count, bytes)` of queued backups per game key, remembered between changes.
    queue_stats: Mutex<Option<BTreeMap<String, (usize, u64)>>>,
    queue_warning_bytes: AtomicU64,
    app: OnceLock<AppHandle>,
    hooks: OnceLock<Arc<dyn AppHooks>>,
    /// What the interface was last told; state events are the difference from it.
    emitter: Mutex<deltas::Baseline>,
    #[cfg(test)]
    emitted: Mutex<Vec<deltas::EmitRecord>>,
    #[cfg(test)]
    progress_seen: Mutex<Vec<ProgressEvent>>,
    /// How often the app decided "nothing is pending any more, exit now".
    #[cfg(test)]
    would_exit: AtomicUsize,
    #[cfg(test)]
    unlocked_seen: Mutex<Vec<achievements::UnlockedEvent>>,
    /// Every event sent to the interface: name -> (how many, serialized bytes). For the
    /// "bytes moved" measurements; see [`AppCtx::record_event`].
    #[cfg(test)]
    ipc_events: Mutex<BTreeMap<String, (u64, u64)>>,
    /// This PC, as written into every new backup (`<data>\machine.json`).
    machine: fireplace_core::model::MachineTag,
    /// How often backups during long sessions are looked at (shortened by tests).
    session_timing: Mutex<saves::SessionTiming>,
    /// Notices that are said once per run (`kind:game key`), however often their cause recurs.
    told_once: Mutex<HashSet<String>>,
    spots: spotted::Spots,
    watch: watch::LibraryWatch,
    /// Tests: run right before a restore or delete claims the game.
    #[cfg(test)]
    before_claim: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// Marks a game busy for the duration of a backup's zip phase, a restore or a delete.
struct Busy<'a> {
    ctx: &'a AppCtx,
    id: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.ctx.activity.lock().unwrap().busy.remove(&self.id);
        self.ctx.activity_changed.notify_all();
        self.ctx.emit();
        self.ctx.exit_if_closing();
    }
}

/// Counts as pending work for as long as it lives, whatever else is or is not held.
/// A backup holds one from start to finish, so there is no instant between its
/// zipping and its uploading at which the app looks idle and may exit.
struct Working<'a>(&'a AppCtx);

impl<'a> Working<'a> {
    fn new(ctx: &'a AppCtx) -> Self {
        ctx.activity.lock().unwrap().settling += 1;
        Working(ctx)
    }
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.activity.lock().unwrap().settling -= 1;
        self.0.activity_changed.notify_all();
        self.0.exit_if_closing();
    }
}

struct Uploading<'a> {
    ctx: &'a AppCtx,
    id: String,
}

impl Drop for Uploading<'_> {
    fn drop(&mut self) {
        self.ctx.activity.lock().unwrap().uploading.remove(&self.id);
        self.ctx.activity_changed.notify_all();
        self.ctx.emit();
        self.ctx.exit_if_closing();
    }
}

/// Watches what happens to the calls a backup operation makes to the destination, so
/// the "reconnect needed" state reflects real evidence: it is set when Google rejects
/// the sign-in, and cleared only when a call to the destination actually succeeded.
/// An operation that never reached Drive (or only queued locally) proves nothing.
struct Observed<'a> {
    inner: &'a dyn BackupProvider,
    auth_error: Mutex<Option<String>>,
    succeeded: AtomicBool,
}

impl<'a> Observed<'a> {
    fn new(inner: &'a dyn BackupProvider) -> Self {
        Observed { inner, auth_error: Mutex::new(None), succeeded: AtomicBool::new(false) }
    }

    fn see<T>(&self, result: Result<T>) -> Result<T> {
        match &result {
            Ok(_) => self.succeeded.store(true, Ordering::SeqCst),
            Err(Error::Auth(message)) => *self.auth_error.lock().unwrap() = Some(message.clone()),
            Err(_) => {}
        }
        result
    }
}

/// Each method passes the call through to the destination and notes what came back.
macro_rules! observed {
    ($(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(fn $name(&self $(, $arg: $ty)*) -> $ret {
            self.see(self.inner.$name($($arg),*))
        })*
    };
}

impl BackupProvider for Observed<'_> {
    fn label(&self) -> &'static str {
        self.inner.label()
    }
    observed! {
        fn list(&self, game_key: &str) -> Result<Vec<StoredBackup>>;
        fn list_for_cleanup(&self, game_key: &str) -> Result<(Vec<StoredBackup>, std::collections::BTreeSet<String>)>;
        fn upload(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta) -> Result<StoredBackup>;
        fn download(&self, game_key: &str, id: &str, dest: &Path) -> Result<()>;
        fn remove(&self, game_key: &str, id: &str) -> Result<()>;
        fn upload_reporting(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta, progress: &dyn Fn(u64, u64)) -> Result<StoredBackup>;
        fn download_reporting(&self, game_key: &str, id: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<()>;
        fn list_blobs(&self, game_key: &str) -> Result<Vec<StoredBlob>>;
        fn upload_blob(&self, game_key: &str, hash: &str, path: &Path) -> Result<StoredBlob>;
        fn upload_blobs(&self, game_key: &str, blobs: &[(String, PathBuf)], progress: &dyn Fn(u64, u64)) -> Result<Vec<StoredBlob>>;
        fn download_blob(&self, game_key: &str, blob: &StoredBlob, dest: &Path) -> Result<()>;
        fn remove_blob(&self, game_key: &str, blob: &StoredBlob) -> Result<()>;
        fn set_note(&self, game_key: &str, id: &str, note: &fireplace_core::provider::BackupNote) -> Result<()>;
        fn list_game_keys(&self) -> Result<Vec<String>>;
    }
}

fn clean_scratch(dir: &Path) {
    // Leftovers from a crash mid-backup. Only this app's own scratch files are touched.
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("build-") || name.starts_with("restore-")) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            // Scratch folders of incremental backups being built or restored.
            let _ = fs::remove_dir_all(entry.path());
        } else if name.ends_with(".zip") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn status(state: BackupState, message: impl Into<String>, queue_reason: Option<QueueReason>) -> BackupStatus {
    BackupStatus { at: iso(Utc::now()), state, message: message.into(), queue_reason }
}

/// Lets through the first report of each stage, the last, and otherwise one per interval.
struct Throttle {
    last: Mutex<(Option<Instant>, Option<Stage>)>,
}

impl Throttle {
    fn new() -> Self {
        Throttle { last: Mutex::new((None, None)) }
    }

    fn pass(&self, stage: Stage, done: u64, total: u64) -> bool {
        let mut last = self.last.lock().unwrap();
        let due = last.0.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
        let finished = total > 0 && done >= total;
        if due || finished || last.1 != Some(stage) {
            *last = (Some(Instant::now()), Some(stage));
            true
        } else {
            false
        }
    }
}

impl AppCtx {
    pub fn new(data_dir: PathBuf, known: KnownDirs, http: Arc<dyn HttpClient>, secrets: Arc<dyn SecretStore>) -> Self {
        let _ = fs::create_dir_all(&data_dir);
        clean_scratch(&data_dir.join("work"));
        let data_dir_for_machine = data_dir.clone();
        AppCtx {
            library: Mutex::new(LibraryStore::load(data_dir.join("library.json"), known.clone())),
            settings: Mutex::new(SettingsStore::load(data_dir.join("settings.json"))),
            queue: PendingQueue::new(data_dir.join("pending-uploads")),
            caches: Caches::new(&data_dir.join("cache")),
            views: ViewCache::new(),
            sessions: SessionLog::new(data_dir.join("sessions.json")),
            history: SessionHistory::new(data_dir.join("session-history.json")),
            achievement_queue: Mutex::new(None),
            achievement_pending: AtomicUsize::new(0),
            popups: Mutex::new(std::collections::VecDeque::new()),
            popup_seq: std::sync::atomic::AtomicU64::new(0),
            popups_handed: AtomicU64::new(0),
            data_dir,
            known,
            activity: Mutex::new(Activity::default()),
            activity_changed: Condvar::new(),
            notices: Mutex::new(Vec::new()),
            close_requested: AtomicBool::new(false),
            presence: Mutex::new(()),
            tray_wanted: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            steam: SteamClient::new(http.clone()),
            artwork_jobs: Mutex::new(()),
            artwork_files: Mutex::new(()),
            artwork_queue: Mutex::new(None),
            artwork_pending: AtomicUsize::new(0),
            artwork_retry: AtomicBool::new(false),
            artwork_epoch: Mutex::new(HashMap::new()),
            http,
            secrets,
            secret_flags: Mutex::new(None),
            drive: Mutex::new(None),
            drive_problem: Mutex::new(None),
            connecting: AtomicBool::new(false),
            connect_cancel: Arc::new(AtomicBool::new(false)),
            flushing: AtomicBool::new(false),
            queue_stats: Mutex::new(None),
            queue_warning_bytes: AtomicU64::new(QUEUE_WARNING_BYTES),
            app: OnceLock::new(),
            hooks: OnceLock::new(),
            emitter: Mutex::new(deltas::Baseline::default()),
            #[cfg(test)]
            emitted: Mutex::new(Vec::new()),
            #[cfg(test)]
            progress_seen: Mutex::new(Vec::new()),
            #[cfg(test)]
            would_exit: AtomicUsize::new(0),
            #[cfg(test)]
            unlocked_seen: Mutex::new(Vec::new()),
            #[cfg(test)]
            ipc_events: Mutex::new(BTreeMap::new()),
            machine: saves::load_machine(&data_dir_for_machine),
            session_timing: Mutex::new(saves::SessionTiming::default()),
            told_once: Mutex::new(HashSet::new()),
            spots: spotted::Spots::load(&data_dir_for_machine),
            watch: watch::LibraryWatch::load(&data_dir_for_machine),
            #[cfg(test)]
            before_claim: Mutex::new(None),
        }
    }

    pub fn attach(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    pub fn emit(&self) {
        #[cfg(test)]
        self.check_emit_cannot_deadlock();
        self.emit_deltas();
        if let Some(hooks) = self.hooks.get() {
            hooks.state_changed();
        }
    }

    /// In the real app `emit` builds a snapshot, which takes every state lock in turn.
    /// A caller that still holds one of them deadlocks, and since tests have no
    /// window to emit to, they would never notice. So in tests every `emit` really
    /// builds the snapshot, on another thread, and the test process is stopped with a
    /// message if that does not come back: it means a lock was held across the call.
    #[cfg(test)]
    fn check_emit_cannot_deadlock(&self) {
        std::thread::scope(|scope| {
            let (done, finished) = mpsc::channel();
            scope.spawn(move || {
                let _ = self.snapshot();
                let _ = done.send(());
            });
            if finished.recv_timeout(Duration::from_secs(20)).is_err() {
                eprintln!("\nDEADLOCK: emit() was called while a state lock (library, settings, activity, notices, ...) was held by the caller.\n{}", std::backtrace::Backtrace::force_capture());
                std::process::abort();
            }
        });
    }

    fn emit_progress(&self, event: ProgressEvent) {
        if let Some(app) = self.app.get() {
            let _ = app.emit(PROGRESS_EVENT, &event);
        }
        #[cfg(test)]
        {
            self.record_event(PROGRESS_EVENT, &event);
            self.progress_seen.lock().unwrap().push(event);
        }
    }

    /// Count an event as the interface would receive it (Tauri sends the payload as
    /// JSON). Every `app.emit` site calls this in tests, so the measurements in
    /// `bytes_tests.rs` see every event, whatever its name. Images served over the
    /// `fireplace-art` protocol are counted here too, under [`MEDIA_IPC`]: they cross
    /// from the backend to the web view just the same.
    #[cfg(test)]
    pub(crate) fn record_event(&self, name: &str, payload: &impl Serialize) {
        let bytes = serde_json::to_vec(payload).map(|v| v.len() as u64).unwrap_or(0);
        let mut events = self.ipc_events.lock().unwrap();
        let entry = events.entry(name.to_string()).or_default();
        entry.0 += 1;
        entry.1 += bytes;
    }

    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().get()
    }

    pub fn snapshot_settings(&self) -> Settings {
        self.settings()
    }

    fn game(&self, id: &str) -> Result<Game> {
        self.library.lock().unwrap().get(id)
    }

    /// Whether a client secret and a sign-in are stored. Looked up once and remembered;
    /// everything in the app that changes a secret calls [`secrets_changed`](Self::secrets_changed).
    fn secret_flags(&self) -> (bool, bool) {
        let mut flags = self.secret_flags.lock().unwrap();
        *flags.get_or_insert_with(|| {
            let has = |name: &str| matches!(self.secrets.get(name), Ok(Some(v)) if !v.is_empty());
            (has(SECRET_CLIENT_SECRET), has(SECRET_REFRESH_TOKEN))
        })
    }

    fn secrets_changed(&self) {
        *self.secret_flags.lock().unwrap() = None;
    }

    pub fn drive_status(&self) -> DriveStatus {
        let settings = self.settings();
        let problem = self.drive_problem.lock().unwrap().clone();
        let has_client_id = !settings.gdrive_client_id.is_empty();
        let (has_client_secret, has_sign_in) = self.secret_flags();
        DriveStatus {
            has_client_id,
            has_client_secret,
            connected: has_client_id && has_sign_in,
            needs_reconnect: problem.is_some(),
            problem,
            account_email: settings.gdrive_account_email,
            connecting: self.connecting.load(Ordering::SeqCst),
        }
    }

    /// Backups can be sent right now: Drive is connected and its sign-in has not been
    /// rejected, or a backup folder is chosen.
    fn destination_ready(settings: &Settings, drive: &DriveStatus) -> bool {
        match settings.destination {
            Destination::Gdrive => drive.connected && !drive.needs_reconnect,
            Destination::Local => !settings.local_folder.is_empty(),
        }
    }

    /// Queued backups per game key. Folder listings only, and only after something changed.
    fn queue_stats(&self) -> BTreeMap<String, (usize, u64)> {
        self.queue_stats.lock().unwrap().get_or_insert_with(|| self.queue.stats()).clone()
    }

    fn queue_changed(&self) {
        *self.queue_stats.lock().unwrap() = None;
    }

    fn queued_count(&self) -> usize {
        self.queue_stats().values().map(|(count, _)| count).sum()
    }

    /// Reporting state touches no disk and no credential store: everything here is
    /// already in memory (the queue figures are remembered between changes).
    pub fn snapshot(&self) -> AppState {
        let settings = self.settings();
        let drive = self.drive_status();
        let destination_ready = Self::destination_ready(&settings, &drive);
        let (mut running, running_since, mut busy, mut uploading) = {
            let activity = self.activity.lock().unwrap();
            let since: BTreeMap<String, String> = activity.running.iter().map(|(id, r)| (id.clone(), iso(r.started_at))).collect();
            (
                activity.running.keys().cloned().collect::<Vec<_>>(),
                since,
                activity.busy.iter().cloned().collect::<Vec<_>>(),
                activity.uploading.iter().cloned().collect::<Vec<_>>(),
            )
        };
        running.sort();
        busy.sort();
        uploading.sort();
        let stats = self.queue_stats();
        let queue_bytes: u64 = stats.values().map(|(_, bytes)| bytes).sum();
        let mut games = self.library.lock().unwrap().list();
        for game in &mut games {
            game.pending_uploads = stats.get(&game.backup_key).map_or(0, |(count, _)| *count as u32);
        }
        let library_check = Some(self.watch.view(&games, &settings.watched_folders)).filter(|c| !c.is_empty());
        let queue_warning = (!destination_ready && queue_bytes > self.queue_warning_bytes.load(Ordering::SeqCst)).then(|| {
            format!(
                "{} of backups are waiting on this PC because {}. They are kept (up to {} per game), but nothing is protected off this PC until they can be sent.",
                human_size(queue_bytes),
                match settings.destination {
                    Destination::Gdrive if drive.needs_reconnect => "Google Drive needs reconnecting",
                    Destination::Gdrive => "Google Drive is not connected",
                    Destination::Local => "no backup folder is chosen",
                },
                settings.retention
            )
        });
        AppState {
            games,
            running,
            running_since,
            busy,
            uploading,
            settings,
            drive,
            pending_uploads: stats.values().map(|(count, _)| count).sum(),
            queue_bytes,
            queue_warning,
            notices: self.notices.lock().unwrap().clone(),
            destination_ready,
            seq: 0,
            spotted_saves: self.spots.all(),
            library_check,
        }
    }

    fn notify(&self, kind: &'static str, game_id: Option<&str>, message: String) {
        self.notify_with(kind, game_id, message, None);
    }

    /// [`notify`](Self::notify), with a technical detail shown under the message.
    fn notify_with(&self, kind: &'static str, game_id: Option<&str>, message: String, detail: Option<String>) {
        // One notice per kind and game: a repeat replaces the earlier one.
        self.notices.lock().unwrap().retain(|n| !(n.kind == kind && n.game_id.as_deref() == game_id));
        self.notices.lock().unwrap().push(Notice { id: random_hex(6), kind, game_id: game_id.map(str::to_string), message, detail });
    }

    /// [`notify`](Self::notify), but only the first time in this run for `once`.
    fn notify_once(&self, kind: &'static str, game_id: Option<&str>, once: &str, message: String) -> bool {
        if !self.told_once.lock().unwrap().insert(format!("{kind}:{once}")) {
            return false;
        }
        self.notify(kind, game_id, message);
        true
    }

    pub fn dismiss_notice(&self, id: &str) {
        self.notices.lock().unwrap().retain(|n| n.id != id);
        self.emit();
    }

    // ---- destinations ------------------------------------------------------------

    fn drive_handle(&self) -> Result<(Arc<DriveAuth>, Arc<DriveProvider>)> {
        let settings = self.settings();
        let mut slot = self.drive.lock().unwrap();
        if let Some(h) = slot.as_ref().filter(|h| h.client_id == settings.gdrive_client_id && h.root_folder == settings.gdrive_root_folder) {
            return Ok((h.auth.clone(), h.provider.clone()));
        }
        let auth = Arc::new(DriveAuth::new(self.http.clone(), self.secrets.clone(), settings.gdrive_client_id.clone()));
        let provider = Arc::new(DriveProvider::new(self.http.clone(), auth.clone(), settings.gdrive_root_folder.clone())?);
        *slot = Some(DriveHandle {
            client_id: settings.gdrive_client_id,
            root_folder: settings.gdrive_root_folder,
            auth: auth.clone(),
            provider: provider.clone(),
        });
        Ok((auth, provider))
    }

    /// Forget the Drive handle and with it every remembered folder id and access token.
    /// Those belong to one Google account; after a disconnect or a new sign-in they
    /// must not be reused.
    fn drop_drive_handle(&self) {
        *self.drive.lock().unwrap() = None;
        self.views.clear();
    }

    /// The configured destination. There is always one to hand back: when nothing is
    /// set up (or Drive is not connected) it is a destination whose every call fails
    /// with "not set up", which makes backups wait in the local queue instead of
    /// being lost, and keeps queued backups listable, restorable and deletable.
    fn provider(&self) -> Arc<dyn BackupProvider> {
        let settings = self.settings();
        match settings.destination {
            Destination::Local if settings.local_folder.is_empty() => {
                Arc::new(Unconfigured::new("the backup folder", "No backup folder is set. Choose one in Settings."))
            }
            Destination::Local => match LocalFolderProvider::new(&settings.local_folder) {
                Ok(provider) => Arc::new(provider),
                Err(e) => Arc::new(Unconfigured::new("the backup folder", e.to_string())),
            },
            // Not connected yet is handled by the Drive provider itself: it answers
            // `NotConnected` without making a request.
            Destination::Gdrive => match self.drive_handle() {
                Ok((_, provider)) => provider,
                Err(e) => Arc::new(Unconfigured::new("Google Drive", e.to_string())),
            },
        }
    }

    /// Which destination is set: its kind and place (the folder; the Google account, the
    /// OAuth client and the Drive folder). Recorded with queued backups, so that one is
    /// never judged by what a different destination holds. `None` when nothing is set up,
    /// or it is not known.
    ///
    /// Folder paths are compared without case (Windows paths are), Drive folder names
    /// with it (Drive's are not). The client id is part of it: with the `drive.file`
    /// scope each OAuth client sees only the files it made, so another client id is
    /// another destination. Queued backups recorded in an earlier form of this (without
    /// the client id) never match, so they are held, never judged lost.
    pub(crate) fn destination_identity(settings: &Settings) -> Option<String> {
        match settings.destination {
            Destination::Local if !settings.local_folder.trim().is_empty() => {
                Some(format!("folder:{}", settings.local_folder.trim().trim_end_matches(['\\', '/']).to_lowercase()))
            }
            Destination::Gdrive if !settings.gdrive_account_email.trim().is_empty() => Some(format!(
                "drive2:{}:{}:{}",
                settings.gdrive_client_id.trim(),
                settings.gdrive_account_email.trim().to_lowercase(),
                settings.gdrive_root_folder.trim()
            )),
            _ => None,
        }
    }

    /// Run a backup operation against the configured destination. `reporting` names the
    /// game and operation (`backup`, `restore`) whose progress the interface should see.
    fn with_ctx<T>(&self, reporting: Option<(&str, &'static str)>, f: impl FnOnce(&BackupContext) -> T) -> T {
        let destination = Self::destination_identity(&self.settings());
        let provider = self.provider();
        let observed = Observed::new(provider.as_ref());
        let work = self.data_dir.join("work");
        let throttle = Throttle::new();
        let report = |p: backup::Progress| {
            if let Some((game_id, op)) = reporting {
                if throttle.pass(p.stage, p.done, p.total) {
                    self.emit_progress(ProgressEvent { game_id: game_id.to_string(), op, stage: p.stage, done: p.done, total: p.total });
                }
            }
        };
        let ctx = BackupContext {
            provider: &observed,
            queue: Some(&self.queue),
            known: &self.known,
            work_dir: &work,
            retention: self.settings().retention as usize,
            progress: Some(&report),
            caches: Some(&self.caches),
            views: Some(&self.views),
            machine: Some(&self.machine),
            destination: destination.as_deref(),
        };
        let result = f(&ctx);
        self.queue_changed();
        self.note_cleanup_blocks(provider.label());
        self.note_drive(&observed);
        result
    }

    /// A clean-up of stored files refused to go on because a backup file there could not
    /// be read: say which file, once (until a clean-up of that game goes through again).
    fn note_cleanup_blocks(&self, label: &str) {
        let blocks = self.caches.cleanup.take_new_blocks();
        if blocks.is_empty() {
            return;
        }
        let games = self.library.lock().unwrap().list();
        for (key, file) in blocks {
            crate::logging::warn(format!("Clean-up of stored files stopped: the backup file \"{file}\" could not be read."));
            let game = games.iter().find(|g| g.backup_key == key);
            self.notify_with(
                "cleanupBlocked",
                game.map(|g| g.id.as_str()),
                format!(
                    "A backup file of {} in {label} cannot be read; it is probably damaged. Until it is removed, Fireplace leaves this game's old stored files in place instead of cleaning them up (nothing is deleted). Remove that file and the clean-up finishes by itself.",
                    game.map(|g| g.name.as_str()).unwrap_or(key.as_str())
                ),
                Some(format!("The file: {file}")),
            );
        }
        self.emit();
    }

    /// Update the "reconnect needed" state from what the destination calls showed,
    /// and tell the interface whenever it changes.
    fn note_drive(&self, observed: &Observed) {
        if self.settings().destination != Destination::Gdrive {
            return;
        }
        let next = match observed.auth_error.lock().unwrap().take() {
            Some(message) => Some(message),
            None if observed.succeeded.load(Ordering::SeqCst) => None,
            // Nothing reached Drive, so nothing was learned about the sign-in.
            None => return,
        };
        let changed = {
            let mut problem = self.drive_problem.lock().unwrap();
            let changed = *problem != next;
            *problem = next;
            changed
        };
        if changed {
            self.emit();
        }
    }

    fn set_drive_problem(&self, next: Option<String>) {
        *self.drive_problem.lock().unwrap() = next;
    }

    const BUSY_MESSAGE: &'static str = "A backup or restore is already running for this game.";

    fn busy_guard(&self, id: &str) -> Busy<'_> {
        Busy { ctx: self, id: id.to_string() }
    }

    /// Mark the game busy, or fail if it already is.
    fn begin(&self, id: &str) -> Result<Busy<'_>> {
        if !self.activity.lock().unwrap().busy.insert(id.to_string()) {
            return Err(Error::validation(Self::BUSY_MESSAGE));
        }
        self.emit();
        Ok(self.busy_guard(id))
    }

    /// Why the game cannot be claimed right now by something that needs it closed and idle.
    fn refusal(activity: &Activity, id: &str, running_message: &str) -> Option<Error> {
        if activity.running.contains_key(id) {
            Some(Error::validation(running_message))
        } else if activity.busy.contains(id) {
            Some(Error::validation(Self::BUSY_MESSAGE))
        } else {
            None
        }
    }

    /// Mark the game busy only if it is neither busy nor running, in one step.
    fn begin_while_closed(&self, id: &str, running_message: &str) -> Result<Busy<'_>> {
        {
            let mut activity = self.activity.lock().unwrap();
            if let Some(refused) = Self::refusal(&activity, id, running_message) {
                return Err(refused);
            }
            activity.busy.insert(id.to_string());
        }
        self.emit();
        Ok(self.busy_guard(id))
    }

    /// Mark the game busy, waiting for whatever currently holds it to finish.
    fn begin_when_free(&self, id: &str) -> Busy<'_> {
        {
            let mut activity = self.activity.lock().unwrap();
            while activity.busy.contains(id) {
                activity = self.activity_changed.wait(activity).unwrap();
            }
            activity.busy.insert(id.to_string());
        }
        self.emit();
        self.busy_guard(id)
    }

    /// Claim the game's upload slot, waiting for an upload already in flight to finish.
    fn begin_upload(&self, id: &str) -> Uploading<'_> {
        {
            let mut activity = self.activity.lock().unwrap();
            while activity.uploading.contains(id) {
                activity = self.activity_changed.wait(activity).unwrap();
            }
            activity.uploading.insert(id.to_string());
        }
        self.emit();
        Uploading { ctx: self, id: id.to_string() }
    }

    /// Claim the game's upload slot for the background flush: only if the game is
    /// neither busy nor already uploading. Never waits.
    fn try_begin_upload(&self, id: &str) -> Option<Uploading<'_>> {
        {
            let mut activity = self.activity.lock().unwrap();
            if activity.busy.contains(id) || !activity.uploading.insert(id.to_string()) {
                return None;
            }
        }
        self.emit();
        Some(Uploading { ctx: self, id: id.to_string() })
    }

    // ---- library -----------------------------------------------------------------

    /// A save folder that contains the backup folder would back the backups up into
    /// themselves, and a restore (which replaces the save folder) would delete them.
    fn check_backup_folder_outside(save_folders: &[String], backup_folder: &str, game_name: &str) -> Result<()> {
        if backup_folder.is_empty() {
            return Ok(());
        }
        match save_folders.iter().find(|f| paths::is_inside(f, backup_folder)) {
            Some(folder) => Err(Error::validation(format!(
                "The backup folder \"{backup_folder}\" is inside the save folder \"{folder}\"{}. Backups must be kept outside the folders they protect, or a restore would delete them.",
                if game_name.is_empty() { String::new() } else { format!(" of {game_name}") }
            ))),
            None => Ok(()),
        }
    }

    pub fn add_game(self: &Arc<Self>, input: &GameInput) -> Result<Game> {
        if let Some(folders) = &input.save_folders {
            Self::check_backup_folder_outside(folders, &self.settings().local_folder, "")?;
        }
        let game = self.library.lock().unwrap().add(input, Utc::now())?;
        // Before the artwork lookup: a Steam app id in the game's files makes it exact.
        let game = self.note_steam_app(game);
        self.emit();
        // Artwork is looked up afterwards, on its own; the add is already done.
        self.auto_match(vec![game.id.clone()]);
        Ok(game)
    }

    pub fn update_game(&self, id: &str, patch: &GamePatch) -> Result<Game> {
        let before = self.game(id)?;
        if let Some(folders) = &patch.save_folders {
            Self::check_backup_folder_outside(folders, &self.settings().local_folder, "")?;
        }
        // Where the saves are and where their backups go cannot change under a backup,
        // restore or upload of the game, while it runs, or while a restore of it is
        // unsettled (its leftovers sit beside the folders it was restoring).
        let moves_saves = patch.save_folders.as_ref().is_some_and(|f| *f != before.save_folders)
            || patch.backup_key.as_ref().is_some_and(|k| *k != before.backup_key);
        let activity = moves_saves.then(|| self.activity.lock().unwrap());
        if let Some(activity) = &activity {
            if activity.running.contains_key(id) {
                return Err(Error::validation("Close the game before changing its save folders."));
            }
            if activity.busy.contains(id) || activity.uploading.contains(id) {
                return Err(Error::validation("A backup, restore or upload is running for this game. Wait for it to finish before changing its save folders."));
            }
            if before.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))) {
                return Err(Error::validation(backup::UNFINISHED_RESTORE));
            }
        }
        // Held (when the saves move) until the change is stored, so nothing can start in between.
        let game = self.library.lock().unwrap().update(id, patch)?;
        drop(activity);
        if !game.save_folders.is_empty() {
            self.forget_spotted(id);
        }
        let game = if !paths::same_path(&before.exe_path, &game.exe_path) {
            let _ = fs::remove_file(self.icon_path(id));
            self.note_steam_app(game)
        } else {
            game
        };
        self.emit();
        Ok(game)
    }

    pub fn remove_game(&self, id: &str) -> Result<()> {
        let game = {
            // Held across the removal, so a launch or backup cannot start in between.
            let activity = self.activity.lock().unwrap();
            if activity.running.contains_key(id) {
                return Err(Error::validation("Close the game before removing it."));
            }
            if activity.busy.contains(id) {
                return Err(Error::validation("A backup or restore is running for this game. Wait for it to finish before removing it."));
            }
            self.library.lock().unwrap().remove(id)?
        };
        if !game.cover_file.is_empty() {
            let _ = fs::remove_file(self.data_dir.join("covers").join(&game.cover_file));
        }
        let _ = fs::remove_file(self.icon_path(id));
        let _ = fs::remove_file(self.data_dir.join("shortcut-icons").join(format!("{id}.ico")));
        {
            let _one_writer = self.artwork_files.lock().unwrap();
            self.remove_art_files(id);
        }
        self.history.remove(id);
        self.forget_spotted(id);
        self.emit();
        Ok(())
    }

    pub fn scan_folder(&self, folder: &str) -> Result<Vec<ScanCandidate>> {
        if let Some(reason) = paths::unsupported_path_reason(folder) {
            return Err(Error::validation(reason));
        }
        if !paths::is_drive_path(folder) || paths::has_dot_segments(folder) {
            return Err(Error::validation("Pick a folder to scan."));
        }
        let found = scan::scan_folder(Path::new(folder))?;
        let library = self.library.lock().unwrap();
        Ok(found
            .into_iter()
            .map(|c| ScanCandidate {
                already_in_library: library.has_exe(&c.exe_path) || c.alternatives.iter().any(|a| library.has_exe(a)),
                name: c.name,
                exe_path: c.exe_path,
                folder: c.folder,
                alternatives: c.alternatives,
                steam_app: c.steam_app,
                folder_name: c.folder_name,
            })
            .collect())
    }

    pub fn suggest_save_folders(&self, id: &str) -> Result<Vec<SaveSuggestion>> {
        let game = self.game(id)?;
        let roots = default_search_roots(&self.known);
        Ok(suggest_save_folders(&SuggestInput {
            name: &game.name,
            exe_path: &game.exe_path,
            roots: &roots,
            existing: &game.save_folders,
            known: &self.known,
            limit: 8,
            app_id: game.steam_app.as_ref().map(|a| a.app_id).or(game.artwork.as_ref().map(|a| a.app_id)),
        }))
    }

    // ---- cover art ---------------------------------------------------------------

    fn icon_path(&self, id: &str) -> PathBuf {
        self.data_dir.join("icons").join(format!("{id}.png"))
    }

    pub fn set_cover_from(&self, id: &str, source: &Path) -> Result<Game> {
        let before = self.game(id)?;
        // A fresh name per import so the UI never shows a stale cached image.
        let file = format!("{id}-{}.jpg", random_hex(4));
        let dest = self.data_dir.join("covers").join(&file);
        art::import_cover(source, &dest).map_err(Error::Validation)?;
        let tint = fs::read(&dest).ok().and_then(|bytes| art::tint_of(&bytes));
        let game = {
            let mut library = self.library.lock().unwrap();
            library.set_cover(id, &file)?;
            library.set_cover_tint(id, &file, tint)?
        };
        if !before.cover_file.is_empty() {
            let _ = fs::remove_file(self.data_dir.join("covers").join(&before.cover_file));
        }
        self.emit();
        Ok(game)
    }

    pub fn clear_cover(&self, id: &str) -> Result<Game> {
        let before = self.game(id)?;
        let game = self.library.lock().unwrap().set_cover(id, "")?;
        if !before.cover_file.is_empty() {
            let _ = fs::remove_file(self.data_dir.join("covers").join(&before.cover_file));
        }
        self.emit();
        Ok(game)
    }

    // ---- launching ---------------------------------------------------------------

    fn game_dir(game: &Game) -> String {
        paths::parent_dir(&game.exe_path).unwrap_or_default()
    }

    /// The executable as it really is on disk, checked again right before it is run.
    /// The check made when the game was added only read the path as text; a junction,
    /// or a library file edited by hand, could still lead into the Windows folder.
    fn launch_target(&self, exe_path: &str) -> Result<()> {
        let Ok(real) = fs::canonicalize(exe_path) else {
            return Ok(()); // missing: `launch` reports that in its own words
        };
        let real = paths::strip_verbatim(&real.to_string_lossy());
        if !real.to_lowercase().ends_with(".exe") {
            return Err(Error::validation("This game's executable does not lead to a .exe file, so it was not started."));
        }
        fireplace_core::library::check_exe_allowed(&real, &self.known)
            .map_err(|_| Error::validation("This game's executable leads into the Windows folder, so it was not started. Edit the game and choose its real executable."))
    }

    /// Start a game with its own settings (the tests' shorthand).
    #[cfg(test)]
    pub fn launch_game(self: &Arc<Self>, id: &str) -> Result<()> {
        self.launch_game_with(id, None)
    }

    /// Start a game with its own settings, or with one of its launch profiles (by id).
    pub fn launch_game_with(self: &Arc<Self>, id: &str, profile: Option<&str>) -> Result<()> {
        let game = self.game(id)?;
        if game.exe_path.is_empty() && profile.is_none_or(str::is_empty) {
            return Err(Error::validation(EXE_NOT_SET));
        }
        let spec = fireplace_core::launching::launch_spec(&game, profile)?;
        self.launch_target(&spec.exe_path)?;
        if game.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))) {
            // A restore of this game was cut short. Put the save folder right first
            // (holding the game while that is done); if that is not possible now, the
            // game is not started on a half-swapped save folder.
            let _busy = self.begin_while_closed(id, "This game is already running.")?;
            self.settle_restores(&game, false)?;
        }
        // An updated executable: the saves are backed up before the new version touches them.
        self.back_up_before_update(&game, &spec.exe_path)?;
        let started_at = Utc::now();
        {
            // Checked and claimed in one step: no second launch, and no launch while a
            // restore is swapping the save files underneath the game. An upload in
            // flight is no obstacle: it reads a finished zip, not the save folder.
            let mut activity = self.activity.lock().unwrap();
            if activity.busy.contains(id) {
                return Err(Error::validation("A backup or restore is running for this game. Wait for it to finish, then play."));
            }
            if activity.running.contains_key(id) {
                return Err(Error::validation("This game is already running."));
            }
            activity.running.insert(id.to_string(), RunningGame { started_at, stopper: None });
        }
        self.watch_for_saves(&game);
        let started = self.run_pre_launch(&game).and_then(|()| launch::launch(&spec.exe_path, &spec.args, &spec.cwd).map_err(Error::Other));
        let process = match started {
            Ok(process) => process,
            Err(e) => {
                self.stop_watching_for_saves(id);
                self.activity.lock().unwrap().running.remove(id);
                self.activity_changed.notify_all();
                return Err(e);
            }
        };
        // On disk before anything else, so the session survives whatever happens to this app.
        self.sessions.begin(Session {
            game_id: id.to_string(),
            processes: session_processes(process.processes()),
            started_at: iso(started_at),
            last_seen: iso(started_at),
        });
        let _ = self.library.lock().unwrap().set_last_played(id, started_at);
        // Started after all: a shortcut start held back for a newer save is settled.
        self.notices.lock().unwrap().retain(|n| !(n.kind == launching::NEWER_SAVE_HELD && n.game_id.as_deref() == Some(id)));
        self.follow(id, process, started_at);
        Ok(())
    }

    /// Wait for a running game on its own thread, then finish its session.
    fn follow(self: &Arc<Self>, id: &str, process: launch::Running, started_at: DateTime<Utc>) {
        let stopper = process.stopper().map(Arc::new);
        self.activity.lock().unwrap().running.insert(id.to_string(), RunningGame { started_at, stopper });
        self.emit();
        // Achievements earned while it runs are reported by a watcher of its own, which
        // shares nothing with this thread but a stop flag.
        let exited = Arc::new(AtomicBool::new(false));
        self.watch_unlocks(id, exited.clone());
        self.watch_session(id, exited.clone());
        let ctx = Arc::clone(self);
        let id = id.to_string();
        std::thread::spawn(move || {
            // Each heartbeat records the game's current processes, so that a restarted
            // Fireplace can find the game even if the process first started was only
            // a launcher stub that has long since exited.
            process.wait_ticking(SESSION_HEARTBEAT, |processes| ctx.sessions.touch(&id, &iso(Utc::now()), session_processes(processes)));
            exited.store(true, Ordering::SeqCst);
            let seconds = (Utc::now() - started_at).num_seconds().max(0) as u64;
            ctx.finish_session(&id, started_at, seconds);
        });
    }

    /// What happens when a play session ends: playtime is recorded and, if the game
    /// has save folders and the setting is on, its saves are backed up.
    fn finish_session(self: &Arc<Self>, id: &str, started_at: DateTime<Utc>, seconds: u64) {
        // The game may have been removed from the library meanwhile; that is fine.
        let recorded = self.library.lock().unwrap().record_session(id, started_at, seconds).is_ok();
        if recorded {
            // The total above is the game's playtime; this is the session itself, for the history.
            self.history.record(id, &iso(started_at), seconds);
        }
        let has_saves = self.game(id).map(|g| !g.save_folders.is_empty()).unwrap_or(false);
        let backing_up = has_saves && self.settings().auto_backup_on_exit;
        let claim = {
            // One step under one lock: "running" becomes "busy" (and "settling"), so
            // there is no instant at which the game is neither. Play stays refused
            // until the exit backup has finished zipping the saves.
            let mut activity = self.activity.lock().unwrap();
            activity.running.remove(id);
            activity.settling += 1;
            // If something else already holds the game, the backup waits its turn below.
            (backing_up && activity.busy.insert(id.to_string())).then(|| self.busy_guard(id))
        };
        self.sessions.end(id);
        self.activity_changed.notify_all();
        self.emit();
        if backing_up {
            // The outcome, including any failure, is recorded on the game and shown in the UI.
            let _ = self.backup_claimed(id, BackupKind::Auto, claim);
        }
        if !has_saves {
            self.spot_saves(id, started_at);
        }
        self.activity.lock().unwrap().settling -= 1;
        self.activity_changed.notify_all();
        self.emit();
        self.exit_if_closing();
    }

    /// End a running game (and whatever it started). Its session then finishes the
    /// usual way: playtime recorded, saves backed up.
    pub fn stop_game(&self, id: &str) -> Result<()> {
        self.game(id)?;
        let stopper = match self.activity.lock().unwrap().running.get(id) {
            Some(running) => running.stopper.clone(),
            None => return Err(Error::validation("This game is not running.")),
        };
        match stopper {
            Some(stopper) => stopper.stop().map_err(Error::Other),
            None => Err(Error::validation("Windows did not give Fireplace the means to end this game. Close it from the game itself or from Task Manager.")),
        }
    }

    /// A game's play sessions, newest first (the most recent ones; see `history`).
    pub fn list_sessions(&self, id: &str) -> Result<Vec<PlaySession>> {
        self.game(id)?;
        Ok(self.history.list(id))
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> Result<Game> {
        let game = self.library.lock().unwrap().set_favorite(id, favorite)?;
        self.emit();
        Ok(game)
    }

    pub fn open_game_folder(&self, id: &str) -> Result<()> {
        open_folder(&Self::game_dir(&self.game(id)?))
    }

    pub fn open_save_folder(&self, id: &str, index: usize) -> Result<()> {
        let game = self.game(id)?;
        let folder = game.save_folders.get(index).ok_or_else(|| Error::validation("Save folder not found."))?;
        open_folder(folder)
    }

    // ---- start-up: settle what an earlier run left unfinished ---------------------

    /// Run once at start, before anything else is done with the library.
    pub fn startup(self: &Arc<Self>) {
        self.recover_restores();
        self.settle_sessions();
        if self.settings().auto_artwork {
            // Games Steam could not be asked about last time (offline, rate limited).
            let waiting: Vec<String> = self.unchecked_artwork_ids();
            self.auto_match(waiting);
        }
        // Achievement counts, for every game that has a Steam app id (does nothing when
        // achievements are switched off).
        self.start_achievement_worker();
        self.queue_achievement_refresh(self.games_played_within(achievements::ACHIEVEMENT_REFRESH_WINDOW));
        // Artwork stored by earlier versions: converted in the background.
        #[cfg(not(test))]
        self.spawn_media_upgrade();
        // Clean-ups left for later (blobs too new to delete then) that are due by now.
        let ctx = Arc::clone(self);
        std::thread::spawn(move || ctx.run_due_cleanups(&[]));
        self.emit();
    }

    /// Undo any restore that was cut short by a crash or power loss, and say so.
    fn recover_restores(&self) {
        // The list is taken first and the lock let go: settling a restore reports
        // state, and reporting state reads the library.
        let games = self.library.lock().unwrap().list();
        for game in games {
            let _ = self.settle_restores(&game, true);
        }
    }

    /// Settle an interrupted restore of this game, if there is one, and tell the user
    /// truthfully what was done. `Err` while one remains unsettled: the game must not
    /// be played, backed up or restored on a half-swapped save folder.
    ///
    /// Must only be called while the game is held (busy) or at startup, never while a
    /// restore of it could be running.
    fn settle_restores(&self, game: &Game, at_startup: bool) -> Result<()> {
        let list = |paths: &[PathBuf]| paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join(" and ");
        let mut unsettled = false;
        for folder in &game.save_folders {
            let folder = Path::new(folder);
            let recovery = if at_startup { archive::recover_at_startup(folder) } else { archive::recover_interrupted(folder) };
            match recovery {
                None => {}
                Some(Recovery::RolledBack { kept, .. }) => self.notify(
                    "restoreRecovered",
                    Some(&game.id),
                    format!(
                        "A restore of {} was interrupted (Fireplace or the PC stopped part-way, or a file was in use). Its saves have been put back exactly as they were before that restore. Restore the backup again if you still want it.{}",
                        game.name,
                        if kept.is_empty() { String::new() } else { format!(" Some files that could not be accounted for were kept in {}.", list(&kept)) }
                    ),
                ),
                Some(Recovery::MovedOn { leftovers, .. }) => self.notify(
                    "restoreLeftovers",
                    Some(&game.id),
                    format!(
                        "An earlier restore of {} was interrupted, and its saves have changed since. Fireplace left the saves exactly as they are now and undid nothing. The files from before that restore are kept in {}; delete that folder once you are sure you do not need them.",
                        game.name,
                        list(&leftovers)
                    ),
                ),
                Some(Recovery::Failed { originals, reason, .. }) => {
                    unsettled = true;
                    self.notify(
                        "restoreRecoveryFailed",
                        Some(&game.id),
                        format!(
                            "A restore of {} was interrupted and could not be undone yet ({reason}). Nothing has been deleted: the save files that were being replaced are in {}. Close anything using the save folder; Fireplace tries again the next time you play, back up or restore this game, or start Fireplace. Until then the game is held.",
                            game.name,
                            list(&originals)
                        ),
                    );
                }
            }
        }
        if unsettled || game.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))) {
            self.emit();
            return Err(Error::validation(backup::UNFINISHED_RESTORE));
        }
        Ok(())
    }

    /// The user's way out when an interrupted restore cannot be undone: keep the saves
    /// as they are now and set the restore's leftovers aside. Nothing is deleted.
    pub fn abandon_interrupted_restore(&self, id: &str) -> Result<Vec<String>> {
        let game = self.game(id)?;
        let _busy = self.begin_while_closed(id, "Close the game first.")?;
        let mut aside: Vec<PathBuf> = Vec::new();
        for folder in &game.save_folders {
            aside.extend(archive::abandon_interrupted(Path::new(folder)));
        }
        let folders: Vec<String> = aside.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        self.notices.lock().unwrap().retain(|n| !(n.kind == "restoreRecoveryFailed" && n.game_id.as_deref() == Some(id)));
        if !folders.is_empty() {
            self.notify(
                "restoreLeftovers",
                Some(id),
                format!(
                    "The interrupted restore of {} was set aside and its saves were left as they are now. Check them before you play: the save folder may hold a mixture of older and newer files, or be empty. The files from before that restore are kept in {} (in its \"old\" folder); copy back what you need, and delete that folder once you are sure you do not need it.",
                    game.name,
                    folders.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(" and ")
                ),
            );
        }
        Ok(folders)
    }

    /// Deal with play sessions that were still open when Fireplace last stopped.
    fn settle_sessions(self: &Arc<Self>) {
        for session in self.sessions.load() {
            let Ok(game) = self.game(&session.game_id) else {
                self.sessions.end(&session.game_id);
                continue;
            };
            let parse = |text: &str| DateTime::parse_from_rfc3339(text).ok().map(|t| t.with_timezone(&Utc));
            let Some(started_at) = parse(&session.started_at) else {
                self.sessions.end(&session.game_id);
                continue;
            };
            let recorded: Vec<launch::ProcessRef> = session.processes.iter().map(|p| launch::ProcessRef { pid: p.pid, created: p.created }).collect();
            // Any of the game's processes still running means the game is: the one
            // first started may have been a launcher stub that is long gone.
            let identity = launch::GameIdentity { exe: &game.exe_path, windows_dir: self.known.system_root.as_deref() };
            if let Some(process) = launch::reattach(&recorded, &identity) {
                // Still running: carry on as if Fireplace had never stopped.
                self.follow(&game.id, process, started_at);
                continue;
            }
            // It ended while nobody was watching. The last heartbeat is the latest
            // moment it is known to have been running.
            let last_seen = parse(&session.last_seen).unwrap_or(started_at);
            let seconds = (last_seen - started_at).num_seconds().max(0) as u64;
            // Say only what will really happen next.
            let backing_up = !game.save_folders.is_empty() && self.settings().auto_backup_on_exit;
            self.notify(
                "sessionRecovered",
                Some(&game.id),
                format!(
                    "Fireplace stopped while {} was running. {} of that session were recorded{}",
                    game.name,
                    human_duration(seconds),
                    if backing_up { ", and its saves are being backed up now." } else { ". Its saves were not backed up (backup on exit is off, or the game has no save folder)." }
                ),
            );
            let ctx = Arc::clone(self);
            // In the background: the exit backup may take a while and must not delay start-up.
            // `finish_session` counts the game as settling from the moment it starts.
            ctx.activity.lock().unwrap().running.insert(game.id.clone(), RunningGame { started_at, stopper: None });
            std::thread::spawn(move || ctx.finish_session(&session.game_id, started_at, seconds));
        }
    }

    // ---- closing ------------------------------------------------------------------

    /// What would be lost or cut short if the app exited this instant; `None` if nothing.
    pub fn pending_work(&self) -> Option<String> {
        let activity = self.activity.lock().unwrap();
        self.pending_in(&activity)
    }

    /// [`pending_work`](Self::pending_work) for a caller that already holds the activity lock.
    fn pending_in(&self, a: &Activity) -> Option<String> {
        let (running, busy, uploading, settling) = (a.running.keys().cloned().collect::<Vec<_>>(), a.busy.len(), a.uploading.len(), a.settling);
        if !running.is_empty() {
            let mut names: Vec<String> = running.iter().filter_map(|id| self.game(id).ok()).map(|g| g.name).collect();
            names.sort();
            return Some(match names.as_slice() {
                [] => "A game is still running.".to_string(),
                [one] => format!("{one} is still running."),
                many => format!("{} are still running.", many.join(", ")),
            });
        }
        if busy > 0 || uploading > 0 || settling > 0 || self.flushing.load(Ordering::SeqCst) {
            return Some("A backup is still being made or uploaded.".to_string());
        }
        None
    }

    /// A restore that was cut short and has not been settled yet: its save folder may be
    /// half-swapped, and the app must be running to put it right. `None` if there is none.
    fn unsettled_restore(&self) -> Option<String> {
        let failed: HashSet<String> = self.notices.lock().unwrap().iter().filter(|n| n.kind == "restoreRecoveryFailed").filter_map(|n| n.game_id.clone()).collect();
        let games = self.library.lock().unwrap().list();
        games
            .into_iter()
            .find(|g| failed.contains(&g.id) || g.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))))
            .map(|g| format!("A restore of {} was interrupted and has not been settled yet.", g.name))
    }

    /// Why stopping the app now (to install an update) would cut something short: a game
    /// running, a backup, restore or upload in flight, or a restore not yet settled.
    pub fn update_blocker(&self) -> Option<String> {
        self.pending_work().or_else(|| self.unsettled_restore())
    }

    /// Run `f` only if nothing would be cut short by the app stopping (see
    /// [`update_blocker`](Self::update_blocker)). The activity lock is held across `f`, so
    /// no game, backup or restore can start in between. `Err` says what is in the way.
    pub fn while_idle<T>(&self, f: impl FnOnce() -> T) -> std::result::Result<T, String> {
        let activity = self.activity.lock().unwrap();
        if let Some(why) = self.pending_in(&activity).or_else(|| self.unsettled_restore()) {
            return Err(why);
        }
        let out = f();
        drop(activity);
        Ok(out)
    }

    /// The window was closed and Fireplace is waiting, out of sight, for work to finish.
    pub fn closing(&self) -> bool {
        self.close_requested.load(Ordering::SeqCst)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Lets the shell (the updater) follow state changes and step in when the app is
    /// about to exit by itself. Set once, at start.
    pub fn set_hooks(&self, hooks: Arc<dyn AppHooks>) {
        let _ = self.hooks.set(hooks);
    }

    /// The user closed the window. `true`: nothing is pending, exit now. `false`: keep
    /// running out of sight (the caller hides the window) and exit by itself as soon
    /// as the running games have ended and their backups are done.
    pub fn request_close(&self) -> bool {
        // The flag goes up before looking. The other way round, the last piece of
        // work could finish between the look and the flag: its own "exit if closing"
        // would then see no flag, and the app would sit hidden for ever with nothing
        // left to make it exit.
        self.close_requested.store(true, Ordering::SeqCst);
        if self.begin_exit() {
            self.close_requested.store(false, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// Quit with work pending, knowingly (the tray's "Quit anyway").
    pub fn quit_anyway(&self) {
        self.exiting.store(true, Ordering::SeqCst);
    }

    /// The window was opened again: stay.
    pub fn cancel_close(&self) {
        self.close_requested.store(false, Ordering::SeqCst);
    }

    /// True when a close was asked for and the last pending work has just finished.
    #[cfg(test)]
    pub fn ready_to_exit(&self) -> bool {
        self.close_requested.load(Ordering::SeqCst) && self.pending_work().is_none()
    }

    fn exit_if_closing(&self) {
        // Decided in one step under the presence and activity locks (in that order, as
        // everywhere), so a play handed over from a shortcut is either taken on before
        // this (and keeps Fireplace running) or refused after, and a window opened again
        // in between is never closed by a look taken before it.
        let leaving = {
            let _presence = self.presence.lock().unwrap();
            self.close_requested.load(Ordering::SeqCst) && self.begin_exit()
        };
        if leaving {
            #[cfg(test)]
            self.would_exit.fetch_add(1, Ordering::SeqCst);
            // An update the user asked for "when I'm done" is installed on the way out
            // (that ends the process); otherwise just exit.
            if self.hooks.get().is_some_and(|h| h.exiting_when_idle()) {
                return;
            }
            if let Some(app) = self.app.get() {
                app.exit(0);
            }
        }
    }

    // ---- backups -----------------------------------------------------------------

    /// Back up one game.
    ///
    /// Only the short first part (zipping the save folder into the local queue) holds
    /// the game: sending the zip happens afterwards, with the game free to be played.
    /// A manual backup is refused while the game is running or busy. The automatic
    /// backup after a play session never gives up like that: it waits its turn,
    /// because those are exactly the saves that have just changed.
    pub fn backup(self: &Arc<Self>, id: &str, kind: BackupKind) -> Result<BackupOutcome> {
        self.backup_claimed(id, kind, None)
    }

    /// [`backup`](Self::backup), optionally with the game already claimed by the caller
    /// (the end of a play session claims it in the same step that ends "running").
    fn backup_claimed(self: &Arc<Self>, id: &str, kind: BackupKind, claimed: Option<Busy<'_>>) -> Result<BackupOutcome> {
        const RUNNING: &str = "Close the game before backing up its saves, so the backup is not taken half-way through a save.";
        let game = self.game(id)?;
        if kind != BackupKind::Auto && kind != BackupKind::Session {
            // Refused before anything is asked of the destination, and without touching the game's status.
            let refusal = Self::refusal(&self.activity.lock().unwrap(), id, RUNNING);
            if let Some(refused) = refusal {
                return Err(refused);
            }
        }
        // Pending from here to the end, across the hand-over from zipping to uploading.
        let _working = Working::new(self);
        let mut refused = false;
        let result = self.with_ctx(Some((id, "backup")), |ctx| -> Result<BackupOutcome> {
            let list = |game: &Game| if game.save_folders.is_empty() { Ok(Default::default()) } else { backup::remote_view(ctx.provider, &game.backup_key) };
            // What was listed, for which backup folder, and whether there was anything to
            // list (no save folders: nothing was asked, the listing is an empty stand-in).
            let listed = |game: &Game| (list(game), game.backup_key.clone(), !game.save_folders.is_empty());
            let (prepared, key) = {
                let (_busy, remote) = match kind {
                    BackupKind::Auto => {
                        // The game is held from here to the end of zipping, the
                        // destination listing included: at no point is it free to be
                        // started while its exit backup is still to be taken.
                        let busy = match claimed {
                            Some(busy) => busy,
                            None => self.begin_when_free(id),
                        };
                        // Second line of defence: never zip the saves of a running game.
                        if self.activity.lock().unwrap().running.contains_key(id) {
                            return Ok(BackupOutcome {
                                state: BackupState::Skipped,
                                message: "Not backed up just now: the game is running again. Its saves will be backed up when it closes.".into(),
                                backup: None,
                                queue_reason: None,
                                skipped_links: Vec::new(),
                            });
                        }
                        let game = self.game(id)?;
                        (busy, listed(&game))
                    }
                    // Taken while the game runs, by the session timer: never waits, and
                    // never holds up anything else (it simply tries again next time).
                    BackupKind::Session => {
                        let busy = self.begin(id).inspect_err(|_| refused = true)?;
                        let game = self.game(id)?;
                        (busy, listed(&game))
                    }
                    _ => {
                        // Asked before the game is held (the claim re-checks that it is closed).
                        let remote = listed(&game);
                        self.before_claim();
                        (self.begin_while_closed(id, RUNNING).inspect_err(|_| refused = true)?, remote)
                    }
                };
                // Read after the wait: the save folders may have been edited in the meantime.
                let game = self.game(id)?;
                // A listing of another backup folder (the game's was renamed meanwhile)
                // says nothing about this one, nor does the empty stand-in for a game that
                // had no save folders then and has some now: list it again.
                let remote = match remote {
                    (_, key, _) if key != game.backup_key => list(&game),
                    (_, _, false) if !game.save_folders.is_empty() => list(&game),
                    (remote, _, _) => remote,
                };
                self.settle_restores(&game, false)?;
                let prepared = backup::prepare_backup(ctx, &game, kind, Utc::now(), remote)?;
                self.queue_changed();
                (prepared, game.backup_key)
            };
            match prepared {
                Prepared::Skipped(outcome) => {
                    if self.caches.cleanup.due(&key, SystemTime::now()) {
                        let _uploading = self.begin_upload(id);
                        self.cleanup_if_due(ctx, &key, &[]);
                    }
                    Ok(outcome)
                }
                Prepared::Queued(queued) => {
                    let _uploading = self.begin_upload(id);
                    let (outcome, uploaded) = backup::send_queued_known(ctx, &key, queued)?;
                    // The backup just sent may not be listed yet: the clean-up counts it as
                    // stored, and is left for next time if it is somehow not among `uploaded`.
                    let sent = outcome.backup.as_ref().map(|b| b.id.as_str());
                    if outcome.state == BackupState::Ok && sent.is_some_and(|id| uploaded.iter().any(|b| b.id == id)) {
                        self.cleanup_if_due(ctx, &key, &uploaded);
                    }
                    Ok(outcome)
                }
            }
        });
        if refused {
            return result;
        }
        // A backup during play that did not happen (nothing changed, or the game was
        // writing) says nothing new about the saves: the status stays as it was. Nor does
        // one that failed: the saves are as safe as the last real backup left them, and
        // the next try (or the backup when the game closes) says how things stand. The
        // failure is logged and told quietly, once per game.
        if kind == BackupKind::Session {
            match &result {
                Ok(o) if o.state == BackupState::Skipped => return result,
                Err(e) => {
                    crate::logging::warn(format!("Backup during play of {} failed: {e}", game.name));
                    self.notify("sessionBackupFailed", Some(id), format!("A backup during play of {} did not work this time: {e} Fireplace tries again later.", game.name));
                    self.emit();
                    return result;
                }
                _ => {}
            }
        }
        let recorded = match &result {
            Ok(outcome) => status(outcome.state, outcome.message.clone(), outcome.queue_reason),
            Err(e) => status(BackupState::Error, e.to_string(), None),
        };
        let _ = self.library.lock().unwrap().set_backup_status(id, recorded);
        self.emit();
        if matches!(&result, Err(Error::MissingBlobs(_))) {
            // Kept on this PC; the next round of uploads puts it right and sends it.
            self.flush_in_background();
        } else if kind == BackupKind::Manual && self.queued_count() > 0 {
            // A manual backup is a good moment to retry whatever is waiting.
            self.flush_in_background();
        }
        result.map(|mut outcome| {
            outcome.backup = outcome.backup.map(|b| self.for_ui(b));
            outcome
        })
    }

    /// The game's backups. What the destination listed in the last few minutes is shown
    /// again without asking it (this app's own backups, restores and uploads keep that
    /// up to date); [`refresh_backups`](Self::refresh_backups) asks it afresh.
    pub fn list_backups(&self, id: &str) -> Result<BackupList> {
        self.backup_list(id, false)
    }

    pub fn refresh_backups(&self, id: &str) -> Result<BackupList> {
        self.backup_list(id, true)
    }

    fn backup_list(&self, id: &str, fresh: bool) -> Result<BackupList> {
        let game = self.game(id)?;
        let (backups, error, storage_bytes) = self.with_ctx(None, |ctx| backup::backups_overview(ctx, &game, fresh));
        // "Nothing is set up yet" is a state the interface already shows calmly, not a
        // failure to list: there is simply no destination to list.
        let error = error.filter(|e| !e.is_not_set_up()).map(|e| e.to_string());
        let backups = backups.into_iter().map(|b| self.for_ui(b)).collect();
        Ok(BackupList { backups, error, storage_bytes })
    }

    pub fn restore_backup(self: &Arc<Self>, id: &str, backup_id: &str, confirmed: bool) -> Result<RestoreOutcome> {
        self.restore_with(id, backup_id, None, confirmed)
    }

    /// A whole restore, or (with `picks`) only the chosen files of the backup. Both are
    /// held, checked and recorded the same way.
    pub(crate) fn restore_with(self: &Arc<Self>, id: &str, backup_id: &str, picks: Option<&[backup::RestorePick]>, confirmed: bool) -> Result<RestoreOutcome> {
        if !confirmed {
            return Err(Error::validation("Restoring overwrites the current saves and must be confirmed."));
        }
        self.game(id)?;
        // Pending work until the game's status is written (see `delete_backup`).
        let _working = Working::new(self);
        let outcome = {
            self.before_claim();
            let _busy = self.begin_while_closed(id, "Close the game before restoring a backup.")?;
            // An upload of this game already in flight is let finish first, and none
            // can start during the restore: a queued backup must not change into a
            // stored one (with a new id) underneath the restore that is using it.
            let _uploading = self.begin_upload(id);
            // Read now that it is held (its save folders cannot change any more): they
            // may have been changed while the claim was being made.
            let game = self.game(id)?;
            // A restore replaces whole save folders. If another game's saves live in or
            // around one of them (possible in libraries made by earlier versions), it
            // would roll that game back too.
            if let Some((other, theirs, mine)) = self.library.lock().unwrap().save_folder_conflict(id, &game.save_folders) {
                return Err(Error::validation(format!(
                    "Restore refused: this game's save folder \"{mine}\" overlaps the save folder \"{theirs}\" of {other}, so restoring would also replace that game's saves. Give each game a save folder of its own, then restore."
                )));
            }
            // Checked every time, not only at startup: an earlier restore that was cut
            // short is undone (or found to be beyond undoing) before another begins.
            self.settle_restores(&game, false)?;
            let restored = self.with_ctx(Some((id, "restore")), |ctx| match picks {
                Some(picks) => backup::restore_files(ctx, &game, backup_id, picks, Utc::now()),
                None => backup::restore_backup(ctx, &game, backup_id, Utc::now()),
            });
            if restored.is_err() && game.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))) {
                // The swap failed part-way and could not be undone on the spot. The
                // game is now held; the notice is where the user finds the way out.
                self.notify(
                    "restoreRecoveryFailed",
                    Some(id),
                    format!(
                        "A restore of {} stopped part-way and could not be undone yet. Nothing has been deleted. Close anything using the save folder; Fireplace tries again the next time you play, back up or restore this game, or start Fireplace. Until then the game is held.",
                        game.name
                    ),
                );
                self.emit();
            }
            restored?
        };
        // The game's status now describes where its saves stand after the restore.
        let state = if outcome.safety_state == BackupState::Queued { BackupState::Queued } else { BackupState::Ok };
        let what = if picks.is_some() { "Restored files from a backup." } else { "Restored a backup." };
        let recorded = status(state, format!("{what} {}", outcome.safety_message), outcome.safety_queue_reason);
        let _ = self.library.lock().unwrap().set_backup_status(id, recorded);
        self.emit();
        if state == BackupState::Queued {
            self.flush_in_background();
        }
        let mut outcome = outcome;
        outcome.safety_backup = outcome.safety_backup.map(|b| self.for_ui(b));
        Ok(outcome)
    }

    pub fn delete_backup(&self, id: &str, backup_id: &str) -> Result<()> {
        self.game(id)?;
        // Pending work until the game's status is written: closing the window meanwhile
        // must not end the app with the status describing a backup that is gone.
        let _working = Working::new(self);
        let (listing, game) = {
            self.before_claim();
            let _busy = self.begin(id)?;
            // An upload of this game may be under way right now (a queued backup going up,
            // its pruning, its clean-up of stored files): wait for it to finish, and keep
            // new ones out, before deleting anything.
            let _uploading = self.begin_upload(id);
            // Read now that it is held: where its backups are cannot change any more.
            let game = self.game(id)?;
            let listing = self.with_ctx(None, |ctx| {
                backup::delete_backup(ctx, &game, backup_id)?;
                let (backups, error, _) = backup::backups_overview(ctx, &game, false);
                Ok::<_, Error>((backups, error))
            })?;
            (listing, game)
        };
        self.refresh_status_from(&game, listing);
        self.emit();
        Ok(())
    }

    /// After a backup has been deleted, make the game's status describe what is left:
    /// the newest remaining backup, or none.
    fn refresh_status_from(&self, game: &Game, (backups, error): (Vec<BackupSummary>, Option<Error>)) {
        let previous = self.game(&game.id).ok().and_then(|g| g.last_backup);
        // A backup kept as incomplete is not waiting for anything, nor does it hold the saves.
        let next = match backups.iter().find(|b| !b.incomplete) {
            Some(newest) if newest.pending => {
                let reason = previous.as_ref().and_then(|p| p.queue_reason).or(Some(match &error {
                    Some(e) if e.is_not_set_up() => QueueReason::NotSetUp,
                    _ => QueueReason::Unreachable,
                }));
                Some(status(BackupState::Queued, "The newest backup is waiting on this PC to be uploaded.", reason))
            }
            Some(newest) => {
                let mut recorded = status(BackupState::Ok, "The newest backup is safely stored.", None);
                recorded.at = newest.created_at.clone();
                Some(recorded)
            }
            // The destination could not be asked, so what is left there is unknown. But a
            // status that says a backup waits here is no longer true: nothing healthy does.
            None if error.as_ref().is_some_and(|e| !e.is_not_set_up()) => {
                if !previous.as_ref().is_some_and(|p| p.state == BackupState::Queued) {
                    return;
                }
                let label = self.provider().label();
                let left = if backups.iter().any(|b| b.pending && b.incomplete) { ", apart from an incomplete backup that cannot be sent" } else { "" };
                Some(status(
                    BackupState::Error,
                    format!("No backup is waiting on this PC any more{left}, and {label} could not be reached to check which backups it holds. Back up again once it can be reached."),
                    None,
                ))
            }
            None => None,
        };
        let mut library = self.library.lock().unwrap();
        let _ = match next {
            Some(recorded) => library.set_backup_status(&game.id, recorded),
            None => library.clear_backup_status(&game.id),
        };
    }

    fn flush_in_background(self: &Arc<Self>) {
        let ctx = Arc::clone(self);
        std::thread::spawn(move || {
            let _ = ctx.flush_uploads();
        });
    }

    /// Try to upload everything in the local queue. Safe to call at any time. Games
    /// that are busy or already uploading are left for the next round.
    pub fn flush_uploads(&self) -> Result<FlushReport> {
        struct Flushing<'a>(&'a AppCtx);
        impl Drop for Flushing<'_> {
            fn drop(&mut self) {
                self.0.flushing.store(false, Ordering::SeqCst);
                self.0.exit_if_closing();
            }
        }
        if self.flushing.swap(true, Ordering::SeqCst) {
            return Ok(FlushReport { remaining: self.queued_count(), ..Default::default() });
        }
        let _flushing = Flushing(self);

        let settings = self.settings();
        let drive = self.drive_status();
        if !Self::destination_ready(&settings, &drive) {
            // Nothing to try against. The backups keep waiting and their status stays as it is.
            let waiting_for = match settings.destination {
                Destination::Gdrive if drive.connected => {
                    drive.problem.unwrap_or_else(|| "Google Drive needs reconnecting. Reconnect it in Settings.".to_string())
                }
                Destination::Gdrive => Error::NotConnected.to_string(),
                Destination::Local => "No backup folder is set. Choose one in Settings.".to_string(),
            };
            return Ok(FlushReport {
                remaining: self.queued_count(),
                needs_reconnect: drive.needs_reconnect,
                error: Some(waiting_for),
                ..Default::default()
            });
        }

        let games = self.library.lock().unwrap().list();
        let id_of = |key: &str| games.iter().find(|g| g.backup_key == key).map(|g| g.id.clone());
        let throttle = Throttle::new();
        let progress = |key: &str, done: u64, total: u64| {
            if let Some(game_id) = id_of(key) {
                if throttle.pass(Stage::Uploading, done, total) {
                    self.emit_progress(ProgressEvent { game_id, op: "upload", stage: Stage::Uploading, done, total });
                }
            }
        };
        let mut report = self.with_ctx(None, |ctx| {
            backup::flush_queue_cached(
                ctx.provider,
                &self.queue,
                ctx.retention,
                |key| match id_of(key) {
                    // `None` leaves the game for later: it is busy, or already uploading.
                    Some(id) => self.try_begin_upload(&id).map(Some),
                    // Backups of a game that has since been removed still go up.
                    None => Some(None),
                },
                &progress,
                ctx.caches,
                ctx.views,
            )
        });
        // Queued backups that can no longer go up as they are (content they count on was
        // removed from the destination meanwhile): put right, then sent in a second round.
        let repaired = self.repair_stale(&report.stale_keys);
        if !repaired.is_empty() {
            let again = self.with_ctx(None, |ctx| {
                backup::flush_queue_cached(
                    ctx.provider,
                    &self.queue,
                    ctx.retention,
                    |key| match (repaired.iter().any(|k| k == key), id_of(key)) {
                        (false, _) => None,
                        (true, Some(id)) => self.try_begin_upload(&id).map(Some),
                        (true, None) => Some(None),
                    },
                    &progress,
                    ctx.caches,
                    ctx.views,
                )
            });
            report.failures.retain(|f| !repaired.contains(&f.game_key));
            report.failures.extend(again.failures);
            report.uploaded += again.uploaded;
            report.uploaded_keys.extend(again.uploaded_keys);
            report.stored.extend(again.stored);
            report.remaining = again.remaining;
            report.needs_reconnect |= again.needs_reconnect;
            report.error = report.failures.first().map(|f| f.message.clone());
        }
        for failure in &mut report.failures {
            failure.game_id = id_of(&failure.game_key);
        }

        let label = self.provider().label();
        for game in &games {
            let current = self.game(&game.id).ok().and_then(|g| g.last_backup);
            let failure = report.failures.iter().find(|f| f.game_key == game.backup_key);
            let next = if let Some(failure) = failure {
                // Still safe on this PC, so not an error; but say why it has not gone up.
                let reason = if failure.message == fireplace_core::drive::STORAGE_FULL {
                    QueueReason::StorageFull
                } else if report.needs_reconnect {
                    QueueReason::SignInExpired
                } else {
                    QueueReason::Unreachable
                };
                Some(status(
                    BackupState::Queued,
                    format!("A backup is still waiting on this PC. The last attempt to send it failed: {}", failure.message),
                    Some(reason),
                ))
            } else {
                // A game whose waiting backups were put right had a status about them
                // (waiting, or the error that sent them to be put right).
                let was_waiting = current.as_ref().is_some_and(|s| matches!(s.state, BackupState::Queued)) || repaired.contains(&game.backup_key);
                let went_up = report.uploaded_keys.contains(&game.backup_key);
                let none_left = !self.queue_stats().contains_key(&game.backup_key);
                if went_up && none_left {
                    Some(status(BackupState::Ok, format!("The queued backup has been sent to {label}."), None))
                } else if was_waiting && none_left {
                    // Nothing went up, yet nothing waits any more (what waited was found
                    // incomplete, or was deleted): say how things really stand.
                    let listed = self.with_ctx(None, |ctx| backup::list_backups(ctx, game));
                    self.refresh_status_from(game, listed);
                    None
                } else {
                    None
                }
            };
            if let Some(next) = next {
                // Do not rewrite an identical status every round.
                if current.as_ref().is_none_or(|c| c.state != next.state || c.message != next.message) {
                    let _ = self.library.lock().unwrap().set_backup_status(&game.id, next);
                }
            }
        }
        self.emit();
        self.run_due_cleanups(&report.stored);
        Ok(report)
    }

    /// Put right the queued backups of these games (by backup folder name) that cannot go
    /// up because content they count on is gone from the destination: see
    /// [`backup::repair_queued`]. Only games that are closed and free right now are
    /// touched (the rest wait for the next round), and each is held, its upload slot
    /// included, while it is put right. Returns the games put right.
    fn repair_stale(&self, keys: &[String]) -> Vec<String> {
        let games = self.library.lock().unwrap().list();
        let mut repaired = Vec::new();
        for key in keys {
            let Some(id) = games.iter().find(|g| &g.backup_key == key).map(|g| g.id.clone()) else { continue };
            let Ok(_busy) = self.begin_while_closed(&id, "running") else { continue };
            // No upload, export or note of this game may run meanwhile: wait for one in flight.
            let _uploading = self.begin_upload(&id);
            // Read now that it is held: it may have changed since the list was taken.
            let Ok(game) = self.game(&id) else { continue };
            if game.backup_key != *key {
                continue;
            }
            let label = self.provider().label();
            match self.with_ctx(None, |ctx| backup::repair_queued(ctx, &game, Utc::now())) {
                Ok(Repair { held: Some(RepairHeld::OtherDestination), .. }) => {
                    let said = self.notify_once(
                        "queuedBackupHeld",
                        Some(&id),
                        key,
                        format!(
                            "A backup of {} waiting on this PC cannot be sent: it counts on files that are not in {label} (it was probably made while a different backup destination was set). It stays on this PC, unchanged. Set that destination again to send it, or delete it if it is no longer needed.",
                            game.name
                        ),
                    );
                    if said {
                        crate::logging::warn(format!("A queued backup of {} counts on another destination; left as it is.", game.name));
                        self.emit();
                    }
                }
                Ok(Repair { held: Some(why), .. }) => crate::logging::warn(format!("The waiting backups of {} were left as they are for now ({why:?}).", game.name)),
                Ok(repair) => {
                    if !repair.incomplete.is_empty() {
                        crate::logging::warn(format!("{} waiting backup(s) of {} can no longer be sent whole; kept as incomplete.", repair.incomplete.len(), game.name));
                        self.notify("queuedBackupIncomplete", Some(&id), incomplete_notice(&game.name, label, &repair));
                        self.emit();
                    }
                    repaired.push(key.clone());
                }
                Err(e) => crate::logging::warn(format!("Could not put right the waiting backups of {}: {e}", game.name)),
            }
        }
        repaired
    }

    /// Run every clean-up of stored files that was left for later and is due now (see
    /// [`backup::collect_garbage_if_due`]): at start, after each round of uploads, and
    /// now and then. A game that is busy or uploading right now is left for next time.
    /// `stored`: `(game key, backup)` the same operation has just uploaded, perhaps not
    /// listed yet, counted as needing their blobs.
    pub(crate) fn run_due_cleanups(&self, stored: &[(String, StoredBackup)]) {
        if !Self::destination_ready(&self.settings(), &self.drive_status()) {
            return;
        }
        let keys = self.caches.cleanup.due_keys(SystemTime::now());
        if keys.is_empty() {
            return;
        }
        let games = self.library.lock().unwrap().list();
        for key in keys {
            let id = games.iter().find(|g| g.backup_key == key).map(|g| g.id.clone());
            let _uploading = match &id {
                Some(id) => match self.try_begin_upload(id) {
                    Some(slot) => Some(slot),
                    None => continue,
                },
                // A game since removed: its stored files are still cleaned up.
                None => None,
            };
            let also: Vec<StoredBackup> = stored.iter().filter(|(k, _)| *k == key).map(|(_, b)| b.clone()).collect();
            self.with_ctx(None, |ctx| self.cleanup_if_due(ctx, &key, &also));
        }
    }

    /// One game's clean-up, if it is due. Call with the game's upload slot held. `uploaded`:
    /// backups this operation has just uploaded, listed yet or not.
    fn cleanup_if_due(&self, ctx: &BackupContext, key: &str, uploaded: &[StoredBackup]) {
        if let Err(e) = backup::collect_garbage_if_due(ctx, key, SystemTime::now(), uploaded) {
            crate::logging::warn(format!("A clean-up of stored files for {key} did not finish: {e}"));
        }
    }

    /// Tests: whatever was set to happen right before a restore or delete claims the game.
    fn before_claim(&self) {
        #[cfg(test)]
        if let Some(hook) = self.before_claim.lock().unwrap().take() {
            hook();
        }
    }

    /// Runs for the life of the app: uploads queued backups once things are reachable.
    pub fn spawn_upload_worker(self: &Arc<Self>) {
        let ctx = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            loop {
                if ctx.queued_count() > 0 {
                    // Runs the clean-ups that are due as well.
                    let _ = ctx.flush_uploads();
                } else {
                    ctx.run_due_cleanups(&[]);
                }
                std::thread::sleep(Duration::from_secs(300));
            }
        });
    }

    // ---- settings and Google Drive -------------------------------------------------

    pub fn update_settings(self: &Arc<Self>, patch: &SettingsPatch) -> Result<Settings> {
        let before = self.settings();
        if let Some(folder) = patch.local_folder.as_deref().filter(|f| !f.is_empty()) {
            if let Some(reason) = paths::unsupported_path_reason(folder) {
                return Err(Error::validation(format!("Backup folder: {reason}")));
            }
            if !Path::new(folder).is_dir() {
                return Err(Error::validation("That backup folder does not exist."));
            }
            let games = self.library.lock().unwrap().list();
            for game in games {
                Self::check_backup_folder_outside(&game.save_folders, folder, &game.name)?;
            }
        }
        let after = self.settings.lock().unwrap().update(patch)?;
        if (&after.destination, &after.local_folder, &after.gdrive_root_folder) != (&before.destination, &before.local_folder, &before.gdrive_root_folder) {
            // Listings belong to the destination they came from.
            self.views.clear();
        }
        if after.gdrive_client_id != before.gdrive_client_id {
            // A sign-in and a client secret both belong to the OAuth client they came with.
            let _ = self.secrets.delete(SECRET_REFRESH_TOKEN);
            // The secret belongs to the client it came with. Entering the secret first
            // and the Client ID second is a perfectly natural order, though: a secret
            // stored while there was no Client ID yet is the new client's, and stays.
            if !before.gdrive_client_id.is_empty() {
                let _ = self.secrets.delete(SECRET_CLIENT_SECRET);
            }
            self.secrets_changed();
            self.drop_drive_handle();
            self.set_drive_problem(None);
        }
        self.emit();
        if after.auto_artwork && !before.auto_artwork {
            // Switched on: catch up on the games Steam has not been asked about yet.
            // (Games it had no match for, or whose artwork the user removed, are left
            // alone; `match_all_artwork` asks about those again on request.)
            let waiting = self.unchecked_artwork_ids();
            self.auto_match(waiting);
        }
        Ok(after)
    }

    pub fn set_drive_secret(&self, secret: &str) -> Result<DriveStatus> {
        let secret = secret.trim();
        if secret.len() > 256 || secret.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(Error::validation("That does not look like a client secret."));
        }
        if secret.is_empty() {
            self.secrets.delete(SECRET_CLIENT_SECRET)?;
        } else {
            self.secrets.set(SECRET_CLIENT_SECRET, secret)?;
        }
        self.secrets_changed();
        self.emit();
        Ok(self.drive_status())
    }

    /// The whole sign-in: open the browser, wait for the loopback redirect, trade the
    /// code for tokens. Blocks until done, cancelled or timed out.
    pub fn connect_drive(self: &Arc<Self>) -> Result<DriveStatus> {
        self.check_ready_to_connect()?;
        if self.connecting.swap(true, Ordering::SeqCst) {
            return Err(Error::validation("A Google sign-in is already in progress."));
        }
        self.connect_cancel.store(false, Ordering::SeqCst);
        // This may be a different Google account from last time.
        self.drop_drive_handle();
        self.emit();
        let result = (|| -> Result<()> {
            let server = LoopbackServer::bind()?;
            let pkce = Pkce::generate();
            let state = oauth::random_token(24);
            let url = oauth::build_auth_url(&self.settings().gdrive_client_id, &server.redirect_uri(), &pkce.challenge, &state);
            open::that_detached(&url).map_err(|e| Error::Other(format!("Could not open your browser: {e}")))?;
            let code = server.wait_for_code(&state, Duration::from_secs(300), &self.connect_cancel)?;
            self.finish_connect(&code, &pkce.verifier, &server.redirect_uri())
        })();
        self.connecting.store(false, Ordering::SeqCst);
        if result.is_ok() {
            self.set_drive_problem(None);
        }
        self.emit();
        result?;
        if self.queued_count() > 0 {
            self.flush_in_background();
        }
        Ok(self.drive_status())
    }

    /// What must be in place before the browser is opened.
    fn check_ready_to_connect(&self) -> Result<()> {
        if self.settings().gdrive_client_id.is_empty() {
            return Err(Error::validation("Enter your Google OAuth Client ID first."));
        }
        if !self.secret_flags().0 {
            // Google would turn the sign-in down at the very last step, after the user
            // had already gone through the consent screen.
            return Err(Error::validation(format!("Enter the client secret first. {CLIENT_SECRET_HINT}")));
        }
        Ok(())
    }

    /// Everything after the browser hands back a code. The sign-in is only kept once
    /// it has been shown to work against Drive. If anything fails after Google issued
    /// the tokens (Drive API not enabled, permission not ticked, network), no sign-in
    /// is left stored: the app shows "not connected" with the reason, rather than a
    /// connection that cannot work.
    fn finish_connect(&self, code: &str, verifier: &str, redirect_uri: &str) -> Result<()> {
        let (auth, provider) = self.drive_handle()?;
        let grant = match auth.begin_grant(code, verifier, redirect_uri) {
            Ok(grant) => grant,
            Err(e) => {
                // If the exchange itself failed, Google issued nothing and whatever was
                // stored before is untouched. If Google did sign the user in but
                // without the Drive permission, that consent replaced the old one.
                if matches!(&e, Error::Auth(m) if m == oauth::SCOPE_NOT_GRANTED) {
                    self.forget_sign_in();
                }
                return Err(e);
            }
        };
        // Proves the token works against Drive and gives us a label for the UI.
        let email = match provider.account_email() {
            Ok(email) => email,
            Err(e) => {
                auth.abandon_grant(grant);
                self.forget_sign_in();
                return Err(Error::Other(format!(
                    "Google signed you in, but Google Drive could not be used, so nothing was connected: {e}"
                )));
            }
        };
        if let Err(e) = auth.save_grant(grant) {
            self.forget_sign_in();
            return Err(e);
        }
        self.secrets_changed();
        self.settings.lock().unwrap().set_account_email(&email)?;
        Ok(())
    }

    /// Remove any stored sign-in and its label. Used when a new sign-in failed after
    /// Google had been asked for tokens: whatever was stored before has been superseded.
    fn forget_sign_in(&self) {
        let _ = self.secrets.delete(SECRET_REFRESH_TOKEN);
        self.secrets_changed();
        let _ = self.settings.lock().unwrap().set_account_email("");
        self.drop_drive_handle();
        self.set_drive_problem(None);
    }

    pub fn cancel_connect_drive(&self) {
        self.connect_cancel.store(true, Ordering::SeqCst);
    }

    pub fn disconnect_drive(&self) -> Result<DriveStatus> {
        let (auth, _) = self.drive_handle()?;
        let disconnected = auth.disconnect();
        self.secrets_changed();
        disconnected?;
        self.settings.lock().unwrap().set_account_email("")?;
        self.drop_drive_handle();
        self.set_drive_problem(None);
        self.emit();
        Ok(self.drive_status())
    }
}

// ---- artwork from Steam ------------------------------------------------------------

/// One search result offered to the user when picking artwork by hand.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkMatch {
    pub app_id: u32,
    pub name: String,
    /// A small preview as a data URL (the web view may not load remote images).
    pub thumbnail: Option<String>,
}

/// Pause between games when matching in the background, to stay polite to Steam.
const ARTWORK_PAUSE: Duration = Duration::from_millis(300);

/// How one automatic lookup ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoMatch {
    Applied,
    /// Steam answered, and has no game that is certainly this one (or no art for it).
    NoMatch,
    /// Nothing to do, or the user got there first.
    Skipped,
    /// Steam could not be reached or is limiting requests: stop and try later.
    Unavailable,
}

/// Offline or rate limited: asking again right away would fail the same way.
fn steam_unavailable(error: &Error) -> bool {
    matches!(error, Error::Network(_) | Error::Remote { status: 429, .. })
}

impl AppCtx {
    /// `<data>\artwork\<game id>`: everything stored for one game, removed with it.
    fn art_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("artwork").join(id)
    }

    fn remove_art_files(&self, id: &str) {
        // Game ids are validated (letters, digits, dashes), so this is always exactly
        // one folder inside the app's own artwork folder.
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            let _ = fs::remove_dir_all(self.art_dir(id));
        }
    }

    fn artwork_epoch(&self, id: &str) -> u64 {
        self.artwork_epoch.lock().unwrap().get(id).copied().unwrap_or(0)
    }

    /// Search Steam for a title. Only ever called because the user asked.
    pub fn search_artwork(&self, query: &str) -> Result<Vec<ArtworkMatch>> {
        let found = self.steam.search(query)?;
        // Previews are fetched side by side; a missing one just leaves the entry without a picture.
        let thumbnails: Vec<Option<String>> = std::thread::scope(|scope| {
            let jobs: Vec<_> = found
                .iter()
                .map(|app| {
                    scope.spawn(move || {
                        let url = app.thumbnail_url.as_deref()?;
                        let bytes = self.steam.get(url, artwork::MAX_THUMBNAIL_BYTES).ok()?;
                        let jpeg = art::reencode(&bytes, art::ArtKind::Thumbnail)?;
                        Some(art::data_url("image/jpeg", &jpeg))
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap_or(None)).collect()
        });
        Ok(found
            .into_iter()
            .zip(thumbnails)
            .map(|(app, thumbnail)| ArtworkMatch { app_id: app.app_id, name: app.name, thumbnail })
            .collect())
    }

    /// Download, re-encode and store the Steam images for a game the user picked.
    pub fn apply_artwork(&self, id: &str, app_id: u32) -> Result<Game> {
        let game = self.game(id)?;
        if app_id == 0 {
            return Err(Error::validation("That is not a Steam game."));
        }
        let game = self.store_artwork(&game, app_id, None, None)?;
        self.emit();
        Ok(game)
    }

    /// Fetch and store an app's images for a game. `only_if_untouched` is given by the
    /// automatic path: the artwork epoch it saw before it started downloading. If the
    /// user has set or cleared this game's artwork since, theirs stands and nothing is written.
    fn store_artwork(&self, game: &Game, app_id: u32, known_name: Option<&str>, only_if_untouched: Option<u64>) -> Result<Game> {
        let sources = self.steam.art_sources(app_id);
        // Nothing fetched is kept as it arrived: each image is decoded and written out
        // again by this app, so only real images in the expected format reach the disk.
        let fetch = |urls: &[String], kind: art::ArtKind| self.steam.first_available(urls, artwork::MAX_IMAGE_BYTES, |bytes| art::reencode(bytes, kind));
        let cover = fetch(&sources.cover, art::ArtKind::Cover)?;
        // The extras are best effort, with one exception: once Steam is unreachable or
        // limiting requests, stop asking it for more.
        let extra = |urls: &[String], kind: art::ArtKind| match fetch(urls, kind) {
            Ok(image) => Ok(image),
            Err(e) if steam_unavailable(&e) => Err(e),
            Err(_) => Ok(None),
        };
        let hero = extra(&sources.hero, art::ArtKind::Hero)?;
        let logo = extra(&sources.logo, art::ArtKind::Logo)?;
        // The small icon is a bonus: whatever goes wrong with it, the artwork is still applied.
        let icon_fetch = self.steam.first_available(&sources.icon, artwork::MAX_GAME_ICON_BYTES, |bytes| art::reencode(bytes, art::ArtKind::Icon));
        // "No icon" is only final if Steam was really asked and really answered.
        let icon_checked = sources.looked_up && icon_fetch.is_ok();
        let icon = icon_fetch.unwrap_or(None);
        if cover.is_none() && hero.is_none() {
            return Err(Error::validation("Steam has no artwork for that game."));
        }
        // Worked out here, once, rather than by the interface on every page view.
        let small_cover = cover.as_deref().and_then(|b| art::small_copy(art::ArtKind::Cover, b));
        let small_hero = hero.as_deref().and_then(|b| art::small_copy(art::ArtKind::Hero, b));
        let tint = hero.as_deref().or(cover.as_deref()).and_then(art::tint_of);

        let _one_writer = self.artwork_files.lock().unwrap();
        match only_if_untouched {
            Some(seen) => {
                let current = self.game(&game.id)?;
                if current.artwork.is_some() || self.artwork_epoch(&game.id) != seen {
                    return Err(Error::validation("The artwork was changed by hand in the meantime."));
                }
            }
            // A choice made by hand: from now on any automatic result that started earlier is void.
            None => *self.artwork_epoch.lock().unwrap().entry(game.id.clone()).or_insert(0) += 1,
        }
        let dir = self.art_dir(&game.id);
        let files = [
            (art::ArtKind::Cover.file_name(), &cover),
            (art::GRID_COVER_FILE, &small_cover),
            (art::SMALL_HERO_FILE, &small_hero),
            (art::ArtKind::Hero.file_name(), &hero),
            (logo.as_deref().map_or(art::LOGO_WEBP_FILE, art::logo_file_for), &logo),
            (art::ArtKind::Icon.file_name(), &icon),
        ];
        // The logo of an earlier match may be in another of its forms: it must not outlive that match.
        for (file, _) in art::LOGO_FILES {
            let _ = fs::remove_file(dir.join(file));
        }
        for (name, image) in files {
            let file = dir.join(name);
            match image {
                Some(bytes) => fireplace_core::fsutil::write_atomic(&file, bytes)?,
                None => {
                    let _ = fs::remove_file(&file);
                }
            }
        }
        let name = sources.name.as_deref().or(known_name).unwrap_or(&game.name);
        let artwork = Artwork {
            source: "steam".into(),
            app_id,
            name: name.chars().filter(|c| !c.is_control()).take(200).collect(),
            cover: cover.is_some(),
            hero: hero.is_some(),
            logo: logo.is_some(),
            icon: icon.is_some(),
            icon_checked: icon.is_some() || icon_checked,
            rev: random_hex(4),
            tint,
        };
        let stored = self.library.lock().unwrap().set_artwork(&game.id, Some(artwork));
        match stored {
            Ok(game) => {
                // The game now has a Steam app id: its achievements can be looked up.
                self.queue_achievement_refresh(vec![game.id.clone()]);
                Ok(game)
            }
            Err(e) => {
                // The game was removed while its art was downloading.
                self.remove_art_files(&game.id);
                Err(e)
            }
        }
    }

    pub fn clear_artwork(&self, id: &str) -> Result<Game> {
        self.game(id)?;
        let game = {
            let _one_writer = self.artwork_files.lock().unwrap();
            *self.artwork_epoch.lock().unwrap().entry(id.to_string()).or_insert(0) += 1;
            self.remove_art_files(id);
            let mut library = self.library.lock().unwrap();
            // Without the Steam match there is no app id to read achievements by.
            let _ = library.set_achievements(id, None);
            library.set_artwork(id, None)?
        };
        self.emit();
        Ok(game)
    }

    /// Look one game up and apply its artwork if, and only if, the match is certain.
    /// Never reports a failure to the user: this runs unasked.
    fn auto_match_one(&self, id: &str) -> AutoMatch {
        if !self.settings().auto_artwork {
            return AutoMatch::Skipped;
        }
        let Ok(game) = self.game(id) else { return AutoMatch::Skipped };
        if let Some(art) = &game.artwork {
            // Already matched. The one thing that may still be owed is the small icon,
            // for a match made before icons were fetched.
            return if art.icon || art.icon_checked { AutoMatch::Skipped } else { self.backfill_icon(&game, art.app_id) };
        }
        let epoch = self.artwork_epoch(id);
        if let Some(app) = &game.steam_app {
            // The game's own files name its Steam app: no search, no guessing.
            return self.auto_match_detected(&game, app.app_id, epoch);
        }
        let found = match self.steam.search(&artwork::search_term(&game.name)) {
            Ok(found) => found,
            Err(e) if steam_unavailable(&e) => return AutoMatch::Unavailable,
            Err(_) => return AutoMatch::Skipped,
        };
        let outcome = match artwork::confident_match(&game.name, &found) {
            None => AutoMatch::NoMatch,
            Some(app) => match self.store_artwork(&game, app.app_id, Some(&app.name), Some(epoch)) {
                Ok(_) => AutoMatch::Applied,
                Err(e) if steam_unavailable(&e) => return AutoMatch::Unavailable,
                Err(Error::Validation(m)) if m.starts_with("Steam has no artwork") => AutoMatch::NoMatch,
                Err(_) => return AutoMatch::Skipped,
            },
        };
        if outcome == AutoMatch::NoMatch && self.artwork_epoch(id) == epoch {
            // A definite answer: do not ask again by ourselves.
            let _ = self.library.lock().unwrap().set_artwork_checked(id);
        }
        self.emit();
        outcome
    }

    /// Fetch the small icon for a game that already has its Steam artwork.
    fn backfill_icon(&self, game: &Game, app_id: u32) -> AutoMatch {
        let fetched = match self.steam.game_icon_source(app_id) {
            Err(e) if steam_unavailable(&e) => return AutoMatch::Unavailable,
            Err(_) => return AutoMatch::Skipped,
            // Steam has no icon for it: a definite answer.
            Ok(None) => None,
            Ok(Some(url)) => match self.steam.get(&url, artwork::MAX_GAME_ICON_BYTES) {
                Ok(bytes) => art::reencode(&bytes, art::ArtKind::Icon),
                Err(e) if steam_unavailable(&e) => return AutoMatch::Unavailable,
                Err(_) => None,
            },
        };
        let _one_writer = self.artwork_files.lock().unwrap();
        // Only if the match is still the one the icon was fetched for.
        let Some(mut art) = self.game(&game.id).ok().and_then(|g| g.artwork).filter(|a| a.app_id == app_id && !a.icon) else { return AutoMatch::Skipped };
        art.icon_checked = true;
        if let Some(bytes) = &fetched {
            if fireplace_core::fsutil::write_atomic(&self.art_dir(&game.id).join(art::ArtKind::Icon.file_name()), bytes).is_err() {
                return AutoMatch::Skipped;
            }
            art.icon = true;
            // A new image: the interface reloads on a new `rev`.
            art.rev = random_hex(4);
        }
        let stored = self.library.lock().unwrap().set_artwork(&game.id, Some(art));
        if stored.is_err() {
            return AutoMatch::Skipped;
        }
        self.emit();
        if fetched.is_some() { AutoMatch::Applied } else { AutoMatch::NoMatch }
    }

    /// Games the background worker still owes something: no definite answer from Steam
    /// yet (and no cover of the user's own), or a Steam match that lacks its small icon.
    fn unchecked_artwork_ids(&self) -> Vec<String> {
        let games = self.library.lock().unwrap().list();
        games
            .into_iter()
            .filter(|g| match &g.artwork {
                None => !g.artwork_checked && g.cover_file.is_empty(),
                Some(art) => !art.icon && !art.icon_checked,
            })
            .map(|g| g.id)
            .collect()
    }

    /// Queue games for a background lookup. Returns at once; adding a game, launching
    /// and backing up never wait for this. One worker thread serves the queue, one
    /// game at a time with a pause in between.
    fn auto_match(self: &Arc<Self>, mut ids: Vec<String>) {
        if !self.settings().auto_artwork {
            return;
        }
        if !ids.is_empty() && self.artwork_retry.swap(false, Ordering::SeqCst) {
            // Steam was unavailable last time: take the games it left behind along.
            for id in self.unchecked_artwork_ids() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        let mut queue = self.artwork_queue.lock().unwrap();
        let sender = queue.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel::<String>();
            let weak = Arc::downgrade(self);
            std::thread::spawn(move || artwork_worker(weak, receiver));
            sender
        });
        for id in ids {
            self.artwork_pending.fetch_add(1, Ordering::SeqCst);
            if sender.send(id).is_err() {
                self.artwork_pending.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    /// Start a background match for every game that has neither Steam artwork nor a
    /// cover the user picked. Returns how many games will be looked up (0 when
    /// automatic artwork is switched off). Unlike the automatic retries, this also
    /// asks again about games Steam had no match for before.
    pub fn match_all_artwork(self: &Arc<Self>) -> usize {
        if !self.settings().auto_artwork {
            return 0;
        }
        let games = self.library.lock().unwrap().list();
        let ids: Vec<String> = games.into_iter().filter(|g| g.artwork.is_none() && g.cover_file.is_empty()).map(|g| g.id).collect();
        let count = ids.len();
        self.auto_match(ids);
        count
    }
}

/// The one thread that performs background artwork lookups.
fn artwork_worker(ctx: Weak<AppCtx>, queue: mpsc::Receiver<String>) {
    while let Ok(id) = queue.recv() {
        let Some(ctx) = ctx.upgrade() else { return };
        let _looking = ctx.artwork_jobs.lock().unwrap();
        let outcome = ctx.auto_match_one(&id);
        ctx.artwork_pending.fetch_sub(1, Ordering::SeqCst);
        if outcome == AutoMatch::Unavailable {
            // No point asking about the rest now. They stay unchecked and are picked
            // up again at the next start or the next time a game is added.
            ctx.artwork_retry.store(true, Ordering::SeqCst);
            while queue.try_recv().is_ok() {
                ctx.artwork_pending.fetch_sub(1, Ordering::SeqCst);
            }
            continue;
        }
        if outcome != AutoMatch::Skipped {
            std::thread::sleep(ARTWORK_PAUSE);
        }
    }
}

fn session_processes(processes: Vec<launch::ProcessRef>) -> Vec<SessionProcess> {
    processes.into_iter().map(|p| SessionProcess { pid: p.pid, created: p.created }).collect()
}

/// What to say when queued backups turned out to be beyond repair (see [`backup::repair_queued`]).
fn incomplete_notice(game: &str, label: &str, repair: &Repair) -> String {
    let one = repair.incomplete.len() == 1;
    let what = if one { "A backup".to_string() } else { format!("{} backups", repair.incomplete.len()) };
    let (it, its) = if one { ("It stays", "it has") } else { ("They stay", "they have") };
    let whole = if one { "It cannot be restored whole" } else { "They cannot be restored whole" };
    let instead = match &repair.replacement {
        Replacement::Queued(_) => "Fireplace backed up the saves as they are now, and sends that backup instead.",
        Replacement::AlreadyStored => "The saves as they are now are already backed up, so no new backup was needed.",
        Replacement::NoSaveFiles | Replacement::None => "There are no save files to back up in their place right now.",
    };
    format!(
        "{what} of {game} waiting on this PC can no longer be sent whole: some of the files {} needed were removed from {label} meanwhile (most likely by Fireplace on another PC), and they are not in the save folders any more. {instead} {it} on this PC, marked incomplete and not sent. {whole}; the files {its} left can still be restored with Browse files on the Saves tab, or exported.",
        if one { "it" } else { "they" }
    )
}

fn human_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.0} MB", mb.max(1.0))
    }
}

fn human_duration(seconds: u64) -> String {
    match seconds / 60 {
        0 => "Less than a minute".to_string(),
        1 => "1 minute".to_string(),
        m if m < 120 => format!("{m} minutes"),
        m => format!("{} hours {} minutes", m / 60, m % 60),
    }
}

fn open_folder(folder: &str) -> Result<()> {
    if folder.is_empty() || !Path::new(folder).is_dir() {
        return Err(Error::validation("That folder does not exist yet."));
    }
    open::that_detached(folder).map_err(|e| Error::Other(format!("Could not open the folder: {e}")))
}

#[path = "app_achievements.rs"]
pub mod achievements;

#[path = "app_media.rs"]
pub mod media;

#[path = "app_deltas.rs"]
pub mod deltas;
#[path = "app_import.rs"]
pub mod import;

#[path = "app_saves.rs"]
pub(crate) mod saves;
#[path = "app_launch.rs"]
pub mod launching;
#[path = "app_spotted.rs"]
pub mod spotted;
#[path = "app_watch.rs"]
pub mod watch;

#[cfg(test)]
#[path = "test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "artwork_tests.rs"]
mod artwork_tests;

#[cfg(test)]
#[path = "achievements_tests.rs"]
mod achievements_tests;

#[cfg(test)]
#[path = "media_tests.rs"]
mod media_tests;

#[cfg(test)]
#[path = "media_bytes_tests.rs"]
mod media_bytes_tests;

#[cfg(test)]
#[path = "bytes_tests.rs"]
mod bytes_tests;
