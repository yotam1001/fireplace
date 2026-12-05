//! Plain data shared with the UI. Everything serialises as camelCase JSON.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupKind {
    #[default]
    Manual,
    Auto,
    /// Taken automatically right before a restore overwrites the current saves.
    Safety,
    /// Taken automatically before a game is started for the first time after its
    /// executable changed (an update). Treated like `Safety` wherever kinds are grouped.
    #[serde(rename = "preUpdate")]
    PreUpdate,
    /// Taken while a game is running, during a long session, once its save files have
    /// been quiet for a while. Kept apart from ordinary backups, with a small cap of its own.
    Session,
}

impl BackupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BackupKind::Manual => "manual",
            BackupKind::Auto => "auto",
            BackupKind::Safety => "safety",
            BackupKind::PreUpdate => "preUpdate",
            BackupKind::Session => "session",
        }
    }

    /// Backups the app takes by itself to protect saves (before a restore, before a
    /// game update): kept apart from ordinary ones by retention, and skipped when the
    /// same state is already stored anywhere.
    pub fn is_safety_like(self) -> bool {
        matches!(self, BackupKind::Safety | BackupKind::PreUpdate)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(BackupKind::Manual),
            "auto" => Some(BackupKind::Auto),
            "safety" => Some(BackupKind::Safety),
            "preUpdate" => Some(BackupKind::PreUpdate),
            "session" => Some(BackupKind::Session),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupState {
    Ok,
    Skipped,
    /// The destination was unreachable; the zip is kept on this PC and uploaded later.
    Queued,
    Error,
}

/// Why a finished backup is waiting on this PC instead of sitting at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueueReason {
    /// No destination is set up yet (Drive not connected, or no backup folder chosen).
    NotSetUp,
    /// The destination could not be reached or refused the upload.
    Unreachable,
    /// Google rejected the stored sign-in; the user has to reconnect.
    SignInExpired,
    /// The destination has no room left (the Google Drive is full).
    StorageFull,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    pub at: String,
    pub state: BackupState,
    pub message: String,
    /// Set exactly when `state` is `queued`.
    #[serde(default)]
    pub queue_reason: Option<QueueReason>,
}

/// Artwork fetched for a game and stored in the app's data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artwork {
    /// Where it came from. Always `steam` for now.
    pub source: String,
    pub app_id: u32,
    /// The game's name at the source.
    pub name: String,
    /// Which images are stored.
    #[serde(default)]
    pub cover: bool,
    #[serde(default)]
    pub hero: bool,
    #[serde(default)]
    pub logo: bool,
    /// Steam's small square game icon is stored.
    #[serde(default)]
    pub icon: bool,
    /// Steam has given a definite answer about the icon (it is stored, or there is
    /// none), so it is not asked about again by itself.
    #[serde(default)]
    pub icon_checked: bool,
    /// Changes whenever the stored images change, so the interface knows to reload them.
    #[serde(default)]
    pub rev: String,
    /// The colour the game page is tinted with (`#rrggbb`), taken from the hero, else
    /// the cover, when they were stored. `None` until it has been worked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<String>,
}

