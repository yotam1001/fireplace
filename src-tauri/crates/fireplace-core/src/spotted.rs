//! "Saves spotted after play": for a game with no save folder, the usual save locations
//! are looked at when it starts and again when it exits, and the folders the session
//! created or wrote to are offered as its save folder. Only ever offered, never applied.
//!
//! Both looks are bounded (folder depth, entries read, time), so a huge Documents folder
//! costs a few seconds at most and can never hold up the end of a session for long.
//! Files are judged by their modified time, so the first look only has to remember which
//! folders existed: it may run alongside the game's start without any race mattering.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::emulators::emulator_roots;
use crate::fsutil::path_string;
use crate::model::{Confidence, SaveSuggestion, SuggestionKind};
use crate::paths::{self, compare_key, KnownDirs};
use crate::suggest::{default_search_roots, is_generic_dir, is_save_dir_name, name_match_score};

/// Entries read per look, across all roots.
pub const MAX_ENTRIES: usize = 60_000;
/// Time per look, across all roots.
pub const MAX_TIME: Duration = Duration::from_secs(3);
/// Files written this little before the session began still count (clock and file-system
/// timestamp granularity).
const SLACK: Duration = Duration::from_secs(2);
/// A folder needs at least this much evidence to be offered.
const MIN_SCORE: i32 = 40;
const MAX_OFFERED: usize = 3;

/// One place that is looked through.
#[derive(Debug, Clone)]
pub struct WatchRoot {
    pub label: String,
    pub dir: PathBuf,
    /// Folder levels below `dir` that are read (1 = its direct children).
    pub depth: u8,
    /// Offer only the folder at exactly this level (an emulator's per-app folder).
    pub level: Option<u8>,
    pub kind: SuggestionKind,
}

/// The suggester's save locations, the emulators' folders and the game's own folder.
pub fn watch_roots(known: &KnownDirs, game_dir: Option<&str>) -> Vec<WatchRoot> {
    let mut roots: Vec<WatchRoot> = default_search_roots(known)
        .into_iter()
        .map(|r| WatchRoot { label: r.label, dir: PathBuf::from(r.dir), depth: 4, level: None, kind: SuggestionKind::Name })
        .collect();
    for e in emulator_roots(known) {
        if !roots.iter().any(|r| paths::same_path(&path_string(&r.dir), &path_string(&e.root))) {
            roots.push(WatchRoot { label: e.label.to_string(), dir: e.root, depth: 3, level: Some(1), kind: SuggestionKind::Emulator });
        }
    }
    if let Some(dir) = game_dir.filter(|d| !d.is_empty()) {
        roots.push(WatchRoot { label: "Game folder".into(), dir: PathBuf::from(dir), depth: 3, level: None, kind: SuggestionKind::GameFolder });
    }
    roots
}

/// Folders that are never anyone's saves and are not looked inside: caches, logs, crash
/// dumps, temporary files, GPU vendors, browsers, launchers and chat apps, which all write
/// while a game runs.
pub fn is_noise_dir(name: &str) -> bool {
    const NOISE: [&str; 44] = [
        "logs", "log", "crashes", "crash", "crashreports", "crash reports", "crashreporter", "crashpad", "dumps", "minidumps", "temp", "tmp",
        "nvidia", "nvidia corporation", "amd", "intel", "d3dscache", "dxcache", "glcache", "google", "mozilla", "microsoft", "packages",
        "bravesoftware", "opera software", "vivaldi", "chromium", "discord", "spotify", "slack", "steam", "epicgameslauncher", "epic games",
        "battle.net", "gog.com", "origin", "ea desktop", "ubisoft game launcher", "electron", "npm-cache", "pip", "unrealengine", "squirreltemp", "webview2",
    ];
    let lower = name.to_ascii_lowercase();
    NOISE.contains(&lower.as_str()) || lower.contains("cache") || lower.ends_with(".tmp") || lower.starts_with('.') || is_generic_dir(name)
}

