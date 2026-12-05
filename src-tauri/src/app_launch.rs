//! Launch profiles, the program run before a game, and the backup taken before the
//! first launch after a game was updated.
//!
//! An update is recognised by the executable's fingerprint: its size, its modified
//! time and the version in its version resource. The fingerprints live in
//! `<data>\exe-fingerprints.json`, per game and per executable (each profile may start
//! a different one). They belong to this PC and are never backed up or uploaded.

use std::os::windows::ffi::OsStrExt;

use fireplace_core::launching::clean_launch_options;
use fireplace_core::model::{LaunchCommandInput, LaunchProfileInput};
use serde::Deserialize;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};

use super::*;
use crate::shortcuts;

/// The longest the program run before a game is waited for. After that the game is
/// started anyway (the program keeps running).
const PRE_LAUNCH_LIMIT: Duration = Duration::from_secs(120);
/// Version resources are small; anything larger is not read.
const MAX_VERSION_INFO: u32 = 1024 * 1024;

/// What identifies one build of an executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExeFingerprint {
    pub size: u64,
    pub modified_ms: u64,
    /// "major.minor.build.revision" from the version resource, when it has one.
    pub version: Option<String>,
}

/// The version in an executable's version resource, e.g. "1.5.78.11833".
pub fn file_version(path: &Path) -> Option<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the calls; the buffer is sized as
    // Windows asks (capped), and VerQueryValueW returns a pointer into that buffer,
    // which is read only while the buffer lives and only within the length it reports.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if size == 0 || size > MAX_VERSION_INFO {
            return None;
        }
        let mut buffer = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, buffer.as_mut_ptr().cast()).ok()?;
        let root: Vec<u16> = "\\".encode_utf16().chain(std::iter::once(0)).collect();
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(buffer.as_ptr().cast(), PCWSTR(root.as_ptr()), &mut info, &mut len).as_bool()
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fixed = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
        if fixed.dwSignature != 0xFEEF04BD {
            return None;
        }
        let (ms, ls) = (fixed.dwFileVersionMS, fixed.dwFileVersionLS);
        Some(format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF))
    }
}

/// The fingerprint of an executable, or `None` when it cannot be read (it is missing,
/// or it is not a plain file).
pub fn fingerprint(path: &Path) -> Option<ExeFingerprint> {
    let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
    let modified_ms = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(ExeFingerprint { size: meta.len(), modified_ms, version: file_version(path) })
}

type FingerprintFile = BTreeMap<String, BTreeMap<String, ExeFingerprint>>;

/// One writer at a time for the fingerprint file.
fn fingerprint_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

impl AppCtx {
    fn fingerprint_file(&self) -> PathBuf {
        self.data_dir.join("exe-fingerprints.json")
    }

