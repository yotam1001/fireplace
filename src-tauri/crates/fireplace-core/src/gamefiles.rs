//! What a game's own folder says about it: a clean display name from a release-style
//! folder name, and the Steam app id that emulator and crack configuration files carry.
//!
//! Everything here reads only small files (capped), never follows a symlink or
//! junction, and walks a bounded number of folder entries.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::achievements::decode_text;
use crate::model::DetectedApp;
use crate::scan::is_excluded_dir;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

// ---- names ----------------------------------------------------------------------

/// Scene groups, repackers and release words that end a release name. Matched whole,
/// case-insensitively, after a `-`, `.`, `_` or space.
const RELEASE_TAGS: &str = "codex|rune|empress|flt|fairlight|plaza|skidrow|reloaded|rld|tenoke|doge|goldberg|p2p|elamigos|darksiders|tinyiso|razor1911|hoodlum|cpy|3dm|prophet|simplex|dinobytes|anomaly|kaos|fitgirl|dodi|chronos|postmortem|hi2u|darkzer0|ali213|steampunks|ofme|xatab|igg|gog|drm[\\s._-]?free|repack|portable|proper|multi\\d{1,2}|early[\\s._-]access";

/// Words after which nothing more belongs to the title: versions, builds, platform and
/// packaging notes. Each must follow a separator, so it is never the first word.
const NOISE: &str = r"(?i)[\s._-]+(?:v\d+(?:[._]\d+)*[a-z]?\b|\d+(?:\.\d+){2,}\b|build[\s._-]?\d+|b\d{5,}\b|update[\s._-]?v?\d|incl(?:uding)?\b|multi\d+\b|early[\s._-]access\b|gog\b|drm[\s._-]?free\b|win(?:dows)?[\s._-]?(?:64|32)\b|x64\b|x86\b|(?:64|32)[\s._-]?bit\b)";

fn is_title_case_word(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase()) && chars.all(|c| c.is_ascii_lowercase())
}

/// Remove one trailing release tag (`-CODEX`, `.RUNE`, ` [GOG]` is already gone). A
/// tag after a space must not look like a plain word ("Rune" stays, "RUNE" goes), and
/// "final" only goes after a `-`, `.` or `_` ("…v2.1.4-final").
fn strip_one_tag(s: &str, release_style: bool) -> Option<String> {
    static TAG: OnceLock<Regex> = OnceLock::new();
    static FINAL: OnceLock<Regex> = OnceLock::new();
    static UNKNOWN_GROUP: OnceLock<Regex> = OnceLock::new();
    let tag = re(&TAG, &format!(r"(?i)([-_.\s]+)({RELEASE_TAGS})$"));
    if let Some(c) = tag.captures(s) {
        let (sep, word) = (c.get(1)?, c.get(2)?);
        let spaced = sep.as_str().chars().all(char::is_whitespace);
        if sep.start() > 0 && !(spaced && is_title_case_word(word.as_str())) {
            return Some(s[..sep.start()].to_string());
        }
    }
    if let Some(m) = re(&FINAL, r"(?i)[-_.]+final$").find(s) {
        if m.start() > 0 {
            return Some(s[..m.start()].to_string());
        }
    }
    // An unknown group after a dash in a dotted release name: "…Edition-InsaneRamZes".
    // Only something that cannot be an ordinary word: a digit, or capitals inside it.
    if release_style {
        if let Some(c) = re(&UNKNOWN_GROUP, r"-([A-Za-z0-9]{2,16})$").captures(s) {
            let word = c.get(1)?;
            let inner_caps = word.as_str().chars().skip(1).filter(char::is_ascii_uppercase).count();
            if word.start() > 1 && (word.as_str().chars().any(|c| c.is_ascii_digit()) || inner_caps >= 1) {
                return Some(s[..word.start() - 1].to_string());
            }
        }
    }
    None
}

fn strip_tags(mut s: String, release_style: bool) -> String {
    for _ in 0..6 {
        match strip_one_tag(s.trim_end(), release_style) {
            Some(next) => s = next,
            None => break,
        }
    }
    s
}