/// Files written as a side effect of running anything.
fn is_noise_file(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "log" | "tmp" | "temp" | "dmp" | "mdmp" | "etl" | "lock" | "pid" | "pf" | "crash")
}

fn is_save_file(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(
        ext.as_str(),
        "sav" | "save" | "sv" | "savegame" | "dat" | "bin" | "sl2" | "ess" | "es3" | "rpgsave" | "rvdata2" | "rxdata" | "sol" | "slot" | "profile" | "gam"
    )
}

struct Budget {
    entries: usize,
    deadline: Instant,
}

impl Budget {
    fn new(entries: usize, time: Duration) -> Self {
        Budget { entries, deadline: Instant::now() + time }
    }

    fn take(&mut self) -> bool {
        if self.spent() {
            return false;
        }
        self.entries -= 1;
        true
    }

    /// Out of entries or out of time. Checked before every folder is opened as well as
    /// for every entry: opening one on a slow drive can take a while by itself.
    fn spent(&mut self) -> bool {
        if self.entries == 0 || Instant::now() >= self.deadline {
            self.entries = 0;
            return true;
        }
        false
    }
}

/// One folder as read: its sub-folders and its files with their modified times.
struct Listing {
    dir: PathBuf,
    level: u8,
    subdirs: Vec<PathBuf>,
    files: Vec<(String, SystemTime)>,
    complete: bool,
}

/// Read `root` breadth first (shallow folders before deep ones, so a budget that runs
/// out leaves the deep ones unread), skipping links, noise and the other roots.
fn walk(root: &WatchRoot, skip: &HashSet<String>, budget: &mut Budget, mut each: impl FnMut(&Listing)) {
    let mut queue = VecDeque::from([(root.dir.clone(), 0u8)]);
    while let Some((dir, level)) = queue.pop_front() {
        if budget.spent() {
            return;
        }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        let mut listing = Listing { dir, level, subdirs: Vec::new(), files: Vec::new(), complete: true };
        for entry in read.flatten() {
            if !budget.take() {
                listing.complete = false;
                break;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                let path = entry.path();
                if !is_noise_dir(&name) && !skip.contains(&compare_key(&path_string(&path))) {
                    if level < root.depth {
                        queue.push_back((path.clone(), level + 1));
                    }
                    listing.subdirs.push(path);
                }
            } else if let Some(modified) = entry.metadata().ok().and_then(|m| m.modified().ok()) {
                listing.files.push((name, modified));
            }
        }
        let out_of_budget = !listing.complete;
        each(&listing);
        if out_of_budget {
            return;
        }
    }
}

/// The user's Downloads, Desktop and Documents folders.
fn everyday_folders(known: &KnownDirs) -> Vec<String> {
    let home = known.user_profile.iter().flat_map(|h| [paths::join(h, "Downloads"), paths::join(h, "Desktop")]);
    known.documents.iter().cloned().chain(home).collect()
}

fn other_roots(roots: &[WatchRoot], i: usize) -> HashSet<String> {
    roots.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, r)| compare_key(&path_string(&r.dir))).collect()
}

/// Which folders existed when the game started.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Every folder seen (compare keys).
    dirs: HashSet<String>,
    /// The folders whose contents were read in full.
    listed: HashSet<String>,
}

impl Snapshot {
    pub fn take(roots: &[WatchRoot]) -> Snapshot {
        Self::take_within(roots, MAX_ENTRIES, MAX_TIME)
    }

    pub fn take_within(roots: &[WatchRoot], entries: usize, time: Duration) -> Snapshot {
        let mut snap = Snapshot::default();
        let mut budget = Budget::new(entries, time);
        for (i, root) in roots.iter().enumerate() {
            if budget.spent() {
                break;
            }
            walk(root, &other_roots(roots, i), &mut budget, |l| {
                let key = compare_key(&path_string(&l.dir));
                for d in &l.subdirs {
                    snap.dirs.insert(compare_key(&path_string(d)));
                }
                if l.complete {
                    snap.listed.insert(key.clone());
                }
                snap.dirs.insert(key);
            });
        }
        snap
    }

