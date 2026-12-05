//! The game library and the settings file: validation, naming, and atomic JSON persistence.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::write_atomic;
use crate::model::{AchievementSummary, Artwork, BackupStatus, DetectedApp, Game, GameInput, GamePatch, LaunchCommand, LaunchProfile, Settings, SettingsPatch};
use crate::paths::{self, same_path, unsafe_save_folder_reason, KnownDirs};

pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

fn is_reserved_device(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"(?i)^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$").is_match(name)
}

/// Turn a display name into a folder name that is safe on Windows and on Drive.
pub fn slugify_key(name: &str) -> String {
    let cleaned: String = name
        .chars()
        // Apostrophes vanish ("Baldurs Gate 3"); everything else unsafe becomes a space.
        .filter(|c| !matches!(c, '\'' | '’' | '‘' | '`'))
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { ' ' } else { c })
        .collect();
    let mut s = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    s = s.trim_matches(['.', ' ']).to_string();
    if s.chars().count() > 80 {
        s = s.chars().take(80).collect::<String>().trim_matches(['.', ' ']).to_string();
    }
    if s.is_empty() {
        s = "game".into();
    }
    if is_reserved_device(&s) {
        s = format!("_{s}");
    }
    s
}

pub fn is_valid_backup_key(key: &str) -> bool {
    !key.is_empty() && key == slugify_key(key)
}

/// "HollowKnight_v1.5.78 (GOG)" -> "Hollow Knight".
pub fn prettify_name(raw: &str) -> String {
    crate::gamefiles::clean_game_name(raw)
}

/// "C:\Games\Hollow Knight\hollow_knight.exe" -> "Hollow Knight" (falls back to the exe name).
pub fn default_game_name(exe_path: &str) -> String {
    static GENERIC: OnceLock<Regex> = OnceLock::new();
    let generic = re(
        &GENERIC,
        r"(?i)^(bin|binaries|win64|win32|x64|x86|game|release|build|shipping|windows|windowsnoeditor|app|dist)$",
    );
    let exe = paths::file_stem(exe_path);
    let dir = paths::parent_dir(exe_path).map(|d| paths::file_name(&d)).unwrap_or_default();
    let usable_dir = !dir.is_empty() && !dir.ends_with(':') && !generic.is_match(&dir);
    let base = if usable_dir { dir } else { exe };
    let pretty = prettify_name(&base);
    if pretty.is_empty() {
        "Game".into()
    } else {
        pretty
    }
}

pub(crate) fn clean_string(value: &str, field: &str, max: usize, allow_empty: bool) -> Result<String> {
    let s = value.trim();
    if !allow_empty && s.is_empty() {
        return Err(Error::validation(format!("{field} is required.")));
    }
    if s.chars().count() > max {
        return Err(Error::validation(format!("{field} is too long.")));
    }
    if s.chars().any(|c| c.is_control()) {
        return Err(Error::validation(format!("{field} contains control characters.")));
    }
    Ok(s.to_string())
}

pub(crate) fn clean_abs_path(value: &str, field: &str, allow_empty: bool) -> Result<String> {
    let s = clean_string(value, field, 1024, allow_empty)?;
    if s.is_empty() {
        return Ok(s);
    }
    if let Some(reason) = paths::unsupported_path_reason(&s) {
        return Err(Error::validation(format!("{field}: {reason}")));
    }
    if !paths::is_drive_path(&s) {
        return Err(Error::validation(format!("{field} must be an absolute path.")));
    }
    if paths::has_dot_segments(&s) {
        return Err(Error::validation(format!("{field} must not contain \"..\".")));
    }
    Ok(paths::normalize(&s))
}

/// A folder to export a backup into: any absolute folder on a lettered drive (the
/// Desktop, Downloads, Documents and the user's own folder included), except the Windows
/// folder. The caller also keeps it out of every save folder
/// ([`crate::backup::check_export_outside`]).
pub fn clean_export_folder(value: &str, known: &KnownDirs) -> Result<String> {
    let s = clean_abs_path(value, "Export folder", false)?;
    if known.system_root.as_deref().is_some_and(|root| paths::is_inside(root, &s)) {
        return Err(Error::validation("Choose a folder outside the Windows folder to export into."));
    }
    Ok(s)
}

/// Library folders to look through for new games: absolute folders on a lettered drive,
/// each once, at most 20.
pub fn clean_watched_folders(value: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for v in value {
        let folder = clean_abs_path(v, "Watched folder", false)?;
        if !out.iter().any(|o| paths::same_path(o, &folder)) {
            out.push(folder);
        }
    }
    if out.len() > 20 {
        return Err(Error::validation("Up to 20 folders can be watched."));
    }
    Ok(out)
}

pub fn clean_exe_path(value: &str) -> Result<String> {
    let s = clean_abs_path(value, "Executable path", false)?;
    if !s.to_lowercase().ends_with(".exe") {
        return Err(Error::validation("Executable must be a .exe file."));
    }
    Ok(s)
}

/// Windows' own programs are not games. Refused so that, even if the interface were
/// ever tricked into asking, the app would not become a way to start system tools.
pub fn check_exe_allowed(exe_path: &str, known: &KnownDirs) -> Result<()> {
    match &known.system_root {
        Some(root) if paths::is_inside(root, exe_path) => {
            Err(Error::validation("Programs inside the Windows folder cannot be added as games."))
        }
        _ => Ok(()),
    }
}

/// A save folder must not be, or contain, the folder the game is installed in:
/// a restore replaces the whole save folder and would take the game with it.
/// (A folder *inside* the game's folder, such as `<game>\Saves`, is fine.)
pub fn check_save_folders_against_game(exe_path: &str, save_folders: &[String]) -> Result<()> {
    let Some(game_dir) = paths::parent_dir(exe_path) else { return Ok(()) };
    match save_folders.iter().find(|f| paths::is_inside(f, &game_dir)) {
        Some(f) if same_path(f, &game_dir) => Err(Error::validation(format!(
            "\"{f}\" is the folder the game is installed in. Pick the folder inside it that holds only the saves."
        ))),
        Some(f) => Err(Error::validation(format!(
            "\"{f}\" contains the folder the game is installed in. Pick the folder that holds only the saves."
        ))),
        None => Ok(()),
    }
}

