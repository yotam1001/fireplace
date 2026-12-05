//! The one small interface every backup destination implements, plus the local-folder
//! destination and the on-disk queue for backups that could not be uploaded yet.

use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::read_manifest;
use crate::error::{Error, Result};
use crate::fsutil::{move_file, random_hex};
use crate::library::is_valid_backup_key;
use crate::model::{BackupFormat, BackupKind, BackupSummary, MachineTag};
use crate::snapshot::{is_blob_name, is_snapshot_name, list_blob_dir, read_snapshot, BLOBS_DIR, SNAPSHOT_SUFFIX};

/// The few facts about a backup that every destination must be able to list cheaply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupMeta {
    pub created_at: String,
    pub kind: BackupKind,
    pub hash: String,
    pub file_count: u64,
    pub total_bytes: u64,
    /// Incremental backups only: compressed size of every blob the backup needs.
    pub stored_bytes: u64,
    /// Incremental backups only: compressed size of the blobs it added when stored.
    pub added_bytes: u64,
    /// Pinned by the user: retention never removes it.
    pub pinned: bool,
    /// The user's label for it; empty when none.
    pub label: String,
    /// The PC that made it, when it says.
    pub machine: Option<MachineTag>,
    /// Queued backups only: it can never be sent whole (see [`QueueInfo::incomplete`]).
    pub incomplete: bool,
}

/// What the user can say about one backup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupNote {
    pub pinned: bool,
    pub label: String,
}

/// The longest label a backup can have (it is stored beside the backup, and Google Drive
/// keeps at most 124 bytes per property).
pub const MAX_LABEL_CHARS: usize = 40;

/// A label as the user typed it, trimmed, or why it cannot be used.
pub fn clean_label(label: &str) -> Result<String> {
    let label = label.trim();
    if label.chars().count() > MAX_LABEL_CHARS || label.len() > 110 || label.chars().any(char::is_control) {
        return Err(Error::validation(format!("A label can be at most {MAX_LABEL_CHARS} characters, on one line.")));
    }
    Ok(label.to_string())
}

/// One content blob at a destination (see [`crate::snapshot`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBlob {
    /// SHA-256 of the uncompressed content.
    pub hash: String,
    /// Opaque id understood by the provider that returned it.
    pub id: String,
    /// Size as stored (compressed).
    pub size: u64,
    /// When it arrived at the destination, as far as the destination can say (Drive's
    /// `createdTime`; the later of a file's creation and last-write time in a folder).
    /// `None`: not known, so it is treated as new and never collected.
    pub stored_at: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBackup {
    /// Opaque id understood by the provider that returned it.
    pub id: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub meta: BackupMeta,
}

impl StoredBackup {
    /// An incremental backup (a snapshot manifest plus shared blobs), not a zip.
    pub fn is_snapshot(&self) -> bool {
        is_snapshot_name(&self.file_name)
    }

    pub fn summary(&self, pending: bool) -> BackupSummary {
        let snapshot = self.is_snapshot();
        BackupSummary {
            id: self.id.clone(),
            file_name: self.file_name.clone(),
            size_bytes: self.size_bytes,
            created_at: self.meta.created_at.clone(),
            kind: self.meta.kind,
            hash: self.meta.hash.clone(),
            file_count: self.meta.file_count,
            total_bytes: self.meta.total_bytes,
            pending,
            format: if snapshot { BackupFormat::Snapshot } else { BackupFormat::Zip },
            added_bytes: if snapshot { self.meta.added_bytes } else { self.size_bytes },
            pinned: self.meta.pinned,
            label: self.meta.label.clone(),
            machine: self.meta.machine.clone(),
            incomplete: self.meta.incomplete,
        }
    }
}

/// A place backups can live. `game_key` is a validated folder name (see
/// [`is_valid_backup_key`]); each game's backups are kept apart under it.
pub trait BackupProvider: Send + Sync {
    /// Short label for messages, e.g. "Google Drive".
    fn label(&self) -> &'static str;
    fn list(&self, game_key: &str) -> Result<Vec<StoredBackup>>;
    fn upload(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta) -> Result<StoredBackup>;
    fn download(&self, game_key: &str, id: &str, dest: &Path) -> Result<()>;
    fn remove(&self, game_key: &str, id: &str) -> Result<()>;