    pub fn folders_seen(&self) -> usize {
        self.dirs.len()
    }

    /// Not seen at the start, inside a folder that was read in full then.
    fn is_new(&self, dir: &str) -> bool {
        let mut key = compare_key(dir);
        if self.dirs.contains(&key) {
            return false;
        }
        while let Some(parent) = paths::parent_dir(&key) {
            key = compare_key(&parent);
            if self.dirs.contains(&key) {
                return self.listed.contains(&key);
            }
        }
        false
    }
}

/// What a session left in one candidate folder (and the folders inside it).
#[derive(Default)]
struct Evidence {
    saves: bool,
    other: bool,
    new: bool,
    files: usize,
}

pub struct SpotInput<'a> {
    pub roots: &'a [WatchRoot],
    pub before: &'a Snapshot,
    /// When the game was started.
    pub since: SystemTime,
    /// The game's name, its executable's stem and its folder's name.
    pub names: &'a [String],
    pub known: &'a KnownDirs,
    /// Other games' save folders: never offered, nor anything overlapping them.
    pub taken: &'a [String],
}

/// The folders the session created or wrote to, best first (at most three).
pub fn spot(input: &SpotInput) -> Vec<SaveSuggestion> {
    spot_within(input, MAX_ENTRIES, MAX_TIME)
}