pub fn clean_save_folders(value: &[String], known: &KnownDirs) -> Result<Vec<String>> {
    if value.len() > 16 {
        return Err(Error::validation("Too many save folders."));
    }
    let mut out: Vec<String> = Vec::new();
    for v in value {
        let s = clean_string(v, "Save folder", 1024, false)?;
        if let Some(reason) = unsafe_save_folder_reason(&s, known) {
            return Err(Error::Validation(reason));
        }
        let norm = paths::normalize(&s);
        if !out.iter().any(|o| same_path(o, &norm)) {
            out.push(norm);
        }
    }
    // Nested save folders would make restore targets ambiguous.
    for a in &out {
        for b in &out {
            if a != b && paths::is_inside(a, b) {
                return Err(Error::validation(format!("\"{b}\" is already inside \"{a}\".")));
            }
        }
    }
    Ok(out)
}

pub fn apply_settings_patch(current: &Settings, patch: &SettingsPatch) -> Result<Settings> {
    let mut next = current.clone();
    if let Some(d) = patch.destination {
        next.destination = d;
    }
    if let Some(v) = &patch.local_folder {
        next.local_folder = clean_abs_path(v, "Backup folder", true)?;
    }
    if let Some(v) = patch.retention {
        if !(1..=200).contains(&v) {
            return Err(Error::validation("Backups to keep must be a whole number between 1 and 200."));
        }
        next.retention = v;
    }
    if let Some(v) = patch.auto_backup_on_exit {
        next.auto_backup_on_exit = v;
    }
    if let Some(v) = patch.auto_artwork {
        next.auto_artwork = v;
    }
    if let Some(v) = patch.achievements {
        next.achievements = v;
    }
    if let Some(v) = patch.auto_update_check {
        next.auto_update_check = v;
    }
    if let Some(v) = patch.achievement_popups {
        next.achievement_popups = v;
    }
    if let Some(v) = patch.achievement_progress {
        next.achievement_progress = v;
    }
    if let Some(v) = patch.achievement_sound {
        next.achievement_sound = v;
    }
    if let Some(v) = patch.achievement_popup_corner {
        next.achievement_popup_corner = v;
    }
    if let Some(v) = patch.session_backups {
        next.session_backups = v;
    }
    if let Some(v) = patch.session_backup_minutes {
        if !(10..=240).contains(&v) {
            return Err(Error::validation("Minutes between backups during a session must be between 10 and 240."));
        }
        next.session_backup_minutes = v;
    }
    if let Some(v) = &patch.watched_folders {
        next.watched_folders = clean_watched_folders(v)?;
    }
    if let Some(v) = &patch.gdrive_client_id {
        let s = clean_string(v, "Client ID", 300, true)?;
        if !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
            return Err(Error::validation("Client ID has unexpected characters. Paste only the ID, e.g. 1234-abc.apps.googleusercontent.com."));
        }
        if s != next.gdrive_client_id {
            // A different OAuth client means a different sign-in.
            next.gdrive_account_email.clear();
        }
        next.gdrive_client_id = s;
    }
    if let Some(v) = &patch.gdrive_root_folder {
        let s = clean_string(v, "Drive folder name", 80, false)?;
        if !is_valid_backup_key(&s) {
            return Err(Error::validation("Drive folder name has characters that are not allowed."));
        }
        next.gdrive_root_folder = s;
    }
    Ok(next)
}

fn read_json_file<T: for<'de> Deserialize<'de>>(file: &Path) -> std::result::Result<Option<T>, String> {
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Keep an unreadable file for inspection instead of silently overwriting it.
fn quarantine(file: &Path) {
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    let mut name = file.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".corrupt-{stamp}"));
    let _ = fs::copy(file, file.with_file_name(name));
}

pub struct SettingsStore {
    file: PathBuf,
    settings: Settings,
}