/// A game's achievement counts, kept with the game so that showing them costs nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementSummary {
    pub total: u32,
    pub unlocked: u32,
    pub updated_at: String,
    /// When every achievement was earned (the latest unlock time, else when it was
    /// noticed). Only set when Steam's full list is known, so that a copy whose files
    /// name just the few achievements it has earned never reads as complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementProgress {
    pub current: u64,
    pub max: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Achievement {
    /// The achievement's API name, as Steam and the local unlock files use it.
    pub id: String,
    pub name: String,
    pub description: String,
    pub hidden: bool,
    pub unlocked: bool,
    /// ISO time, when unlocked and the time is known.
    pub unlocked_at: Option<String>,
    /// Share of all players who have it (0-100), when Steam says.
    pub global_percent: Option<f64>,
    pub progress: Option<AchievementProgress>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementList {
    pub app_id: Option<u32>,
    /// Where unlocks were read from, e.g. "GSE Saves"; `None` when no local file was found.
    pub source: Option<String>,
    pub items: Vec<Achievement>,
    /// Why the list is empty or incomplete. Not a failure of the call.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    /// Raw argument string exactly as typed by the user.
    #[serde(default)]
    pub args: String,
    /// Working directory; empty means "the exe's folder".
    #[serde(default)]
    pub cwd: String,
    /// File name of a user-picked cover inside the app's covers folder, or empty.
    #[serde(default)]
    pub cover_file: String,
    #[serde(default)]
    pub save_folders: Vec<String>,
    /// Folder name used for this game at the backup destination.
    #[serde(default)]
    pub backup_key: String,
    #[serde(default)]
    pub added_at: String,
    #[serde(default)]
    pub last_played_at: Option<String>,
    #[serde(default)]
    pub playtime_seconds: u64,
    #[serde(default)]
    pub last_backup: Option<BackupStatus>,
    #[serde(default)]
    pub artwork: Option<Artwork>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub achievements: Option<AchievementSummary>,
    /// True once Steam has given a definite answer for this game (matched or not), so
    /// it is not asked again by itself.
    #[serde(default)]
    pub artwork_checked: bool,
    /// Backups of this game waiting on this PC. Filled in when state is reported; the
    /// library file does not carry a meaningful value.
    #[serde(default, skip_deserializing)]
    pub pending_uploads: u32,
    /// The page tint (`#rrggbb`) taken from the user's own cover (`cover_file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_tint: Option<String>,
    /// The Steam app id found in the game's own files (`steam_appid.txt` and the like).
    #[serde(default)]
    pub steam_app: Option<DetectedApp>,
    /// Other ways to start the game (a different exe, other arguments). The game's own
    /// executable, arguments and working directory are always the default.
    #[serde(default)]
    pub launch_profiles: Vec<LaunchProfile>,
    /// A program run before the game starts, every time.
    #[serde(default)]
    pub pre_launch: Option<LaunchCommand>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GameInput {
    #[serde(default)]
    pub name: String,
    pub exe_path: String,
    #[serde(default)]
    pub args: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub save_folders: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GamePatch {
    pub name: Option<String>,
    pub exe_path: Option<String>,
    pub args: Option<String>,
    pub cwd: Option<String>,
    pub save_folders: Option<Vec<String>>,
    pub backup_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    /// Google Drive through the Drive API. The default.
    Gdrive,
    /// Any folder on this PC, e.g. one synced by a cloud client.
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub destination: Destination,
    pub local_folder: String,
    pub retention: u32,
    pub auto_backup_on_exit: bool,
    /// OAuth client ID. Not a secret; the client secret and tokens live in the OS credential store.
    pub gdrive_client_id: String,
    pub gdrive_root_folder: String,
    /// Shown in Settings after a successful connect. Informational only.
    pub gdrive_account_email: String,
    /// Look games up on Steam for artwork when they are added. When off, the app makes
    /// no artwork request unless the user searches for one.
    #[serde(default = "default_true")]
    pub auto_artwork: bool,
    /// Read the local achievement files and ask Steam for achievement names. When
    /// off, neither happens.
    #[serde(default = "default_true")]
    pub achievements: bool,
    /// Look for a new version of Fireplace at start and every few hours. When off, no
    /// update check is made unless the user asks for one.
    #[serde(default = "default_true")]
    pub auto_update_check: bool,
    /// Pop up over the game when an achievement is earned. Left out of what is sent
    /// while on (the default), like the two below.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub achievement_popups: bool,
    /// Pop up when an achievement that counts up (kills, pages found...) gets further.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub achievement_progress: bool,
    /// Play a chime with each unlock pop-up.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub achievement_sound: bool,
    /// The screen corner the pop-ups appear in.
    #[serde(default, skip_serializing_if = "PopupCorner::is_default")]
    pub achievement_popup_corner: PopupCorner,
    /// Back up a running game's saves during long sessions (off by default). Left out
    /// of what is sent while it has its default value (the interface knows the default).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_backups: bool,
    /// Minutes between backups during a session, when `session_backups` is on.
    #[serde(default = "default_session_minutes", skip_serializing_if = "is_default_session_minutes")]
    pub session_backup_minutes: u32,
    /// Folders looked through at start (and on request) for games not in the library yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watched_folders: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PopupCorner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl PopupCorner {
    fn is_default(&self) -> bool {
        *self == PopupCorner::default()
    }

    pub fn is_top(self) -> bool {
        matches!(self, PopupCorner::TopRight | PopupCorner::TopLeft)
    }

    pub fn is_left(self) -> bool {
        matches!(self, PopupCorner::BottomLeft | PopupCorner::TopLeft)
    }
}

fn default_session_minutes() -> u32 {
    30
}

fn is_default_session_minutes(m: &u32) -> bool {
    *m == default_session_minutes()
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            destination: Destination::Gdrive,
            local_folder: String::new(),
            retention: 10,
            auto_backup_on_exit: true,
            gdrive_client_id: String::new(),
            gdrive_root_folder: "GameSaves".into(),
            gdrive_account_email: String::new(),
            auto_artwork: true,
            achievements: true,
            auto_update_check: true,
            achievement_popups: true,
            achievement_progress: true,
            achievement_sound: true,
            achievement_popup_corner: PopupCorner::BottomRight,
            session_backups: false,
            session_backup_minutes: 30,
            watched_folders: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsPatch {
    pub destination: Option<Destination>,
    pub local_folder: Option<String>,
    pub retention: Option<u32>,
    pub auto_backup_on_exit: Option<bool>,
    pub gdrive_client_id: Option<String>,
    pub gdrive_root_folder: Option<String>,
    pub auto_artwork: Option<bool>,
    pub achievements: Option<bool>,
    pub auto_update_check: Option<bool>,
    pub achievement_popups: Option<bool>,
    pub achievement_progress: Option<bool>,
    pub achievement_sound: Option<bool>,
    pub achievement_popup_corner: Option<PopupCorner>,
    pub session_backups: Option<bool>,
    pub session_backup_minutes: Option<u32>,
    pub watched_folders: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCandidate {
    pub name: String,
    pub exe_path: String,
    pub folder: String,
    /// Other plausible executables in the same folder, best first.
    pub alternatives: Vec<String>,
    pub already_in_library: bool,
    /// The Steam app id found in the game's files, if any.
    pub steam_app: Option<DetectedApp>,
    /// The folder's name as it is on disk, before it was cleaned into `name`.
    pub folder_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSuggestion {
    pub path: String,
    /// Human label of the location family, e.g. "Documents\\My Games".
    pub origin: String,
    pub score: i32,
    pub kind: SuggestionKind,
    pub confidence: Confidence,
    /// `path` shortened with `%APPDATA%`-style tokens, for display only.
    pub display_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    pub id: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub created_at: String,
    pub kind: BackupKind,
    pub hash: String,
    pub file_count: u64,
    pub total_bytes: u64,
    /// True while the backup only exists on this PC, waiting to be uploaded.
    pub pending: bool,
    pub format: BackupFormat,
    /// Space this backup took beyond what earlier backups already held. For a zip, its
    /// whole size; for an incremental backup, the files that had changed.
    pub added_bytes: u64,
    /// Kept whatever retention says.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The user's own name for it; empty when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The PC it was made on, for backups made since this was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineTag>,
    /// A backup waiting on this PC that can never be sent whole: some content it needs
    /// is gone everywhere. Kept (never sent) so the files it does have can still be
    /// browsed, restored or exported.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// Which PC made a backup: a random id made once per PC, and the PC's name for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineTag {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

impl MachineTag {
    /// A tag as read from a backup made elsewhere: the id is plain, the name is short
    /// and printable, or the tag is dropped.
    pub fn sanitized(id: &str, name_in: &str) -> Option<MachineTag> {
        let id_ok = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let mut name = String::new();
        for c in name_in.chars().filter(|c| !c.is_control()).take(60) {
            if name.len() + c.len_utf8() > 100 {
                break;
            }
            name.push(c);
        }
        id_ok.then(|| MachineTag { id: id.to_string(), name: name.trim().to_string() })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BackupFormat {
    /// One zip holding every file (backups made by earlier versions).
    Zip,
    /// A manifest plus content blobs shared with the game's other backups.
    Snapshot,
}

/// A Steam app id read from a game's own files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedApp {
    pub app_id: u32,
    /// Which file said so, relative to the folder it was found in, e.g. `steam_appid.txt`.
    pub source: String,
}

/// Another way to start a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchProfile {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    /// Raw argument string exactly as typed by the user.
    #[serde(default)]
    pub args: String,
    /// Working directory; empty means "the exe's folder".
    #[serde(default)]
    pub cwd: String,
}

/// A program run before the game (a mod loader, a controller mapper, a script).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchCommand {
    pub exe_path: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub cwd: String,
    /// Wait for it to exit (up to a time limit) before starting the game.
    #[serde(default)]
    pub wait: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaunchProfileInput {
    /// Empty for a new profile.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub exe_path: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub cwd: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaunchCommandInput {
    pub exe_path: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub wait: bool,
}

/// How a save-folder suggestion was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SuggestionKind {
    /// A Steam emulator's per-app folder for this game's app id.
    Emulator,
    /// An emulator's portable save folder set up inside the game folder.
    Portable,
    /// A folder named like the game in one of the usual save locations.
    Name,
    /// A "Saves"-like folder next to the game.
    GameFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Low,
    Medium,
    High,
}
