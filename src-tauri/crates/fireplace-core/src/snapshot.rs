//! The incremental backup format.
//!
//! A snapshot is a small manifest (`<stamp>_<kind>_<hash>.snapshot.json`) listing every
//! file of the save folders with its size, time and SHA-256. The bytes themselves live
//! in content blobs, one per distinct content, kept in a `blobs` folder beside the
//! game's backups: zlib-compressed, and named by the SHA-256 of the *uncompressed*
//! bytes. A blob is stored once and shared by every snapshot that has a file with those
//! exact bytes, so a new backup only sends the files that changed.
//!
//! The rules that keep this safe:
//! - blobs go up before the manifest that names them, so a stored manifest never points
//!   at a blob that was not stored;
//! - a blob is only deleted by garbage collection, which runs under the game's lock (see
//!   [`lock_game`]) and keeps every blob named by a stored snapshot or by a snapshot
//!   still waiting in the local queue;
//! - a restore decompresses and hashes every blob and refuses if any is missing or does
//!   not match.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::archive::{hash_line, BackupManifest, BlobFile, APP_TAG};
use crate::error::{Error, Result};
use crate::fsutil::{hex, random_hex};
use crate::model::MachineTag;
use crate::provider::BackupMeta;

/// File-name ending of a snapshot manifest.
pub const SNAPSHOT_SUFFIX: &str = ".snapshot.json";
/// `formatVersion` of a snapshot manifest (zip backups are version 1).
pub const FORMAT_VERSION: u32 = 2;
/// The folder, beside a game's backups, that holds its content blobs.
pub const BLOBS_DIR: &str = "blobs";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 200_000;

/// One file in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotFile {
    /// Index of the save folder it came from (see the manifest's `sources`).
    pub source: u32,
    /// Path relative to that folder, forward slashes.
    pub path: String,
    pub size: u64,
    /// SHA-256 of the content, lowercase hex. Also the name of its blob.
    pub sha256: String,
    /// Last-modified time, milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<i64>,
}

impl SnapshotFile {
    pub fn modified(&self) -> Option<SystemTime> {
        let ms = u64::try_from(self.modified_ms?).ok()?;
        Some(UNIX_EPOCH + Duration::from_millis(ms))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotManifest {
    /// Game, time, kind, folders, counts and content hash, exactly as a zip backup
    /// records them (`hash` is computed the same way, so either format can tell that
    /// nothing changed since the other).
    #[serde(flatten)]
    pub base: BackupManifest,
    /// Compressed size of every distinct blob this snapshot needs: what a restore fetches.
    #[serde(default)]
    pub stored_bytes: u64,
    /// Compressed size of the blobs this snapshot added when it was stored: the space it
    /// took beyond what earlier backups already held.
    #[serde(default)]
    pub added_bytes: u64,
    /// The PC that made it. Absent in backups made before this was recorded.
    #[serde(default, rename = "pc", skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineTag>,
    pub files: Vec<SnapshotFile>,
}

impl SnapshotManifest {
    pub fn meta(&self) -> BackupMeta {
        BackupMeta {
            created_at: self.base.created_at.clone(),
            kind: self.base.kind,
            hash: self.base.hash.clone(),
            file_count: self.base.file_count,
            total_bytes: self.base.total_bytes,
            stored_bytes: self.stored_bytes,
            added_bytes: self.added_bytes,
            machine: self.machine.clone(),
            ..Default::default()
        }
    }

    /// Every distinct blob the snapshot needs.
    pub fn blob_hashes(&self) -> BTreeSet<String> {
        self.files.iter().map(|f| f.sha256.clone()).collect()
    }

    /// The files to unpack, each from its blob in `blob_dir`.
    pub fn blob_files(&self, blob_dir: &Path) -> Vec<BlobFile> {
        self.files
            .iter()
            .map(|f| BlobFile { source_index: f.source, rel: f.path.clone(), blob: blob_dir.join(&f.sha256), hash: f.sha256.clone(), size: f.size, modified: f.modified(), reuse: None })
            .collect()
    }

    /// Compact: a manifest lists every file, and is uploaded, downloaded and cached
    /// whole. Older, indented manifests read the same.
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
}

/// The content hash of a list of files, in the same form as a zip backup's.
pub fn content_hash(files: &[SnapshotFile]) -> String {
    let mut sorted: Vec<&SnapshotFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.path.cmp(&b.path)));
    let mut hasher = Sha256::new();
    for f in sorted {
        hasher.update(hash_line(f.source, &f.path, f.size, &f.sha256).as_bytes());
    }
    hex(&hasher.finalize())
}