    /// Every content blob stored for the game, in one listing.
    fn list_blobs(&self, game_key: &str) -> Result<Vec<StoredBlob>>;
    /// Store one blob, named `hash`, from the local file `path`.
    fn upload_blob(&self, game_key: &str, hash: &str, path: &Path) -> Result<StoredBlob>;
    fn download_blob(&self, game_key: &str, blob: &StoredBlob, dest: &Path) -> Result<()>;
    fn remove_blob(&self, game_key: &str, blob: &StoredBlob) -> Result<()>;

    /// Pin or unpin one backup, and set its label.
    fn set_note(&self, _game_key: &str, _id: &str, _note: &BackupNote) -> Result<()> {
        Err(Error::validation("This destination cannot pin backups."))
    }

    /// Everything the game's stored backups need, for deciding which blobs may be
    /// deleted: unlike [`list`](Self::list), this fails if anything that looks like a
    /// backup cannot be read, rather than leaving it out. Returns the backups (as `list`
    /// does) and the blobs needed by files that look like backups but are not listed as
    /// one (a copy being written, a sync client's conflict copy).
    fn list_for_cleanup(&self, game_key: &str) -> Result<(Vec<StoredBackup>, std::collections::BTreeSet<String>)> {
        Ok((self.list(game_key)?, Default::default()))
    }

    /// The names of the game folders at the destination (each a [`is_valid_backup_key`]).
    fn list_game_keys(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Store several blobs, calling `progress(bytes sent, bytes in all)` on the way.
    /// Stops at the first failure.
    fn upload_blobs(&self, game_key: &str, blobs: &[(String, PathBuf)], progress: &dyn Fn(u64, u64)) -> Result<Vec<StoredBlob>> {
        let total: u64 = blobs.iter().map(|(_, p)| fs::metadata(p).map(|m| m.len()).unwrap_or(0)).sum();
        let mut done = 0u64;
        progress(0, total);
        let mut out = Vec::with_capacity(blobs.len());
        for (hash, path) in blobs {
            let stored = self.upload_blob(game_key, hash, path)?;
            done += fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            progress(done, total);
            out.push(stored);
        }
        Ok(out)
    }

    /// [`upload`](Self::upload), calling `progress(bytes sent, bytes in all)` on the
    /// way. Destinations that cannot tell report the start and the end.
    fn upload_reporting(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta, progress: &dyn Fn(u64, u64)) -> Result<StoredBackup> {
        let total = fs::metadata(zip_path).map(|m| m.len()).unwrap_or(0);
        progress(0, total);
        let stored = self.upload(game_key, file_name, zip_path, meta)?;
        progress(total, total);
        Ok(stored)
    }

    /// [`download`](Self::download), calling `progress(bytes received, bytes in all)`;
    /// a total of 0 means the size is not known in advance.
    fn download_reporting(&self, game_key: &str, id: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<()> {
        progress(0, 0);
        self.download(game_key, id, dest)?;
        let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        progress(size, size);
        Ok(())
    }
}

/// `20260102T030405Z_manual_ab12cd34.zip` (a zip backup) or
/// `20260102T030405Z_manual_ab12cd34.snapshot.json` (an incremental one), and nothing fancier.
pub fn is_backup_file_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".zip").or_else(|| name.strip_suffix(SNAPSHOT_SUFFIX)) else { return false };
    !stem.is_empty()
        && stem.len() <= 120
        && stem.as_bytes()[0].is_ascii_alphanumeric()
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !stem.contains("..")
}

pub fn check_backup_file_name(name: &str) -> Result<()> {
    if is_backup_file_name(name) {
        Ok(())
    } else {
        Err(Error::validation("Invalid backup file name."))
    }
}

pub fn check_game_key(key: &str) -> Result<()> {
    if is_valid_backup_key(key) {
        Ok(())
    } else {
        Err(Error::validation("Invalid backup folder name."))
    }
}

pub fn check_blob_name(hash: &str) -> Result<()> {
    if is_blob_name(hash) {
        Ok(())
    } else {
        Err(Error::validation("Invalid stored file name."))
    }
}

