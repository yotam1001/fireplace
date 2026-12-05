//! Remembered content hashes of save files, so a backup does not have to read every
//! file again to find the few that changed.
//!
//! A file is identified by what Windows says about the file itself, not by its name:
//! the volume and the file's id on it, its size, its last-write time and its change
//! time (NTFS moves the change time on every write and on every change to the file's
//! metadata, and programs do not normally set it). A hash is reused only when all five
//! are exactly as they were when the bytes were read; anything else, and the file is
//! read again. Two further rules keep this honest:
//! - a hash is only remembered if the file looked the same before and after it was
//!   read, and had not been touched in the last few seconds (a write landing within the
//!   same tick as the read could otherwise go unnoticed);
//! - safety and pre-update backups (taken before a restore, and before a game update
//!   runs) never use the cache: they read every byte.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::fsutil::write_atomic;
use crate::library::is_valid_backup_key;

/// Windows file times count 100 ns ticks from 1601; 1970 is this many ticks later.
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
/// A file touched more recently than this before it was read is not remembered.
const SETTLE_TICKS: i64 = 3 * 10_000_000;
/// The cache of one game never grows past this many files.
const MAX_ENTRIES: usize = 200_000;

/// What identifies a file's current content without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStamp {
    pub volume: u64,
    /// The file's id on its volume (128 bits, as ReFS has them), as two halves.
    pub id_high: u64,
    pub id_low: u64,
    pub size: u64,
    /// Last-write time, in Windows ticks.
    pub modified: i64,
    /// Change time, in Windows ticks: moves on any write or metadata change.
    pub changed: i64,
}

impl FileStamp {
    /// The same file, with the same size and last-write time: what is left unchanged
    /// when another name (a hard link) is added to a file, which moves its change time.
    pub fn same_content_as(&self, other: &FileStamp) -> bool {
        self.volume == other.volume && self.id_high == other.id_high && self.id_low == other.id_low && self.size == other.size && self.modified == other.modified
    }

    #[cfg(windows)]
    pub fn of(file: &File) -> io::Result<FileStamp> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO};
        let handle = HANDLE(file.as_raw_handle());
        let mut id = FILE_ID_INFO::default();
        let mut basic = FILE_BASIC_INFO::default();
        // SAFETY: the handle is open for the life of `file`, and each buffer is the
        // struct the information class fills, with its exact size.
        unsafe {
            GetFileInformationByHandleEx(handle, FileIdInfo, (&mut id as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32)
                .map_err(io::Error::other)?;
            GetFileInformationByHandleEx(handle, FileBasicInfo, (&mut basic as *mut FILE_BASIC_INFO).cast(), size_of::<FILE_BASIC_INFO>() as u32)
                .map_err(io::Error::other)?;
        }
        // FAT and exFAT keep no change time (it reads as zero): a write there could leave
        // the stamp as it was, so such a file is never stamped.
        if basic.ChangeTime <= 0 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "this volume keeps no change time"));
        }
        #[cfg(test)]
        if testing::no_change_time() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "this volume keeps no change time (test)"));
        }
        let bytes = id.FileId.Identifier;
        Ok(FileStamp {
            volume: id.VolumeSerialNumber,
            id_high: u64::from_le_bytes(bytes[8..].try_into().expect("8 bytes")),
            id_low: u64::from_le_bytes(bytes[..8].try_into().expect("8 bytes")),
            size: file.metadata()?.len(),
            modified: basic.LastWriteTime,
            changed: basic.ChangeTime,
        })
    }

    /// Elsewhere there is no reliable change time: nothing is ever stamped, so nothing
    /// is ever taken from the cache or reused without reading it.
    #[cfg(not(windows))]
    pub fn of(_file: &File) -> io::Result<FileStamp> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "file stamps need Windows"))
    }

    pub fn of_path(path: &Path) -> io::Result<FileStamp> {
        FileStamp::of(&File::open(path)?)
    }

    fn key(&self) -> String {
        format!("{:x}:{:x}:{:x}", self.volume, self.id_high, self.id_low)
    }

    /// Which file this is (volume and file id), whatever its name or content.
    pub fn file_id(&self) -> (u64, u64, u64) {
        (self.volume, self.id_high, self.id_low)
    }
}

/// Tests: act, on this thread, as if every file were on a volume without change times
/// (FAT, exFAT).
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::Cell;

    thread_local! {
        static NO_CHANGE_TIME: Cell<bool> = const { Cell::new(false) };
    }

    pub fn no_change_time() -> bool {
        NO_CHANGE_TIME.with(|c| c.get())
    }

    pub fn set_no_change_time(on: bool) {
        NO_CHANGE_TIME.with(|c| c.set(on));
    }
}

fn now_ticks() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as i64
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    stamp: FileStamp,
    sha256: String,
}

/// The remembered hashes of one game's save files.
#[derive(Debug, Default)]
pub struct GameHashes {
    entries: BTreeMap<String, Entry>,
    /// Files seen by the backup that is using this, so the rest can be dropped.
    seen: Vec<String>,
    changed: bool,
}

impl GameHashes {
    /// The content hash of a file, if it is exactly as it was when it was last read.
    pub fn get(&mut self, stamp: &FileStamp) -> Option<String> {
        let key = stamp.key();
        self.seen.push(key.clone());
        self.entries.get(&key).filter(|e| e.stamp == *stamp).map(|e| e.sha256.clone())
    }