pub fn is_snapshot_name(name: &str) -> bool {
    name.ends_with(SNAPSHOT_SUFFIX)
}

/// 64 lowercase hex digits: a SHA-256, and nothing that could name a path.
pub fn is_blob_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn damaged() -> Error {
    Error::Archive("This backup's record of its files is damaged or not a Fireplace backup, so it cannot be restored.".into())
}

/// Parse and check a snapshot manifest: its own fields, every file entry, and that the
/// recorded content hash really is the hash of the files it lists.
pub fn parse_snapshot(text: &str) -> Result<SnapshotManifest> {
    let mut m: SnapshotManifest = serde_json::from_str(text).map_err(|_| damaged())?;
    m.machine = m.machine.and_then(|t| MachineTag::sanitized(&t.id, &t.name));
    let b = &m.base;
    if b.app != APP_TAG || b.format_version != FORMAT_VERSION || b.hash.is_empty() || DateTime::parse_from_rfc3339(&b.created_at).is_err() {
        return Err(damaged());
    }
    let mut sources = BTreeSet::new();
    if b.sources.iter().any(|s| s.index > 9999 || !sources.insert(s.index)) {
        return Err(Error::Archive("Backup manifest has an invalid source entry.".into()));
    }
    if m.files.len() > MAX_FILES {
        return Err(damaged());
    }
    let mut seen = BTreeSet::new();
    for f in &m.files {
        if !is_blob_name(&f.sha256) || !sources.contains(&f.source) || f.path.is_empty() || !seen.insert((f.source, f.path.to_lowercase())) {
            return Err(damaged());
        }
    }
    if content_hash(&m.files) != b.hash || m.files.len() as u64 != b.file_count {
        return Err(Error::Archive("This backup's record of its files does not match its own content hash, so it may be damaged. Nothing was restored.".into()));
    }
    Ok(m)
}

pub fn read_snapshot(path: &Path) -> Result<SnapshotManifest> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Archive("Backup manifest is unreasonably large.".into()));
    }
    let mut text = String::new();
    BufReader::new(file).take(MAX_MANIFEST_BYTES).read_to_string(&mut text).map_err(|_| damaged())?;
    parse_snapshot(&text)
}

/// A file as it went into a blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenBlob {
    /// Bytes read from the file (uncompressed).
    pub size: u64,
    /// SHA-256 of those bytes.
    pub hash: String,
    /// Size of the blob on disk.
    pub stored: u64,
    pub modified_ms: Option<i64>,
}

pub fn modified_ms(t: SystemTime) -> Option<i64> {
    i64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

/// Read `src` once, compressing it into `blob_dir` under the SHA-256 of the bytes read
/// (so the name always describes the content, even if the file changed since it was
/// last hashed). An identical blob already there is kept as it is. `Ok(None)` when the
/// file has been deleted in the meantime.
pub fn write_blob(src: &Path, blob_dir: &Path, progress: &mut dyn FnMut(u64)) -> Result<Option<WrittenBlob>> {
    let mut file = match File::open(src) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    write_blob_from(&mut file, blob_dir, progress).map(Some)
}

/// [`write_blob`] for a file already open (read from where it stands, to the end).
pub fn write_blob_from(file: &mut File, blob_dir: &Path, progress: &mut dyn FnMut(u64)) -> Result<WrittenBlob> {
    let modified_ms = file.metadata().ok().and_then(|m| m.modified().ok()).and_then(modified_ms);
    fs::create_dir_all(blob_dir)?;
    let tmp = blob_dir.join(format!(".tmp-{}", random_hex(8)));
    let written = (|| -> Result<(u64, String)> {
        let mut encoder = flate2::write::ZlibEncoder::new(BufWriter::new(File::create(&tmp)?), flate2::Compression::default());
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            encoder.write_all(&buf[..n])?;
            size += n as u64;
            progress(n as u64);
        }
        let mut inner = encoder.finish()?;
        inner.flush()?;
        inner.get_ref().sync_all()?;
        Ok((size, hex(&hasher.finalize())))
    })();
    let (size, hash) = match written {
        Ok(w) => w,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let dest = blob_dir.join(&hash);
    if dest.is_file() {
        let _ = fs::remove_file(&tmp);
    } else if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    let stored = fs::metadata(&dest)?.len();
    Ok(WrittenBlob { size, hash, stored, modified_ms })
}

/// Read to the end for the size and SHA-256 of the bytes, calling `progress` per chunk.
pub fn hash_reader(reader: &mut dyn Read, progress: &mut dyn FnMut(u64)) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
        progress(n as u64);
    }
    Ok((size, hex(&hasher.finalize())))
}