/// The listing facts of a backup file on disk: from the manifest inside a zip, or from
/// a snapshot manifest. `None` for anything that is not a readable backup of ours.
fn read_backup_file(path: &Path, name: &str) -> Option<(BackupMeta, u64)> {
    if is_snapshot_name(name) {
        let m = read_snapshot(path).ok()?;
        let stored = m.stored_bytes;
        return Some((m.meta(), stored));
    }
    let size = fs::metadata(path).ok()?.len();
    let m = read_manifest(path).ok()?;
    Some((BackupMeta { created_at: m.created_at, kind: m.kind, hash: m.hash, file_count: m.file_count, total_bytes: m.total_bytes, ..Default::default() }, size))
}

/// Where a backup's pin and label are kept in a folder: a small file beside it (the
/// backup itself never changes once stored).
fn note_path(backup: &Path) -> PathBuf {
    let mut name = backup.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(NOTE_SUFFIX);
    backup.with_file_name(name)
}

/// Ending of the file beside a backup that holds its pin and label.
pub const NOTE_SUFFIX: &str = ".note.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteFile {
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    label: String,
}

fn read_note(path: &Path) -> Option<BackupNote> {
    let bytes = fs::read(path).ok().filter(|b| b.len() <= 4096)?;
    let note: NoteFile = serde_json::from_slice(&bytes).ok()?;
    Some(BackupNote { pinned: note.pinned, label: clean_label(&note.label).unwrap_or_default() })
}

/// Write (or, for an empty note, remove) the note beside a backup file.
fn write_note(backup: &Path, note: &BackupNote) -> Result<()> {
    let path = note_path(backup);
    if !note.pinned && note.label.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let json = serde_json::to_vec(&NoteFile { pinned: note.pinned, label: note.label.clone() })?;
    crate::fsutil::write_atomic(&path, &json)
}

fn list_backup_dir(dir: &Path, id_prefix: &str) -> Result<Vec<StoredBackup>> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_backup_file_name(&name) {
            continue;
        }
        // Not one of ours, or still being synced: leave it alone.
        let Some((mut meta, size_bytes)) = read_backup_file(&entry.path(), &name) else { continue };
        if let Some(note) = read_note(&note_path(&entry.path())) {
            meta.pinned = note.pinned;
            meta.label = note.label;
        }
        out.push(StoredBackup { id: format!("{id_prefix}{name}"), file_name: name, size_bytes, meta });
    }
    Ok(out)
}

/// A file name that may hold a snapshot manifest, however a sync client or an
/// interrupted copy has dressed it up (`... (1).snapshot.json`,
/// `.name.snapshot.json.ab12.partial`), but not the note kept beside one.
fn looks_like_snapshot(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains(".snapshot") && (lower.ends_with(".json") || lower.ends_with(".partial")) && !lower.ends_with(NOTE_SUFFIX)
}

/// How long a copy left half-written by an interrupted [`LocalFolderProvider`] upload
/// may stay unreadable before it is taken for the dead leftover it is.
const DEAD_PARTIAL_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// [`BackupProvider::list_for_cleanup`] for a folder: every entry is looked at, and every
/// one that may hold a manifest must be read. Only a `.partial` copy that is unreadable
/// and over a day old is passed over: an upload renames its copy the moment it is
/// written, so such a file can never become a backup. Readable zip backups are listed
/// too (the listing is also what is shown afterwards); an unreadable one is passed over,
/// since a zip holds its own files and needs no blob. `game_key` names the folder, for
/// saying which file stopped the clean-up.
fn list_backup_dir_strictly(dir: &Path, game_key: &str) -> Result<(Vec<StoredBackup>, std::collections::BTreeSet<String>)> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    };
    let unreadable = |name: &str| Error::UnreadableBackup(format!("{game_key}/{name}"));
    let mut listed = Vec::new();
    let mut extra = std::collections::BTreeSet::new();
    for entry in read {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if is_backup_file_name(&name) {
            let Some((mut meta, size_bytes)) = read_backup_file(&path, &name) else {
                if !is_snapshot_name(&name) {
                    continue;
                }
                return Err(unreadable(&name));
            };
            if let Some(note) = read_note(&note_path(&path)) {
                meta.pinned = note.pinned;
                meta.label = note.label;
            }
            listed.push(StoredBackup { id: name.clone(), file_name: name, size_bytes, meta });
        } else if looks_like_snapshot(&name) {
            match read_snapshot(&path) {
                Ok(m) => extra.extend(m.blob_hashes()),
                Err(_) if name.to_ascii_lowercase().ends_with(".partial") && age_of(&path).is_some_and(|age| age >= DEAD_PARTIAL_AGE) => {}
                Err(_) => return Err(unreadable(&name)),
            }
        }
    }
    Ok((listed, extra))
}

