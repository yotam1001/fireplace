//! Watched library folders. At start, and when the user asks, every watched folder is
//! scanned (the same scan as "Scan a folder") for games not in the library, and every
//! game's executable is checked to still be there. Nothing is polled in between, and a
//! finding the user dismissed is not brought up again for the same paths.

use std::collections::BTreeSet;

use super::*;

/// What the library banner shows. Left out of the state when there is nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCheck {
    /// Games found in watched folders and not in the library, per folder.
    pub new_games: Vec<NewGames>,
    /// Ids of games whose executable is gone.
    pub missing: Vec<String>,
    pub checking: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewGames {
    pub folder: String,
    pub candidates: Vec<ScanCandidate>,
}

impl LibraryCheck {
    pub fn is_empty(&self) -> bool {
        self.new_games.is_empty() && self.missing.is_empty() && !self.checking
    }
}

/// A game whose executable was gone at the last check: its id and that executable.
type Missing = (String, String);

#[derive(Default)]
struct Found {
    new_games: Vec<NewGames>,
    missing: Vec<Missing>,
}

/// The last check's findings, and the ones dismissed (`<data>\library-check.json`).
pub(crate) struct LibraryWatch {
    file: PathBuf,
    found: Mutex<Found>,
    checking: AtomicBool,
    dismissed: Mutex<BTreeSet<String>>,
}

/// More are not remembered: the oldest go first.
const MAX_DISMISSED: usize = 2000;

#[derive(Serialize, serde::Deserialize, Default)]
struct Stored {
    dismissed: Vec<String>,
}

fn new_key(exe: &str) -> String {
    format!("new:{}", paths::compare_key(exe))
}

fn missing_key(id: &str, exe: &str) -> String {
    format!("missing:{id}:{}", paths::compare_key(exe))
}

/// The drive a path is on is there. An unplugged drive's games are not "missing".
fn drive_present(path: &str) -> bool {
    paths::is_drive_path(path) && Path::new(&path[..3]).is_dir()
}

impl LibraryWatch {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("library-check.json");
        let stored: Stored = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        LibraryWatch { file, found: Mutex::new(Found::default()), checking: AtomicBool::new(false), dismissed: Mutex::new(stored.dismissed.into_iter().collect()) }
    }

    fn dismiss(&self, keys: Vec<String>) {
        let mut dismissed = self.dismissed.lock().unwrap();
        dismissed.extend(keys);
        while dismissed.len() > MAX_DISMISSED {
            let first = dismissed.iter().next().cloned().unwrap_or_default();
            dismissed.remove(&first);
        }
        if let Ok(json) = serde_json::to_vec(&Stored { dismissed: dismissed.iter().cloned().collect() }) {
            let _ = fireplace_core::fsutil::write_atomic(&self.file, &json);
        }
    }

    /// The findings as they stand against the library now: a game added since, or one
    /// whose executable was found or which was removed, drops out at once.
    pub(crate) fn view(&self, games: &[Game]) -> LibraryCheck {
        let Found { new_games, missing } = &*self.found.lock().unwrap();
        let known: HashSet<String> = games.iter().filter(|g| !g.exe_path.is_empty()).map(|g| paths::compare_key(&g.exe_path)).collect();
        LibraryCheck {
            new_games: new_games
                .iter()
                .map(|n| NewGames { folder: n.folder.clone(), candidates: n.candidates.iter().filter(|c| !known.contains(&paths::compare_key(&c.exe_path))).cloned().collect() })
                .filter(|n| !n.candidates.is_empty())
                .collect(),
            missing: missing.iter().filter(|(id, exe)| games.iter().any(|g| g.id == *id && paths::same_path(&g.exe_path, exe))).map(|(id, _)| id.clone()).collect(),
            checking: self.checking.load(Ordering::SeqCst),
        }
    }
}

impl AppCtx {
    /// Look through the watched folders and the library's executables. Run at start and
    /// on request; one check at a time.
    pub fn check_library(&self) -> LibraryCheck {
        if self.watch.checking.swap(true, Ordering::SeqCst) {
            return self.watch.view(&self.library.lock().unwrap().list());
        }
        self.emit();
        let dismissed = self.watch.dismissed.lock().unwrap().clone();
        let mut new_games = Vec::new();
        for folder in self.settings().watched_folders {
            if !drive_present(&folder) || !Path::new(&folder).is_dir() {
                continue;
            }
            let Ok(found) = self.scan_folder(&folder) else { continue };
            let candidates: Vec<ScanCandidate> = found.into_iter().filter(|c| !c.already_in_library && !dismissed.contains(&new_key(&c.exe_path))).collect();
            if !candidates.is_empty() {
                new_games.push(NewGames { folder, candidates });
            }
        }
        let missing: Vec<Missing> = self
            .library
            .lock()
            .unwrap()
            .list()
            .into_iter()
            .filter(|g| !g.exe_path.is_empty() && drive_present(&g.exe_path) && !Path::new(&g.exe_path).exists())
            .filter(|g| !dismissed.contains(&missing_key(&g.id, &g.exe_path)))
            .map(|g| (g.id, g.exe_path))
            .collect();
        *self.watch.found.lock().unwrap() = Found { new_games, missing };
        self.watch.checking.store(false, Ordering::SeqCst);
        self.emit();
        self.watch.view(&self.library.lock().unwrap().list())
    }