/// Snapshot manifests kept on this PC, so they need not be downloaded again: once
/// stored, a manifest never changes, so a copy filed under the destination's id for
/// it and its name stays right. A copy is still checked like a download (it must
/// parse, match its own content hash, and carry the hash the destination lists) and is
/// simply fetched again if it does not. Lives in `<data>\cache\manifests\<game>\`.
pub struct ManifestCache {
    dir: PathBuf,
}

impl ManifestCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ManifestCache { dir: dir.into() }
    }

    fn path(&self, game_key: &str, id: &str, file_name: &str) -> Option<PathBuf> {
        let id_ok = !id.is_empty() && id.len() <= 200 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) && !id.contains("..");
        let ok = id_ok && is_snapshot_name(file_name) && crate::provider::is_backup_file_name(file_name) && crate::library::is_valid_backup_key(game_key);
        ok.then(|| self.dir.join(game_key).join(format!("{id}--{file_name}")))
    }

    /// The manifest stored under `id`, if a copy is here and is sound. `hash` is the
    /// content hash the destination lists for it (empty: not known).
    pub fn get(&self, game_key: &str, id: &str, file_name: &str, hash: &str) -> Option<SnapshotManifest> {
        let manifest = read_snapshot(&self.path(game_key, id, file_name)?).ok()?;
        (hash.is_empty() || manifest.base.hash == hash).then_some(manifest)
    }

    /// Keep a copy of a stored manifest. Best effort. The copy is another name for the
    /// same file where the volume allows (no bytes move: a manifest is never written to
    /// again once stored, only replaced), else a copy; either way it replaces any older
    /// copy in one step.
    pub fn put(&self, game_key: &str, id: &str, file_name: &str, manifest: &Path) {
        let Some(path) = self.path(game_key, id, file_name) else { return };
        let Some(dir) = path.parent() else { return };
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        let linked = dir.join(format!(".link-{}", random_hex(6)));
        if fs::hard_link(manifest, &linked).is_ok() {
            if fs::rename(&linked, &path).is_err() {
                let _ = fs::remove_file(&linked);
            }
            return;
        }
        if let Ok(bytes) = fs::read(manifest) {
            let _ = crate::fsutil::write_atomic(&path, &bytes);
        }
    }

    /// Drop the copies of the game's manifests that are no longer stored.
    pub fn keep_only(&self, game_key: &str, stored: &[(String, String)]) {
        let keep: BTreeSet<PathBuf> = stored.iter().filter_map(|(id, name)| self.path(game_key, id, name)).collect();
        let Ok(read) = fs::read_dir(self.dir.join(game_key)) else { return };
        for entry in read.flatten() {
            if !keep.contains(&entry.path()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Decompress a blob and check it is what its name says. For tests and diagnostics;
/// restores check blobs as they unpack them.
pub fn verify_blob(path: &Path, hash: &str) -> Result<u64> {
    let mut reader = flate2::read::ZlibDecoder::new(BufReader::new(File::open(path)?));
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|_| Error::Archive("A stored file of this backup is damaged.".into()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    if hex(&hasher.finalize()) != hash {
        return Err(Error::Archive("A stored file of this backup is damaged.".into()));
    }
    Ok(size)
}

/// Blobs in a local folder: name -> size. Missing folder: none. An entry that cannot be
/// looked at fails the whole listing: a blob briefly locked (a virus scanner) must not
/// look like a missing one.
pub fn list_blob_dir(dir: &Path) -> io::Result<BTreeMap<String, u64>> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    blobs_among(read.map(|entry| {
        let entry = entry?;
        let meta = entry.metadata().map(|m| (m.is_file(), m.len()));
        Ok((entry.file_name().to_string_lossy().into_owned(), meta))
    }))
}

/// One entry of a folder, as [`blobs_among`] looks at it: `(name, (is a file, size))`.
type DirEntryFacts = io::Result<(String, io::Result<(bool, u64)>)>;

/// [`list_blob_dir`] over a folder's entries.
fn blobs_among(entries: impl Iterator<Item = DirEntryFacts>) -> io::Result<BTreeMap<String, u64>> {
    let mut out = BTreeMap::new();
    for entry in entries {
        let (name, meta) = entry?;
        if is_blob_name(&name) {
            let (is_file, len) = meta?;
            if is_file {
                out.insert(name, len);
            }
        }
    }
    Ok(out)
}

// ---- the per-game lock -----------------------------------------------------------

struct Locks {
    held: Mutex<BTreeSet<String>>,
    freed: Condvar,
    /// Bumped whenever garbage collection deletes a blob of the game.
    generations: Mutex<HashMap<String, u64>>,
}

fn locks() -> &'static Locks {
    static LOCKS: OnceLock<Locks> = OnceLock::new();
    LOCKS.get_or_init(|| Locks { held: Mutex::new(BTreeSet::new()), freed: Condvar::new(), generations: Mutex::new(HashMap::new()) })
}

/// Held while a game's set of blobs and snapshots is decided on: while a backup chooses
/// which blobs it can count on and records itself in the queue, while a queued snapshot
/// leaves the queue, and while garbage is collected. Not re-entrant; held only for
/// short, self-contained steps, never across a long upload.
pub struct GameLock {
    key: String,
}

pub fn lock_game(key: &str) -> GameLock {
    let l = locks();
    let mut held = l.held.lock().unwrap();
    while held.contains(key) {
        held = l.freed.wait(held).unwrap();
    }
    held.insert(key.to_string());
    GameLock { key: key.to_string() }
}

impl Drop for GameLock {
    fn drop(&mut self) {
        let l = locks();
        l.held.lock().unwrap().remove(&self.key);
        l.freed.notify_all();
    }
}

/// How many times garbage collection has deleted blobs of this game. A listing of the
/// destination's blobs taken at one generation can no longer be trusted at the next.
pub fn gc_generation(key: &str) -> u64 {
    locks().generations.lock().unwrap().get(key).copied().unwrap_or(0)
}

pub(crate) fn bump_gc_generation(key: &str) {
    *locks().generations.lock().unwrap().entry(key.to_string()).or_default() += 1;
}

/// A scratch folder removed, with everything in it, when dropped.
pub struct TempDir(pub PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ManifestSource;
    use crate::model::BackupKind;

    pub(crate) fn manifest(files: Vec<SnapshotFile>) -> SnapshotManifest {
        let hash = content_hash(&files);
        SnapshotManifest {
            base: BackupManifest {
                format_version: FORMAT_VERSION,
                app: APP_TAG.into(),
                game_id: "g".into(),
                game_name: "Game".into(),
                backup_key: "Game".into(),
                created_at: "2026-01-02T03:04:05Z".into(),
                kind: BackupKind::Manual,
                sources: vec![ManifestSource { index: 0, path: "%APPDATA%\\Game".into(), file_count: 0, total_bytes: 0 }],
                file_count: files.len() as u64,
                total_bytes: files.iter().map(|f| f.size).sum(),
                hash,
                skipped_links: vec![],
            },
            stored_bytes: 0,
            added_bytes: 0,
            machine: None,
            files,
        }
    }

    fn file(path: &str, sha: char) -> SnapshotFile {
        SnapshotFile { source: 0, path: path.into(), size: 3, sha256: sha.to_string().repeat(64), modified_ms: Some(1_700_000_000_000) }
    }

    #[test]
    fn a_manifest_round_trips_and_is_checked_against_its_own_hash() {
        let m = manifest(vec![file("a.sav", 'a'), file("dir/b.sav", 'b')]);
        let parsed = parse_snapshot(&m.to_json().unwrap()).unwrap();
        assert_eq!(parsed, m);
        assert_eq!(parsed.blob_hashes().len(), 2);

        let mut tampered = m.clone();
        tampered.files[0].sha256 = "c".repeat(64);
        assert!(parse_snapshot(&tampered.to_json().unwrap()).is_err(), "a changed file list no longer matches the hash");

        for bad in [
            {
                let mut m = manifest(vec![file("a.sav", 'a')]);
                m.files[0].sha256 = "../../evil".into();
                m.base.hash = content_hash(&m.files);
                m
            },
            {
                let mut m = manifest(vec![file("a.sav", 'a')]);
                m.files[0].source = 7;
                m.base.hash = content_hash(&m.files);
                m
            },
            manifest(vec![file("a.sav", 'a'), file("A.SAV", 'b')]),
        ] {
            assert!(parse_snapshot(&bad.to_json().unwrap()).is_err());
        }
        assert!(parse_snapshot("{}").is_err());
    }

    #[test]
    fn blobs_are_named_by_their_content_and_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("save.bin");
        fs::write(&src, b"hello hello hello hello").unwrap();
        let blobs = dir.path().join("blobs");
        let mut seen = 0u64;
        let w = write_blob(&src, &blobs, &mut |n| seen += n).unwrap().unwrap();
        assert_eq!(w.size, 23);
        assert_eq!(seen, 23);
        assert_eq!(w.hash, hex(&Sha256::digest(b"hello hello hello hello")));
        assert_eq!(verify_blob(&blobs.join(&w.hash), &w.hash).unwrap(), 23);
        let again = write_blob(&src, &blobs, &mut |_| {}).unwrap().unwrap();
        assert_eq!(again, w);
        assert_eq!(list_blob_dir(&blobs).unwrap().len(), 1, "no temporary files are left behind");
        assert!(write_blob(&dir.path().join("gone"), &blobs, &mut |_| {}).unwrap().is_none());

        let mut bytes = fs::read(blobs.join(&w.hash)).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 0x55;
        fs::write(blobs.join(&w.hash), bytes).unwrap();
        assert!(verify_blob(&blobs.join(&w.hash), &w.hash).is_err());
    }

    #[test]
    fn a_cached_manifest_is_another_name_that_later_writes_do_not_reach() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ManifestCache::new(dir.path().join("cache"));
        let m = manifest(vec![file("a.sav", 'a')]);
        let src = dir.path().join("m.json");
        fs::write(&src, m.to_json().unwrap()).unwrap();
        let name = "20260102T030405Z_manual_abcdef12.snapshot.json";
        cache.put("Game", "id1", name, &src);
        assert_eq!(cache.get("Game", "id1", name, &m.base.hash), Some(m.clone()));
        // The source is replaced (as stored manifests are rewritten), then removed.
        let other = manifest(vec![file("b.sav", 'b')]);
        crate::fsutil::write_atomic(&src, other.to_json().unwrap().as_bytes()).unwrap();
        fs::remove_file(&src).unwrap();
        assert_eq!(cache.get("Game", "id1", name, ""), Some(m.clone()));
        // A newer copy replaces it; nothing temporary is left.
        fs::write(&src, other.to_json().unwrap()).unwrap();
        cache.put("Game", "id1", name, &src);
        assert_eq!(cache.get("Game", "id1", name, ""), Some(other));
        assert_eq!(fs::read_dir(dir.path().join("cache").join("Game")).unwrap().count(), 1);
    }

    #[test]
    fn the_game_lock_excludes_and_releases() {
        let first = lock_game("lock test game");
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _second = lock_game("lock test game");
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "the second holder waits");
        let _other = lock_game("another game");
        drop(first);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        waiter.join().unwrap();
    }

    #[test]
    fn a_blob_that_cannot_be_looked_at_fails_the_listing_instead_of_going_missing() {
        let blob = "a".repeat(64);
        let locked = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "locked");
        let entries = vec![Ok(("b".repeat(64), Ok((true, 3)))), Ok((blob.clone(), Err(locked())))];
        assert!(blobs_among(entries.into_iter()).is_err(), "a locked blob must not look like a missing one");
        let entries: Vec<DirEntryFacts> = vec![Ok(("b".repeat(64), Ok((true, 3)))), Err(locked())];
        assert!(blobs_among(entries.into_iter()).is_err(), "nor may an entry that could not be read");
        // Anything that is not a blob is no concern of the listing.
        let entries = vec![Ok(("notes.txt".to_string(), Err(locked()))), Ok((blob.clone(), Ok((true, 3))))];
        assert_eq!(blobs_among(entries.into_iter()).unwrap().get(&blob), Some(&3));
    }
}