    /// Whether this file (by identity, whatever its content) was remembered: when
    /// [`get`](Self::get) then finds nothing, the file has changed since.
    pub fn knows_file(&self, stamp: &FileStamp) -> bool {
        self.entries.contains_key(&stamp.key())
    }

    /// Remember a hash read from a file that looked like `before` when the read began
    /// and like `after` when it ended. Not remembered if those differ, or if the file
    /// had been touched just before.
    pub fn put(&mut self, before: &FileStamp, after: &FileStamp, sha256: &str) {
        let key = before.key();
        self.seen.push(key.clone());
        let settled = now_ticks().saturating_sub(before.modified.max(before.changed)) >= SETTLE_TICKS;
        if before != after || !settled {
            self.changed |= self.entries.remove(&key).is_some();
            return;
        }
        let entry = Entry { stamp: *before, sha256: sha256.to_string() };
        if self.entries.get(&key) != Some(&entry) && self.entries.len() < MAX_ENTRIES {
            self.entries.insert(key, entry);
            self.changed = true;
        }
    }

    /// Forget a file (its content turned out not to be what was remembered).
    pub fn forget(&mut self, stamp: &FileStamp) {
        self.changed |= self.entries.remove(&stamp.key()).is_some();
    }

    /// Drop every file the backup did not come across: deleted, or moved out of the save folders.
    fn keep_seen_only(&mut self) {
        let seen: std::collections::BTreeSet<&String> = self.seen.iter().collect();
        let before = self.entries.len();
        self.entries.retain(|k, _| seen.contains(k));
        self.changed |= self.entries.len() != before;
    }
}

/// The remembered hashes, one small file per game under `<data>\hash-cache\`.
pub struct HashCache {
    dir: PathBuf,
}

impl HashCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        HashCache { dir: dir.into() }
    }

    fn path(&self, game_key: &str) -> Option<PathBuf> {
        is_valid_backup_key(game_key).then(|| self.dir.join(format!("{game_key}.json")))
    }

    /// The game's remembered hashes; none if there are none yet or the file is unreadable.
    pub fn load(&self, game_key: &str) -> GameHashes {
        let entries = self
            .path(game_key)
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, Entry>>(&bytes).ok())
            .unwrap_or_default();
        GameHashes { entries, ..Default::default() }
    }

    /// Store what a backup learnt, keeping only the files it came across. Best effort:
    /// a cache that cannot be written only means files are read again next time.
    pub fn save(&self, game_key: &str, mut hashes: GameHashes) -> Result<()> {
        hashes.keep_seen_only();
        let Some(path) = self.path(game_key) else { return Ok(()) };
        if !hashes.changed {
            return Ok(());
        }
        write_atomic(&path, serde_json::to_string(&hashes.entries)?.as_bytes())?;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn old(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
        // As if written a while ago, so the stamp counts as settled.
        let past = SystemTime::now() - std::time::Duration::from_secs(60);
        File::options().write(true).open(path).unwrap().set_modified(past).unwrap();
    }

    #[test]
    fn a_file_is_known_by_its_identity_and_any_change_makes_it_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.sav");
        old(&file, "one");
        let stamp = FileStamp::of_path(&file).unwrap();
        assert_eq!(stamp, FileStamp::of_path(&file).unwrap());
        assert_eq!(stamp.size, 3);

        let cache = HashCache::new(dir.path().join("cache"));
        let mut hashes = cache.load("Game");
        assert_eq!(hashes.get(&stamp), None);
        // The change time is the moment of the last write above: too recent to trust yet.
        hashes.put(&stamp, &stamp, "h1");
        assert_eq!(hashes.get(&stamp), None, "a just-touched file is not remembered");

        // Forge a settled stamp to check the rest of the rules.
        let settled = FileStamp { changed: stamp.changed - 2 * SETTLE_TICKS, modified: stamp.modified.min(stamp.changed - 2 * SETTLE_TICKS), ..stamp };
        hashes.put(&settled, &settled, "h1");
        assert_eq!(hashes.get(&settled).as_deref(), Some("h1"));
        cache.save("Game", hashes).unwrap();
        let mut again = cache.load("Game");
        assert_eq!(again.get(&settled).as_deref(), Some("h1"), "kept on disk");
        for different in [
            FileStamp { size: settled.size + 1, ..settled },
            FileStamp { modified: settled.modified + 1, ..settled },
            FileStamp { changed: settled.changed + 1, ..settled },
        ] {
            assert_eq!(again.get(&different), None);
        }
        // Changed while it was being read: not remembered.
        let moved = FileStamp { changed: settled.changed + 1, ..settled };
        again.put(&settled, &moved, "h2");
        assert_eq!(again.get(&settled), None);

        // Writing to the file moves its stamp.
        old(&file, "two");
        assert_ne!(FileStamp::of_path(&file).unwrap(), stamp);
    }

    #[test]
    fn files_not_seen_again_are_dropped_and_odd_keys_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let cache = HashCache::new(dir.path().join("cache"));
        let s = |id: u64| FileStamp { volume: 1, id_high: 0, id_low: id, size: 1, modified: 1, changed: 1 };
        let mut hashes = cache.load("Game");
        hashes.put(&s(1), &s(1), "a");
        hashes.put(&s(2), &s(2), "b");
        cache.save("Game", hashes).unwrap();
        let mut next = cache.load("Game");
        assert_eq!(next.get(&s(1)).as_deref(), Some("a"));
        cache.save("Game", next).unwrap();
        let mut last = cache.load("Game");
        assert_eq!(last.get(&s(2)), None, "file 2 was not seen by the last backup");
        assert!(cache.path("..").is_none());
    }
}