/// How long ago a file was last created or written, whichever is later.
fn age_of(path: &Path) -> Option<std::time::Duration> {
    stored_at(&fs::metadata(path).ok()?).and_then(|t| t.elapsed().ok())
}

/// When a file arrived: the later of its creation and last-write times (a copy keeps
/// the last-write time of its source, but is created anew).
fn stored_at(meta: &fs::Metadata) -> Option<std::time::SystemTime> {
    match (meta.created().ok(), meta.modified().ok()) {
        (Some(c), Some(m)) => Some(c.max(m)),
        (c, m) => c.or(m),
    }
}

/// Stores backups as plain zip files under `<root>\<game>\`. Point it at a folder synced
/// by a cloud client to get cloud backup without any API setup.
pub struct LocalFolderProvider {
    root: PathBuf,
}

impl LocalFolderProvider {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(Error::validation("Backup folder must be an absolute path."));
        }
        Ok(LocalFolderProvider { root })
    }

    /// The folder was chosen while it existed, so a missing root means the drive it
    /// lives on is not there right now. That must not look like "no backups yet".
    fn check_root(&self) -> Result<()> {
        if self.root.is_dir() {
            Ok(())
        } else {
            Err(Error::Unreachable(format!(
                "The backup folder \"{}\" can't be reached. If it is on a removable or network drive, connect it.",
                self.root.display()
            )))
        }
    }

    fn write_failed(&self, e: std::io::Error) -> Error {
        Error::Unreachable(format!("Could not write to the backup folder \"{}\": {e}", self.root.display()))
    }

    fn file_path(&self, game_key: &str, id: &str) -> Result<PathBuf> {
        check_game_key(game_key)?;
        check_backup_file_name(id)?;
        Ok(self.root.join(game_key).join(id))
    }

    fn blob_path(&self, game_key: &str, hash: &str) -> Result<PathBuf> {
        check_game_key(game_key)?;
        check_blob_name(hash)?;
        Ok(self.root.join(game_key).join(BLOBS_DIR).join(hash))
    }

    /// Copy a file into the destination. From the first write on, every failure is about
    /// the destination (unplugged, full, read-only), so the caller keeps the backup in
    /// the local queue instead of dropping it.
    fn copy_in(&self, from: &Path, dest: &Path) -> Result<()> {
        let dir = dest.parent().expect("joined path has a parent");
        let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        fs::create_dir_all(dir).map_err(|e| self.write_failed(e))?;
        // Copy under a temporary name first so sync clients never see a half-written file.
        let partial = dir.join(format!(".{name}.{}.partial", random_hex(4)));
        let copied = fs::copy(from, &partial).and_then(|_| fs::rename(&partial, dest));
        if let Err(e) = copied {
            let _ = fs::remove_file(&partial);
            return Err(self.write_failed(e));
        }
        Ok(())
    }
}

