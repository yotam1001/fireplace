//! When a game's clean-up of stored files is due again.
//!
//! A clean-up ([`crate::backup::collect_garbage`]) never deletes a blob stored in the last
//! day, and deletes nothing while a file that looks like a backup cannot be read. Either
//! way something may be left for later, and nothing else would come back for it until
//! another backup of the game is pruned or deleted. So each game that has something left
//! gets a small mark here (`<cache>\cleanup\<game key>.json`): the time from which the
//! clean-up is worth running again, and the file that stopped the last one, if any. The
//! app looks at the marks on start, after a backup and after each round of uploads.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fsutil::write_atomic;
use crate::library::is_valid_backup_key;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mark {
    /// RFC 3339. Run the clean-up again from then on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    due_after: Option<String>,
    /// The file (relative to the destination) that stopped the last clean-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocked: Option<String>,
}

pub struct CleanupMarks {
    dir: PathBuf,
    /// Files that newly stopped a clean-up, `(game key, file)`, not yet told to the user.
    new_blocks: Mutex<Vec<(String, String)>>,
}

fn parse(at: &str) -> Option<SystemTime> {
    DateTime::parse_from_rfc3339(at).ok().map(|t| t.with_timezone(&Utc).into())
}

fn format(at: SystemTime) -> String {
    DateTime::<Utc>::from(at).to_rfc3339()
}

impl CleanupMarks {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        CleanupMarks { dir: dir.into(), new_blocks: Mutex::new(Vec::new()) }
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        is_valid_backup_key(key).then(|| self.dir.join(format!("{key}.json")))
    }

    fn read(path: &Path) -> Mark {
        fs::read(path).ok().filter(|b| b.len() <= 64 * 1024).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn write(path: &Path, mark: &Mark) {
        if *mark == Mark::default() {
            let _ = fs::remove_file(path);
        } else if let Ok(json) = serde_json::to_vec(mark) {
            let _ = write_atomic(path, &json);
        }
    }

    /// A clean-up went through. `next`: when the first blob it had to leave (too new to
    /// tell whether a backup on its way needs it) becomes old enough; `None`, nothing left.
    pub fn done(&self, key: &str, next: Option<SystemTime>) {
        let Some(path) = self.path(key) else { return };
        Self::write(&path, &Mark { due_after: next.map(format), blocked: None });
    }

    /// A clean-up could not finish (at `now`): try again from `retry`. `blocked` names the
    /// file that stopped it, if one did; a file not named before is kept for
    /// [`take_new_blocks`](Self::take_new_blocks). An earlier time already marked stands
    /// only while it is still to come: one that has passed is what just failed.
    pub fn failed(&self, key: &str, now: SystemTime, retry: SystemTime, blocked: Option<&str>) {
        let Some(path) = self.path(key) else { return };
        let mark = Self::read(&path);
        let due = match mark.due_after.as_deref().and_then(parse) {
            Some(earlier) if earlier > now && earlier < retry => earlier,
            _ => retry,
        };
        if let Some(file) = blocked {
            if mark.blocked.as_deref() != Some(file) {
                self.new_blocks.lock().unwrap().push((key.to_string(), file.to_string()));
            }
        }
        Self::write(&path, &Mark { due_after: Some(format(due)), blocked: blocked.map(str::to_string).or(mark.blocked) });
    }

    /// Is the game's clean-up due at `now`?
    pub fn due(&self, key: &str, now: SystemTime) -> bool {
        self.path(key).is_some_and(|p| Self::read(&p).due_after.as_deref().and_then(parse).is_some_and(|at| at <= now))
    }

    /// Every game whose clean-up is due at `now`.
    pub fn due_keys(&self, now: SystemTime) -> Vec<String> {
        let Ok(read) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut keys: Vec<String> = read
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".json").map(str::to_string))
            .filter(|k| is_valid_backup_key(k) && self.due(k, now))
            .collect();
        keys.sort();
        keys
    }

    /// Files that stopped a clean-up and have not been told about yet: each is handed
    /// out once, until a clean-up of its game goes through again.
    pub fn take_new_blocks(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.new_blocks.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn marks_say_when_a_cleanup_is_due_and_name_a_blocking_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let marks = CleanupMarks::new(dir.path().join("cleanup"));
        let now = SystemTime::now();
        assert!(!marks.due("Game", now) && marks.due_keys(now).is_empty());
        marks.done("Game", Some(now + Duration::from_secs(3600)));
        assert!(!marks.due("Game", now));
        assert_eq!(marks.due_keys(now + Duration::from_secs(3601)), ["Game"]);
        marks.failed("Game", now, now + Duration::from_secs(7200), Some("Game/a.snapshot.json"));
        assert!(marks.due("Game", now + Duration::from_secs(3601)), "the earlier time stands");
        marks.failed("Game", now, now, Some("Game/a.snapshot.json"));
        assert_eq!(marks.take_new_blocks(), [("Game".to_string(), "Game/a.snapshot.json".to_string())], "told once");
        // A new start knows the file already.
        let again = CleanupMarks::new(dir.path().join("cleanup"));
        again.failed("Game", now, now, Some("Game/a.snapshot.json"));
        assert!(again.take_new_blocks().is_empty());
        again.done("Game", None);
        assert!(!again.due("Game", now + Duration::from_secs(1_000_000)), "nothing left: no mark");
        assert!(fs::read_dir(dir.path().join("cleanup")).unwrap().next().is_none());
    }

    #[test]
    fn a_failed_cleanup_past_its_due_time_waits_for_the_retry() {
        let dir = tempfile::tempdir().unwrap();
        let marks = CleanupMarks::new(dir.path().join("cleanup"));
        let now = SystemTime::now();
        // Due an hour ago; it runs now and is stopped by an unreadable file.
        marks.done("Game", Some(now - Duration::from_secs(3600)));
        assert!(marks.due("Game", now));
        marks.failed("Game", now, now + Duration::from_secs(3600), Some("Game/a.snapshot.json"));
        assert!(!marks.due("Game", now + Duration::from_secs(60)), "not tried again every tick");
        assert!(marks.due("Game", now + Duration::from_secs(3600)), "tried again at the retry time");
    }
}
