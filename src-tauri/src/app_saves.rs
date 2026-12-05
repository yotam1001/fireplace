//! The save-protection features around backups: pin and label, browse and restore
//! single files, export, what changed between backups, the save folders' sizes,
//! setting a new PC up from the destination, the "newer save from another PC" check
//! before a launch, and backups during long play sessions.

use fireplace_core::backup::{BackupChange, BackupContents, ExportFormat, ExportOutcome, RestorableGame, RestorePick, LISTING_MAX_AGE};
use fireplace_core::model::MachineTag;
use serde::Deserialize;

use super::*;

/// How long the check before a launch waits for the destination to answer. After that
/// the game simply starts (the listing still arrives, for next time).
const NEWER_CHECK_WAIT: Duration = Duration::from_millis(2500);
/// At most this many lists of files are downloaded to say what changed between backups.
const CHANGES_FETCH_LIMIT: usize = 12;
/// At most this many game folders are looked at when setting up a new PC.
const RESTORABLE_LIMIT: usize = 200;

/// How backups during long sessions are timed. Tests shorten it.
#[derive(Debug, Clone, Copy)]
pub struct SessionTiming {
    /// How often a running game is looked at.
    pub poll: Duration,
    /// How long the save files must have been left alone before they are read.
    pub quiet: Duration,
    /// Time between backups; `None`: the setting's minutes.
    pub interval: Option<Duration>,
}

impl Default for SessionTiming {
    fn default() -> Self {
        SessionTiming { poll: Duration::from_secs(10), quiet: Duration::from_secs(60), interval: None }
    }
}

/// This PC's tag: a random id made the first time (kept in `<data>\machine.json`) and
/// the computer's name, read afresh at every start (a PC can be renamed).
pub fn load_machine(data_dir: &Path) -> MachineTag {
    load_machine_with(data_dir, machine_guid().as_deref())
}

/// [`load_machine`], given this Windows installation's `MachineGuid`. A hash of it is kept
/// beside the id: a data folder copied to another PC (or restored onto a reinstalled
/// one) then no longer matches, and that PC gets an id of its own, so that the backups
/// of the two are told apart. Without a `MachineGuid` the stored id is trusted as it is.
pub(crate) fn load_machine_with(data_dir: &Path, guid: Option<&str>) -> MachineTag {
    #[derive(Serialize, Deserialize)]
    struct Stored {
        id: String,
        /// Hash of the `MachineGuid` of the PC the id was made on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        windows: Option<String>,
    }
    let file = data_dir.join("machine.json");
    let here = guid.map(guid_hash);
    let stored = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Stored>(&b).ok())
        .filter(|s| MachineTag::sanitized(&s.id, "").is_some())
        .filter(|s| match (&s.windows, &here) {
            (Some(then), Some(now)) => then == now,
            _ => true,
        });
    let (id, write) = match stored {
        // An id made before the hash was kept: this is taken to be its PC, and noted.
        Some(s) => {
            let note = s.windows.is_none() && here.is_some();
            (s.id, note)
        }
        None => (new_machine_id(), true),
    };
    if write {
        if let Ok(json) = serde_json::to_vec(&Stored { id: id.clone(), windows: here }) {
            let _ = fireplace_core::fsutil::write_atomic(&file, &json);
        }
    }
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    MachineTag::sanitized(&id, &name).unwrap_or(MachineTag { id, name: String::new() })
}

/// What is kept of a `MachineGuid`: enough to tell PCs apart, never the id itself.
fn guid_hash(guid: &str) -> String {
    let text = format!("fireplace-machine:{}", guid.trim().to_ascii_lowercase());
    let (_, hash) = fireplace_core::snapshot::hash_reader(&mut text.as_bytes(), &mut |_| {}).expect("hashing bytes in memory cannot fail");
    hash[..16].to_string()
}

/// This Windows installation's id (`HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`).
fn machine_guid() -> Option<String> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY};
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the buffer and its size in bytes are passed together, and Windows writes
    // at most that many bytes into it.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..chars]);
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 64 random bits: plenty to tell one user's PCs apart, and short, since it is stored
/// with every backup.
fn new_machine_id() -> String {
    random_hex(8)
}

/// One save folder's size and when its newest file was written.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderStats {
    pub path: String,
    /// `path` with `%APPDATA%`-style tokens, for display.
    pub display_path: String,
    pub exists: bool,
    pub files: u64,
    pub bytes: u64,
    /// ISO time, when there is any file.
    pub last_modified: Option<String>,
}

/// The newest backup came from another PC and is newer than the saves here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewerSave {
    pub backup: BackupSummary,
    /// The other PC's name ("another PC" when it gave none).
    pub machine_name: String,
}

/// A game found at the destination, to set up again on this PC.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdoptInput {
    pub backup_key: String,
    #[serde(default)]
    pub name: String,
    /// Empty: saves only, the executable is chosen later.
    #[serde(default)]
    pub exe_path: String,
    /// The save folders as the backups record them (`%APPDATA%\...`).
    #[serde(default)]
    pub folders: Vec<String>,
}