    fn load_fingerprints(&self) -> FingerprintFile {
        // Unreadable or hand-edited into nonsense: start over (the worst case is one
        // missed "before update" backup, never a wrong restore).
        fs::read(self.fingerprint_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn remember_fingerprint(&self, game_id: &str, exe: &str, print: ExeFingerprint) {
        let _one = fingerprint_lock().lock().unwrap();
        let mut all = self.load_fingerprints();
        // Games removed from the library are forgotten here too.
        let ids: HashSet<String> = self.library.lock().unwrap().list().into_iter().map(|g| g.id).collect();
        all.retain(|id, _| ids.contains(id) || id == game_id);
        all.entry(game_id.to_string()).or_default().insert(paths::compare_key(exe), print);
        if let Ok(json) = serde_json::to_vec(&all) {
            let _ = fireplace_core::fsutil::write_atomic(&self.fingerprint_file(), &json);
        }
    }

    /// Called right before a launch. The first time an executable is seen, its
    /// fingerprint is only noted. When it has changed since (the game was updated),
    /// the saves are backed up first as a "Before an update" backup. A backup that fails
    /// does not stop the game: the user is told, and it is tried again next launch.
    pub(crate) fn back_up_before_update(self: &Arc<Self>, game: &Game, exe: &str) -> Result<()> {
        // A game already running, or held by a backup or restore, is not launched anyway:
        // say so now, rather than try a backup that can only be refused and report that
        // as a failed "before update" backup.
        {
            let activity = self.activity.lock().unwrap();
            if activity.running.contains_key(&game.id) {
                return Err(Error::validation("This game is already running."));
            }
            if activity.busy.contains(&game.id) {
                return Err(Error::validation("A backup or restore is running for this game. Wait for it to finish, then play."));
            }
        }
        let Some(now) = fingerprint(Path::new(exe)) else { return Ok(()) };
        // The fingerprint file is locked only while it is read or written, never across
        // the backup: that may take a while, and other games' launches must not wait.
        let prior = {
            let _one = fingerprint_lock().lock().unwrap();
            self.load_fingerprints().get(&game.id).and_then(|m| m.get(&paths::compare_key(exe)).cloned())
        };
        match prior {
            Some(prior) if prior == now => return Ok(()),
            Some(_) if !game.save_folders.is_empty() => {}
            // First sight, or nothing to protect yet.
            _ => {
                self.remember_fingerprint(&game.id, exe, now);
                return Ok(());
            }
        }
        let outcome = self.backup(&game.id, BackupKind::PreUpdate);
        match outcome {
            Ok(out) if out.state != BackupState::Error => {
                self.remember_fingerprint(&game.id, exe, now);
                if out.state != BackupState::Skipped {
                    self.notify(
                        "preUpdateBackup",
                        Some(&game.id),
                        format!("{} was updated since it was last played. Its saves were backed up first, as a \u{201c}Before an update\u{201d} backup.", game.name),
                    );
                }
            }
            Ok(out) => self.pre_update_failed(game, &out.message),
            Err(e) => self.pre_update_failed(game, &e.to_string()),
        }
        self.emit();
        Ok(())
    }

    fn pre_update_failed(&self, game: &Game, why: &str) {
        self.notify(
            "preUpdateBackupFailed",
            Some(&game.id),
            format!("{} was updated since it was last played, and its saves could not be backed up before it started: {why} Fireplace tries again at the next launch.", game.name),
        );
    }

    /// Start the game's pre-launch program, if it has one, and wait for it when asked
    /// to (at most [`PRE_LAUNCH_LIMIT`]). Checked like the game's own executable.
    pub(crate) fn run_pre_launch(&self, game: &Game) -> Result<()> {
        let Some(cmd) = &game.pre_launch else { return Ok(()) };
        fireplace_core::library::clean_exe_path(&cmd.exe_path)?;
        self.launch_target(&cmd.exe_path)
            .map_err(|_| Error::validation("The program set to run before this game is not allowed (it leads into the Windows folder, or is not a .exe). Edit the game's launch options."))?;
        let cwd = if cmd.cwd.is_empty() { paths::parent_dir(&cmd.exe_path).unwrap_or_default() } else { cmd.cwd.clone() };
        let running = launch::launch(&cmd.exe_path, &cmd.args, &cwd).map_err(|e| Error::Other(format!("The program set to run before the game could not be started, so the game was not started either. {e}")))?;
        if cmd.wait {
            // A program still running at the limit is left alone; the game starts anyway.
            let _ = running.wait_at_most(PRE_LAUNCH_LIMIT);
        }
        Ok(())
    }

    /// Replace a game's launch profiles and its pre-launch program.
    pub fn set_launch_options(&self, id: &str, profiles: &[LaunchProfileInput], pre_launch: Option<&LaunchCommandInput>) -> Result<Game> {
        let game = self.game(id)?;
        let (profiles, pre) = clean_launch_options(&game, profiles, pre_launch, &self.known)?;
        let game = self.library.lock().unwrap().set_launch_options(id, profiles, pre)?;
        self.emit();
        Ok(game)
    }

    /// A shortcut that plays the game through Fireplace (`fireplace` is this app's
    /// executable). Its icon is the game's executable's, or else its Steam icon.
    pub(crate) fn shortcut_for(&self, id: &str, fireplace: &Path) -> Result<shortcuts::Link> {
        let game = self.game(id)?;
        let steam_icon = self.art_dir(id).join(crate::art::ArtKind::Icon.file_name());
        let icon = if !game.exe_path.is_empty() && Path::new(&game.exe_path).is_file() {
            Some((PathBuf::from(&game.exe_path), 0))
        } else {
            let ico = self.data_dir.join("shortcut-icons").join(format!("{id}.ico"));
            let made = fs::read(&steam_icon).ok().and_then(|b| shortcuts::ico_from_image(&b)).is_some_and(|bytes| {
                fs::create_dir_all(self.data_dir.join("shortcut-icons")).is_ok() && fireplace_core::fsutil::write_atomic(&ico, &bytes).is_ok()
            });
            made.then_some((ico, 0))
        };
        Ok(shortcuts::Link { target: fireplace.to_path_buf(), args: format!("{} {id}", shortcuts::PLAY_FLAG), icon, description: format!("Play {} with Fireplace", game.name) })
    }

    pub fn create_shortcut(&self, id: &str, place: shortcuts::Place) -> Result<String> {
        let exe = std::env::current_exe().map_err(|e| Error::Other(format!("Could not find Fireplace's own program file: {e}")))?;
        let link = self.shortcut_for(id, &exe)?;
        let dir = shortcuts::folder(place).map_err(Error::Other)?;
        let path = shortcuts::place_link(&dir, &self.game(id)?.name, &link).map_err(Error::Other)?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// A start from a shortcut (`--play <id>`). Anything but [`ShortcutStart::Started`]
    /// leaves a notice saying why, and the caller shows the window.
    pub fn play_from_shortcut(self: &Arc<Self>, id: &str) -> ShortcutStart {
        let started = match self.game(id) {
            Err(_) => Err(Error::validation("That shortcut is for a game that is no longer in your library. You can delete the shortcut.")),
            // As Play in the window does: a newer save made on another PC is offered
            // first, never played over unasked. No answer in time: start as usual.
            Ok(game) => match self.check_newer_save(id) {
                Ok(Some(newer)) => {
                    self.notify(
                        NEWER_SAVE_HELD,
                        Some(id),
                        format!("{} has a newer save of {}, so the game was not started from its shortcut. Choose whether to restore that save first, then play.", newer.machine_name, game.name),
                    );
                    self.emit();
                    if let Some(app) = self.app.get() {
                        // With the save found: the window asks about it as it is, rather than
                        // looking again (a second look that failed would start the game).
                        let _ = app.emit(PLAY_HELD_EVENT, PlayHeld { game_id: id.to_string(), newer });
                    }
                    return ShortcutStart::HeldForNewerSave;
                }
                _ => self.launch_game_with(id, None),
            },
        };
        match started {
            Ok(()) => ShortcutStart::Started,
            Err(e) => {
                let game = self.game(id).ok();
                self.notify(SHORTCUT_FAILED, game.as_ref().map(|g| g.id.as_str()), e.to_string());
                self.emit();
                ShortcutStart::Failed
            }
        }
    }

    /// Take on a game to play from a shortcut, unless Fireplace is already on its way
    /// out (`None`: the start that asked then becomes the running copy itself).
    ///
    /// The claim counts as pending work until it is done with, so nothing exits under
    /// it. `exit_after`: Fireplace was started only for this game, so it is set to exit
    /// once the session is over, as if its window had been closed; this is set before
    /// anything can open the window, and opening it (see [`Self::reopen`]) cancels that
    /// for good.
    pub fn claim_play(self: &Arc<Self>, exit_after: bool) -> Option<PlayClaim> {
        let _presence = self.presence.lock().unwrap();
        {
            let mut activity = self.activity.lock().unwrap();
            if self.exiting.load(Ordering::SeqCst) {
                return None;
            }
            activity.settling += 1;
        }
        if exit_after {
            self.close_requested.store(true, Ordering::SeqCst);
        }
        Some(PlayClaim { ctx: Arc::clone(self), exit_after })
    }

    /// The window is being opened: stay, and no tray icon. Decided in one step with a
    /// play claim's choice about the icon; the caller then brings the icon in line
    /// (`tray::sync`), with no lock held.
    pub fn reopen(&self) {
        let _presence = self.presence.lock().unwrap();
        self.cancel_close();
        self.tray_wanted.store(false, Ordering::SeqCst);
    }

    /// The user closed the window (see [`Self::request_close`]). `false`: stay, out of
    /// sight; the caller hides the window and brings the tray icon in line, after this
    /// has let go of the lock.
    pub fn close_window(&self) -> bool {
        let _presence = self.presence.lock().unwrap();
        let now = self.request_close();
        if !now {
            self.tray_wanted.store(true, Ordering::SeqCst);
        }
        now
    }

    /// Whether the notification-area icon should show now.
    pub fn tray_wanted(&self) -> bool {
        self.tray_wanted.load(Ordering::SeqCst)
    }

    /// Fireplace is about to exit: no more plays are taken on. False if it is not, since
    /// work came in meanwhile.
    pub(crate) fn begin_exit(&self) -> bool {
        let activity = self.activity.lock().unwrap();
        if self.pending_in(&activity).is_some() {
            return false;
        }
        self.exiting.store(true, Ordering::SeqCst);
        true
    }
}

/// How a start from a shortcut went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutStart {
    Started,
    /// Not started: a newer save is on another PC, and the user chooses in the window.
    HeldForNewerSave,
    Failed,
}

/// A game taken on to play from a shortcut (see [`AppCtx::claim_play`]).
pub struct PlayClaim {
    ctx: Arc<AppCtx>,
    exit_after: bool,
}

impl PlayClaim {
    /// Start the game. Started and still set to exit afterwards: the tray icon is wanted
    /// (it keeps Fireplace reachable meanwhile) and `show_tray` brings it in line. Not
    /// started: `open_window`, to say why.
    pub fn play(self, id: &str, show_tray: impl FnOnce(), open_window: impl FnOnce()) -> ShortcutStart {
        let outcome = self.ctx.play_from_shortcut(id);
        if outcome == ShortcutStart::Started {
            let wanted = {
                let _presence = self.ctx.presence.lock().unwrap();
                let wanted = self.exit_after && self.ctx.closing();
                if wanted {
                    self.ctx.tray_wanted.store(true, Ordering::SeqCst);
                }
                wanted
            };
            // Outside the lock: the icon may wait for the main thread, which takes it.
            if wanted {
                show_tray();
            }
        } else {
            // Opening the window cancels the exit before this claim lets go below.
            open_window();
        }
        outcome
    }
}

impl Drop for PlayClaim {
    fn drop(&mut self) {
        self.ctx.activity.lock().unwrap().settling -= 1;
        self.ctx.activity_changed.notify_all();
        self.ctx.exit_if_closing();
    }
}

pub(crate) const SHORTCUT_FAILED: &str = "shortcutFailed";
/// A shortcut's game was not started because a newer save is on another PC.
pub(crate) const NEWER_SAVE_HELD: &str = "newerSaveHeld";
/// Tells the window which game's shortcut start is waiting for the user ([`PlayHeld`]).
pub const PLAY_HELD_EVENT: &str = "play-held";

/// The `play-held` event: the game, and the newer save on another PC it was held for.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayHeld {
    pub game_id: String,
    pub newer: super::saves::NewerSave,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn a_system_program_has_a_version_and_a_stable_fingerprint() {
        let cmd = PathBuf::from(std::env::var("ComSpec").unwrap());
        let version = file_version(&cmd).expect("cmd.exe has a version resource");
        assert_eq!(version.split('.').count(), 4, "{version}");
        assert_eq!(fingerprint(&cmd), fingerprint(&cmd));
        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().join("game.exe");
        fs::write(&plain, b"MZ not really").unwrap();
        let print = fingerprint(&plain).unwrap();
        assert_eq!((print.size, print.version), (13, None));
        assert_eq!(fingerprint(&tmp.path().join("missing.exe")), None);
        assert_eq!(fingerprint(tmp.path()), None, "a folder is not an executable");
    }

    struct Rig(GameRig);

    impl std::ops::Deref for Rig {
        type Target = GameRig;
        fn deref(&self) -> &GameRig {
            &self.0
        }
    }

    /// A game backed up to a local folder.
    fn rig(args: &str) -> Rig {
        Rig(game_rig("Game", args, Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true))
    }

    impl Rig {
        /// Launch, then wait for the game to exit and its exit backup to finish.
        fn play(&self, profile: Option<&str>) {
            self.ctx.launch_game_with(&self.id, profile).unwrap();
            wait_until("the game to finish", || {
                let state = self.ctx.snapshot();
                // The exit backup has been recorded once the status is newer than the launch.
                !state.running.contains(&self.id)
                    && !state.busy.contains(&self.id)
                    && self.ctx.artwork_pending.load(Ordering::SeqCst) == 0
                    && self.ctx.game(&self.id).unwrap().last_backup.is_some()
                    && !self.kinds().is_empty()
            });
            // Let the session's own thread finish its bookkeeping.
            std::thread::sleep(Duration::from_millis(200));
        }

        fn kinds(&self) -> Vec<BackupKind> {
            self.ctx.list_backups(&self.id).unwrap().backups.iter().map(|b| b.kind).collect()
        }

        fn count(&self, kind: BackupKind) -> usize {
            self.kinds().into_iter().filter(|k| *k == kind).count()
        }
    }

    #[test]
    fn saves_are_backed_up_before_the_first_launch_after_an_update() {
        let r = rig("/c exit 0");
        r.play(None);
        assert_eq!(r.count(BackupKind::PreUpdate), 0, "first sight of the executable: noted, nothing more");
        assert!(r.data_file_exists());

        // The game is updated: its executable changes. The saves change too while it runs
        // afterwards, but the backup must hold the saves from before.
        fs::write(r.saves.join("slot1.sav"), b"level 2").unwrap();
        r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
        let mut bytes = fs::read(&r.exe).unwrap();
        bytes.extend_from_slice(b"patch");
        fs::write(&r.exe, bytes).unwrap();
        r.play(None);
        assert_eq!(r.count(BackupKind::PreUpdate), 0, "the saves were already stored exactly as they are: nothing new to keep");

        fs::write(r.saves.join("slot1.sav"), b"level 3").unwrap();
        let mut bytes = fs::read(&r.exe).unwrap();
        bytes.extend_from_slice(b"patch 2");
        fs::write(&r.exe, bytes).unwrap();
        r.play(None);
        assert_eq!(r.count(BackupKind::PreUpdate), 1, "{:?}", r.kinds());
        let notice = r.ctx.snapshot().notices.into_iter().find(|n| n.kind == "preUpdateBackup").expect("the user is told");
        assert!(notice.message.contains("was updated"), "{}", notice.message);

        // Unchanged since: no more of them.
        fs::write(r.saves.join("slot1.sav"), b"level 4").unwrap();
        r.play(None);
        assert_eq!(r.count(BackupKind::PreUpdate), 1);
    }

    #[test]
    fn a_game_already_running_is_neither_backed_up_before_update_nor_started_again() {
        let r = rig("/c exit 0");
        r.play(None);
        let mut bytes = fs::read(&r.exe).unwrap();
        bytes.extend_from_slice(b"patch");
        fs::write(&r.exe, bytes).unwrap();
        fs::write(r.saves.join("slot1.sav"), b"level 2").unwrap();
        r.ctx.activity.lock().unwrap().running.insert(r.id.clone(), RunningGame { started_at: Utc::now(), stopper: None });
        let err = r.ctx.launch_game_with(&r.id, None).unwrap_err();
        assert_eq!(err.to_string(), "This game is already running.");
        assert!(!r.ctx.snapshot().notices.iter().any(|n| n.kind == "preUpdateBackupFailed"), "no failed backup to report: none was tried");
        r.ctx.activity.lock().unwrap().running.remove(&r.id);
        // Once it is closed, the update is noticed as usual.
        r.play(None);
        assert_eq!(r.count(BackupKind::PreUpdate), 1, "{:?}", r.kinds());
    }

    impl Rig {
        fn data_file_exists(&self) -> bool {
            self.tmp.path().join("data").join("exe-fingerprints.json").is_file()
        }
    }

    #[test]
    fn a_profile_and_the_pre_launch_program_run_as_set_up() {
        let r = rig("/c exit 0");
        let work = r.tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let tool = r.tmp.path().join("tools").join("tool.exe");
        fs::create_dir_all(tool.parent().unwrap()).unwrap();
        fs::copy(&r.exe, &tool).unwrap();
        let profile = LaunchProfileInput {
            id: String::new(),
            name: "Marker".into(),
            exe_path: text(&r.exe),
            args: "/c echo profile> \"profile ran.txt\"".into(),
            cwd: text(&work),
        };
        // The pre-launch program waits a moment, then writes its file: the game only
        // starts after that, so the game's file is always the newer one.
        let pre = LaunchCommandInput { exe_path: text(&tool), args: "/c ping -n 2 127.0.0.1 >nul & echo pre> \"pre ran.txt\"".into(), cwd: text(&work), wait: true };
        let game = r.ctx.set_launch_options(&r.id, &[profile], Some(&pre)).unwrap();
        assert_eq!(game.launch_profiles.len(), 1);
        let profile_id = game.launch_profiles[0].id.clone();

        r.play(Some(&profile_id));
        let pre_file = work.join("pre ran.txt");
        let game_file = work.join("profile ran.txt");
        assert!(pre_file.is_file() && game_file.is_file());
        let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        assert!(modified(&pre_file) <= modified(&game_file), "the pre-launch program finished before the game started");

        // An unknown profile is refused, and does not leave the game marked as running.
        assert!(r.ctx.launch_game_with(&r.id, Some("nope")).is_err());
        assert!(!r.ctx.snapshot().running.contains(&r.id));
        // Bad input is refused before anything is stored.
        let bad = LaunchCommandInput { exe_path: "C:\\Windows\\System32\\cmd.exe".into(), ..Default::default() };
        assert!(r.ctx.set_launch_options(&r.id, &[], Some(&bad)).is_err());
        assert_eq!(r.ctx.game(&r.id).unwrap().pre_launch.unwrap().exe_path, text(&tool));
    }

    #[test]
    fn a_shortcut_plays_through_fireplace_and_one_for_a_removed_game_explains_itself() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let fireplace = PathBuf::from(std::env::var("ComSpec").unwrap());
        let link = rig.ctx.shortcut_for(&rig.id, &fireplace).unwrap();
        assert_eq!(link.icon, Some((rig.exe.clone(), 0)), "the game's own icon");
        // Written into a temporary folder (never the real Desktop) and read back.
        let path = shortcuts::place_link(rig.tmp.path(), "Ember Tide", &link).unwrap();
        let back = shortcuts::read_link(&path).unwrap();
        assert!(shortcuts::same_file(&back.target, &fireplace), "{back:?}");
        assert_eq!(shortcuts::play_request(back.args.split(' ').map(String::from)), Some(rig.id.clone()));

        assert_eq!(rig.ctx.play_from_shortcut(&rig.id), ShortcutStart::Started);
        wait_until("the session to end", || !rig.running() && rig.backups().len() == 1);

        // No executable any more: the Steam icon, as an .ico Fireplace keeps.
        fs::create_dir_all(rig.ctx.art_dir(&rig.id)).unwrap();
        fs::write(rig.ctx.art_dir(&rig.id).join(crate::art::ArtKind::Icon.file_name()), jpeg(32, 32)).unwrap();
        fs::remove_file(&rig.exe).unwrap();
        let (ico, _) = rig.ctx.shortcut_for(&rig.id, &fireplace).unwrap().icon.unwrap();
        assert!(ico.starts_with(rig.ctx.data_dir()) && fs::read(&ico).unwrap().starts_with(&[0, 0, 1, 0]));

        rig.ctx.remove_game(&rig.id).unwrap();
        assert_eq!(rig.ctx.play_from_shortcut(&rig.id), ShortcutStart::Failed);
        let notices = rig.ctx.snapshot().notices;
        assert_eq!(notices.len(), 1);
        assert_eq!((notices[0].kind, notices[0].game_id.as_deref()), (SHORTCUT_FAILED, None));
        assert!(notices[0].message.contains("no longer in your library"), "{}", notices[0].message);
        assert!(!rig.ctx.data_dir().join("shortcut-icons").join(format!("{}.ico", rig.id)).exists(), "its shortcut icon goes with it");
    }

