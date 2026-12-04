//! The play sessions of each game, one entry per session. Kept in its own file so
//! that the library (which is reported to the interface on every change) stays small:
//! nothing here is read unless a game's history is asked for.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The most recent sessions kept per game. Older ones still count in the game's total
/// playtime, which is stored with the game and is not derived from this list.
pub const SESSIONS_KEPT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaySession {
    pub started_at: String,
    pub seconds: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct HistoryFile {
    version: u32,
    /// By game id, oldest first.
    #[serde(default)]
    games: BTreeMap<String, Vec<PlaySession>>,
}

pub struct SessionHistory {
    file: PathBuf,
    /// One reader or writer at a time; the file is rewritten whole.
    lock: Mutex<()>,
}

impl SessionHistory {
    pub fn new(file: PathBuf) -> Self {
        SessionHistory { file, lock: Mutex::new(()) }
    }

    fn read(&self) -> HistoryFile {
        match fs::read(&self.file) {
            Ok(bytes) => match serde_json::from_slice::<HistoryFile>(&bytes) {
                Ok(history) => history,
                Err(_) => {
                    // Unreadable: set it aside for inspection rather than overwrite it.
                    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
                    let mut name = self.file.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                    name.push(format!(".corrupt-{stamp}"));
                    let _ = fs::rename(&self.file, self.file.with_file_name(name));
                    HistoryFile::default()
                }
            },
            Err(_) => HistoryFile::default(),
        }
    }

    fn write(&self, mut history: HistoryFile) {
        history.version = 1;
        if let Ok(text) = serde_json::to_string(&history) {
            let _ = fireplace_core::fsutil::write_atomic(&self.file, text.as_bytes());
        }
    }

    /// Add one finished session to a game's history.
    pub fn record(&self, game_id: &str, started_at: &str, seconds: u64) {
        let _guard = self.lock.lock().unwrap();
        let mut history = self.read();
        let sessions = history.games.entry(game_id.to_string()).or_default();
        sessions.push(PlaySession { started_at: started_at.to_string(), seconds });
        if sessions.len() > SESSIONS_KEPT {
            let extra = sessions.len() - SESSIONS_KEPT;
            sessions.drain(..extra);
        }
        self.write(history);
    }

    /// A game's sessions, newest first.
    pub fn list(&self, game_id: &str) -> Vec<PlaySession> {
        let _guard = self.lock.lock().unwrap();
        let mut sessions = self.read().games.remove(game_id).unwrap_or_default();
        sessions.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        sessions
    }

    pub fn remove(&self, game_id: &str) {
        let _guard = self.lock.lock().unwrap();
        let mut history = self.read();
        if history.games.remove(game_id).is_some() {
            self.write(history);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_kept_per_game_newest_first_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-history.json");
        let history = SessionHistory::new(file.clone());
        assert!(history.list("a").is_empty());
        history.record("a", "2026-03-01T12:00:00Z", 60);
        history.record("b", "2026-03-01T13:00:00Z", 5);
        history.record("a", "2026-03-02T09:30:00Z", 3600);
        history.record("a", "2026-02-27T20:00:00Z", 0);

        // Read back by a new instance, as after a restart.
        let again = SessionHistory::new(file.clone());
        let a = again.list("a");
        assert_eq!(a.iter().map(|s| (s.started_at.as_str(), s.seconds)).collect::<Vec<_>>(), vec![("2026-03-02T09:30:00Z", 3600), ("2026-03-01T12:00:00Z", 60), ("2026-02-27T20:00:00Z", 0)]);
        assert_eq!(again.list("b").len(), 1);
        assert_eq!(serde_json::to_value(&a[0]).unwrap(), serde_json::json!({ "startedAt": "2026-03-02T09:30:00Z", "seconds": 3600 }));

        // Removing a game removes its sessions and nobody else's.
        again.remove("a");
        again.remove("never-there");
        assert!(again.list("a").is_empty());
        assert_eq!(again.list("b").len(), 1);

        // Only the most recent ones are kept.
        for i in 0..(SESSIONS_KEPT + 25) {
            history.record("c", &format!("2026-04-01T00:00:00Z+{i:05}"), i as u64);
        }
        let c = history.list("c");
        assert_eq!(c.len(), SESSIONS_KEPT);
        assert_eq!(c[0].seconds, (SESSIONS_KEPT + 24) as u64, "the newest is there");
        assert_eq!(c.last().unwrap().seconds, 25, "the oldest 25 were dropped");
    }

    #[test]
    fn a_corrupt_history_file_is_set_aside_not_lost_and_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session-history.json");
        fs::write(&file, b"{ this is not json").unwrap();
        let history = SessionHistory::new(file.clone());
        assert!(history.list("a").is_empty());
        history.record("a", "2026-03-01T12:00:00Z", 60);
        assert_eq!(history.list("a").len(), 1);
        let kept: Vec<String> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".corrupt-")).collect();
        assert_eq!(kept.len(), 1, "the unreadable file was kept under another name");
        assert_eq!(fs::read(dir.path().join(&kept[0])).unwrap(), b"{ this is not json");
        // No temp files left behind by the atomic writes.
        let names: Vec<String> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }
}