impl AppCtx {
    /// A backup as the interface is told about it: the PC is named only when it is
    /// another one (the interface only ever says "from <PC>"), which keeps every
    /// listing of this PC's own backups as small as before.
    pub(crate) fn for_ui(&self, mut b: BackupSummary) -> BackupSummary {
        if b.machine.as_ref().is_some_and(|m| m.id == self.machine.id) {
            b.machine = None;
        }
        b
    }

    #[cfg(test)]
    pub fn machine_tag(&self) -> &MachineTag {
        &self.machine
    }

    /// Pin or unpin a backup, and set its label. A queued backup's upload is let finish
    /// first, so the note lands on the backup wherever it now is.
    pub fn set_backup_note(&self, id: &str, backup_id: &str, pinned: bool, label: &str) -> Result<BackupSummary> {
        let game = self.game(id)?;
        let _uploading = backup_id.starts_with(fireplace_core::provider::PENDING_PREFIX).then(|| self.begin_upload(id));
        let summary = self.with_ctx(None, |ctx| backup::set_backup_note(ctx, &game, backup_id, pinned, label))?;
        self.queue_changed();
        Ok(self.for_ui(summary))
    }

    pub fn backup_contents(&self, id: &str, backup_id: &str) -> Result<BackupContents> {
        let game = self.game(id)?;
        self.with_ctx(None, |ctx| backup::backup_contents(ctx, &game, backup_id))
    }

    pub fn restore_files(self: &Arc<Self>, id: &str, backup_id: &str, picks: &[RestorePick], confirmed: bool) -> Result<RestoreOutcome> {
        if picks.is_empty() {
            return Err(Error::validation("Choose at least one file to restore."));
        }
        self.restore_with(id, backup_id, Some(picks), confirmed)
    }

    /// Export a backup into a folder the user chose. The save folders are not touched,
    /// so the game may even be running.
    pub fn export_backup(&self, id: &str, backup_id: &str, dest: &str, format: ExportFormat) -> Result<ExportOutcome> {
        let game = self.game(id)?;
        let dest = fireplace_core::library::clean_export_folder(dest, &self.known)?;
        // Never into any game's save folder, however the path is written.
        let save_folders: Vec<String> = self.library.lock().unwrap().list().into_iter().flat_map(|g| g.save_folders).collect();
        backup::check_export_outside(Path::new(&dest), &save_folders)?;
        let _uploading = backup_id.starts_with(fireplace_core::provider::PENDING_PREFIX).then(|| self.begin_upload(id));
        let _working = Working::new(self);
        self.with_ctx(Some((id, "export")), |ctx| backup::export_backup(ctx, &game, backup_id, Path::new(&dest), format))
    }

    pub fn backup_changes(&self, id: &str) -> Result<Vec<BackupChange>> {
        let game = self.game(id)?;
        if game.save_folders.is_empty() {
            return Ok(Vec::new());
        }
        let mut changes = self.with_ctx(None, |ctx| backup::backup_changes(ctx, &game, CHANGES_FETCH_LIMIT));
        for c in &mut changes {
            if c.machine.as_ref().is_some_and(|m| m.id == self.machine.id) {
                c.machine = None;
            }
        }
        Ok(changes)
    }

    /// Size, file count and newest change of each save folder. Reads folder listings only.
    pub fn save_folder_stats(&self, id: &str) -> Result<Vec<FolderStats>> {
        let game = self.game(id)?;
        let tokens = self.known.token_env(paths::parent_dir(&game.exe_path).as_deref());
        Ok(game
            .save_folders
            .iter()
            .enumerate()
            .map(|(i, folder)| {
                let collected = archive::collect(&[(i as u32, PathBuf::from(folder))]).unwrap_or_default();
                let newest = collected.entries.iter().filter_map(|e| fs::metadata(&e.abs).ok()?.modified().ok()).max();
                FolderStats {
                    path: folder.clone(),
                    display_path: tokens.tokenize(folder),
                    exists: Path::new(folder).is_dir(),
                    files: collected.entries.len() as u64,
                    bytes: collected.entries.iter().map(|e| e.size).sum(),
                    last_modified: newest.map(|t| iso(DateTime::<Utc>::from(t))),
                }
            })
            .collect())
    }

    /// Games with backups at the destination that are not in the library.
    pub fn find_restorable_games(&self) -> Result<Vec<RestorableGame>> {
        let taken: Vec<String> = self.library.lock().unwrap().list().into_iter().map(|g| g.backup_key).collect();
        self.with_ctx(None, |ctx| backup::restorable_games(ctx, &taken, RESTORABLE_LIMIT))
    }

