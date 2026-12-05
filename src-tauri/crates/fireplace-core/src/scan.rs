//! "Scan a folder": propose one game per subfolder by picking its most plausible executable.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::error::{Error, Result};
use crate::fsutil::path_string;
use crate::gamefiles::detect_app_id;
use crate::library::prettify_name;
use crate::model::DetectedApp;
use crate::paths;

fn excluded_name() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Executables that are never the game itself.
        let parts = [
            "^unins", "uninstall", "setup", "install", "redist", "vc_?redist", "dxsetup", "dxwebsetup", "directx",
            "dotnet", r"^ndp\d", "oalinst", "physx", "crash(handler|report|pad|sender|dump)", "bugreport", "bugsplat",
            "errorreport", "reporter", "dumper", "prereq", "updater", "^update", "patcher", "cefprocess",
            "cefsubprocess", "subprocess", "webhelper", "qtwebengineprocess", "notification_helper", "easyanticheat",
            "^eac", "battleye", "^beservice", "touchup", "cleanup", "activation", "^7z", "ffmpeg", "dxdiag",
            "steamcmd", "gamelaunchhelper", "quicksfv", "dowser", "^python", "vconsole", "shadercompile",
            "handler(32|64)?$", "diagnostic", "benchmark", "language ?selector",
        ];
        Regex::new(&format!("(?i){}", parts.join("|"))).expect("static regex")
    })
}

fn excluded_dir() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Folders that only hold installers, runtimes or anti-cheat.
        Regex::new(r"(?i)^(_?commonredist|_?redist(ributables?)?|directx|dotnet(fx)?|vcredist|_{0,2}installers?|support|easyanticheat|battleye|thirdparty|prerequisites?|extras|tools|sdk|docs?|manual|soundtrack|ost|__macosx|\.git)$")
            .expect("static regex")
    })
}

fn penalised_name() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Not excluded outright, but rarely the thing the player wants.
    RE.get_or_init(|| {
        Regex::new(r"(?i)(launcher|config|settings|server|dedicated|editor|modtool|modkit|debug|test|tool|util|console|cmd$|_be$|vr$)")
            .expect("static regex")
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExeInfo {
    /// Path relative to the game folder, using backslashes.
    pub rel_path: String,
    pub size_bytes: u64,
    /// Names of directories sitting next to the exe.
    pub sibling_dirs: Vec<String>,
}

fn alnum(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

fn acronym(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).collect::<String>().to_lowercase()
}

pub fn is_excluded_exe(file_name: &str) -> bool {
    excluded_name().is_match(&paths::file_stem(file_name))
}

pub fn is_excluded_dir(dir_name: &str) -> bool {
    excluded_dir().is_match(dir_name)
}

/// Higher is more likely to be the game's main executable. `None` for excluded files.
pub fn score_exe(exe: &ExeInfo, folder_name: &str) -> Option<f64> {
    let base = paths::file_stem(&exe.rel_path);
    if is_excluded_exe(&base) {
        return None;
    }
    let parts: Vec<&str> = exe.rel_path.split('\\').collect();
    if parts[..parts.len() - 1].iter().any(|d| is_excluded_dir(d)) {
        return None;
    }

    let mut score = 0.0;
    score -= (parts.len() - 1) as f64 * 8.0;

    let a = alnum(&base);
    let pretty = prettify_name(folder_name);
    let f = alnum(&pretty);
    let f_raw = alnum(folder_name);
    if !a.is_empty() && (a == f || a == f_raw) {
        score += 40.0;
    } else if a.len() >= 3 && (f.contains(&a) || f_raw.contains(&a) || (f.len() >= 3 && a.contains(&f))) {
        score += 25.0;
    } else if a.len() >= 2 && acronym(&pretty) == a {
        score += 20.0;
    }

    // Unity ships "<Name>.exe" next to "<Name>_Data".
    let unity_dir = format!("{}_data", base.to_lowercase());
    if exe.sibling_dirs.iter().any(|d| d.to_lowercase() == unity_dir) {
        score += 50.0;
    }

    // Larger executables are more likely the game than a helper; cap the influence.
    let mb = exe.size_bytes as f64 / (1024.0 * 1024.0);
    score += ((1.0 + mb).log2() * 4.0).min(20.0);

    if penalised_name().is_match(&base) {
        score -= 18.0;
    }
    let lower = base.to_lowercase();
    if lower.ends_with("32") || lower.ends_with("x86") {
        score -= 5.0;
    }
    Some(score)
}

/// Best executable first, then up to four runners-up.
pub fn pick_best_exe(exes: &[ExeInfo], folder_name: &str) -> Option<(ExeInfo, Vec<ExeInfo>)> {
    let mut scored: Vec<(f64, &ExeInfo)> = exes.iter().filter_map(|e| score_exe(e, folder_name).map(|s| (s, e))).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));
    let mut it = scored.into_iter().map(|(_, e)| e.clone());
    let best = it.next()?;
    Some((best, it.take(4).collect()))
}

