//! Watched library folders. At start, and when the user asks, every watched folder is
//! scanned (the same scan as "Scan a folder") for games not in the library, and every
//! game's executable is checked to still be there. Nothing is polled in between, and a
//! finding the user dismissed is not brought up again for the same paths.

use std::os::windows::ffi::OsStrExt;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;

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
    /// Oldest first, each once.
    dismissed: Mutex<Vec<String>>,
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

/// `GetDriveTypeW`'s answer for a network drive.
const DRIVE_REMOTE: u32 = 4;

/// A lettered drive's root (`C:\`), when `path` is on one.
fn drive_root(path: &str) -> Option<String> {
    let path = paths::normalize(path);
    paths::is_drive_path(&path).then(|| path.get(..3).map(str::to_string)).flatten()
}

/// On a network drive or share: whether it is there may say only that the network is
/// not, right now.
pub(crate) fn on_network(path: &str) -> bool {
    let Some(root) = drive_root(path) else { return paths::normalize(path).starts_with("\\\\") };
    let wide: Vec<u16> = Path::new(&root).as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated root path that outlives the call.
    unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == DRIVE_REMOTE }
}

/// The drive a path is on is a local one, and is there. An unplugged drive's games are
/// not "missing", and neither are a network drive's.
fn local_drive_present(path: &str) -> bool {
    drive_root(path).is_some_and(|root| !on_network(&root) && Path::new(&root).is_dir())
}

/// Known to be gone: an error (no permission to look, say) is not taken for "missing".
fn known_missing(exe: &str) -> bool {
    !exe.is_empty() && local_drive_present(exe) && matches!(Path::new(exe).try_exists(), Ok(false))
}

/// Lowers the "checking" flag however the check ends.
struct Checking<'a>(&'a AtomicBool);

impl Drop for Checking<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl LibraryWatch {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("library-check.json");
        let stored: Stored = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        LibraryWatch { file, found: Mutex::new(Found::default()), checking: AtomicBool::new(false), dismissed: Mutex::new(stored.dismissed) }
    }

    /// Note `keys` as dismissed and save the list. The caller holds `dismissed`.
    fn dismiss(&self, dismissed: &mut Vec<String>, keys: Vec<String>) {
        for key in keys {
            // Dismissed again: it moves to the newest end, kept for longest.
            dismissed.retain(|k| *k != key);
            dismissed.push(key);
        }
        let excess = dismissed.len().saturating_sub(MAX_DISMISSED);
        dismissed.drain(..excess);
        if let Ok(json) = serde_json::to_vec(&Stored { dismissed: dismissed.clone() }) {
            let _ = fireplace_core::fsutil::write_atomic(&self.file, &json);
        }
    }

    /// The findings as they stand against the library now: a game added since, or one
    /// whose executable was found or which was removed, drops out at once.
    /// A folder no longer watched drops out too.
    pub(crate) fn view(&self, games: &[Game], watched: &[String]) -> LibraryCheck {
        let Found { new_games, missing } = &*self.found.lock().unwrap();
        let known = known_exes(games);
        LibraryCheck {
            new_games: new_games
                .iter()
                .filter(|n| watched.iter().any(|w| paths::same_path(w, &n.folder)))
                .map(|n| NewGames { folder: n.folder.clone(), candidates: n.candidates.iter().filter(|c| !known.contains(&paths::compare_key(&c.exe_path))).cloned().collect() })
                .filter(|n| !n.candidates.is_empty())
                .collect(),
            missing: missing.iter().filter(|(id, exe)| games.iter().any(|g| g.id == *id && paths::same_path(&g.exe_path, exe))).map(|(id, _)| id.clone()).collect(),
            checking: self.checking.load(Ordering::SeqCst),
        }
    }
}

/// The library's executables (compare keys).
fn known_exes(games: &[Game]) -> HashSet<String> {
    games.iter().filter(|g| !g.exe_path.is_empty()).map(|g| paths::compare_key(&g.exe_path)).collect()
}

impl AppCtx {
    fn library_check_view(&self) -> LibraryCheck {
        let games = self.library.lock().unwrap().list();
        self.watch.view(&games, &self.settings().watched_folders)
    }

    /// Look through the watched folders and the library's executables. Run at start and
    /// on request; one check at a time.
    pub fn check_library(&self) -> LibraryCheck {
        if self.watch.checking.swap(true, Ordering::SeqCst) {
            return self.library_check_view();
        }
        let checking = Checking(&self.watch.checking);
        self.emit();
        let mut new_games = Vec::new();
        for folder in self.settings().watched_folders {
            if !paths::is_drive_path(&folder) || !Path::new(&folder).is_dir() {
                continue;
            }
            let Ok(found) = self.scan_folder(&folder) else { continue };
            let candidates: Vec<ScanCandidate> = found.into_iter().filter(|c| !c.already_in_library).collect();
            if !candidates.is_empty() {
                new_games.push(NewGames { folder, candidates });
            }
        }
        // Copied out: the disk is looked at with the library free for everything else.
        let games: Vec<(String, String)> = self.library.lock().unwrap().list().into_iter().map(|g| (g.id, g.exe_path)).collect();
        let missing: Vec<Missing> = games.into_iter().filter(|(_, exe)| known_missing(exe)).collect();
        {
            // Filtered against what is dismissed now, not at the start: something
            // dismissed while the folders were being scanned stays dismissed. Both are
            // held (dismissed, then found, as in a dismiss) until the findings are in, so
            // a dismiss can never fall between the look and the store.
            let dismissed_now = self.watch.dismissed.lock().unwrap();
            let dismissed: HashSet<&String> = dismissed_now.iter().collect();
            let mut found = self.watch.found.lock().unwrap();
            for n in &mut new_games {
                n.candidates.retain(|c| !dismissed.contains(&new_key(&c.exe_path)));
            }
            new_games.retain(|n| !n.candidates.is_empty());
            let missing = missing.into_iter().filter(|(id, exe)| !dismissed.contains(&missing_key(id, exe))).collect();
            *found = Found { new_games, missing };
        }
        drop(checking);
        self.emit();
        self.library_check_view()
    }