    /// Add a game found at the destination: it takes over its backups there, with the
    /// save folders they record (as they map onto this PC). Nothing is restored here;
    /// that is the normal restore, which the user starts.
    pub fn adopt_game(self: &Arc<Self>, input: &AdoptInput) -> Result<Game> {
        if input.folders.len() > 32 {
            return Err(Error::validation("Too many save folders."));
        }
        let exe = input.exe_path.trim();
        let folders: Vec<String> = backup::expand_folders(&self.known, exe, &input.folders).into_iter().flatten().collect();
        Self::check_backup_folder_outside(&folders, &self.settings().local_folder, "")?;
        let game = self.library.lock().unwrap().adopt(&input.name, &input.backup_key, exe, Utc::now())?;
        let game = if folders.is_empty() {
            game
        } else {
            let patched = self.library.lock().unwrap().update(&game.id, &GamePatch { save_folders: Some(folders), ..Default::default() });
            match patched {
                Ok(g) => g,
                Err(e) => {
                    let _ = self.library.lock().unwrap().remove(&game.id);
                    return Err(e);
                }
            }
        };
        let game = if game.exe_path.is_empty() { game } else { self.note_steam_app(game) };
        self.emit();
        self.auto_match(vec![game.id.clone()]);
        Ok(game)
    }

    /// Before a launch: is the newest backup from another PC, and newer than the saves
    /// here? Answers from the listing of the last few minutes when there is one, else
    /// asks the destination for at most [`NEWER_CHECK_WAIT`]. Unreachable, slow or not
    /// set up: no answer, and the game starts as usual. Never restores anything.
    pub fn check_newer_save(self: &Arc<Self>, id: &str) -> Result<Option<NewerSave>> {
        let game = self.game(id)?;
        if game.save_folders.is_empty() || !Self::destination_ready(&self.settings(), &self.drive_status()) {
            return Ok(None);
        }
        let key = game.backup_key.clone();
        let mut view = self.views.get(&key, LISTING_MAX_AGE);
        if view.is_none() {
            let (tx, rx) = mpsc::channel();
            let ctx = Arc::clone(self);
            let listed = game.clone();
            std::thread::spawn(move || {
                // Fills the remembered listing, which is what is read below.
                let _ = ctx.with_ctx(None, |c| backup::backups_overview(c, &listed, false));
                let _ = tx.send(());
            });
            if rx.recv_timeout(NEWER_CHECK_WAIT).is_err() {
                return Ok(None);
            }
            view = self.views.get(&key, LISTING_MAX_AGE);
        }
        let Some(view) = view else { return Ok(None) };
        let found = self.with_ctx(None, |ctx| backup::newer_from_elsewhere(ctx, &game, &self.machine.id, &view.backups))?;
        Ok(found.map(|backup| {
            let machine_name = backup.machine.as_ref().map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "another PC".into());
            NewerSave { backup, machine_name }
        }))
    }

    pub fn set_session_timing(&self, timing: SessionTiming) {
        *self.session_timing.lock().unwrap() = timing;
    }

    /// While the game runs, back its saves up every so often (when the setting is on):
    /// only once they have been left alone for a while, and only if not one of them
    /// changed while they were read. Ends with the game.
    pub(crate) fn watch_session(self: &Arc<Self>, id: &str, exited: Arc<AtomicBool>) {
        let ctx = Arc::downgrade(self);
        let id = id.to_string();
        std::thread::spawn(move || {
            let mut last = Instant::now();
            loop {
                let Some(app) = ctx.upgrade() else { return };
                let timing = *app.session_timing.lock().unwrap();
                drop(app);
                // Sleep in short steps, so the thread ends soon after the game does.
                let mut slept = Duration::ZERO;
                while slept < timing.poll {
                    if exited.load(Ordering::SeqCst) {
                        return;
                    }
                    let step = Duration::from_millis(250).min(timing.poll - slept);
                    std::thread::sleep(step);
                    slept += step;
                }
                if exited.load(Ordering::SeqCst) {
                    return;
                }
                let Some(app) = ctx.upgrade() else { return };
                let settings = app.settings();
                let interval = timing.interval.unwrap_or(Duration::from_secs(u64::from(settings.session_backup_minutes.max(1)) * 60));
                if !settings.session_backups || last.elapsed() < interval {
                    if !settings.session_backups {
                        last = Instant::now();
                    }
                    continue;
                }
                let Ok(game) = app.game(&id) else { return };
                if game.save_folders.is_empty() {
                    continue;
                }
                // Quiet: nothing written for a while (a game mid-save is left alone).
                let quiet = backup::saves_last_changed(&game).is_none_or(|t| t.elapsed().unwrap_or_default() >= timing.quiet);
                if !quiet {
                    continue;
                }
                let outcome = app.backup(&id, BackupKind::Session);
                // Tried again after another interval whatever happened; an error is on the game's status.
                if !matches!(&outcome, Err(e) if e.to_string() == Self::BUSY_MESSAGE) {
                    last = Instant::now();
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "saves_tests.rs"]
mod tests;