const MAX_DEPTH: usize = 4;
const MAX_ENTRIES_PER_GAME: usize = 4000;

fn collect_exes(game_dir: &Path) -> Vec<ExeInfo> {
    fn walk(dir: &Path, rel: &str, depth: usize, budget: &mut usize, out: &mut Vec<ExeInfo>) {
        let Ok(read) = fs::read_dir(dir) else { return };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in read.flatten() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                dirs.push(name);
            } else if ft.is_file() && name.to_lowercase().ends_with(".exe") {
                if let Ok(meta) = entry.metadata() {
                    files.push((name, meta.len()));
                }
            }
        }
        dirs.sort();
        for (name, size) in files {
            let rel_path = if rel.is_empty() { name } else { format!("{rel}\\{name}") };
            out.push(ExeInfo { rel_path, size_bytes: size, sibling_dirs: dirs.clone() });
        }
        if depth >= MAX_DEPTH {
            return;
        }
        for d in &dirs {
            if is_excluded_dir(d) {
                continue;
            }
            let child_rel = if rel.is_empty() { d.clone() } else { format!("{rel}\\{d}") };
            walk(&dir.join(d), &child_rel, depth + 1, budget, out);
        }
    }
    let mut out = Vec::new();
    let mut budget = MAX_ENTRIES_PER_GAME;
    walk(game_dir, "", 0, &mut budget, &mut out);
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct FolderCandidate {
    pub name: String,
    pub folder: String,
    pub exe_path: String,
    pub alternatives: Vec<String>,
    /// The Steam app id named by the game's files, if any.
    pub steam_app: Option<DetectedApp>,
    /// The folder's own name, before cleaning.
    pub folder_name: String,
}

/// True when the executable's name ties it to the folder it sits in (same name, one
/// contains the other, or the Unity `<Name>_Data` layout): the folder is that game.
fn belongs_to_folder(exe: &ExeInfo, folder_name: &str) -> bool {
    let base = paths::file_stem(&exe.rel_path);
    let a = alnum(&base);
    let f = alnum(&prettify_name(folder_name));
    let f_raw = alnum(folder_name);
    let named_alike = !a.is_empty() && (a == f || a == f_raw || (a.len() >= 3 && (f.contains(&a) || f_raw.contains(&a) || (f.len() >= 3 && a.contains(&f)))));
    let unity_dir = format!("{}_data", base.to_lowercase());
    named_alike || exe.sibling_dirs.iter().any(|d| d.to_lowercase() == unity_dir)
}

/// A display name for a candidate: the folder's name, or the executable's when the
/// folder has none (a drive root such as `D:\`).
fn candidate_name(dir_name: &str, exe_rel: &str) -> String {
    let from_dir = prettify_name(dir_name);
    if !from_dir.trim().is_empty() {
        return from_dir;
    }
    let from_exe = prettify_name(&paths::file_stem(exe_rel));
    if from_exe.trim().is_empty() {
        "Game".into()
    } else {
        from_exe
    }
}

fn candidate(dir: &Path, name: &str, exes: &[ExeInfo]) -> Option<FolderCandidate> {
    let (best, alternatives) = pick_best_exe(exes, name)?;
    Some(FolderCandidate {
        name: candidate_name(name, &best.rel_path),
        // `normalize` drops a trailing separator everywhere except on a drive root,
        // where `D:\` is the only correct spelling.
        folder: paths::normalize(&path_string(dir)),
        exe_path: paths::normalize(&path_string(&dir.join(&best.rel_path))),
        alternatives: alternatives.iter().map(|a| paths::normalize(&path_string(&dir.join(&a.rel_path)))).collect(),
        steam_app: detect_app_id(&dir.join(&best.rel_path), Some(dir)),
        folder_name: name.to_string(),
    })
}