impl SettingsStore {
    pub fn load(file: impl Into<PathBuf>) -> Self {
        let file = file.into();
        let mut settings = Settings::default();
        match read_json_file::<serde_json::Value>(&file) {
            Ok(Some(serde_json::Value::Object(map))) => {
                // Apply field by field so one bad value cannot poison the rest.
                for (k, v) in map {
                    if k == "gdriveAccountEmail" {
                        if let Some(s) = v.as_str().filter(|s| s.len() <= 320 && !s.chars().any(char::is_control)) {
                            settings.gdrive_account_email = s.to_string();
                        }
                        continue;
                    }
                    let one = serde_json::Value::Object([(k, v)].into_iter().collect());
                    if let Ok(patch) = serde_json::from_value::<SettingsPatch>(one) {
                        // Client-ID changes clear the email; preserve whatever was stored.
                        let email = settings.gdrive_account_email.clone();
                        if let Ok(mut next) = apply_settings_patch(&settings, &patch) {
                            next.gdrive_account_email = email;
                            settings = next;
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(_) => quarantine(&file),
        }
        SettingsStore { file, settings }
    }

    pub fn get(&self) -> Settings {
        self.settings.clone()
    }

    pub fn update(&mut self, patch: &SettingsPatch) -> Result<Settings> {
        let next = apply_settings_patch(&self.settings, patch)?;
        self.save(next)
    }

    pub fn set_account_email(&mut self, email: &str) -> Result<Settings> {
        let mut next = self.settings.clone();
        next.gdrive_account_email = email.chars().filter(|c| !c.is_control()).take(320).collect();
        self.save(next)
    }

    fn save(&mut self, next: Settings) -> Result<Settings> {
        write_atomic(&self.file, serde_json::to_string_pretty(&next)?.as_bytes())?;
        self.settings = next;
        Ok(self.get())
    }
}

#[derive(Serialize, Deserialize)]
struct LibraryFile {
    version: u32,
    games: Vec<serde_json::Value>,
}

pub struct LibraryStore {
    file: PathBuf,
    known: KnownDirs,
    games: Vec<Game>,
    /// Entries of the library file this version could not make sense of. They are
    /// written back untouched on every save, so nothing a newer version (or a hand
    /// edit) put there is ever erased.
    unreadable: Vec<serde_json::Value>,
}

impl LibraryStore {
    pub fn load(file: impl Into<PathBuf>, known: KnownDirs) -> Self {
        let file = file.into();
        let mut games = Vec::new();
        let mut unreadable = Vec::new();
        match read_json_file::<LibraryFile>(&file) {
            Ok(Some(data)) => {
                for value in data.games {
                    // An entry that is not game-shaped is set aside, not dropped: the
                    // rest of the library still loads, and the entry survives the next save.
                    match serde_json::from_value::<Game>(value.clone()).ok().and_then(normalize_game) {
                        Some(g) => games.push(g),
                        None => unreadable.push(value),
                    }
                }
            }
            Ok(None) => {}
            Err(_) => quarantine(&file),
        }
        LibraryStore { file, known, games, unreadable }
    }

    pub fn list(&self) -> Vec<Game> {
        self.games.clone()
    }

    pub fn get(&self, id: &str) -> Result<Game> {
        self.games.iter().find(|g| g.id == id).cloned().ok_or_else(|| Error::validation("Game not found."))
    }

    pub fn has_exe(&self, exe_path: &str) -> bool {
        if exe_path.is_empty() {
            return false;
        }
        self.games.iter().any(|g| same_path(&g.exe_path, exe_path))
    }

    fn unique_key(&self, base: &str, except_id: Option<&str>) -> String {
        let taken: Vec<String> =
            self.games.iter().filter(|g| Some(g.id.as_str()) != except_id).map(|g| g.backup_key.to_lowercase()).collect();
        if !taken.contains(&base.to_lowercase()) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} ({i})")).find(|c| !taken.contains(&c.to_lowercase())).expect("unbounded range")
    }

    pub fn add(&mut self, input: &GameInput, now: DateTime<Utc>) -> Result<Game> {
        let exe_path = clean_exe_path(&input.exe_path)?;
        check_exe_allowed(&exe_path, &self.known)?;
        if self.has_exe(&exe_path) {
            return Err(Error::validation("That executable is already in your library."));
        }
        let mut name = clean_string(&input.name, "Name", 200, true)?;
        if name.is_empty() {
            name = default_game_name(&exe_path);
        }
        let game = Game {
            id: uuid::Uuid::new_v4().to_string(),
            backup_key: self.unique_key(&slugify_key(&name), None),
            name,
            exe_path,
            args: match &input.args {
                Some(a) => clean_string(a, "Launch arguments", 2000, true)?,
                None => String::new(),
            },
            cwd: match &input.cwd {
                Some(c) => clean_abs_path(c, "Working directory", true)?,
                None => String::new(),
            },
            cover_file: String::new(),
            save_folders: match &input.save_folders {
                Some(f) => clean_save_folders(f, &self.known)?,
                None => Vec::new(),
            },
            added_at: iso(now),
            last_played_at: None,
            playtime_seconds: 0,
            last_backup: None,
            artwork: None,
            favorite: false,
            achievements: None,
            artwork_checked: false,
            pending_uploads: 0,
            cover_tint: None,
            steam_app: None,
            launch_profiles: Vec::new(),
            pre_launch: None,
        };
        check_save_folders_against_game(&game.exe_path, &game.save_folders)?;
        self.check_save_folders_against_other_games(&game.id, &game.save_folders)?;
        self.games.push(game.clone());
        self.persist()?;
        Ok(game)
    }

    /// Add a game whose backups are already at the destination under `backup_key` (a
    /// new PC being set up): it takes over that folder, so its backups are its own.
    /// `exe_path` may be empty ("saves only"): the game can be backed up and restored,
    /// and is played once an executable is chosen.
    pub fn adopt(&mut self, name: &str, backup_key: &str, exe_path: &str, now: DateTime<Utc>) -> Result<Game> {
        if !is_valid_backup_key(backup_key) {
            return Err(Error::validation("That backup folder name is not valid."));
        }
        if self.unique_key(backup_key, None) != backup_key {
            return Err(Error::validation("A game in the library already uses those backups."));
        }
        let exe_path = if exe_path.trim().is_empty() {
            String::new()
        } else {
            let exe = clean_exe_path(exe_path)?;
            check_exe_allowed(&exe, &self.known)?;
            if self.has_exe(&exe) {
                return Err(Error::validation("That executable is already in your library."));
            }
            exe
        };
        let mut name = clean_string(name, "Name", 200, true)?;
        if name.is_empty() {
            name = if exe_path.is_empty() { backup_key.to_string() } else { default_game_name(&exe_path) };
        }
        let game = Game {
            id: uuid::Uuid::new_v4().to_string(),
            backup_key: backup_key.to_string(),
            name,
            exe_path,
            args: String::new(),
            cwd: String::new(),
            cover_file: String::new(),
            save_folders: Vec::new(),
            added_at: iso(now),
            last_played_at: None,
            playtime_seconds: 0,
            last_backup: None,
            artwork: None,
            favorite: false,
            achievements: None,
            artwork_checked: false,
            pending_uploads: 0,
            cover_tint: None,
            steam_app: None,
            launch_profiles: Vec::new(),
            pre_launch: None,
        };
        self.games.push(game.clone());
        self.persist()?;
        Ok(game)
    }

    pub fn update(&mut self, id: &str, patch: &GamePatch) -> Result<Game> {
        let mut next = self.get(id)?;
        if let Some(v) = &patch.name {
            next.name = clean_string(v, "Name", 200, false)?;
        }
        if let Some(v) = &patch.exe_path {
            let exe = clean_exe_path(v)?;
            check_exe_allowed(&exe, &self.known)?;
            if self.games.iter().any(|g| g.id != id && same_path(&g.exe_path, &exe)) {
                return Err(Error::validation("Another game already uses that executable."));
            }
            next.exe_path = exe;
        }
        if let Some(v) = &patch.args {
            next.args = clean_string(v, "Launch arguments", 2000, true)?;
        }
        if let Some(v) = &patch.cwd {
            next.cwd = clean_abs_path(v, "Working directory", true)?;
        }
        if let Some(v) = &patch.save_folders {
            next.save_folders = clean_save_folders(v, &self.known)?;
        }
        if let Some(v) = &patch.backup_key {
            let k = clean_string(v, "Backup folder name", 80, false)?;
            if !is_valid_backup_key(&k) {
                return Err(Error::validation("Backup folder name has characters that are not allowed."));
            }
            if self.unique_key(&k, Some(id)) != k {
                return Err(Error::validation("Another game already uses that backup folder name."));
            }
            if k != next.backup_key {
                // The status described backups under the old folder name.
                next.last_backup = None;
            }
            next.backup_key = k;
        }
        // Checked on the result, so moving the exe is covered as well as changing the folders.
        if patch.exe_path.is_some() || patch.save_folders.is_some() {
            check_save_folders_against_game(&next.exe_path, &next.save_folders)?;
        }
        if patch.save_folders.is_some() {
            self.check_save_folders_against_other_games(id, &next.save_folders)?;
        }
        self.replace(next)
    }

    // Trusted updates made by the app itself (cover, playtime, backup status).

    pub fn set_cover(&mut self, id: &str, cover_file: &str) -> Result<Game> {
        let mut g = self.get(id)?;
        g.cover_file = cover_file.to_string();
        // Worked out again for the new cover (see `set_cover_tint`).
        g.cover_tint = None;
        self.replace(g)
    }

    /// The page tint taken from the user's cover, kept only while that cover is the
    /// one the tint was taken from.
    pub fn set_cover_tint(&mut self, id: &str, cover_file: &str, tint: Option<String>) -> Result<Game> {
        let mut g = self.get(id)?;
        if g.cover_file != cover_file {
            return Ok(g);
        }
        g.cover_tint = tint;
        self.replace(g)
    }

    pub fn set_last_played(&mut self, id: &str, at: DateTime<Utc>) -> Result<Game> {
        let mut g = self.get(id)?;
        g.last_played_at = Some(iso(at));
        self.replace(g)
    }

    pub fn record_session(&mut self, id: &str, started_at: DateTime<Utc>, seconds: u64) -> Result<Game> {
        let mut g = self.get(id)?;
        g.last_played_at = Some(iso(started_at));
        g.playtime_seconds = g.playtime_seconds.saturating_add(seconds);
        self.replace(g)
    }

    pub fn set_backup_status(&mut self, id: &str, status: BackupStatus) -> Result<Game> {
        let mut g = self.get(id)?;
        g.last_backup = Some(status);
        self.replace(g)
    }

    pub fn set_artwork(&mut self, id: &str, artwork: Option<Artwork>) -> Result<Game> {
        let mut g = self.get(id)?;
        g.artwork = artwork;
        g.artwork_checked = true;
        self.replace(g)
    }

    /// Note that Steam was asked about this game and had no certain match.
    pub fn set_artwork_checked(&mut self, id: &str) -> Result<Game> {
        let mut g = self.get(id)?;
        g.artwork_checked = true;
        self.replace(g)
    }

    pub fn set_achievements(&mut self, id: &str, summary: Option<AchievementSummary>) -> Result<Game> {
        let mut g = self.get(id)?;
        g.achievements = summary;
        self.replace(g)
    }

    pub fn set_favorite(&mut self, id: &str, favorite: bool) -> Result<Game> {
        let mut g = self.get(id)?;
        g.favorite = favorite;
        self.replace(g)
    }

    /// Record the Steam app id found in the game's files (or that none was found).
    pub fn set_steam_app(&mut self, id: &str, app: Option<DetectedApp>) -> Result<Game> {
        let mut g = self.get(id)?;
        g.steam_app = app;
        self.replace(g)
    }

    /// Replace the launch profiles and the pre-launch command. Both are checked by
    /// [`crate::launching::clean_launch_options`] first.
    pub fn set_launch_options(&mut self, id: &str, profiles: Vec<LaunchProfile>, pre_launch: Option<LaunchCommand>) -> Result<Game> {
        let mut g = self.get(id)?;
        g.launch_profiles = profiles;
        g.pre_launch = pre_launch;
        self.replace(g)
    }

    /// Another game whose save folder is the same as, inside, or around one of these.
    /// Returns `(that game's name, its folder, the conflicting folder given)`.
    pub fn save_folder_conflict(&self, id: &str, save_folders: &[String]) -> Option<(String, String, String)> {
        // Compared both as written and as they really are on disk: a junction, a
        // `subst` drive or an 8.3 short name can spell the same folder differently.
        let real = |folder: &str| {
            crate::archive::real_location(Path::new(folder)).ok().map(|(path, _)| path.to_string_lossy().into_owned())
        };
        let overlap = |a: &str, b: &str| paths::is_inside(a, b) || paths::is_inside(b, a);
        let mine_real: Vec<(&String, Option<String>)> = save_folders.iter().map(|m| (m, real(m))).collect();
        for other in self.games.iter().filter(|g| g.id != id) {
            for theirs in &other.save_folders {
                let theirs_real = real(theirs);
                for (mine, mine_real) in &mine_real {
                    let same_place = matches!((mine_real, &theirs_real), (Some(a), Some(b)) if overlap(a, b));
                    if overlap(mine, theirs) || same_place {
                        return Some((other.name.clone(), theirs.clone(), (*mine).clone()));
                    }
                }
            }
        }
        None
    }

    /// Two games must never share or nest save folders: restoring one of them replaces
    /// its whole save folder, and would silently roll the other game back with it.
    fn check_save_folders_against_other_games(&self, id: &str, save_folders: &[String]) -> Result<()> {
        match self.save_folder_conflict(id, save_folders) {
            Some((name, theirs, mine)) => Err(Error::validation(format!(
                "\"{mine}\" overlaps the save folder \"{theirs}\" of {name}. Each game needs save folders of its own; pick the folder that holds only this game's saves."
            ))),
            None => Ok(()),
        }
    }

    pub fn clear_backup_status(&mut self, id: &str) -> Result<Game> {
        let mut g = self.get(id)?;
        g.last_backup = None;
        self.replace(g)
    }

    pub fn remove(&mut self, id: &str) -> Result<Game> {
        let g = self.get(id)?;
        self.games.retain(|x| x.id != id);
        self.persist()?;
        Ok(g)
    }

    fn replace(&mut self, game: Game) -> Result<Game> {
        let slot = self.games.iter_mut().find(|g| g.id == game.id).ok_or_else(|| Error::validation("Game not found."))?;
        *slot = game.clone();
        self.persist()?;
        Ok(game)
    }

    fn persist(&self) -> Result<()> {
        let mut entries: Vec<serde_json::Value> = self.games.iter().map(serde_json::to_value).collect::<std::result::Result<_, _>>()?;
        entries.extend(self.unreadable.iter().cloned());
        let data = serde_json::json!({ "version": 1, "games": entries });
        write_atomic(&self.file, serde_json::to_string_pretty(&data)?.as_bytes())
    }
}

/// Repair a stored entry so the rest of the app can rely on its invariants.
fn normalize_game(mut g: Game) -> Option<Game> {
    if g.id.is_empty() || g.id.len() > 64 || !g.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    // A game set up from its backups alone has no executable until one is chosen.
    if !g.exe_path.is_empty() {
        g.exe_path = clean_exe_path(&g.exe_path).ok()?;
    }
    if g.name.trim().is_empty() {
        g.name = default_game_name(&g.exe_path);
    }
    if !is_valid_backup_key(&g.backup_key) {
        g.backup_key = slugify_key(&g.name);
    }
    if g.cover_file.contains(['/', '\\', ':']) {
        g.cover_file.clear();
    }
    if g.artwork.as_ref().is_some_and(|a| a.source != "steam" || a.app_id == 0) {
        g.artwork = None;
    }
    g.save_folders.retain(|f| paths::is_drive_path(f) && paths::unsupported_path_reason(f).is_none() && !paths::has_dot_segments(f));
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BackupState, Destination, PopupCorner};
    use crate::paths::test_dirs;

    fn store(dir: &Path) -> LibraryStore {
        LibraryStore::load(dir.join("library.json"), test_dirs("C:\\Users\\Ann"))
    }

    fn input(exe: &str) -> GameInput {
        GameInput { exe_path: exe.into(), ..Default::default() }
    }

    #[test]
    fn names_are_derived_from_folder_or_exe() {
        assert_eq!(default_game_name("C:\\Games\\Hollow Knight\\hollow_knight.exe"), "Hollow Knight");
        assert_eq!(default_game_name("C:\\Games\\HollowKnight_v1.5.78 (GOG)\\hk.exe"), "Hollow Knight");
        assert_eq!(default_game_name("C:\\Games\\Foo\\Binaries\\Win64\\FooGame.exe"), "Foo Game");
        assert_eq!(default_game_name("D:\\celeste.exe"), "celeste");
        assert_eq!(prettify_name("Stardew.Valley.v1.6.8-GOG"), "Stardew Valley");
        assert_eq!(prettify_name("Hades [DRM-Free]"), "Hades");
    }

    #[test]
    fn slugs_are_safe_folder_names() {
        assert_eq!(slugify_key("  Half: Life? <2>  "), "Half Life 2");
        assert_eq!(slugify_key("con"), "_con");
        assert_eq!(slugify_key("..."), "game");
        assert_eq!(slugify_key("Baldur's Gate 3"), "Baldurs Gate 3");
        assert_eq!(slugify_key("Assassin’s Creed"), "Assassins Creed");
        assert!(is_valid_backup_key("Baldur s Gate"), "keys made by earlier versions stay valid");
        assert!(is_valid_backup_key("Hollow Knight"));
        assert!(!is_valid_backup_key("a/b") && !is_valid_backup_key("..") && !is_valid_backup_key("x."));
    }

    #[test]
    fn a_game_can_be_set_up_from_its_backups_with_or_without_an_executable() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut lib = store(dir.path());
        let g = lib.adopt("Hollow Knight", "Hollow Knight", "", now).unwrap();
        assert_eq!((g.exe_path.as_str(), g.backup_key.as_str()), ("", "Hollow Knight"));
        assert!(lib.adopt("Again", "hollow knight", "", now).is_err(), "one game per backup folder");
        assert!(lib.adopt("Bad", "../x", "", now).is_err());
        // Survives a reload with no executable, and gets one later.
        let mut lib = store(dir.path());
        assert_eq!(lib.get(&g.id).unwrap().exe_path, "");
        let g = lib.update(&g.id, &GamePatch { exe_path: Some("C:/Games/HK/hk.exe".into()), ..Default::default() }).unwrap();
        assert_eq!(g.exe_path, r"C:\Games\HK\hk.exe");
        let other = lib.adopt("", "Celeste", "C:/Games/Celeste/Celeste.exe", now).unwrap();
        assert_eq!(other.name, "Celeste");
        assert!(lib.adopt("", "Dup", "C:/Games/Celeste/Celeste.exe", now).is_err(), "the same executable twice");
    }

    #[test]
    fn add_update_remove_persist_across_reload() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut lib = store(dir.path());
        let g = lib.add(&input("C:/Games/Hollow Knight/hollow_knight.exe"), now).unwrap();
        assert_eq!(g.name, "Hollow Knight");
        assert_eq!(g.exe_path, "C:\\Games\\Hollow Knight\\hollow_knight.exe");
        assert_eq!(g.backup_key, "Hollow Knight");

        let g = lib
            .update(
                &g.id,
                &GamePatch {
                    args: Some("-windowed".into()),
                    save_folders: Some(vec!["C:\\Users\\Ann\\AppData\\LocalLow\\Team Cherry\\Hollow Knight\\".into()]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(g.save_folders, vec!["C:\\Users\\Ann\\AppData\\LocalLow\\Team Cherry\\Hollow Knight"]);
        lib.record_session(&g.id, now, 90).unwrap();
        lib.record_session(&g.id, now, 30).unwrap();
        lib.set_backup_status(&g.id, BackupStatus { at: iso(now), state: BackupState::Ok, message: "done".into(), queue_reason: None }).unwrap();
        let art = Artwork { source: "steam".into(), app_id: 367520, name: "Hollow Knight".into(), cover: true, hero: true, logo: false, icon: true, icon_checked: true, rev: "ab12".into(), tint: None };
        lib.set_artwork(&g.id, Some(art.clone())).unwrap();

        let reloaded = store(dir.path());
        let again = reloaded.get(&g.id).unwrap();
        assert_eq!(again.playtime_seconds, 120);
        assert_eq!(again.args, "-windowed");
        assert_eq!(again.artwork, Some(art));
        let raw = fs::read_to_string(dir.path().join("library.json")).unwrap();
        assert!(raw.contains("\"appId\": 367520") && raw.contains("\"source\": \"steam\""), "{raw}");
        assert_eq!(again.last_backup.unwrap().state, BackupState::Ok);

        let mut lib = reloaded;
        lib.remove(&g.id).unwrap();
        assert!(store(dir.path()).list().is_empty());
    }

    #[test]
    fn rejects_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        assert!(lib.add(&input("relative\\game.exe"), now).is_err());
        assert!(lib.add(&input("C:\\Games\\readme.txt"), now).is_err());
        assert!(lib.add(&input("C:\\Games\\..\\Windows\\cmd.exe"), now).is_err());
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), now).unwrap();
        assert!(lib.add(&input("c:\\games\\a\\A.EXE"), now).is_err(), "duplicate exe");
        let bad_folder = GamePatch { save_folders: Some(vec!["C:\\Users\\Ann\\Documents".into()]), ..Default::default() };
        assert!(lib.update(&g.id, &bad_folder).is_err());
        let nested = GamePatch { save_folders: Some(vec!["D:\\S".into(), "D:\\S\\inner".into()]), ..Default::default() };
        assert!(lib.update(&g.id, &nested).is_err());
        assert!(lib.update(&g.id, &GamePatch { name: Some("  ".into()), ..Default::default() }).is_err());
        assert!(lib.update("missing", &GamePatch::default()).is_err());
    }