/// Dots between words become spaces, except in runs of single letters, which are
/// acronyms: `S.T.A.L.K.E.R.Shadow.of.Chernobyl` -> `S.T.A.L.K.E.R. Shadow of Chernobyl`.
fn undot(word: &str) -> String {
    let parts: Vec<&str> = word.split('.').filter(|p| !p.is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let single = |p: &str| p.chars().count() == 1 && p.chars().all(|c| c.is_alphabetic());
        let mut j = i;
        while j < parts.len() && single(parts[j]) {
            j += 1;
        }
        if j - i >= 2 {
            out.push(format!("{}.", parts[i..j].join(".")));
            i = j;
        } else {
            out.push(parts[i].to_string());
            i += 1;
        }
    }
    out.join(" ")
}

/// A display name from a folder or file name as releases spell them:
/// `Hollow.Knight.v1.5.78-GOG` -> `Hollow Knight`,
/// `Baldurs_Gate_3-[FitGirl Repack]` -> `Baldurs Gate 3`.
/// Falls back to the input (trimmed) when nothing would be left.
pub fn clean_game_name(raw: &str) -> String {
    static BRACKETS: OnceLock<Regex> = OnceLock::new();
    static NOISE_RE: OnceLock<Regex> = OnceLock::new();
    static CAMEL: OnceLock<Regex> = OnceLock::new();
    let trimmed = raw.trim();
    // Bracketed notes anywhere: [FitGirl Repack], (Build 1491.50), (2019), {GOG}.
    let mut s = re(&BRACKETS, r"[(\[{][^)\]}]*[)\]}]").replace_all(trimmed, " ").into_owned();
    // A release name uses dots or underscores between its words instead of spaces.
    let release_style = !s.trim().contains(' ') && (s.contains('.') || s.contains('_'));
    s = strip_tags(s, release_style);
    if let Some(m) = re(&NOISE_RE, NOISE).find(&s) {
        if m.start() > 0 {
            s.truncate(m.start());
        }
    }
    s = strip_tags(s, release_style);
    s = s.replace('_', " ");
    s = s.split_whitespace().map(undot).collect::<Vec<_>>().join(" ");
    s = re(&CAMEL, r"([a-z])([A-Z])").replace_all(&s, "$1 $2").into_owned();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| matches!(c, '-' | '–' | '—' | ':' | ',' | '+' | '&') || c.is_whitespace()).to_string();
    if s.is_empty() {
        trimmed.to_string()
    } else {
        s
    }
}

// ---- Steam app id ---------------------------------------------------------------

/// Larger files are not configuration files.
pub const MAX_ID_FILE_BYTES: u64 = 64 * 1024;
/// How far below the starting folder the downward search looks.
const MAX_DEPTH: usize = 4;
/// How many folder entries the downward search may look at in all.
const MAX_ENTRIES: usize = 3000;
/// How many folders above the executable's own are looked in.
const MAX_ASCENT: usize = 2;

/// Steam's own test app, which many emulators are configured with as a stand-in.
const SPACEWAR: u32 = 480;

#[derive(Debug, Clone, Copy)]
enum IdFile {
    /// The whole file is the number.
    Plain,
    /// An ini file; the first of these keys (lower case) holding a number.
    Ini(&'static [&'static str]),
}

/// Files that name the app id, by the name they are found under, best first.
const ID_FILES: [(&str, IdFile); 8] = [
    ("steam_appid.txt", IdFile::Plain),
    ("steam_settings\\steam_appid.txt", IdFile::Plain),
    ("steam_emu.ini", IdFile::Ini(&["appid"])),
    ("steam_api.ini", IdFile::Ini(&["appid"])),
    // OnlineFix runs games under Spacewar's id; the real one is kept beside it.
    ("OnlineFix.ini", IdFile::Ini(&["realappid"])),
    ("cream_api.ini", IdFile::Ini(&["appid"])),
    ("SmartSteamEmu.ini", IdFile::Ini(&["appid"])),
    ("ColdClientLoader.ini", IdFile::Ini(&["appid"])),
];

fn valid_app_id(text: &str) -> Option<u32> {
    let t = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if t.is_empty() || t.len() > 10 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id: u32 = t.parse().ok()?;
    (id != 0 && id != SPACEWAR).then_some(id)
}