/// Propose one game per immediate subfolder of `root`.
///
/// When `root` has executables of its own there are two readings:
/// - it is a single game's folder (its executable is named after it, or no subfolder
///   holds a game of its own): it is proposed as one game;
/// - it is a folder of games that also has a loose program lying in it: the subfolders
///   are proposed as usual, and the loose program as one more candidate.
pub fn scan_folder(root: &Path) -> Result<Vec<FolderCandidate>> {
    let read = fs::read_dir(root).map_err(|e| Error::validation(format!("Cannot read that folder: {e}")))?;
    let mut subdirs = Vec::new();
    let mut has_root_exe = false;
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if !name.starts_with('.') && !name.starts_with('$') && !is_excluded_dir(&name) {
                subdirs.push(name);
            }
        } else if ft.is_file() && name.to_lowercase().ends_with(".exe") && !is_excluded_exe(&name) {
            has_root_exe = true;
        }
    }
    subdirs.sort_by_key(|s| s.to_lowercase());
    let root_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();

    let mut out: Vec<FolderCandidate> = Vec::new();
    for d in &subdirs {
        let dir = root.join(d);
        out.extend(candidate(&dir, d, &collect_exes(&dir)));
    }
    if !has_root_exe {
        return Ok(out);
    }

    let everything = collect_exes(root);
    let loose: Vec<ExeInfo> = everything.iter().filter(|e| !e.rel_path.contains('\\')).cloned().collect();
    let single_game = out.is_empty() || (!root_name.is_empty() && loose.iter().any(|e| !is_excluded_exe(&e.rel_path) && belongs_to_folder(e, &root_name)));
    if single_game {
        return Ok(candidate(root, &root_name, &everything).into_iter().collect());
    }
    // A folder of games with a loose program in it: keep the games, add the program
    // (named after itself, since the folder's name belongs to the collection).
    out.extend(candidate(root, "", &loose));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; size]).unwrap();
    }

    #[test]
    fn helpers_and_installers_are_excluded() {
        for bad in [
            "unins000.exe", "Uninstall.exe", "vc_redist.x64.exe", "UnityCrashHandler64.exe", "CrashReportClient.exe",
            "dxsetup.exe", "setup.exe", "QtWebEngineProcess.exe", "EasyAntiCheat_Setup.exe", "updater.exe",
        ] {
            assert!(is_excluded_exe(bad), "{bad}");
        }
        for ok in ["hollow_knight.exe", "Celeste.exe", "Game.exe", "DOOM64.exe"] {
            assert!(!is_excluded_exe(ok), "{ok}");
        }
        assert!(is_excluded_dir("_CommonRedist") && is_excluded_dir("Redist") && !is_excluded_dir("Binaries"));
    }

    #[test]
    fn prefers_the_exe_that_matches_the_folder_or_unity_layout() {
        let exes = vec![
            ExeInfo { rel_path: "launcher.exe".into(), size_bytes: 900_000, sibling_dirs: vec![] },
            ExeInfo { rel_path: "Hollow Knight.exe".into(), size_bytes: 650_000, sibling_dirs: vec!["Hollow Knight_Data".into()] },
            ExeInfo { rel_path: "UnityCrashHandler64.exe".into(), size_bytes: 1_200_000, sibling_dirs: vec![] },
        ];
        let (best, alts) = pick_best_exe(&exes, "Hollow Knight").unwrap();
        assert_eq!(best.rel_path, "Hollow Knight.exe");
        assert_eq!(alts.len(), 1);
        assert_eq!(alts[0].rel_path, "launcher.exe");
    }

    #[test]
    fn scans_one_candidate_per_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(&root.join("Celeste/Celeste.exe"), 4096);
        touch(&root.join("Celeste/unins000.exe"), 900_000);
        // Unreal layout: tiny stub at the top, real binary deeper.
        touch(&root.join("Foo Quest v1.2/FooQuest.exe"), 200_000);
        touch(&root.join("Foo Quest v1.2/FooQuest/Binaries/Win64/FooQuest-Win64-Shipping.exe"), 3_000_000);
        touch(&root.join("Foo Quest v1.2/_CommonRedist/vcredist/vc_redist.x64.exe"), 5_000_000);
        // Only an installer: no candidate.
        touch(&root.join("JustInstaller/setup.exe"), 10_000);
        touch(&root.join("Empty/readme.txt"), 10);

        let found = scan_folder(root).unwrap();
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Celeste", "Foo Quest"]);
        assert!(found[0].exe_path.ends_with("Celeste\\Celeste.exe"));
        assert!(found[0].alternatives.is_empty());
        assert!(found[1].exe_path.ends_with("Foo Quest v1.2\\FooQuest.exe"));
        assert_eq!(found[1].alternatives.len(), 1);
    }

    #[test]
    fn a_single_game_folder_is_proposed_as_itself() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Hades");
        touch(&root.join("Hades.exe"), 5000);
        touch(&root.join("x86/Hades.exe"), 5000);
        let found = scan_folder(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Hades");
        assert!(found[0].exe_path.ends_with("Hades\\Hades.exe"));
    }

    #[test]
    fn a_loose_program_in_a_games_folder_does_not_hide_the_games() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Games");
        touch(&root.join("Celeste/Celeste.exe"), 4096);
        touch(&root.join("Hades/Hades.exe"), 5000);
        touch(&root.join("Hades/x86/Hades.exe"), 5000);
        touch(&root.join("trainer_tool.exe"), 2_000_000);
        touch(&root.join("unins000.exe"), 2_000_000);
        let found = scan_folder(&root).unwrap();
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Celeste", "Hades", "trainer tool"]);
        assert!(found[2].exe_path.ends_with("Games\\trainer_tool.exe"));
        assert!(found[2].alternatives.is_empty(), "the games' executables are not offered as its alternatives");
        assert!(found[2].folder.ends_with("\\Games"));

        // A game whose own folder has helper subfolders with executables is still one game.
        let unity = dir.path().join("Hollow Knight");
        touch(&unity.join("hk.exe"), 600_000);
        fs::create_dir_all(unity.join("hk_Data")).unwrap();
        touch(&unity.join("Mods/ModManager/ModManager.exe"), 900_000);
        let found = scan_folder(&unity).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Hollow Knight");
        assert!(found[0].exe_path.ends_with("Hollow Knight\\hk.exe"));
    }

    #[test]
    fn release_folders_get_clean_names_and_their_steam_app_id() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(&root.join("Hollow.Knight.v1.5.78-GOG/hollow_knight.exe"), 600_000);
        fs::create_dir_all(root.join("Hollow.Knight.v1.5.78-GOG/hollow_knight_Data")).unwrap();
        fs::write(root.join("Hollow.Knight.v1.5.78-GOG/steam_appid.txt"), "367520").unwrap();
        touch(&root.join("Baldurs_Gate_3-[FitGirl Repack]/bin/bg3.exe"), 3_000_000);
        fs::write(root.join("Baldurs_Gate_3-[FitGirl Repack]/bin/steam_emu.ini"), "[Settings]\nAppId=1086940\n").unwrap();
        touch(&root.join("Antikytheria_Supercalifragilistic_v2.1.4-final/Antikytheria.exe"), 900_000);

        let found = scan_folder(root).unwrap();
        let summary: Vec<(&str, Option<u32>)> = found.iter().map(|c| (c.name.as_str(), c.steam_app.as_ref().map(|a| a.app_id))).collect();
        assert_eq!(summary, vec![("Antikytheria Supercalifragilistic", None), ("Baldurs Gate 3", Some(1086940)), ("Hollow Knight", Some(367520))]);
        assert_eq!(found[1].steam_app.as_ref().unwrap().source, "steam_emu.ini");
        assert_eq!(found[2].folder_name, "Hollow.Knight.v1.5.78-GOG");
    }

    #[test]
    fn candidates_from_a_drive_root_get_a_real_name() {
        // A drive root has no folder name of its own.
        assert_eq!(candidate_name("", "hollow_knight.exe"), "hollow knight");
        assert_eq!(candidate_name("", "Sub\\FooGame.exe"), "Foo Game");
        assert_eq!(candidate_name("", ""), "Game");
        assert_eq!(candidate_name("Foo Quest v1.2", "x.exe"), "Foo Quest");
        // The folder is normalised: no trailing separator, except the drive root itself.
        assert_eq!(paths::normalize("D:\\Games\\"), "D:\\Games");
        assert_eq!(paths::normalize("D:\\"), "D:\\");
        assert_eq!(paths::normalize(&path_string(&Path::new("D:\\").join("Celeste"))), "D:\\Celeste");
    }

    #[test]
    fn unreadable_root_is_a_validation_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(scan_folder(&dir.path().join("missing")), Err(Error::Validation(_))));
    }
}
