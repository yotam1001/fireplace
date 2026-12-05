//! Suggest likely save folders for a game by matching folder names in the usual
//! per-user locations. Suggestions only; the user confirms each one.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::emulators::emulator_roots;
use crate::fsutil::path_string;
use crate::gamefiles::portable_save_dir;
use crate::model::{Confidence, SaveSuggestion, SuggestionKind};
use crate::paths::{self, same_path, unsafe_save_folder_reason, KnownDirs};

#[derive(Debug, Clone)]
pub struct SearchRoot {
    pub label: String,
    pub dir: String,
    /// How many folder levels below `dir` to look at (1 = direct children).
    pub depth: u8,
}

/// The usual places Windows games keep saves.
pub fn default_search_roots(known: &KnownDirs) -> Vec<SearchRoot> {
    let mut roots: Vec<SearchRoot> = Vec::new();
    let mut add = |label: &str, dir: Option<String>, depth: u8| {
        if let Some(dir) = dir {
            if !roots.iter().any(|r| same_path(&r.dir, &dir)) {
                roots.push(SearchRoot { label: label.into(), dir, depth });
            }
        }
    };
    add("Documents\\My Games", known.documents.as_deref().map(|d| paths::join(d, "My Games")), 2);
    add("Documents", known.documents.clone(), 1);
    add("Saved Games", known.saved_games(), 2);
    add("AppData\\Roaming", known.app_data.clone(), 2);
    add("AppData\\Local", known.local_app_data.clone(), 2);
    add("AppData\\LocalLow", known.local_low(), 2);
    roots
}

fn alnum(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

const STOP: [&str; 10] = ["the", "and", "game", "games", "edition", "deluxe", "definitive", "remastered", "complete", "goty"];

fn words(s: &str) -> Vec<String> {
    static CAMEL: OnceLock<Regex> = OnceLock::new();
    let split = CAMEL.get_or_init(|| Regex::new(r"([a-z])([A-Z])").expect("static regex")).replace_all(s, "$1 $2").to_lowercase();
    split
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// 0..100 similarity between a folder name and the names we know for the game.
pub fn name_match_score(folder_name: &str, game_names: &[String]) -> i32 {
    let f = alnum(folder_name);
    if f.len() < 2 {
        return 0;
    }
    let mut best = 0;
    for name in game_names {
        let n = alnum(name);
        if n.len() < 2 {
            continue;
        }
        let score = if f == n {
            100
        } else if n.len() >= 4 && f.contains(&n) {
            80
        } else if f.len() >= 4 && n.contains(&f) {
            70
        } else {
            let nw = words(name);
            let fw: HashSet<String> = words(folder_name).into_iter().collect();
            let hit = nw.iter().filter(|w| fw.contains(*w)).count();
            if nw.len() >= 2 && hit >= 2 && hit as f64 / nw.len() as f64 >= 0.6 {
                55
            } else {
                0
            }
        };
        best = best.max(score);
    }
    best
}

/// Folders in the usual locations that belong to Windows, vendors or tools, never to one
/// game, whatever a game's name happens to contain.
pub(crate) fn is_generic_dir(name: &str) -> bool {
    const GENERIC: [&str; 24] = [
        "microsoft", "windows", "packages", "programs", "temp", "tmp", "google", "mozilla", "nvidia", "nvidia corporation", "amd", "intel",
        "apple", "adobe", "steam", "unity", "unrealengine", "crashdumps", "d3dscache", "comms", "publishers", "virtualstore", "connecteddevicesplatform", "cache",
    ];
    GENERIC.contains(&name.to_ascii_lowercase().as_str())
}

pub(crate) fn is_save_dir_name(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(saves?|save ?games?|saved ?games?|save ?data|saved|profiles?|user ?data)$").expect("static regex")
    })
    .is_match(name)
}

fn child_dirs(dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<String> = read
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

pub struct SuggestInput<'a> {
    pub name: &'a str,
    pub exe_path: &'a str,
    pub roots: &'a [SearchRoot],
    /// Already configured folders are left out.
    pub existing: &'a [String],
    pub known: &'a KnownDirs,
    pub limit: usize,
    /// The game's Steam app id (found in its files, or from its Steam match): the
    /// emulators' per-app folders are looked at for it.
    pub app_id: Option<u32>,
}

/// Emulator suggestions rank above every name match (whose best is 105).
const EMULATOR_SCORE: i32 = 150;
const PORTABLE_SCORE: i32 = 140;