impl BackupProvider for LocalFolderProvider {
    fn label(&self) -> &'static str {
        "the backup folder"
    }

    fn list(&self, game_key: &str) -> Result<Vec<StoredBackup>> {
        check_game_key(game_key)?;
        self.check_root()?;
        list_backup_dir(&self.root.join(game_key), "")
    }

    fn upload(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta) -> Result<StoredBackup> {
        let dest = self.file_path(game_key, file_name)?;
        // A problem with the zip itself is not the destination's fault.
        let file_size = fs::metadata(zip_path)?.len();
        self.check_root()?;
        self.copy_in(zip_path, &dest)?;
        if meta.pinned || !meta.label.is_empty() {
            // Best effort: the backup is stored either way.
            let _ = write_note(&dest, &BackupNote { pinned: meta.pinned, label: meta.label.clone() });
        }
        let size_bytes = if is_snapshot_name(file_name) { meta.stored_bytes } else { file_size };
        Ok(StoredBackup { id: file_name.into(), file_name: file_name.into(), size_bytes, meta: meta.clone() })
    }

    fn list_for_cleanup(&self, game_key: &str) -> Result<(Vec<StoredBackup>, std::collections::BTreeSet<String>)> {
        check_game_key(game_key)?;
        self.check_root()?;
        list_backup_dir_strictly(&self.root.join(game_key), game_key)
    }

    fn list_blobs(&self, game_key: &str) -> Result<Vec<StoredBlob>> {
        check_game_key(game_key)?;
        self.check_root()?;
        let dir = self.root.join(game_key).join(BLOBS_DIR);
        let found = list_blob_dir(&dir)?;
        Ok(found
            .into_iter()
            .map(|(hash, size)| {
                let stored_at = fs::metadata(dir.join(&hash)).ok().and_then(|m| stored_at(&m));
                StoredBlob { id: hash.clone(), hash, size, stored_at }
            })
            .collect())
    }

    fn upload_blob(&self, game_key: &str, hash: &str, path: &Path) -> Result<StoredBlob> {
        let dest = self.blob_path(game_key, hash)?;
        let size = fs::metadata(path)?.len();
        self.check_root()?;
        if !dest.is_file() {
            self.copy_in(path, &dest)?;
        }
        Ok(StoredBlob { hash: hash.into(), id: hash.into(), size, stored_at: Some(std::time::SystemTime::now()) })
    }

    fn download_blob(&self, game_key: &str, blob: &StoredBlob, dest: &Path) -> Result<()> {
        let source = self.blob_path(game_key, &blob.id)?;
        self.check_root()?;
        fs::copy(source, dest)?;
        Ok(())
    }

    fn remove_blob(&self, game_key: &str, blob: &StoredBlob) -> Result<()> {
        let path = self.blob_path(game_key, &blob.id)?;
        self.check_root()?;
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn download(&self, game_key: &str, id: &str, dest: &Path) -> Result<()> {
        let source = self.file_path(game_key, id)?;
        self.check_root()?;
        fs::copy(source, dest)?;
        Ok(())
    }

    fn remove(&self, game_key: &str, id: &str) -> Result<()> {
        let path = self.file_path(game_key, id)?;
        self.check_root()?;
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => {
                let _ = fs::remove_file(note_path(&path));
                Ok(())
            }
        }
    }

    fn set_note(&self, game_key: &str, id: &str, note: &BackupNote) -> Result<()> {
        let path = self.file_path(game_key, id)?;
        self.check_root()?;
        if !path.is_file() {
            return Err(Error::validation("Backup not found."));
        }
        let note = BackupNote { pinned: note.pinned, label: clean_label(&note.label)? };
        write_note(&path, &note).map_err(|e| match e {
            Error::Io(io) => self.write_failed(io),
            other => other,
        })
    }

    fn list_game_keys(&self) -> Result<Vec<String>> {
        self.check_root()?;
        let mut keys: Vec<String> = fs::read_dir(&self.root)?
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|k| is_valid_backup_key(k))
            .collect();
        keys.sort();
        Ok(keys)
    }
}

/// Stands in while no destination has been chosen. Every call fails with the same
/// "not set up" error, which makes new backups wait in the local queue.
pub struct Unconfigured {
    label: &'static str,
    message: String,
}

impl Unconfigured {
    pub fn new(label: &'static str, message: impl Into<String>) -> Self {
        Unconfigured { label, message: message.into() }
    }

    fn error(&self) -> Error {
        Error::NotConfigured(self.message.clone())
    }
}

impl BackupProvider for Unconfigured {
    fn label(&self) -> &'static str {
        self.label
    }
    fn list(&self, _: &str) -> Result<Vec<StoredBackup>> {
        Err(self.error())
    }
    fn upload(&self, _: &str, _: &str, _: &Path, _: &BackupMeta) -> Result<StoredBackup> {
        Err(self.error())
    }
    fn download(&self, _: &str, _: &str, _: &Path) -> Result<()> {
        Err(self.error())
    }
    fn remove(&self, _: &str, _: &str) -> Result<()> {
        Err(self.error())
    }
    fn list_blobs(&self, _: &str) -> Result<Vec<StoredBlob>> {
        Err(self.error())
    }
    fn upload_blob(&self, _: &str, _: &str, _: &Path) -> Result<StoredBlob> {
        Err(self.error())
    }
    fn download_blob(&self, _: &str, _: &StoredBlob, _: &Path) -> Result<()> {
        Err(self.error())
    }
    fn remove_blob(&self, _: &str, _: &StoredBlob) -> Result<()> {
        Err(self.error())
    }
    fn set_note(&self, _: &str, _: &str, _: &BackupNote) -> Result<()> {
        Err(self.error())
    }
    fn list_game_keys(&self) -> Result<Vec<String>> {
        Err(self.error())
    }
}