/// The number in a `steam_appid.txt`: its first line, nothing else on it.
pub fn parse_plain_app_id(bytes: &[u8]) -> Option<u32> {
    let text = decode_text(bytes);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    valid_app_id(line)
}

/// The first of `keys` (any section, any case) holding a valid app id.
pub fn parse_ini_app_id(bytes: &[u8], keys: &[&str]) -> Option<u32> {
    let text = decode_text(bytes);
    for key in keys {
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with([';', '#', '[']) {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            if k.trim().eq_ignore_ascii_case(key) {
                // Inline comments: "AppId=12345 ; real id".
                let v = v.split([';', '#']).next().unwrap_or_default();
                if let Some(id) = valid_app_id(v) {
                    return Some(id);
                }
            }
        }
    }
    None
}

/// A real directory, reached without a link at the last step.
fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.is_dir() && !m.file_type().is_symlink()).unwrap_or(false)
}

/// Read a small plain file: not a link, not larger than the cap. `None` otherwise.
pub fn read_small_file(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > cap {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(cap + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= cap).then_some(bytes)
}

/// The app id named by the files in one folder, if any.
fn app_id_in(dir: &Path) -> Option<DetectedApp> {
    for (name, kind) in ID_FILES {
        let path = match name.split_once('\\') {
            Some((sub, file)) => {
                let sub_dir = dir.join(sub);
                if !is_real_dir(&sub_dir) {
                    continue;
                }
                sub_dir.join(file)
            }
            None => dir.join(name),
        };
        let Some(bytes) = read_small_file(&path, MAX_ID_FILE_BYTES) else { continue };
        let id = match kind {
            IdFile::Plain => parse_plain_app_id(&bytes),
            IdFile::Ini(keys) => parse_ini_app_id(&bytes, keys),
        };
        if let Some(app_id) = id {
            return Some(DetectedApp { app_id, source: name.to_string() });
        }
    }
    None
}

/// Folders an engine keeps the real binary (and the emulator files beside it) in, below
/// the folder a stub executable starts from: `<Game>\<Game>\Binaries\Win64`, `bin\x64`.
const ENGINE_DIRS: [&str; 14] =
    ["binaries", "bin", "bin64", "bin_x64", "win64", "win32", "x64", "x86", "x86_64", "game", "release", "shipping", "windows", "windowsnoeditor"];

fn alnum_lower(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// Folders below `start` where a game's own binary may live, breadth first, within the
/// depth and entry budget: engine folders, and a folder named like the executable
/// (Unreal's `<Game>.exe` beside `<Game>\`). Nothing else is entered, so a program
/// sitting in a folder of games never picks up a neighbouring game's id. Links and
/// junctions are never entered.
fn folders_below(start: &Path, exe_stem: &str) -> Vec<PathBuf> {
    let stem = alnum_lower(exe_stem);
    let mut out = Vec::new();
    let mut level = vec![start.to_path_buf()];
    let mut budget = MAX_ENTRIES;
    for _ in 0..MAX_DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            let Ok(read) = fs::read_dir(dir) else { continue };
            let mut children = Vec::new();
            for entry in read.flatten() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let lower = name.to_ascii_lowercase();
                let wanted = ENGINE_DIRS.contains(&lower.as_str()) || (!stem.is_empty() && alnum_lower(&name) == stem);
                if !wanted || is_excluded_dir(&name) {
                    continue;
                }
                children.push(entry.path());
            }
            children.sort();
            next.extend(children);
        }
        out.extend(next.iter().cloned());
        if next.is_empty() || budget == 0 {
            break;
        }
        level = next;
    }
    out
}