/// A real folder (not a link) with something in it, and whether that includes saves
/// rather than only the emulator's bookkeeping (achievements, stats, settings).
fn emulator_folder_state(dir: &Path) -> Option<bool> {
    let meta = fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    let mut any = false;
    let mut saves = false;
    for entry in fs::read_dir(dir).ok()?.flatten().take(200) {
        any = true;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let is_dir = entry.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false);
        let bookkeeping = matches!(name.as_str(), "achievements.json" | "achievements.ini" | "stats" | "settings" | "steam_settings" | "inventory.json" | "items.json");
        if (is_dir && matches!(name.as_str(), "remote" | "saves" | "save" | "savegames")) || !bookkeeping {
            saves = true;
        }
    }
    any.then_some(saves)
}

/// Name matches: the folder is called like the game (100), or contains its name (80):
/// likely. The game's name merely containing the folder's ("playtest", "Windows"), or a
/// few shared words: possible.
fn confidence_for_name(score: i32) -> Confidence {
    if score >= 75 {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

pub fn suggest_save_folders(input: &SuggestInput) -> Vec<SaveSuggestion> {
    let exe_dir = paths::parent_dir(input.exe_path).unwrap_or_default();
    let names = vec![input.name.to_string(), paths::file_stem(input.exe_path), paths::file_name(&exe_dir)];
    let mut found: Vec<SaveSuggestion> = Vec::new();

    let tokens = input.known.token_env((!exe_dir.is_empty()).then_some(exe_dir.as_str()));
    let mut push = |path: String, origin: &str, score: i32, kind: SuggestionKind, confidence: Confidence| {
        // Leave out anything that could not be added anyway: unsafe folders, folders
        // that are, contain or sit inside one already configured (save folders may not
        // nest), and folders that would swallow the game's own folder.
        let overlaps_existing = input.existing.iter().any(|e| paths::is_inside(e, &path) || paths::is_inside(&path, e));
        let holds_game = !exe_dir.is_empty() && paths::is_inside(&path, &exe_dir);
        if unsafe_save_folder_reason(&path, input.known).is_some() || overlaps_existing || holds_game {
            return;
        }
        if let Some(prior) = found.iter_mut().find(|f| same_path(&f.path, &path)) {
            if score > prior.score {
                prior.score = score;
                prior.kind = kind;
                prior.origin = origin.to_string();
            }
            prior.confidence = prior.confidence.max(confidence);
        } else {
            let display_path = tokens.tokenize(&path);
            found.push(SaveSuggestion { path, origin: origin.to_string(), score, kind, confidence, display_path });
        }
    };

    // An emulator's own folder for this app id is certain to be this game's.
    if let Some(app_id) = input.app_id {
        for root in emulator_roots(input.known) {
            let dir = root.app_dir(app_id);
            if let Some(has_saves) = emulator_folder_state(&dir) {
                let confidence = if has_saves { Confidence::High } else { Confidence::Medium };
                let score = if has_saves { EMULATOR_SCORE } else { EMULATOR_SCORE - 10 };
                push(paths::normalize(&path_string(&dir)), root.label, score, SuggestionKind::Emulator, confidence);
            }
        }
    }
    // An emulator told to keep saves inside the game's folder.
    if !input.exe_path.is_empty() {
        if let Some(dir) = portable_save_dir(Path::new(input.exe_path), None) {
            let specific = input.app_id.map(|id| dir.join(id.to_string())).filter(|d| emulator_folder_state(d).is_some());
            let (dir, confidence) = match specific {
                Some(d) => (d, Confidence::High),
                None => (dir, Confidence::Medium),
            };
            push(paths::normalize(&path_string(&dir)), "Portable emulator saves", PORTABLE_SCORE, SuggestionKind::Portable, confidence);
        }
    }

    for root in input.roots {
        let root_dir = Path::new(&root.dir);
        for child in child_dirs(root_dir) {
            if is_generic_dir(&child) {
                continue;
            }
            let full = root_dir.join(&child);
            let score = name_match_score(&child, &names);
            if score > 0 {
                push(paths::normalize(&path_string(&full)), &root.label, score, SuggestionKind::Name, confidence_for_name(score));
                // Unreal Engine layout: <Game>\Saved\SaveGames
                if child_dirs(&full.join("Saved")).iter().any(|d| d.eq_ignore_ascii_case("SaveGames")) {
                    push(paths::normalize(&path_string(&full.join("Saved").join("SaveGames"))), &root.label, score + 5, SuggestionKind::Name, confidence_for_name(score + 5));
                }
                continue;
            }
            if root.depth < 2 {
                continue;
            }
            // Publisher\Game layout, e.g. AppData\LocalLow\<Studio>\<Game>
            for grand in child_dirs(&full).into_iter().filter(|g| !is_generic_dir(g)) {
                let s = name_match_score(&grand, &names);
                if s > 0 {
                    push(paths::normalize(&path_string(&full.join(&grand))), &root.label, s - 5, SuggestionKind::Name, confidence_for_name(s - 5));
                }
            }
        }
    }

    // Saves kept next to the game.
    if !exe_dir.is_empty() {
        for child in child_dirs(Path::new(&exe_dir)) {
            if is_save_dir_name(&child) {
                push(paths::join(&exe_dir, &child), "Game folder", 60, SuggestionKind::GameFolder, Confidence::Medium);
            }
        }
    }

    // Two suggestions where one contains the other cannot both be accepted. Keep the
    // more specific (deeper) one: it is the narrower, safer thing to back up and restore.
    let all = found.clone();
    found.retain(|f| !all.iter().any(|other| !same_path(&other.path, &f.path) && paths::is_inside(&f.path, &other.path)));
    found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    found.truncate(input.limit);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn scores_names() {
        assert_eq!(name_match_score("Hollow Knight", &names(&["Hollow Knight"])), 100);
        assert_eq!(name_match_score("HollowKnight", &names(&["Hollow Knight"])), 100);
        assert_eq!(name_match_score("Hollow Knight Silksong", &names(&["Hollow Knight"])), 80);
        assert_eq!(name_match_score("Stardew", &names(&["Stardew Valley"])), 70);
        assert_eq!(name_match_score("Microsoft", &names(&["Hollow Knight"])), 0);
        assert_eq!(name_match_score("Witcher Wild Hunt", &names(&["The Witcher 3 Wild Hunt"])), 55);
    }

    #[test]
    fn finds_saves_in_injected_roots_and_game_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let known = KnownDirs {
            user_profile: Some(path_string(&home)),
            app_data: Some(path_string(&home.join("AppData/Roaming"))),
            local_app_data: Some(path_string(&home.join("AppData/Local"))),
            documents: Some(path_string(&home.join("Documents"))),
            ..Default::default()
        };
        for d in [
            "AppData/LocalLow/Team Cherry/Hollow Knight",
            "AppData/LocalLow/Other Studio/Unrelated",
            "Documents/My Games/HollowKnight",
            "AppData/Local/HollowKnight/Saved/SaveGames",
            "Saved Games/Something Else",
            "Saved Games/Hollow Knight/Profiles",
            "AppData/Roaming/Hollow Knight",
        ] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        let game_dir = tmp.path().join("games").join("Hollow Knight");
        fs::create_dir_all(game_dir.join("Saves")).unwrap();
        fs::create_dir_all(game_dir.join("hollow_knight_Data")).unwrap();
        let exe = path_string(&game_dir.join("hollow_knight.exe"));

        let roots = default_search_roots(&known);
        let existing = vec![
            path_string(&home.join("Documents/My Games/HollowKnight")),
            // A folder inside a would-be suggestion.
            path_string(&home.join("Saved Games/Hollow Knight/Profiles")),
            path_string(&home.join("AppData/Roaming/Hollow Knight")),
        ];
        let out = suggest_save_folders(&SuggestInput {
            name: "Hollow Knight",
            exe_path: &exe,
            roots: &roots,
            existing: &existing,
            known: &known,
            limit: 8,
            app_id: None,
        });
        let found: Vec<(String, i32)> = out.iter().map(|s| (s.path.clone(), s.score)).collect();
        let has = |suffix: &str| found.iter().any(|(p, _)| p.ends_with(suffix));
        assert!(has("AppData\\Local\\HollowKnight\\Saved\\SaveGames"), "{found:?}");
        assert!(!has("AppData\\Local\\HollowKnight"), "nested suggestions keep only the more specific one: {found:?}");
        assert!(!has("Saved Games\\Hollow Knight"), "contains a configured folder: {found:?}");
        assert!(!has("Roaming\\Hollow Knight"), "already configured: {found:?}");
        // Whatever is suggested can be added alongside what is configured, and together.
        let mut all: Vec<String> = existing.clone();
        all.extend(out.iter().map(|s| s.path.clone()));
        assert!(crate::library::clean_save_folders(&all, &known).is_ok(), "{all:?}");
        assert!(crate::library::check_save_folders_against_game(&exe, &all).is_ok());
        assert!(has("LocalLow\\Team Cherry\\Hollow Knight"), "{found:?}");
        assert!(has("games\\Hollow Knight\\Saves"), "{found:?}");
        assert!(!has("My Games\\HollowKnight"), "already configured: {found:?}");
        assert!(!has("Unrelated") && !has("Something Else"), "{found:?}");
        assert!(out[0].path.ends_with("Saved\\SaveGames"), "best first: {found:?}");
        assert_eq!(out.iter().find(|s| s.path.ends_with("Saves")).unwrap().origin, "Game folder");
    }

    #[test]
    fn generic_folders_are_never_suggested_and_weak_matches_are_only_possible() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let known = KnownDirs { user_profile: Some(path_string(&home)), local_app_data: Some(path_string(&home.join("AppData/Local"))), documents: Some(path_string(&home.join("Documents"))), ..Default::default() };
        for d in ["AppData/Local/Microsoft/Windows", "Documents/playtest", "AppData/Local/ScissorFighter"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        let exe = path_string(&tmp.path().join("g").join("ScissorFighter-playtest-10").join("schema-engine-windows.exe"));
        let roots = default_search_roots(&known);
        let out = suggest_save_folders(&SuggestInput { name: "ScissorFighter", exe_path: &exe, roots: &roots, existing: &[], known: &known, limit: 8, app_id: None });
        let found: Vec<(String, Confidence)> = out.iter().map(|s| (s.display_path.clone(), s.confidence)).collect();
        assert!(!found.iter().any(|(p, _)| p.contains("Microsoft")), "{found:?}");
        assert_eq!(out.iter().find(|s| s.path.ends_with("playtest")).map(|s| s.confidence), Some(Confidence::Low), "{found:?}");
        assert_eq!(out.iter().find(|s| s.path.ends_with("ScissorFighter")).map(|s| s.confidence), Some(Confidence::Medium), "{found:?}");
    }

    #[test]
    fn emulator_folders_rank_above_name_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let public = tmp.path().join("Public");
        let known = KnownDirs {
            user_profile: Some(path_string(&home)),
            app_data: Some(path_string(&home.join("AppData/Roaming"))),
            local_app_data: Some(path_string(&home.join("AppData/Local"))),
            documents: Some(path_string(&home.join("Documents"))),
            public: Some(path_string(&public)),
            ..Default::default()
        };
        let mk = |p: &std::path::Path| fs::create_dir_all(p).unwrap();
        // GSE with saves in remote: certain. CODEX with only its achievements file: likely.
        mk(&home.join("AppData/Roaming/GSE Saves/367520/remote"));
        fs::write(home.join("AppData/Roaming/GSE Saves/367520/remote/user1.dat"), b"x").unwrap();
        mk(&public.join("Documents/Steam/CODEX/367520"));
        fs::write(public.join("Documents/Steam/CODEX/367520/achievements.ini"), b"[x]").unwrap();
        // An empty per-app folder says nothing; another app's folder is not this game's.
        mk(&public.join("Documents/OnlineFix/367520"));
        mk(&home.join("AppData/Roaming/GSE Saves/999999/remote"));
        // And a plain name match.
        mk(&home.join("AppData/LocalLow/Team Cherry/Hollow Knight"));
        // A portable save folder set up in the game's folder.
        let game_dir = tmp.path().join("games").join("Hollow.Knight.v1.5.78-GOG");
        mk(&game_dir.join("saves"));
        fs::write(game_dir.join("local_save.txt"), "saves").unwrap();
        let exe = path_string(&game_dir.join("hollow_knight.exe"));

        let roots = default_search_roots(&known);
        let input = SuggestInput { name: "Hollow Knight", exe_path: &exe, roots: &roots, existing: &[], known: &known, limit: 8, app_id: Some(367520) };
        let out = suggest_save_folders(&input);
        let summary: Vec<(String, SuggestionKind, Confidence)> = out.iter().map(|s| (s.display_path.clone(), s.kind, s.confidence)).collect();
        assert!(out[0].path.ends_with(r"GSE Saves\367520"), "{summary:?}");
        assert_eq!((out[0].kind, out[0].confidence), (SuggestionKind::Emulator, Confidence::High));
        assert_eq!(out[0].display_path, r"%APPDATA%\GSE Saves\367520");
        assert_eq!(out[0].origin, "GSE Saves");
        assert!(out[1].path.ends_with(r"CODEX\367520") && out[1].confidence == Confidence::Medium, "{summary:?}");
        let portable = out.iter().find(|s| s.kind == SuggestionKind::Portable).expect("portable");
        assert_eq!(portable.display_path, r"%GAMEDIR%\saves");
        let name = out.iter().position(|s| s.kind == SuggestionKind::Name).expect("name match");
        assert!(name > 2, "name matches come after the emulator ones: {summary:?}");
        assert!(!out.iter().any(|s| s.path.contains("OnlineFix") || s.path.contains("999999")), "{summary:?}");

        // Without an app id, no emulator folder is offered.
        let out = suggest_save_folders(&SuggestInput { app_id: None, ..input });
        assert!(!out.iter().any(|s| s.kind == SuggestionKind::Emulator));
    }
}