pub const PENDING_PREFIX: &str = "pending:";

/// Ending of the empty file beside a queued backup that can never be sent whole (content
/// it needs is gone everywhere). It stays queued for what it does have, and is not sent.
pub const INCOMPLETE_SUFFIX: &str = ".incomplete";

/// Ending of the file beside a queued backup that names the destination whose stored
/// files it counts on (see [`crate::backup::BackupContext::destination`]).
pub const DESTINATION_SUFFIX: &str = ".destination";

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Finished backups waiting for the destination to become reachable again. Lives in the
/// app data folder as `<root>\<game key>\<file>` (a zip, or a snapshot manifest), with
/// the blobs that queued snapshots need and the destination may not have yet in
/// `<root>\<game key>\blobs\`, shared between them.
pub struct PendingQueue {
    root: PathBuf,
}

impl PendingQueue {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        PendingQueue { root: root.into() }
    }

    pub fn path(&self, game_key: &str, file_name: &str) -> Result<PathBuf> {
        check_game_key(game_key)?;
        check_backup_file_name(file_name)?;
        Ok(self.root.join(game_key).join(file_name))
    }

    /// Where queued snapshots of the game keep their blobs.
    pub fn blobs_dir(&self, game_key: &str) -> Result<PathBuf> {
        check_game_key(game_key)?;
        Ok(self.root.join(game_key).join(BLOBS_DIR))
    }

    pub fn blob_path(&self, game_key: &str, hash: &str) -> Result<PathBuf> {
        check_blob_name(hash)?;
        Ok(self.blobs_dir(game_key)?.join(hash))
    }

    /// Every blob needed by a snapshot queued for the game. Fails if any queued snapshot
    /// cannot be read, so that nothing it might need is mistaken for garbage.
    pub fn needed_blobs(&self, game_key: &str) -> Result<std::collections::BTreeSet<String>> {
        check_game_key(game_key)?;
        let mut needed = std::collections::BTreeSet::new();
        let read = match fs::read_dir(self.root.join(game_key)) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(needed),
            Err(e) => return Err(e.into()),
        };
        for entry in read {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_backup_file_name(&name) && is_snapshot_name(&name) {
                needed.extend(read_snapshot(&entry.path())?.blob_hashes());
            }
        }
        Ok(needed)
    }

    /// Delete the game's queued blobs that no queued snapshot needs any more, and the
    /// game's folder once nothing is left in it. Call with the game locked
    /// ([`crate::snapshot::lock_game`]). If any queued snapshot cannot be read, nothing
    /// is deleted: its blobs might be among them.
    pub fn collect_garbage(&self, game_key: &str) -> Result<()> {
        let dir = self.root.join(game_key);
        let blobs = self.blobs_dir(game_key)?;
        let needed = self.needed_blobs(game_key)?;
        if let Ok(read) = fs::read_dir(&blobs) {
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // Unneeded blobs, and the remains of a blob whose writing was cut short.
                if (is_blob_name(&name) && !needed.contains(&name)) || name.starts_with(".tmp-") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        // Markers left beside a backup that is gone (a delete cut short, or an older
        // version that did not remove them).
        if let Ok(read) = fs::read_dir(&dir) {
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let of = name.strip_suffix(INCOMPLETE_SUFFIX).or_else(|| name.strip_suffix(DESTINATION_SUFFIX));
                if of.is_some_and(|b| is_backup_file_name(b) && !dir.join(b).is_file()) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(&blobs);
        let _ = fs::remove_dir(&dir);
        Ok(())
    }

    /// Take ownership of a finished zip.
    pub fn enqueue(&self, game_key: &str, file_name: &str, zip_path: &Path) -> Result<()> {
        Ok(move_file(zip_path, &self.path(game_key, file_name)?)?)
    }

    /// Queued backups for one game; ids carry [`PENDING_PREFIX`].
    pub fn list(&self, game_key: &str) -> Result<Vec<StoredBackup>> {
        check_game_key(game_key)?;
        let dir = self.root.join(game_key);
        let mut list = list_backup_dir(&dir, PENDING_PREFIX)?;
        for b in &mut list {
            b.meta.incomplete = beside(&dir.join(&b.file_name), INCOMPLETE_SUFFIX).is_file();
        }
        Ok(list)
    }

    /// Mark a queued backup as never to be sent: content it needs is gone everywhere.
    /// It stays, for the files it does have.
    pub fn mark_incomplete(&self, game_key: &str, file_name: &str) -> Result<()> {
        let path = self.path(game_key, file_name)?;
        if !path.is_file() {
            return Err(Error::validation("Backup not found."));
        }
        crate::fsutil::write_atomic(&beside(&path, INCOMPLETE_SUFFIX), b"")
    }

    /// Record which destination's stored files a queued backup counts on.
    pub fn set_destination(&self, game_key: &str, file_name: &str, destination: &str) -> Result<()> {
        let path = self.path(game_key, file_name)?;
        crate::fsutil::write_atomic(&beside(&path, DESTINATION_SUFFIX), destination.as_bytes())
    }

    /// The destination a queued backup counts on, as recorded; `None` when not known.
    pub fn destination(&self, game_key: &str, file_name: &str) -> Option<String> {
        let path = self.path(game_key, file_name).ok()?;
        let bytes = fs::read(beside(&path, DESTINATION_SUFFIX)).ok().filter(|b| b.len() <= 4096)?;
        String::from_utf8(bytes).ok().filter(|d| !d.is_empty())
    }

    pub fn game_keys(&self) -> Vec<String> {
        let Ok(read) = fs::read_dir(&self.root) else { return Vec::new() };
        let mut keys: Vec<String> = read
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|k| is_valid_backup_key(k))
            .collect();
        keys.sort();
        keys
    }

    pub fn count(&self) -> usize {
        self.stats().values().map(|(count, _)| count).sum()
    }

    /// `(number of queued backups, their size in bytes)` per game key, the blobs kept
    /// for queued snapshots included. Reads folder listings only; no backup is opened,
    /// so this stays cheap however much is queued.
    pub fn stats(&self) -> std::collections::BTreeMap<String, (usize, u64)> {
        let mut out = std::collections::BTreeMap::new();
        for key in self.game_keys() {
            let Ok(read) = fs::read_dir(self.root.join(&key)) else { continue };
            let (mut count, mut bytes) = (0usize, 0u64);
            let mut files = std::collections::BTreeSet::new();
            let mut incomplete = std::collections::BTreeSet::new();
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_backup_file_name(&name) {
                    count += 1;
                    bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                    files.insert(name);
                } else if let Some(of) = name.strip_suffix(INCOMPLETE_SUFFIX).filter(|b| is_backup_file_name(b)) {
                    incomplete.insert(of.to_string());
                }
            }
            // Backups that will never be sent are not waiting for anything. A marker
            // whose backup is gone stands for nothing.
            let count = count - incomplete.intersection(&files).count();
            if count > 0 {
                bytes += list_blob_dir(&self.root.join(&key).join(BLOBS_DIR)).map(|b| b.values().sum()).unwrap_or(0);
                out.insert(key, (count, bytes));
            }
        }
        out
    }

    /// Pin, unpin or label a queued backup; it keeps that when it is uploaded.
    pub fn set_note(&self, game_key: &str, file_name: &str, note: &BackupNote) -> Result<()> {
        let path = self.path(game_key, file_name)?;
        if !path.is_file() {
            return Err(Error::validation("Backup not found."));
        }
        let note = BackupNote { pinned: note.pinned, label: clean_label(&note.label)? };
        write_note(&path, &note)
    }

    pub fn remove(&self, game_key: &str, file_name: &str) -> Result<()> {
        let path = self.path(game_key, file_name)?;
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {
                let _ = fs::remove_file(note_path(&path));
                let _ = fs::remove_file(beside(&path, INCOMPLETE_SUFFIX));
                let _ = fs::remove_file(beside(&path, DESTINATION_SUFFIX));
            }
        }
        // Drop the game's folder once it is empty; ignore "not empty". Blobs left for
        // queued snapshots are tidied by `collect_garbage`, under the game's lock.
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_whose_backup_is_gone_count_for_nothing_and_are_tidied() {
        let dir = tempfile::tempdir().unwrap();
        let queue = PendingQueue::new(dir.path().join("queue"));
        let (a, b) = ("20260102T030405Z_manual_ab12cd34.zip", "20260102T030406Z_manual_ab12cd35.zip");
        let game = dir.path().join("queue").join("Game");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join(a), b"zip").unwrap();
        // `b` is gone; its markers were left behind.
        fs::write(game.join(format!("{b}{INCOMPLETE_SUFFIX}")), b"").unwrap();
        fs::write(game.join(format!("{b}{DESTINATION_SUFFIX}")), b"folder:x").unwrap();
        assert_eq!(queue.stats().get("Game").map(|s| s.0), Some(1), "the healthy backup still counts as waiting");
        queue.collect_garbage("Game").unwrap();
        assert!(!game.join(format!("{b}{INCOMPLETE_SUFFIX}")).exists() && !game.join(format!("{b}{DESTINATION_SUFFIX}")).exists());
        queue.mark_incomplete("Game", a).unwrap();
        queue.set_destination("Game", a, "folder:x").unwrap();
        queue.collect_garbage("Game").unwrap();
        assert!(game.join(format!("{a}{INCOMPLETE_SUFFIX}")).is_file(), "a live backup's markers stay");
        assert_eq!(queue.destination("Game", a).as_deref(), Some("folder:x"));
        assert!(queue.stats().is_empty(), "an incomplete backup is not waiting");
    }

    #[test]
    fn backup_file_names_are_strict() {
        assert!(is_backup_file_name("20260102T030405Z_manual_ab12cd34.zip"));
        assert!(is_backup_file_name("20260102T030405Z_manual_ab12cd34.snapshot.json"));
        for bad in ["", ".zip", ".snapshot.json", "a.json", "../a.snapshot.json", "a.txt", "../a.zip", "a/b.zip", "a\\b.zip", ".hidden.zip", "a..b.zip", "a b.zip", "pending:a.zip"] {
            assert!(!is_backup_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn local_provider_rejects_escaping_names() {
        let dir = tempfile::tempdir().unwrap();
        let p = LocalFolderProvider::new(dir.path()).unwrap();
        assert!(p.list("..").is_err());
        assert!(p.list("a/b").is_err());
        assert!(p.download("Game", "..\\..\\x.zip", &dir.path().join("out")).is_err());
        assert!(p.remove("Game", "../x.zip").is_err());
        assert!(LocalFolderProvider::new("relative").is_err());
        assert!(p.list("Never Backed Up").unwrap().is_empty());
    }

    fn meta() -> BackupMeta {
        BackupMeta { created_at: "2026-01-02T03:04:05Z".into(), kind: BackupKind::Manual, hash: "h".into(), file_count: 1, total_bytes: 1, ..Default::default() }
    }

    #[test]
    fn a_missing_backup_folder_is_unreachable_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        fs::write(&zip, b"zip bytes").unwrap();
        // As if the USB drive holding the folder had been unplugged.
        let p = LocalFolderProvider::new(dir.path().join("unplugged")).unwrap();
        for err in [
            p.list("Game").map(|_| ()),
            p.upload("Game", "20260102T030405Z_manual_ab12cd34.zip", &zip, &meta()).map(|_| ()),
            p.download("Game", "20260102T030405Z_manual_ab12cd34.zip", &dir.path().join("out.zip")),
            p.remove("Game", "20260102T030405Z_manual_ab12cd34.zip"),
        ] {
            assert!(matches!(&err, Err(Error::Unreachable(_))), "{err:?}");
            assert!(err.unwrap_err().is_destination_failure());
        }
        assert!(!dir.path().join("unplugged").exists(), "the missing folder is not silently recreated");
    }

    #[test]
    fn a_destination_that_cannot_be_written_is_a_destination_failure() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        fs::write(&zip, b"zip bytes").unwrap();
        let root = dir.path().join("dest");
        fs::create_dir_all(&root).unwrap();
        // A file where the game's folder should be: create_dir_all fails.
        fs::write(root.join("Game"), b"in the way").unwrap();
        let p = LocalFolderProvider::new(&root).unwrap();
        let err = p.upload("Game", "20260102T030405Z_manual_ab12cd34.zip", &zip, &meta());
        assert!(matches!(&err, Err(e) if e.is_destination_failure()), "{err:?}");
    }

    #[test]
    fn unconfigured_destination_always_says_so() {
        let p = Unconfigured::new("the backup folder", "No backup folder is set. Choose one in Settings.");
        let err = p.list("Game").unwrap_err();
        assert!(err.is_destination_failure() && err.is_not_set_up());
        assert_eq!(err.to_string(), "No backup folder is set. Choose one in Settings.");
    }
}