    /// What a start from a shortcut did about the tray and the window.
    #[derive(Default)]
    struct Shell {
        tray: AtomicBool,
        window: AtomicBool,
    }

    impl Shell {
        fn play(self: &Arc<Self>, claim: PlayClaim, ctx: &Arc<AppCtx>, id: &str) -> ShortcutStart {
            let (tray, window, ctx) = (self.clone(), self.clone(), ctx.clone());
            claim.play(id, move || tray.tray.store(true, Ordering::SeqCst), move || {
                window.window.store(true, Ordering::SeqCst);
                ctx.reopen();
            })
        }
    }

    fn exits(rig: &GameRig) -> usize {
        rig.ctx.would_exit.load(Ordering::SeqCst)
    }

    fn wait_for_session(rig: &GameRig) {
        wait_until("the session and its backup", || !rig.running() && rig.ctx.pending_work().is_none() && rig.ctx.game(&rig.id).unwrap().last_backup.is_some());
    }

    #[test]
    fn started_only_for_a_shortcut_fireplace_exits_after_the_session() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let claim = rig.ctx.claim_play(true).unwrap();
        assert!(rig.ctx.closing(), "set to exit before anything can open the window");
        // Work that ends meanwhile (an upload, say) does not end Fireplace under the claim.
        rig.ctx.exit_if_closing();
        assert_eq!(exits(&rig), 0);
        let shell = Arc::new(Shell::default());
        assert_eq!(shell.play(claim, &rig.ctx, &rig.id), ShortcutStart::Started);
        assert!(shell.tray.load(Ordering::SeqCst) && !shell.window.load(Ordering::SeqCst));
        wait_for_session(&rig);
        wait_until("the exit", || exits(&rig) >= 1);
        // On its way out: a game handed over now is refused, so the start that asked runs it.
        assert!(rig.ctx.claim_play(false).is_none());
    }

    #[test]
    fn opening_the_window_before_or_during_the_session_cancels_the_exit_for_good() {
        let rig = game_rig("Ember Tide", "/c ping -n 2 127.0.0.1 >nul", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        // Opened (a second start, the tray) before the game was even started.
        let claim = rig.ctx.claim_play(true).unwrap();
        rig.ctx.reopen();
        let shell = Arc::new(Shell::default());
        assert_eq!(shell.play(claim, &rig.ctx, &rig.id), ShortcutStart::Started);
        assert!(!shell.tray.load(Ordering::SeqCst) && !rig.ctx.tray_wanted(), "no tray icon over an open window");
        assert!(!rig.ctx.closing());
        wait_for_session(&rig);
        assert_eq!(exits(&rig), 0, "the window is open: stay");

        // Opened while the game runs.
        let claim = rig.ctx.claim_play(true).unwrap();
        let shell = Arc::new(Shell::default());
        assert_eq!(shell.play(claim, &rig.ctx, &rig.id), ShortcutStart::Started);
        assert!(shell.tray.load(Ordering::SeqCst) && rig.ctx.tray_wanted());
        rig.ctx.reopen();
        assert!(!rig.ctx.tray_wanted(), "no icon once the window is open");
        wait_until("the session", || !rig.running() && rig.ctx.pending_work().is_none());
        assert_eq!(exits(&rig), 0);
        assert!(rig.ctx.claim_play(false).is_some(), "still taking games from shortcuts");
    }

    #[test]
    fn a_shortcut_start_that_fails_opens_the_window_and_does_not_exit() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let claim = rig.ctx.claim_play(true).unwrap();
        let shell = Arc::new(Shell::default());
        assert_eq!(shell.play(claim, &rig.ctx, "no-such-game"), ShortcutStart::Failed);
        assert!(shell.window.load(Ordering::SeqCst) && !shell.tray.load(Ordering::SeqCst));
        assert!(!rig.ctx.closing());
        assert_eq!(exits(&rig), 0, "the window says why: stay");
        assert!(rig.ctx.pending_work().is_none(), "the claim was let go");
    }

    #[test]
    fn a_window_opened_as_the_last_work_ends_is_never_closed_under_it() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        // Set to exit, with a play claim as the last work.
        let claim = rig.ctx.claim_play(true).unwrap();
        // The window is being opened: its presence is held while the close is cancelled.
        let presence = rig.ctx.presence.lock().unwrap();
        let ending = std::thread::spawn(move || drop(claim));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(exits(&rig), 0, "the exit decision waits for the window's presence");
        rig.ctx.cancel_close();
        drop(presence);
        ending.join().unwrap();
        assert_eq!(exits(&rig), 0, "decided after the window opened: stay");
        assert!(rig.ctx.claim_play(false).is_some());
    }

    #[test]
    fn closing_the_window_with_work_pending_wants_the_tray_icon_and_opening_it_does_not() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let claim = rig.ctx.claim_play(false).unwrap();
        assert!(!rig.ctx.close_window(), "a game is being started: stay out of sight");
        assert!(rig.ctx.tray_wanted() && rig.ctx.closing());
        rig.ctx.reopen();
        assert!(!rig.ctx.tray_wanted() && !rig.ctx.closing());
        drop(claim);
        assert_eq!(exits(&rig), 0);
        assert!(rig.ctx.close_window(), "nothing pending: close now");
        assert!(!rig.ctx.tray_wanted(), "and no icon for a Fireplace on its way out");
    }
}