    /// Do not bring these up again: the new games found in `target` (a watched folder),
    /// or the missing executable of game `target`.
    pub fn dismiss_library_finding(&self, kind: &str, target: &str) -> Result<()> {
        let known = known_exes(&self.library.lock().unwrap().list());
        {
            // Dismissed, then found: the order a check takes them in.
            let mut dismissed = self.watch.dismissed.lock().unwrap();
            let mut found = self.watch.found.lock().unwrap();
            let keys = match kind {
                // Only what the banner still offers: a game already added from it is not
                // dismissed along with the rest (were it removed later, it would be offered again).
                "new" => {
                    let (taken, kept): (Vec<NewGames>, Vec<NewGames>) = found.new_games.drain(..).partition(|n| paths::same_path(&n.folder, target));
                    found.new_games = kept;
                    taken
                        .iter()
                        .flat_map(|n| n.candidates.iter().filter(|c| !known.contains(&paths::compare_key(&c.exe_path))).map(|c| new_key(&c.exe_path)))
                        .collect::<Vec<_>>()
                }
                "missing" => {
                    let (taken, kept): (Vec<Missing>, Vec<Missing>) = found.missing.drain(..).partition(|(id, _)| id == target);
                    found.missing = kept;
                    taken.iter().map(|(id, exe)| missing_key(id, exe)).collect()
                }
                _ => return Err(Error::validation("Unknown finding.")),
            };
            self.watch.dismiss(&mut dismissed, keys);
        }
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

    #[test]
    fn an_unwatched_folder_drops_out_and_an_added_game_is_not_dismissed_with_the_rest() {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let watched = rig.tmp.path().join("library");
        touch_exe(&watched.join("Moss Harbor"), "MossHarbor.exe");
        touch_exe(&watched.join("Cinder Road"), "CinderRoad.exe");
        let watch = |folders: Vec<String>| rig.ctx.update_settings(&SettingsPatch { watched_folders: Some(folders), ..Default::default() }).unwrap();
        watch(vec![text(&watched)]);
        let check = rig.ctx.check_library();
        assert_eq!(check.new_games[0].candidates.len(), 2);
        assert!(!rig.ctx.snapshot().library_check.unwrap().checking, "the flag is down once the check is over");

        // No longer watched: its findings go at once, without a new check.
        watch(Vec::new());
        assert!(rig.ctx.snapshot().library_check.is_none());
        watch(vec![text(&watched)]);
        assert_eq!(rig.ctx.snapshot().library_check.unwrap().new_games[0].candidates.len(), 2);

        // One is added from the banner, the rest dismissed. Removed again later, the added
        // one is offered again: it was never among those dismissed.
        let moss = check.new_games[0].candidates.iter().find(|c| c.name == "Moss Harbor").unwrap().exe_path.clone();
        let added = rig.ctx.add_game(&GameInput { name: "Moss Harbor".into(), exe_path: moss, ..Default::default() }).unwrap();
        rig.ctx.dismiss_library_finding("new", &text(&watched)).unwrap();
        rig.ctx.remove_game(&added.id).unwrap();
        let names: Vec<String> = rig.ctx.check_library().new_games.iter().flat_map(|n| n.candidates.iter().map(|c| c.name.clone())).collect();
        assert_eq!(names, ["Moss Harbor"]);
    }

    #[test]
    fn dismissals_are_forgotten_oldest_first_and_odd_paths_are_never_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = LibraryWatch::load(tmp.path());
        let dismiss = |keys: Vec<String>| watch.dismiss(&mut watch.dismissed.lock().unwrap(), keys);
        dismiss(vec!["new:z-oldest".into()]);
        dismiss((0..MAX_DISMISSED).map(|i| format!("new:a{i:05}")).collect());
        dismiss(vec!["new:a00001".into()]);
        let kept = watch.dismissed.lock().unwrap().clone();
        assert_eq!(kept.len(), MAX_DISMISSED);
        assert!(!kept.contains(&"new:z-oldest".to_string()), "the oldest goes, not the last in sort order");
        assert_eq!(kept.last().map(String::as_str), Some("new:a00001"), "dismissed again: newest");
        assert_eq!(LibraryWatch::load(tmp.path()).dismissed.lock().unwrap().clone(), kept);

        assert_eq!(drive_root("  c:/Games/x  ").as_deref(), Some("c:\\"));
        for odd in ["", "é", r"ü:\x", "C:", r"\\server\share\game.exe", r"relative\game.exe"] {
            assert!(!known_missing(odd), "{odd:?}");
        }
        assert!(on_network(r"\\server\share\game.exe"));
        assert!(!on_network(&std::env::var("SystemRoot").unwrap()));
        let gone = tmp.path().join("gone.exe");
        assert!(known_missing(&text(&gone)));
    }
}
