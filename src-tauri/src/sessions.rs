//! A small record of the games that are running, kept on disk so that a play session
//! is not lost when Fireplace itself is closed, killed or crashes while a game runs.
//! The next start reads it and settles each entry: the game is picked up again if it
//! is still running, otherwise its playtime is recorded and its saves are backed up.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProcess {
    /// A process id and its creation time: together they identify one run of a program.
    pub pid: u32,
    pub created: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub game_id: String,
    /// Every process the game consisted of when last seen. The first process started
    /// is often only a launcher stub that exits at once, so the whole list is kept
    /// and refreshed while the game runs.
    #[serde(default)]
    pub processes: Vec<SessionProcess>,
    pub started_at: String,
    /// Updated while the game runs. If the end of the session was never seen, this is
    /// the latest moment the game is known to have been running.
    pub last_seen: String,
}

pub struct SessionLog {
    file: PathBuf,
    /// One writer at a time; the file is small and rewritten whole.
    lock: Mutex<()>,
}

impl SessionLog {
    pub fn new(file: PathBuf) -> Self {
        SessionLog { file, lock: Mutex::new(()) }
    }

    fn read(&self) -> Vec<Session> {
        fs::read(&self.file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn write(&self, sessions: &[Session]) {
        if sessions.is_empty() {
            let _ = fs::remove_file(&self.file);
        } else if let Ok(text) = serde_json::to_string_pretty(sessions) {
            let _ = fireplace_core::fsutil::write_atomic(&self.file, text.as_bytes());
        }
    }

    pub fn load(&self) -> Vec<Session> {
        let _guard = self.lock.lock().unwrap();
        self.read()
    }

    /// Record a session, replacing any earlier one of the same game.
    pub fn begin(&self, session: Session) {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.read();
        all.retain(|s| s.game_id != session.game_id);
        all.push(session);
        self.write(&all);
    }

    /// The game was seen running just now, consisting of these processes.
    pub fn touch(&self, game_id: &str, now: &str, processes: Vec<SessionProcess>) {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.read();
        if let Some(session) = all.iter_mut().find(|s| s.game_id == game_id) {
            session.last_seen = now.to_string();
            if !processes.is_empty() {
                session.processes = processes;
            }
            self.write(&all);
        }
    }

    pub fn end(&self, game_id: &str) {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.read();
        let before = all.len();
        all.retain(|s| s.game_id != game_id);
        if all.len() != before {
            self.write(&all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> Session {
        Session {
            game_id: id.into(),
            processes: vec![SessionProcess { pid: 4242, created: 99 }],
            started_at: "2026-03-01T12:00:00Z".into(),
            last_seen: "2026-03-01T12:00:00Z".into(),
        }
    }

    #[test]
    fn sessions_survive_a_restart_until_they_are_ended() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sessions.json");
        let log = SessionLog::new(file.clone());
        assert!(log.load().is_empty());
        log.begin(session("a"));
        log.begin(session("b"));
        log.begin(Session { processes: vec![SessionProcess { pid: 7, created: 1 }], ..session("a") });
        // The stub (7) has gone; the real game (8) and a helper (9) are what is running now.
        log.touch("a", "2026-03-01T12:30:00Z", vec![SessionProcess { pid: 8, created: 2 }, SessionProcess { pid: 9, created: 3 }]);
        log.touch("missing", "2026-03-01T12:30:00Z", vec![]);

        // A new process reading the same file.
        let again = SessionLog::new(file.clone()).load();
        assert_eq!(again.len(), 2);
        let a = again.iter().find(|s| s.game_id == "a").unwrap();
        assert_eq!(a.last_seen, "2026-03-01T12:30:00Z");
        assert_eq!(a.processes.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![8, 9]);
        // A heartbeat that could not list anything keeps what was known.
        log.touch("a", "2026-03-01T12:31:00Z", vec![]);
        assert_eq!(log.load().iter().find(|s| s.game_id == "a").unwrap().processes.len(), 2);

        log.end("a");
        log.end("a");
        assert_eq!(log.load(), vec![session("b")]);
        log.end("b");
        assert!(!file.exists(), "nothing running, nothing on disk");

        // A damaged file is treated as empty rather than stopping the app.
        fs::write(&file, b"{ not json").unwrap();
        assert!(log.load().is_empty());
    }
}
