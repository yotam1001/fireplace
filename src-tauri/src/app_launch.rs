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
}

#[cfg(test)]
mod tests {
    use super::*;
    use fireplace_core::oauth::MemorySecretStore;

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

    struct Rig {
        tmp: tempfile::TempDir,
        ctx: Arc<AppCtx>,
        exe: PathBuf,
        saves: PathBuf,
        id: String,
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// A game whose "executable" is a copy of cmd.exe running `args`, backed up to a
    /// local folder.
    fn rig(args: &str) -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let saves = home.join("AppData").join("Roaming").join("Studio").join("Game");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("slot1.sav"), b"level 1").unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir_all(&dest).unwrap();
        let game_dir = tmp.path().join("games").join("Game");
        fs::create_dir_all(&game_dir).unwrap();
        let exe = game_dir.join("game.exe");
        fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();
        let known = KnownDirs {
            user_profile: Some(text(&home)),
            app_data: Some(text(&home.join("AppData").join("Roaming"))),
            local_app_data: Some(text(&home.join("AppData").join("Local"))),
            documents: Some(text(&home.join("Documents"))),
            system_root: std::env::var("SystemRoot").ok(),
            ..Default::default()
        };
        let http: Arc<dyn HttpClient> = Arc::new(fireplace_core::artwork::testing::MockSteam::new());
        let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known, http, Arc::new(MemorySecretStore::default())));
        let patch = SettingsPatch { auto_artwork: Some(false), destination: Some(Destination::Local), local_folder: Some(text(&dest)), ..Default::default() };
        ctx.update_settings(&patch).unwrap();
        let game = ctx
            .add_game(&GameInput { name: "Game".into(), exe_path: text(&exe), args: Some(args.into()), cwd: None, save_folders: Some(vec![text(&saves)]) })
            .unwrap();
        Rig { tmp, ctx, exe, saves, id: game.id }
    }

    impl Rig {
        /// Launch, then wait for the game to exit and its exit backup to finish.
        fn play(&self, profile: Option<&str>) {
            self.ctx.launch_game_with(&self.id, profile).unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let state = self.ctx.snapshot();
                if !state.running.contains(&self.id) && !state.busy.contains(&self.id) && self.ctx.artwork_pending.load(Ordering::SeqCst) == 0 {
                    let backups = self.kinds();
                    // The exit backup has been recorded once the status is newer than the launch.
                    if self.ctx.game(&self.id).unwrap().last_backup.is_some() && !backups.is_empty() {
                        break;
                    }
                }
                assert!(Instant::now() < deadline, "the game never finished");
                std::thread::sleep(Duration::from_millis(25));
            }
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
}