    #[test]
    fn rejects_path_forms_that_dodge_lexical_checks() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        for exe in ["\\\\?\\C:\\Games\\A\\a.exe", "\\\\.\\C:\\Games\\A\\a.exe", "\\\\nas\\games\\A\\a.exe", "//nas/games/A/a.exe"] {
            let err = lib.add(&input(exe), now);
            assert!(matches!(err, Err(Error::Validation(_))), "{exe}: {err:?}");
        }
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), now).unwrap();
        for folder in ["\\\\?\\C:\\Users\\Ann", "\\\\nas\\share\\saves\\a", "\\\\.\\C:\\Saves\\a"] {
            let patch = GamePatch { save_folders: Some(vec![folder.into()]), ..Default::default() };
            assert!(lib.update(&g.id, &patch).is_err(), "{folder}");
        }
        assert!(lib.update(&g.id, &GamePatch { cwd: Some("\\\\?\\C:\\Games\\A".into()), ..Default::default() }).is_err());
        assert!(apply_settings_patch(&Settings::default(), &SettingsPatch { local_folder: Some("\\\\nas\\backups".into()), ..Default::default() }).is_err());
        assert!(apply_settings_patch(&Settings::default(), &SettingsPatch { local_folder: Some("\\\\?\\D:\\Backups".into()), ..Default::default() }).is_err());
        assert!(apply_settings_patch(&Settings::default(), &SettingsPatch { local_folder: Some("D:\\Backups".into()), ..Default::default() }).is_ok());
    }

    #[test]
    fn watched_folders_are_absolute_local_folders_listed_once() {
        let watch = |folders: &[&str]| apply_settings_patch(&Settings::default(), &SettingsPatch { watched_folders: Some(folders.iter().map(|f| f.to_string()).collect()), ..Default::default() });
        assert_eq!(watch(&["D:/Games/", "d:\\games", "E:\\More"]).unwrap().watched_folders, vec!["D:\\Games".to_string(), "E:\\More".to_string()]);
        for bad in ["\\\\nas\\games", "Games", "D:\\Games\\..\\x", "\\\\?\\D:\\Games"] {
            assert!(watch(&[bad]).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..21).map(|i| format!("D:\\G{i}")).collect();
        assert!(watch(&many.iter().map(String::as_str).collect::<Vec<_>>()).is_err());
        assert!(watch(&[]).unwrap().watched_folders.is_empty());
    }

    #[test]
    fn windows_programs_cannot_be_added_as_games() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        for exe in ["C:\\Windows\\System32\\cmd.exe", "c:/windows/SysWOW64/WindowsPowerShell/v1.0/powershell.exe", "C:\\Windows\\notepad.exe"] {
            let err = lib.add(&input(exe), now);
            assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("Windows folder")), "{exe}: {err:?}");
        }
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), now).unwrap();
        let moved = GamePatch { exe_path: Some("C:\\Windows\\System32\\cmd.exe".into()), ..Default::default() };
        assert!(lib.update(&g.id, &moved).is_err());
        assert!(lib.add(&input("C:\\WindowsGames\\b.exe"), now).is_ok(), "only the Windows folder itself");
    }

    #[test]
    fn a_save_folder_may_not_be_or_contain_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        let with = |folder: &str| GameInput { exe_path: "D:\\Games\\Foo\\bin\\foo.exe".into(), save_folders: Some(vec![folder.into()]), ..Default::default() };
        for bad in ["D:\\Games\\Foo\\bin", "D:\\Games\\Foo", "d:/games"] {
            let err = lib.add(&with(bad), now);
            assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("installed in")), "{bad}: {err:?}");
        }
        assert!(lib.list().is_empty());
        let g = lib.add(&with("D:\\Games\\Foo\\bin\\Saves"), now).unwrap();

        let folders = |f: &str| GamePatch { save_folders: Some(vec![f.into()]), ..Default::default() };
        assert!(lib.update(&g.id, &folders("D:\\Games\\Foo")).is_err());
        assert!(lib.update(&g.id, &folders("D:\\Games\\Foo\\Saves")).is_ok(), "beside the exe's folder is fine");
        // Moving the exe so that the existing save folder would contain it is refused too.
        let moved = GamePatch { exe_path: Some("D:\\Games\\Foo\\Saves\\tools\\foo.exe".into()), ..Default::default() };
        assert!(lib.update(&g.id, &moved).is_err());
        assert_eq!(lib.get(&g.id).unwrap().exe_path, "D:\\Games\\Foo\\bin\\foo.exe");
    }

    #[test]
    fn two_games_may_not_share_or_nest_save_folders() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        let with = |exe: &str, folder: &str| GameInput { exe_path: exe.into(), save_folders: Some(vec![folder.into()]), ..Default::default() };
        let a = lib.add(&with("D:\\Games\\A\\a.exe", "D:\\Saves\\Studio\\A"), now).unwrap();
        for overlapping in ["D:\\Saves\\Studio\\A", "d:/saves/studio/a/slot1", "D:\\Saves\\Studio"] {
            let err = lib.add(&with("D:\\Games\\B\\b.exe", overlapping), now);
            assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("overlaps the save folder") && m.contains('A')), "{overlapping}: {err:?}");
        }
        assert_eq!(lib.list().len(), 1);
        let b = lib.add(&with("D:\\Games\\B\\b.exe", "D:\\Saves\\Studio\\B"), now).unwrap();
        let onto_a = GamePatch { save_folders: Some(vec!["D:\\Saves\\Studio\\A\\profiles".into()]), ..Default::default() };
        assert!(lib.update(&b.id, &onto_a).is_err());
        // A game's own folders are not a conflict with itself.
        let same = GamePatch { save_folders: Some(vec!["D:\\Saves\\Studio\\A".into(), "D:\\Saves\\Other".into()]), ..Default::default() };
        assert!(lib.update(&a.id, &same).is_ok());
        assert_eq!(lib.save_folder_conflict(&a.id, &lib.get(&a.id).unwrap().save_folders), None);

        // A library that already overlaps (made by an earlier version) still loads; the conflict is reported.
        let json = r#"{"version":1,"games":[
            {"id":"a1","name":"First","exePath":"C:\\G\\1\\a.exe","saveFolders":["D:\\Shared\\Saves"]},
            {"id":"b2","name":"Second","exePath":"C:\\G\\2\\b.exe","saveFolders":["D:\\Shared\\Saves\\b"]}
        ]}"#;
        fs::write(dir.path().join("library.json"), json).unwrap();
        let old = store(dir.path());
        assert_eq!(old.list().len(), 2);
        let (name, theirs, mine) = old.save_folder_conflict("b2", &old.get("b2").unwrap().save_folders).unwrap();
        assert_eq!((name.as_str(), theirs.as_str(), mine.as_str()), ("First", "D:\\Shared\\Saves", "D:\\Shared\\Saves\\b"));
    }

    #[test]
    fn two_spellings_of_the_same_folder_are_still_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("Real Saves");
        fs::create_dir_all(real.join("slot")).unwrap();
        // A junction: a different path as text, the same folder on disk.
        let alias = dir.path().join("alias");
        let made = std::process::Command::new(std::env::var("ComSpec").unwrap())
            .args(["/c", "mklink", "/J"])
            .arg(&alias)
            .arg(&real)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success());
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let mut lib = LibraryStore::load(dir.path().join("library.json"), KnownDirs::default());
        let now = Utc::now();
        let with = |exe: &str, folder: String| GameInput { exe_path: exe.into(), save_folders: Some(vec![folder]), ..Default::default() };
        lib.add(&with("D:\\Games\\A\\a.exe", text(&real)), now).unwrap();
        for other_spelling in [text(&alias), text(&alias.join("slot")), text(&real).to_uppercase()] {
            let err = lib.add(&with("D:\\Games\\B\\b.exe", other_spelling.clone()), now);
            assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("overlaps the save folder")), "{other_spelling}: {err:?}");
        }
        // A folder that does not exist yet under the alias is still inside the real one.
        assert!(lib.add(&with("D:\\Games\\B\\b.exe", text(&alias.join("not-there-yet"))), now).is_err());
        assert!(lib.add(&with("D:\\Games\\B\\b.exe", text(&dir.path().join("Elsewhere"))), now).is_ok());
        fs::remove_dir(&alias).unwrap();
    }

    #[test]
    fn the_achievement_summary_is_kept_with_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), Utc::now()).unwrap();
        assert_eq!(g.achievements, None);
        let summary = AchievementSummary { total: 54, unlocked: 14, updated_at: "2026-12-04T10:00:00Z".into(), completed_at: None };
        lib.set_achievements(&g.id, Some(summary.clone())).unwrap();
        assert_eq!(store(dir.path()).get(&g.id).unwrap().achievements, Some(summary));
        let raw = fs::read_to_string(dir.path().join("library.json")).unwrap();
        assert!(raw.contains("\"updatedAt\"") && raw.contains("\"unlocked\": 14"), "{raw}");
        lib.set_achievements(&g.id, None).unwrap();
        assert_eq!(store(dir.path()).get(&g.id).unwrap().achievements, None);
    }

    #[test]
    fn favorites_persist() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), Utc::now()).unwrap();
        assert!(!g.favorite);
        assert!(lib.set_favorite(&g.id, true).unwrap().favorite);
        assert!(store(dir.path()).get(&g.id).unwrap().favorite);
        assert!(!lib.set_favorite(&g.id, false).unwrap().favorite);
        assert!(lib.set_favorite("missing", true).is_err());
    }

    #[test]
    fn changing_the_backup_folder_name_resets_the_backup_status() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        let g = lib.add(&input("C:\\Games\\A\\a.exe"), now).unwrap();
        let status = BackupStatus { at: iso(now), state: BackupState::Error, message: "old".into(), queue_reason: None };
        lib.set_backup_status(&g.id, status.clone()).unwrap();
        let same = lib.update(&g.id, &GamePatch { backup_key: Some(g.backup_key.clone()), name: Some("Renamed".into()), ..Default::default() }).unwrap();
        assert_eq!(same.last_backup, Some(status), "an unchanged key keeps the status");
        let changed = lib.update(&g.id, &GamePatch { backup_key: Some("Somewhere Else".into()), ..Default::default() }).unwrap();
        assert_eq!(changed.last_backup, None);
        assert_eq!(store(dir.path()).get(&g.id).unwrap().last_backup, None);
    }

    #[test]
    fn backup_keys_stay_unique() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = store(dir.path());
        let now = Utc::now();
        let a = lib.add(&GameInput { name: "Doom".into(), exe_path: "C:\\G\\1\\doom.exe".into(), ..Default::default() }, now).unwrap();
        let b = lib.add(&GameInput { name: "DOOM".into(), exe_path: "C:\\G\\2\\doom.exe".into(), ..Default::default() }, now).unwrap();
        assert_eq!(a.backup_key, "Doom");
        assert_eq!(b.backup_key, "DOOM (2)");
        assert!(lib.update(&b.id, &GamePatch { backup_key: Some("doom".into()), ..Default::default() }).is_err());
    }

    #[test]
    fn corrupt_library_is_quarantined_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("library.json"), b"{ not json").unwrap();
        let lib = store(dir.path());
        assert!(lib.list().is_empty());
        let kept = fs::read_dir(dir.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".corrupt-")).count();
        assert_eq!(kept, 1);
    }

    #[test]
    fn malformed_entries_are_set_aside_and_survive_later_saves() {
        let dir = tempfile::tempdir().unwrap();
        let json = r#"{"version":1,"games":[
            {"id":"a1","name":"Ok","exePath":"C:\\G\\ok.exe"},
            {"id":"../evil","name":"Bad id","exePath":"C:\\G\\x.exe"},
            {"name":"No id"},
            {"id":"b2","name":"Not exe","exePath":"C:\\G\\x.bat","playtimeSeconds":4242},
            {"id":"c3","name":"From a newer version","exePath":"C:\\G\\new.exe","playtimeSeconds":"ninety","futureField":{"x":1}}
        ]}"#;
        fs::write(dir.path().join("library.json"), json).unwrap();
        let mut lib = store(dir.path());
        assert_eq!(lib.list().len(), 1);
        assert_eq!(lib.list()[0].backup_key, "Ok");

        // Any save rewrites the file. The entries that could not be read must still be there, untouched.
        lib.record_session("a1", Utc::now(), 60).unwrap();
        lib.add(&input("C:\\G\\another.exe"), Utc::now()).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&fs::read(dir.path().join("library.json")).unwrap()).unwrap();
        let entries = raw["games"].as_array().unwrap();
        assert_eq!(entries.len(), 6);
        let find = |name: &str| entries.iter().find(|e| e["name"] == name).unwrap_or_else(|| panic!("{name} was erased"));
        assert_eq!(find("Bad id")["id"], "../evil");
        assert_eq!(find("No id"), &serde_json::json!({"name":"No id"}));
        assert_eq!(find("Not exe")["playtimeSeconds"], 4242);
        assert_eq!(find("From a newer version")["futureField"]["x"], 1);
        assert_eq!(find("From a newer version")["playtimeSeconds"], "ninety");
        assert_eq!(find("Ok")["playtimeSeconds"], 60);

        // And they are still set aside, not resurrected as games, after a reload.
        let again = store(dir.path());
        assert_eq!(again.list().len(), 2);
    }

    #[test]
    fn settings_default_to_drive_and_validate() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut s = SettingsStore::load(&file);
        assert_eq!(s.get().destination, Destination::Gdrive);
        assert_eq!(s.get().retention, 10);
        assert!(s.get().auto_backup_on_exit);
        assert!(s.get().auto_artwork, "artwork lookup is on by default");
        assert!(s.get().achievements, "achievements are on by default");
        s.update(&SettingsPatch { achievements: Some(false), ..Default::default() }).unwrap();
        assert!(!SettingsStore::load(&file).get().achievements);
        s.update(&SettingsPatch { achievements: Some(true), ..Default::default() }).unwrap();
        s.update(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
        assert!(!SettingsStore::load(&file).get().auto_artwork);
        s.update(&SettingsPatch { auto_artwork: Some(true), ..Default::default() }).unwrap();
        assert!(s.get().auto_update_check, "update checks are on by default");
        s.update(&SettingsPatch { auto_update_check: Some(false), ..Default::default() }).unwrap();
        assert!(!SettingsStore::load(&file).get().auto_update_check);
        s.update(&SettingsPatch { auto_update_check: Some(true), ..Default::default() }).unwrap();
        let on = s.get();
        assert!(on.achievement_popups && on.achievement_progress && on.achievement_sound, "pop-ups, progress and the chime are on by default");
        assert!(!serde_json::to_string(&on).unwrap().contains("achievementPopups"), "left out while on");
        s.update(&SettingsPatch { achievement_popups: Some(false), achievement_sound: Some(false), ..Default::default() }).unwrap();
        let off = SettingsStore::load(&file).get();
        assert!(!off.achievement_popups && !off.achievement_sound && off.achievement_progress);
        s.update(&SettingsPatch { achievement_popups: Some(true), achievement_sound: Some(true), ..Default::default() }).unwrap();

        assert_eq!(s.get().achievement_popup_corner, PopupCorner::BottomRight, "pop-ups start bottom right");
        assert!(!serde_json::to_string(&s.get()).unwrap().contains("achievementPopupCorner"), "left out while the default");
        s.update(&SettingsPatch { achievement_popup_corner: Some(PopupCorner::TopLeft), ..Default::default() }).unwrap();
        assert_eq!(SettingsStore::load(&file).get().achievement_popup_corner, PopupCorner::TopLeft);
        let patch = |json: &str| serde_json::from_str::<SettingsPatch>(json);
        assert_eq!(patch(r#"{"achievementPopupCorner":"bottomLeft"}"#).unwrap().achievement_popup_corner, Some(PopupCorner::BottomLeft));
        assert!(patch(r#"{"achievementPopupCorner":"middle"}"#).is_err(), "only the four corners");
        std::fs::write(&file, r#"{"achievementPopupCorner":"middle","retention":4}"#).unwrap();
        let stored = SettingsStore::load(&file).get();
        assert_eq!((stored.achievement_popup_corner, stored.retention), (PopupCorner::BottomRight, 4), "a bad stored corner falls back to the default");
        s = SettingsStore::load(&file);

        assert!(s.update(&SettingsPatch { retention: Some(0), ..Default::default() }).is_err());
        assert!(s.update(&SettingsPatch { local_folder: Some("relative".into()), ..Default::default() }).is_err());
        assert!(s.update(&SettingsPatch { gdrive_client_id: Some("id with spaces".into()), ..Default::default() }).is_err());
        assert!(s.update(&SettingsPatch { gdrive_root_folder: Some("a/b".into()), ..Default::default() }).is_err());

        s.update(&SettingsPatch { retention: Some(3), gdrive_client_id: Some("abc.apps.googleusercontent.com".into()), ..Default::default() }).unwrap();
        s.set_account_email("ann@example.com").unwrap();
        let again = SettingsStore::load(&file);
        assert_eq!(again.get().retention, 3);
        assert_eq!(again.get().gdrive_account_email, "ann@example.com");

        // Switching OAuth client forgets the account label.
        let mut again = again;
        let next = again.update(&SettingsPatch { gdrive_client_id: Some("other".into()), ..Default::default() }).unwrap();
        assert_eq!(next.gdrive_account_email, "");
    }

    #[test]
    fn settings_ignore_invalid_stored_values_field_by_field() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, r#"{"retention":9999,"autoBackupOnExit":false,"destination":"local","bogus":1}"#).unwrap();
        let s = SettingsStore::load(&file).get();
        assert_eq!(s.retention, 10);
        assert!(!s.auto_backup_on_exit);
        assert_eq!(s.destination, Destination::Local);
    }
}