    /// Do not bring these up again: the new games found in `target` (a watched folder),
    /// or the missing executable of game `target`.
    pub fn dismiss_library_finding(&self, kind: &str, target: &str) -> Result<()> {
        let keys = {
            let mut found = self.watch.found.lock().unwrap();
            match kind {
                "new" => {
                    let (taken, kept): (Vec<NewGames>, Vec<NewGames>) = found.new_games.drain(..).partition(|n| paths::same_path(&n.folder, target));
                    found.new_games = kept;
                    taken.iter().flat_map(|n| n.candidates.iter().map(|c| new_key(&c.exe_path))).collect::<Vec<_>>()
                }
                "missing" => {
                    let (taken, kept): (Vec<Missing>, Vec<Missing>) = found.missing.drain(..).partition(|(id, _)| id == target);
                    found.missing = kept;
                    taken.iter().map(|(id, exe)| missing_key(id, exe)).collect()
                }
                _ => return Err(Error::validation("Unknown finding.")),
            }
        };
        self.watch.dismiss(keys);
        self.emit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    fn touch_exe(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), vec![0u8; 4096]).unwrap();
    }

    #[test]
    fn watched_folders_offer_new_games_and_missing_executables_once() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let watched = rig.tmp.path().join("library");
        touch_exe(&watched.join("Moss Harbor"), "MossHarbor.exe");
        touch_exe(&watched.join("Cinder Road"), "CinderRoad.exe");
        // Nothing watched yet, nothing missing: an empty check, left out of the state.
        assert!(rig.ctx.check_library().is_empty());
        assert!(rig.ctx.snapshot().library_check.is_none());

        rig.ctx.update_settings(&SettingsPatch { watched_folders: Some(vec![text(&watched)]), ..Default::default() }).unwrap();
        let check = rig.ctx.check_library();
        assert_eq!(check.new_games.len(), 1);
        let names: Vec<&str> = check.new_games[0].candidates.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Cinder Road", "Moss Harbor"]);

        // Adding one of them drops it from the banner at once.
        let moss = check.new_games[0].candidates[1].exe_path.clone();
        rig.ctx.add_game(&GameInput { name: "Moss Harbor".into(), exe_path: moss, ..Default::default() }).unwrap();
        let view = rig.ctx.snapshot().library_check.unwrap();
        assert_eq!(view.new_games[0].candidates.len(), 1);

        // Dismissed: not offered again, even after a new check, until a new game appears.
        rig.ctx.dismiss_library_finding("new", &text(&watched)).unwrap();
        assert!(rig.ctx.snapshot().library_check.is_none());
        assert!(rig.ctx.check_library().new_games.is_empty());
        touch_exe(&watched.join("Pale Lantern"), "PaleLantern.exe");
        assert_eq!(rig.ctx.check_library().new_games[0].candidates.len(), 1);

        // The game's executable goes missing.
        fs::remove_file(&rig.exe).unwrap();
        let check = rig.ctx.check_library();
        assert_eq!(check.missing, vec![rig.id.clone()]);
        rig.ctx.dismiss_library_finding("missing", &rig.id).unwrap();
        assert!(rig.ctx.check_library().missing.is_empty());
        assert!(rig.ctx.dismiss_library_finding("other", "x").is_err());

        // Dismissals are remembered across restarts.
        let again = AppCtx::new(rig.tmp.path().join("data"), rig.known.clone(), rig.http.clone(), rig.secrets.clone());
        assert!(again.check_library().missing.is_empty());
    }

    #[test]
    fn a_found_executable_or_a_removed_game_drops_out() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let moved = rig.tmp.path().join("moved");
        fs::create_dir_all(&moved).unwrap();
        fs::rename(&rig.exe, moved.join("game.exe")).unwrap();
        assert_eq!(rig.ctx.check_library().missing, vec![rig.id.clone()]);
        rig.ctx.update_game(&rig.id, &GamePatch { exe_path: Some(text(&moved.join("game.exe"))), ..Default::default() }).unwrap();
        assert!(rig.ctx.snapshot().library_check.is_none());

        fs::remove_file(moved.join("game.exe")).unwrap();
        assert_eq!(rig.ctx.check_library().missing.len(), 1);
        rig.ctx.remove_game(&rig.id).unwrap();
        assert!(rig.ctx.snapshot().library_check.is_none());
    }
}
