//! Suggest likely save folders for a game by matching folder names in the usual
//! per-user locations. Suggestions only; the user confirms each one.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::fsutil::path_string;
use crate::model::SaveSuggestion;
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

fn is_save_dir_name(name: &str) -> bool {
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
}

pub fn suggest_save_folders(input: &SuggestInput) -> Vec<SaveSuggestion> {
    let exe_dir = paths::parent_dir(input.exe_path).unwrap_or_default();
    let names = vec![input.name.to_string(), paths::file_stem(input.exe_path), paths::file_name(&exe_dir)];
    let mut found: Vec<SaveSuggestion> = Vec::new();

    let mut push = |path: String, origin: &str, score: i32| {
        // Leave out anything that could not be added anyway: unsafe folders, folders
        // that are, contain or sit inside one already configured (save folders may not
        // nest), and folders that would swallow the game's own folder.
        let overlaps_existing = input.existing.iter().any(|e| paths::is_inside(e, &path) || paths::is_inside(&path, e));
        let holds_game = !exe_dir.is_empty() && paths::is_inside(&path, &exe_dir);
        if unsafe_save_folder_reason(&path, input.known).is_some() || overlaps_existing || holds_game {
            return;
        }
        if let Some(prior) = found.iter_mut().find(|f| same_path(&f.path, &path)) {
            prior.score = prior.score.max(score);
        } else {
            found.push(SaveSuggestion { path, origin: origin.to_string(), score });
        }
    };

    for root in input.roots {
        let root_dir = Path::new(&root.dir);
        for child in child_dirs(root_dir) {
            let full = root_dir.join(&child);
            let score = name_match_score(&child, &names);
            if score > 0 {
                push(paths::normalize(&path_string(&full)), &root.label, score);
                // Unreal Engine layout: <Game>\Saved\SaveGames
                if child_dirs(&full.join("Saved")).iter().any(|d| d.eq_ignore_ascii_case("SaveGames")) {
                    push(paths::normalize(&path_string(&full.join("Saved").join("SaveGames"))), &root.label, score + 5);
                }
                continue;
            }
            if root.depth < 2 {
                continue;
            }
            // Publisher\Game layout, e.g. AppData\LocalLow\<Studio>\<Game>
            for grand in child_dirs(&full) {
                let s = name_match_score(&grand, &names);
                if s > 0 {
                    push(paths::normalize(&path_string(&full.join(&grand))), &root.label, s - 5);
                }
            }
        }
    }

    // Saves kept next to the game.
    if !exe_dir.is_empty() {
        for child in child_dirs(Path::new(&exe_dir)) {
            if is_save_dir_name(&child) {
                push(paths::join(&exe_dir, &child), "Game folder", 60);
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
}