/// The Steam app id for a game, from the files that emulators and cracks keep next to
/// it. Looked for in the executable's folder, then up to two folders above it (but not
/// above `root`, the game's folder when known), then in the folders below the game's
/// folder. `None` when nothing names a usable id.
pub fn detect_app_id(exe_path: &Path, root: Option<&Path>) -> Option<DetectedApp> {
    let exe_dir = exe_path.parent()?;
    let mut dir = exe_dir.to_path_buf();
    for step in 0..=MAX_ASCENT {
        if let Some(found) = app_id_in(&dir) {
            return Some(found);
        }
        if root.is_some_and(|r| crate::paths::same_path(&dir.to_string_lossy(), &r.to_string_lossy())) || step == MAX_ASCENT {
            break;
        }
        // Never into a drive root: a file there would speak for every game on the drive.
        match dir.parent() {
            Some(parent) if parent.parent().is_some() => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    let start = root.unwrap_or(exe_dir);
    let stem = exe_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    folders_below(start, &stem).iter().find_map(|d| app_id_in(d))
}

/// The folder an emulator was told to keep saves in, inside the game's folder
/// (`local_save.txt` next to Goldberg's DLL, or GSE's `local_save_path`). Looked for
/// in the executable's folder and up to two above it. Only plain relative paths that
/// stay inside the folder they are named from are accepted.
pub fn portable_save_dir(exe_path: &Path, root: Option<&Path>) -> Option<PathBuf> {
    let mut dir = exe_path.parent()?.to_path_buf();
    for step in 0..=MAX_ASCENT {
        let named = read_small_file(&dir.join("local_save.txt"), 1024)
            .map(|b| decode_text(&b).lines().next().unwrap_or_default().trim().to_string())
            .or_else(|| {
                let ini = dir.join("steam_settings");
                if !is_real_dir(&ini) {
                    return None;
                }
                let bytes = read_small_file(&ini.join("configs.user.ini"), MAX_ID_FILE_BYTES)?;
                decode_text(&bytes).lines().find_map(|l| {
                    let (k, v) = l.trim().split_once('=')?;
                    k.trim().eq_ignore_ascii_case("local_save_path").then(|| v.trim().trim_matches('"').to_string())
                })
            });
        if let Some(rel) = named.filter(|r| !r.is_empty()) {
            let rel = rel.trim_start_matches("./").trim_start_matches(".\\").replace('/', "\\");
            let plain = !rel.is_empty()
                && rel != "."
                && !crate::paths::is_absolute(&rel)
                && !rel.contains(':')
                && !rel.split('\\').any(|part| part == ".." || part == ".")
                && !rel.chars().any(char::is_control);
            if plain {
                let target = dir.join(rel.trim_end_matches('\\'));
                return is_real_dir(&target).then_some(target);
            }
            return None;
        }
        if root.is_some_and(|r| crate::paths::same_path(&dir.to_string_lossy(), &r.to_string_lossy())) || step == MAX_ASCENT {
            break;
        }
        match dir.parent() {
            Some(parent) if parent.parent().is_some() => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_names_clean_up() {
        let table = [
            ("Hollow.Knight.v1.5.78-GOG", "Hollow Knight"),
            ("Baldurs_Gate_3-[FitGirl Repack]", "Baldurs Gate 3"),
            ("Antikytheria_Supercalifragilistic_v2.1.4-final", "Antikytheria Supercalifragilistic"),
            ("Elden.Ring.Shadow.of.the.Erdtree-RUNE", "Elden Ring Shadow of the Erdtree"),
            ("Cyberpunk.2077.v2.12-GOG", "Cyberpunk 2077"),
            ("Sekiro.Shadows.Die.Twice.GOTY.Edition.v1.06-CODEX", "Sekiro Shadows Die Twice GOTY Edition"),
            ("Red Dead Redemption 2 (Build 1491.50) [FitGirl Repack]", "Red Dead Redemption 2"),
            ("Hogwarts Legacy [DODI Repack]", "Hogwarts Legacy"),
            ("DOOM.Eternal-EMPRESS", "DOOM Eternal"),
            ("Stray-FLT", "Stray"),
            ("Grand.Theft.Auto.V.v1.0.3179-Razor1911", "Grand Theft Auto V"),
            ("S.T.A.L.K.E.R.Shadow.of.Chernobyl-GOG", "S.T.A.L.K.E.R. Shadow of Chernobyl"),
            ("Hades.II.v0.90-Early.Access", "Hades II"),
            ("Portal.2.MULTi10-ElAmigos", "Portal 2"),
            ("Outer.Wilds.Archaeologist.Edition.v1.1.13.Incl.DLC-GOG", "Outer Wilds Archaeologist Edition"),
            ("Starfield.Premium.Edition-InsaneRamZes", "Starfield Premium Edition"),
            ("Game.Name.Update.12-TENOKE", "Game Name"),
            ("Terraria v1.4.4.9", "Terraria"),
            ("Stardew.Valley.v1.6.8-GOG", "Stardew Valley"),
            ("HollowKnight_v1.5.78 (GOG)", "Hollow Knight"),
            ("Hades [DRM-Free]", "Hades"),
            ("Foo Quest v1.2", "Foo Quest"),
            ("Stardew Valley (2016)", "Stardew Valley"),
            ("Celeste x64", "Celeste"),
            // Left alone: real titles with dashes, dots, roman numerals and odd words.
            ("Half-Life 2", "Half-Life 2"),
            ("Spider-Man Remastered", "Spider-Man Remastered"),
            ("Disco Elysium - The Final Cut", "Disco Elysium - The Final Cut"),
            ("Mount & Blade II - Bannerlord", "Mount & Blade II - Bannerlord"),
            ("Rune II", "Rune II"),
            ("The Rune", "The Rune"),
            ("X-COM", "X-COM"),
            ("Celeste", "Celeste"),
            ("Baldur's Gate 3", "Baldur's Gate 3"),
            ("A.Plague.Tale.Innocence-CODEX", "A Plague Tale Innocence"),
            ("F.E.A.R.", "F.E.A.R."),
            ("HollowKnight", "Hollow Knight"),
            ("hollow_knight", "hollow knight"),
            ("Left 4 Dead 2", "Left 4 Dead 2"),
            ("Marvels.Spider-Man.Remastered-FLT", "Marvels Spider-Man Remastered"),
            // Nothing would be left: the raw name stands.
            ("[FitGirl Repack]", "[FitGirl Repack]"),
            ("", ""),
        ];
        let mut failures = Vec::new();
        for (raw, want) in table {
            let got = clean_game_name(raw);
            if got != want {
                failures.push(format!("{raw:?}: got {got:?}, want {want:?}"));
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    #[test]
    fn app_id_files_are_parsed() {
        assert_eq!(parse_plain_app_id(b"367520\r\n"), Some(367520));
        assert_eq!(parse_plain_app_id(b"\xEF\xBB\xBF  1145360 "), Some(1145360), "UTF-8 BOM");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("1086940".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(parse_plain_app_id(&utf16), Some(1086940), "UTF-16");
        assert_eq!(parse_plain_app_id(b"480"), None, "Spacewar is a stand-in, not the game");
        assert_eq!(parse_plain_app_id(b"0"), None);
        assert_eq!(parse_plain_app_id(b"12ab"), None);
        assert_eq!(parse_plain_app_id(b"99999999999"), None, "beyond 32 bits");
        assert_eq!(parse_plain_app_id(b""), None);

        let codex = b"[Settings]\r\n; comment AppId=1\r\nAppId=1245620\r\nUserName=x\r\n";
        assert_eq!(parse_ini_app_id(codex, &["appid"]), Some(1245620));
        let onlinefix = b"[Main]\nFakeAppId=480\nRealAppId=1172470 ; real\n";
        assert_eq!(parse_ini_app_id(onlinefix, &["realappid"]), Some(1172470));
        assert_eq!(parse_ini_app_id(onlinefix, &["appid"]), None);
        let cream = b"[config]\nappid = \"413150\"\n";
        assert_eq!(parse_ini_app_id(cream, &["appid"]), Some(413150));
        assert_eq!(parse_ini_app_id(b"AppId=", &["appid"]), None);
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn app_id_is_found_near_the_exe_and_below_the_game_folder() {
        let tmp = tempfile::tempdir().unwrap();
        // Next to the exe.
        let a = tmp.path().join("Hollow.Knight.v1.5.78-GOG");
        put(&a.join("steam_appid.txt"), "367520");
        assert_eq!(detect_app_id(&a.join("hollow_knight.exe"), Some(&a)), Some(DetectedApp { app_id: 367520, source: "steam_appid.txt".into() }));

        // Unreal layout: stub exe at the top, the id beside the real binary below.
        let b = tmp.path().join("Foo");
        put(&b.join("Foo.exe"), "");
        put(&b.join("Foo/Binaries/Win64/steam_settings/steam_appid.txt"), "1234567");
        assert_eq!(detect_app_id(&b.join("Foo.exe"), None).unwrap().source, "steam_settings\\steam_appid.txt");

        // Above the exe, within the game folder.
        let c = tmp.path().join("Bar");
        put(&c.join("OnlineFix.ini"), "[Main]\nFakeAppId=480\nRealAppId=1172470\n");
        put(&c.join("bin/x64/Bar.exe"), "");
        assert_eq!(detect_app_id(&c.join("bin/x64/Bar.exe"), Some(&c)).unwrap().app_id, 1172470);

        // Not above the game folder: a stray file in the library folder speaks for no game.
        put(&tmp.path().join("steam_appid.txt"), "999");
        let d = tmp.path().join("Baz");
        put(&d.join("Baz.exe"), "");
        assert_eq!(detect_app_id(&d.join("Baz.exe"), Some(&d)), None);

        // A program lying in a folder of games does not take a neighbouring game's id.
        let library = tmp.path().join("a").join("b").join("Downloads");
        put(&library.join("tool.exe"), "");
        put(&library.join("Some Game/steam_appid.txt"), "3312030");
        put(&library.join("Other/bin/steam_appid.txt"), "893720");
        assert_eq!(detect_app_id(&library.join("tool.exe"), Some(&library)), None);
        assert_eq!(detect_app_id(&library.join("tool.exe"), None), None);
        // But an engine folder of the program's own is looked in.
        put(&library.join("bin/steam_appid.txt"), "1145360");
        assert_eq!(detect_app_id(&library.join("tool.exe"), None).map(|d| d.app_id), Some(1145360));

        // Too large to be a configuration file.
        let e = tmp.path().join("Big");
        put(&e.join("steam_appid.txt"), &format!("12345\n{}", " ".repeat(MAX_ID_FILE_BYTES as usize)));
        assert_eq!(detect_app_id(&e.join("Big.exe"), Some(&e)), None);
    }

    #[test]
    fn links_are_never_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        put(&outside.join("steam_appid.txt"), "220");
        let game = tmp.path().join("Game");
        put(&game.join("Game.exe"), "");
        // A junction needs no special rights on Windows.
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(game.join("linked"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
        assert_eq!(detect_app_id(&game.join("Game.exe"), Some(&game)), None, "the junction below the game is not entered");
        let stub_dir = game.join("linked");
        assert_eq!(app_id_in(&stub_dir).map(|d| d.app_id), Some(220), "read directly it is there");
        assert_eq!(detect_app_id(&stub_dir.join("x.exe"), Some(&game)).map(|d| d.app_id), Some(220), "an exe the user picked inside it is the user's choice");
        assert!(folders_below(&game, "Game").is_empty());
        assert!(folders_below(&game, "linked").is_empty(), "not even when named like the exe");
    }

    #[test]
    fn portable_saves_stay_inside_the_game_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Game");
        put(&game.join("Game.exe"), "");
        put(&game.join("local_save.txt"), "./saves\n");
        assert_eq!(portable_save_dir(&game.join("Game.exe"), Some(&game)), None, "named but not created yet");
        fs::create_dir_all(game.join("saves")).unwrap();
        assert_eq!(portable_save_dir(&game.join("Game.exe"), Some(&game)), Some(game.join("saves")));
        for bad in ["..\\elsewhere", "C:\\Windows", ".", "a\\..\\..\\b"] {
            put(&game.join("local_save.txt"), bad);
            assert_eq!(portable_save_dir(&game.join("Game.exe"), Some(&game)), None, "{bad}");
        }
        fs::remove_file(game.join("local_save.txt")).unwrap();
        put(&game.join("steam_settings/configs.user.ini"), "[user::saves]\nlocal_save_path=./GSE Saves\n");
        fs::create_dir_all(game.join("GSE Saves")).unwrap();
        assert_eq!(portable_save_dir(&game.join("Game.exe"), Some(&game)), Some(game.join("GSE Saves")));
    }
}