pub fn spot_within(input: &SpotInput, entries: usize, time: Duration) -> Vec<SaveSuggestion> {
    let since = input.since.checked_sub(SLACK).unwrap_or(input.since);
    let mut budget = Budget::new(entries, time);
    // (root index, candidate path, its level, evidence)
    let mut found: Vec<(usize, String, u8, Evidence)> = Vec::new();
    for (i, root) in input.roots.iter().enumerate() {
        if budget.spent() {
            break;
        }
        let root_text = path_string(&root.dir);
        walk(root, &other_roots(input.roots, i), &mut budget, |l| {
            if l.level == 0 {
                return;
            }
            let dir = paths::normalize(&path_string(&l.dir));
            let written: Vec<&String> = l.files.iter().filter(|(n, t)| *t >= since && !is_noise_file(n)).map(|(n, _)| n).collect();
            let new = input.before.is_new(&dir) && !l.files.is_empty();
            if written.is_empty() && !new {
                return;
            }
            // The folder and each of its parents below the root collect what was written here.
            let levels: Vec<u8> = match root.level {
                Some(at) if l.level >= at => vec![at],
                Some(_) => Vec::new(),
                None => (1..=l.level).collect(),
            };
            for level in levels {
                let up = (l.level - level) as usize;
                let path = (0..up).fold(dir.clone(), |p, _| paths::parent_dir(&p).unwrap_or(p));
                if !paths::is_inside(&root_text, &path) {
                    continue;
                }
                let at = match found.iter().position(|(r, p, _, _)| *r == i && paths::same_path(p, &path)) {
                    Some(at) => at,
                    None => {
                        found.push((i, path, level, Evidence::default()));
                        found.len() - 1
                    }
                };
                let e = &mut found[at].3;
                e.saves |= written.iter().any(|n| is_save_file(n));
                e.other |= written.iter().any(|n| !is_save_file(n));
                e.new |= new;
                e.files += written.len();
            }
        });
    }

    let exe_dir = input.roots.iter().find(|r| r.kind == SuggestionKind::GameFolder).map(|r| path_string(&r.dir));
    let tokens = input.known.token_env(exe_dir.as_deref());
    // A game run from Downloads, the Desktop or Documents: its "game folder" holds
    // whatever else the user keeps there, so only a folder named for the game counts.
    let everyday_game_dir = exe_dir.as_deref().is_some_and(|dir| everyday_folders(input.known).iter().any(|f| paths::is_inside(f, dir)));
    let mut scored: Vec<(i32, u8, SaveSuggestion)> = found
        .into_iter()
        .filter_map(|(i, path, level, e)| {
            let root = &input.roots[i];
            let below = path_string(Path::new(&path).strip_prefix(&root.dir).ok()?);
            let segments: Vec<&str> = below.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
            let name = segments.iter().map(|s| name_match_score(s, input.names)).max().unwrap_or(0);
            if root.kind == SuggestionKind::GameFolder && everyday_game_dir && name == 0 && name_match_score(&paths::file_name(&path_string(&root.dir)), input.names) == 0 {
                return None;
            }
            let mut score = name * 6 / 10;
            score += if e.saves { 30 } else { 0 };
            score += if segments.iter().any(|s| is_save_dir_name(s)) { 15 } else { 0 };
            score += if e.new { 10 } else { 0 };
            score -= if e.other { 10 } else { 0 };
            score += match root.kind {
                SuggestionKind::Emulator => 45,
                SuggestionKind::GameFolder => 15,
                _ => 0,
            };
            let unsafe_folder = paths::unsafe_save_folder_reason(&path, input.known).is_some();
            let overlaps = input.taken.iter().any(|t| paths::is_inside(t, &path) || paths::is_inside(&path, t));
            if score < MIN_SCORE || e.files == 0 || unsafe_folder || overlaps {
                return None;
            }
            let confidence = if score >= 80 { Confidence::High } else if score >= 55 { Confidence::Medium } else { Confidence::Low };
            let display_path = tokens.tokenize(&path);
            Some((score, level, SaveSuggestion { path, origin: root.label.clone(), score, kind: root.kind, confidence, display_path }))
        })
        .collect();
    // Best first; on a tie the shallower folder, which holds everything the deeper one does.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then_with(|| a.2.path.cmp(&b.2.path)));
    let mut offered: Vec<SaveSuggestion> = Vec::new();
    for (_, _, s) in scored {
        // Save folders may not nest: one of two overlapping folders is offered, the better one.
        if !offered.iter().any(|o| paths::is_inside(&o.path, &s.path) || paths::is_inside(&s.path, &o.path)) {
            offered.push(s);
        }
        if offered.len() == MAX_OFFERED {
            break;
        }
    }
    offered
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        _tmp: tempfile::TempDir,
        home: PathBuf,
        game_dir: PathBuf,
        known: KnownDirs,
    }

    fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let known = KnownDirs {
            user_profile: Some(path_string(&home)),
            app_data: Some(path_string(&home.join("AppData/Roaming"))),
            local_app_data: Some(path_string(&home.join("AppData/Local"))),
            documents: Some(path_string(&home.join("Documents"))),
            public: Some(path_string(&tmp.path().join("Public"))),
            ..Default::default()
        };
        let game_dir = tmp.path().join("games").join("Lantern Hollow");
        fs::create_dir_all(&game_dir).unwrap();
        for d in ["AppData/Roaming", "AppData/Local", "AppData/LocalLow", "Documents/My Games", "Saved Games"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        Rig { _tmp: tmp, home, game_dir, known }
    }

    impl Rig {
        fn roots(&self) -> Vec<WatchRoot> {
            watch_roots(&self.known, Some(&path_string(&self.game_dir)))
        }

        fn write(&self, rel: &str, body: &str) {
            let p = self.home.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }

        fn spot(&self, before: &Snapshot, since: SystemTime, taken: &[String]) -> Vec<SaveSuggestion> {
            let names = vec!["Lantern Hollow".to_string(), "LanternHollow".to_string()];
            spot(&SpotInput { roots: &self.roots(), before, since, names: &names, known: &self.known, taken })
        }
    }

    /// Files dated before the session: written, then their time set into the past.
    fn age(path: &Path) {
        let old = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
    }

    #[test]
    fn a_folder_the_session_wrote_saves_to_is_offered_and_noise_is_not() {
        let r = rig();
        // Present before: an unrelated app's folder and the game's own (empty) folder.
        r.write("AppData/Roaming/Other App/state.json", "{}");
        age(&r.home.join("AppData/Roaming/Other App/state.json"));
        fs::create_dir_all(r.home.join("AppData/LocalLow/Glowworm/Lantern Hollow")).unwrap();
        let before = Snapshot::take(&r.roots());
        assert!(before.folders_seen() > 5);
        let since = SystemTime::now();

        // The session: saves, a log, a shader cache, a browser profile and the other app.
        r.write("AppData/LocalLow/Glowworm/Lantern Hollow/slot1.sav", "save");
        r.write("AppData/LocalLow/Glowworm/Lantern Hollow/Player.log", "log");
        r.write("AppData/Local/Lantern Hollow/ShaderCache/a.bin", "cache");
        r.write("AppData/Local/Google/Chrome/User Data/Default/History", "x");
        r.write("AppData/Local/NVIDIA/DXCache/x.bin", "x");
        r.write("AppData/Roaming/Other App/state.json", "{\"x\":1}");
        r.write("AppData/Local/CrashDumps/game.dmp", "x");

        let out = r.spot(&before, since, &[]);
        let paths: Vec<&str> = out.iter().map(|s| s.display_path.as_str()).collect();
        assert_eq!(paths.first().copied(), Some(r"%LOCALLOW%\Glowworm\Lantern Hollow"), "{paths:?}");
        assert!(!paths.iter().any(|p| p.contains("Cache") || p.contains("Google") || p.contains("NVIDIA") || p.contains("Other App") || p.contains("CrashDumps")), "{paths:?}");
        assert_eq!(out[0].kind, SuggestionKind::Name);
        // Whatever is offered can be set as a save folder.
        let all: Vec<String> = out.iter().map(|s| s.path.clone()).collect();
        assert!(crate::library::clean_save_folders(&all, &r.known).is_ok(), "{all:?}");

        // Nothing written since: nothing offered. Another game's folder: never offered.
        assert!(r.spot(&before, SystemTime::now() + Duration::from_secs(60), &[]).is_empty());
        let taken = vec![path_string(&r.home.join("AppData/LocalLow/Glowworm"))];
        assert!(!r.spot(&before, since, &taken).iter().any(|s| s.path.contains("Glowworm")));
    }

    #[test]
    fn a_new_folder_with_unremarkable_names_is_found_by_its_save_files() {
        let r = rig();
        let before = Snapshot::take(&r.roots());
        let since = SystemTime::now();
        // A studio-named folder created during the session, with saves and a settings file.
        r.write("Documents/My Games/Glowworm/profile_1/save0.dat", "s");
        r.write("Documents/My Games/Glowworm/profile_1/backup/save0.dat", "s");
        r.write("Documents/My Games/Glowworm/settings.ini", "s");
        let out = r.spot(&before, since, &[]);
        let paths: Vec<&str> = out.iter().map(|s| s.display_path.as_str()).collect();
        // The profile holds only saves; its parent also has settings, so the profile ranks first.
        assert_eq!(paths.first().copied(), Some(r"%DOCUMENTS%\My Games\Glowworm\profile_1"), "{paths:?}");
        assert!(!paths.iter().any(|p| p.ends_with("backup")), "nested folders are offered once: {paths:?}");
        assert!(!paths.iter().any(|p| p.ends_with("My Games")), "{paths:?}");

        // An old folder that only had its settings touched is not a save folder.
        let r = rig();
        r.write("AppData/Roaming/Glowworm/prefs.ini", "a");
        let before = Snapshot::take(&r.roots());
        let since = SystemTime::now();
        r.write("AppData/Roaming/Glowworm/prefs.ini", "b");
        assert!(r.spot(&before, since, &[]).is_empty());
    }

    #[test]
    fn emulator_and_game_folder_saves_are_offered_at_their_own_level() {
        let r = rig();
        let before = Snapshot::take(&r.roots());
        let since = SystemTime::now();
        r.write("AppData/Roaming/GSE Saves/367520/remote/user1.dat", "s");
        fs::create_dir_all(r.game_dir.join("saves")).unwrap();
        fs::write(r.game_dir.join("saves").join("quick.sav"), "s").unwrap();
        fs::write(r.game_dir.join("game.log"), "l").unwrap();
        let out = r.spot(&before, since, &[]);
        let summary: Vec<(&str, SuggestionKind)> = out.iter().map(|s| (s.display_path.as_str(), s.kind)).collect();
        assert_eq!(summary.first().copied(), Some((r"%APPDATA%\GSE Saves\367520", SuggestionKind::Emulator)), "{summary:?}");
        assert!(summary.contains(&(r"%GAMEDIR%\saves", SuggestionKind::GameFolder)), "{summary:?}");
    }

    #[test]
    fn the_work_is_capped() {
        let r = rig();
        // A big Documents folder: far more entries than a look may read.
        for i in 0..300 {
            fs::create_dir_all(r.home.join(format!("Documents/Project {i}/src"))).unwrap();
        }
        let roots = r.roots();
        let started = Instant::now();
        let before = Snapshot::take_within(&roots, 50, Duration::from_secs(10));
        assert!(before.folders_seen() < 120, "stopped after its entry budget: {}", before.folders_seen());
        let since = SystemTime::now();
        r.write("Documents/Project 299/src/x.sav", "s");
        let names = vec!["Lantern Hollow".to_string()];
        let input = SpotInput { roots: &roots, before: &before, since, names: &names, known: &r.known, taken: &[] };
        assert!(spot_within(&input, 50, Duration::from_secs(10)).is_empty(), "nothing past the budget is read");
        let _ = spot_within(&input, usize::MAX, Duration::ZERO);
        assert!(started.elapsed() < Duration::from_secs(5));
        // A folder that was never read in full is not taken for new.
        assert!(!before.is_new(&path_string(&r.home.join("Documents/Project 299/src"))));
        // Out of time before the first folder: not one is opened.
        assert_eq!(Snapshot::take_within(&roots, usize::MAX, Duration::ZERO).folders_seen(), 0);
    }

    #[test]
    fn a_game_run_from_downloads_is_offered_only_folders_named_for_it() {
        let r = rig();
        let downloads = r.home.join("Downloads");
        let names = vec!["Lantern Hollow".to_string()];
        let spot_in = |game_dir: &Path, before: &Snapshot, since| {
            let roots = watch_roots(&r.known, Some(&path_string(game_dir)));
            spot(&SpotInput { roots: &roots, before, since, names: &names, known: &r.known, taken: &[] })
        };
        // The executable sits loose in Downloads: other downloads are not its saves.
        fs::create_dir_all(&downloads).unwrap();
        let roots = watch_roots(&r.known, Some(&path_string(&downloads)));
        let before = Snapshot::take(&roots);
        let since = SystemTime::now();
        r.write("Downloads/Some Archive/data.sav", "x");
        assert!(spot_in(&downloads, &before, since).is_empty());
        r.write("Downloads/Lantern Hollow Saves/slot.sav", "s");
        let out = spot_in(&downloads, &before, since);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].path.ends_with("Lantern Hollow Saves"), "{out:?}");

        // In a folder of its own there: that folder's name is the game's.
        let own = downloads.join("Lantern Hollow");
        fs::create_dir_all(&own).unwrap();
        let roots = watch_roots(&r.known, Some(&path_string(&own)));
        let before = Snapshot::take(&roots);
        let since = SystemTime::now();
        r.write("Downloads/Lantern Hollow/saves/quick.sav", "s");
        assert!(spot_in(&own, &before, since).iter().any(|s| s.path.ends_with(r"Lantern Hollow\saves")));
    }
}
