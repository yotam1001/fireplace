// Mirrors the camelCase JSON produced by the Rust side (fireplace-core `model` and the app's `AppState`).

/** `preUpdate`: taken by itself before the first launch after the game's executable changed (treated like `safety`). */
export type BackupKind = 'manual' | 'auto' | 'safety' | 'preUpdate' | 'session'
export type BackupState = 'ok' | 'skipped' | 'queued' | 'error'
export type Destination = 'gdrive' | 'local'

/** Why a finished backup is waiting on this PC. Set exactly when the state is `queued`. */
export type QueueReason = 'notSetUp' | 'unreachable' | 'signInExpired' | 'storageFull'

export interface BackupStatus {
  at: string
  state: BackupState
  message: string
  /** Set exactly when `state` is `queued`. */
  queueReason: QueueReason | null
}

export interface Game {
  id: string
  name: string
  exePath: string
  args: string
  cwd: string
  coverFile: string
  saveFolders: string[]
  backupKey: string
  addedAt: string
  lastPlayedAt: string | null
  playtimeSeconds: number
  lastBackup: BackupStatus | null
  /** Steam artwork stored for this game, or null. Images are URLs: see lib/media.ts. */
  artwork: Artwork | null
  favorite: boolean
  /** Cached achievement counts, or null when unknown (no Steam match, none found, or achievements are off). */
  achievements: AchievementSummary | null
  /** Backups of this game waiting on this PC to be uploaded. */
  pendingUploads: number
  /** True once Steam has been asked about this game (whether or not it matched). */
  artworkChecked: boolean
  /** The page tint (#rrggbb) from the user's own cover; absent without one, or until worked out. */
  coverTint?: string
  /** The Steam app id found in the game's own files (steam_appid.txt and the like), or null. */
  steamApp: DetectedApp | null
  /** Other ways to start the game. The game's own exe, args and cwd are always the default. */
  launchProfiles: LaunchProfile[]
  /** A program run before the game every time, or null. */
  preLaunch: LaunchCommand | null
}

export type ArtKind = 'cover' | 'hero' | 'logo' | 'icon'

export interface AchievementSummary {
  total: number
  unlocked: number
  /** ISO time the summary was last worked out. */
  updatedAt: string
  /** When every achievement was earned; only set against Steam's full list. Shown as the 100% badge. */
  completedAt?: string
}

export interface Achievement {
  /** The achievement's API name (as in Steam and in the local unlock files). */
  id: string
  name: string
  description: string
  hidden: boolean
  unlocked: boolean
  /** ISO time, or null when locked or the time is not known. */
  unlockedAt: string | null
  /** Share of all players who have it, 0-100, or null when Steam did not say. */
  globalPercent: number | null
  progress: { current: number; max: number } | null
}

export interface AchievementList {
  /** The game's Steam app id (from its artwork match), or null when it has none. */
  appId: number | null
  /** Where unlocks were read from, e.g. "GSE Saves"; null when no local file was found. */
  source: string | null
  items: Achievement[]
  /** Why the list is empty or incomplete ("no Steam match", offline, ...). Not a rejection. */
  error: string | null
}

/** One pop-up for the window shown over the game (`take_popups`). */
export interface AchievementPopup {
  id: number
  kind: 'unlock' | 'progress' | 'complete'
  gameId: string
  gameName: string
  appId: number | null
  /** Null for "every achievement earned". */
  achievement: Achievement | null
  corner: PopupCorner
  /** The chime to play as it appears; null when sound is off. */
  sound: Chime | null
}

export type Chime = 'unlock' | 'rare' | 'complete'
export type PopupCorner = 'bottomRight' | 'bottomLeft' | 'topRight' | 'topLeft'

/** Payload of the `achievement-unlocked` event. */
export interface AchievementUnlocked {
  gameId: string
  achievement: Achievement
}

export interface Session {
  startedAt: string
  seconds: number
}

export interface Artwork {
  source: 'steam'
  appId: number
  /** The game's name on Steam. */
  name: string
  /** Which images are stored. */
  cover: boolean
  hero: boolean
  logo: boolean
  /** Steam's small square game icon is stored. */
  icon: boolean
  /** Changes whenever the stored images change; use it as a cache key. */
  rev: string
  /** The page tint (#rrggbb) from the banner, else the cover; absent until worked out. */
  tint?: string
}

export interface ArtworkMatch {
  appId: number
  name: string
  /** Data URL of a small preview, or null if it could not be fetched. */
  thumbnail: string | null
}

export type GameInput = Pick<Game, 'name' | 'exePath'> & Partial<Pick<Game, 'args' | 'cwd' | 'saveFolders'>>

export type GamePatch = Partial<Pick<Game, 'name' | 'exePath' | 'args' | 'cwd' | 'saveFolders'>>

export interface Settings {
  destination: Destination
  localFolder: string
  retention: number
  autoBackupOnExit: boolean
  gdriveClientId: string
  gdriveRootFolder: string
  gdriveAccountEmail: string
  /** Look new games up on Steam for artwork. Default true. */
  autoArtwork: boolean
  /** Read local achievement files and ask Steam for achievement names. Default true. */
  achievements: boolean
  /** Look for a new version of Fireplace at start and every six hours. Default true. */
  autoUpdateCheck: boolean
  /** Pop up over the game when an achievement is earned. Default true (left out while true). */
  achievementPopups?: boolean
  /** Pop up when a counting achievement gets a step further. Default true (left out while true). */
  achievementProgress?: boolean
  /** Play a chime with each unlock. Default true (left out while true). */
  achievementSound?: boolean
  /** The screen corner pop-ups appear in. Default bottomRight (left out while the default). */
  achievementPopupCorner?: PopupCorner
  /** Back up a running game's saves during long sessions. Default false. */
  sessionBackups: boolean
  /** Minutes between those backups (10-240). Default 30. */
  sessionBackupMinutes: number
  /** Folders looked through at start (and on request) for new games. Left out while empty. */
  watchedFolders?: string[]
}

/** A newer Fireplace found on the release page. */
export interface AvailableUpdate {
  version: string
  /** The release notes as written in the release (plain text). */
  notes: string
  /** ISO time the release was published, when known. */
  date: string | null
}

/** Payload of `update-changed` and the answer of the update commands. */
export interface UpdateStatus {
  currentVersion: string
  checking: boolean
  /** ISO time of the last finished check (successful or not). */
  lastChecked: string | null
  /** Why the last check or download failed, in a few words. Shown only in Settings. */
  error: string | null
  available: AvailableUpdate | null
  /** `ready`: downloaded and its signature verified. */
  download: 'none' | 'downloading' | 'ready'
  downloaded: number
  /** 0 when the size is not known. */
  total: number
  /** The user chose "Update when I'm done": it installs by itself once nothing is in the way. */
  installWhenIdle: boolean
  /** What installing now would cut short (a running game, a backup in flight…), or null. */
  blockedBy: string | null
  /** A local test endpoint is in use instead of GitHub. */
  testEndpoint: boolean
}

export type SettingsPatch = Partial<Omit<Settings, 'gdriveAccountEmail'>>

export interface DriveStatus {
  hasClientId: boolean
  hasClientSecret: boolean
  connected: boolean
  needsReconnect: boolean
  problem: string | null
  accountEmail: string
  connecting: boolean
}

export type ProgressOp = 'backup' | 'restore' | 'upload' | 'export'
export type ProgressStage = 'zipping' | 'uploading' | 'downloading' | 'verifying'

/** Payload of the `progress` event. Byte counts; `total: 0` means indeterminate. */
export interface Progress {
  gameId: string
  op: ProgressOp
  stage: ProgressStage
  done: number
  total: number
}

/** Something the app did or found by itself that the user should be told once. */
export interface Notice {
  id: string
  /**
   * restoreRecovered: an interrupted restore was undone. restoreLeftovers: it was not undone (the saves had
   * changed, or the user gave up on it); the older files were set aside. restoreRecoveryFailed: it could not
   * be undone yet and the game is held (offer `api.abandonInterruptedRestore`). newerSaveHeld: a game's shortcut
   * did not start it because a newer save is on another PC (offer Play, which asks about that save).
   */
  kind: 'restoreRecovered' | 'restoreLeftovers' | 'restoreRecoveryFailed' | 'sessionRecovered' | 'preUpdateBackup' | 'preUpdateBackupFailed' | 'sessionBackupFailed' | 'queuedBackupIncomplete' | 'queuedBackupHeld' | 'cleanupBlocked' | 'savesSpotted' | 'shortcutFailed' | 'newerSaveHeld'
  gameId: string | null
  message: string
  /** A technical detail shown smaller, under the message (a file's path, say). */
  detail?: string
}

export interface AppState {
  games: Game[]
  running: string[]
  /** Ids of games with an upload in flight. Uploading does not hold the game (it is not in `busy`). */
  uploading: string[]
  /** ISO start time of each running game, by game id. */
  runningSince: Record<string, string>
  /** Bytes of backups waiting on this PC. */
  queueBytes: number
  /** Set when the local queue has grown large while no destination is usable. */
  queueWarning: string | null
  /** Dismiss with `api.dismissNotice(id)`. */
  notices: Notice[]
  busy: string[]
  settings: Settings
  drive: DriveStatus
  pendingUploads: number
  destinationReady: boolean
  /** The number of the last change event this state includes. */
  seq: number
  /** Folders a game with no save folder wrote to while it ran, best first, by game id. Left out while empty. */
  spottedSaves?: Record<string, SaveSuggestion[]>
  /** New games in watched folders and games whose executable is gone. Left out while there are none. */
  libraryCheck?: LibraryCheck
}

export interface LibraryCheck {
  newGames: { folder: string; candidates: ScanCandidate[] }[]
  /** Ids of games whose executable is gone. */
  missing: string[]
  checking: boolean
}

export type ShortcutPlace = 'desktop' | 'startMenu'

/** `games-changed`: games that changed (sent whole), ids removed, and the full order when it changed. */
export interface GamesChanged {
  seq: number
  upserts: Game[]
  removed: string[]
  order?: string[]
}

/** `status-changed`: everything in the state that is not a game. */
export type StatusChanged = Omit<AppState, 'games'>

export interface ScanCandidate {
  name: string
  exePath: string
  folder: string
  alternatives: string[]
  alreadyInLibrary: boolean
  /** The Steam app id named by the game's files, or null. */
  steamApp: DetectedApp | null
  /** The folder's name as it is on disk, before it was cleaned into `name`. */
  folderName: string
}

export interface SaveSuggestion {
  path: string
  origin: string
  score: number
  /** How it was found: an emulator's folder for the game's Steam app id, an emulator's portable folder, a folder named like the game, or a Saves folder next to it. */
  kind: SuggestionKind
  confidence: Confidence
  /** `path` with `%APPDATA%`-style abbreviations, for display only. */
  displayPath: string
}

export interface BackupSummary {
  id: string
  fileName: string
  sizeBytes: number
  createdAt: string
  kind: BackupKind
  hash: string
  fileCount: number
  totalBytes: number
  pending: boolean
  /** `snapshot`: unchanged files are shared with the game's other backups. `zip`: made by an earlier version. */
  format: BackupFormat
  /** Space this backup took beyond what earlier backups already held (a zip: its whole size). */
  addedBytes: number
  /** Kept whatever retention says. Absent means false. */
  pinned?: boolean
  /** The user's name for it. Absent means none. */
  label?: string
  /** Some of its files are gone everywhere, so it is never sent; what remains can still be browsed, restored and exported. Absent means false. */
  incomplete?: boolean
  /** The PC that made it (backups made since v0.2). */
  machine?: MachineTag
}

export interface MachineTag {
  id: string
  name: string
}

export type BackupFormat = 'zip' | 'snapshot'

export interface BackupOutcome {
  state: BackupState
  message: string
  backup: BackupSummary | null
  /** `notSetUp`: no destination yet (not an error). `signInExpired`: reconnect Google Drive. */
  queueReason: QueueReason | null
  /** Junctions/symlinks inside the save folders that were not followed (absolute paths). */
  skippedLinks: string[]
}

export interface BackupList {
  backups: BackupSummary[]
  error: string | null
  /** Space the game's backups take at the destination, shared files counted once. */
  storageBytes: number | null
}

export interface RestoreOutcome {
  filesWritten: number
  restoredFolders: string[]
  skippedSources: string[]
  safetyBackup: BackupSummary | null
  safetyMessage: string
  /** What became of the safety backup: `ok`, `skipped` (already backed up / nothing to protect) or `queued`. Always sent by the app. */
  safetyState?: BackupState
  safetyQueueReason?: QueueReason | null
}

export interface FlushFailure {
  /** The game's `backupKey`. */
  gameKey: string
  /** The game's id, or null if it is no longer in the library. */
  gameId: string | null
  message: string
}

export interface FlushReport {
  uploaded: number
  remaining: number
  /** The first failure, or why nothing was tried (destination not set up). */
  error: string | null
  needsReconnect: boolean
  /** One entry per game whose queued backups could not be sent. */
  failures: FlushFailure[]
  /** `backupKey`s of games that had at least one queued backup uploaded. */
  uploadedKeys: string[]
  /** Games skipped this round because a backup or restore was running for them. */
  skippedBusy: number
}


// ---- Batch C: import, save detection, launch profiles --------------------------------

export interface DetectedApp {
  appId: number
  /** The file that named it, e.g. "steam_appid.txt" or "steam_settings\steam_appid.txt". */
  source: string
}

export type SuggestionKind = 'emulator' | 'portable' | 'name' | 'gameFolder'
export type Confidence = 'low' | 'medium' | 'high'

export interface LaunchProfile {
  id: string
  name: string
  exePath: string
  args: string
  /** Empty: the executable's folder. */
  cwd: string
}

export interface LaunchCommand {
  exePath: string
  args: string
  cwd: string
  /** Wait for it to exit (at most two minutes) before the game starts. */
  wait: boolean
}

/** A profile as sent to `setLaunchOptions`; `id` is empty for a new one. */
export type LaunchProfileInput = LaunchProfile

/** What "Copy diagnostics" copies (Settings → About, the error screen). Already redacted by the backend. */
export interface Diagnostics {
  version: string
  dataDir: string
  logPath: string
  report: string
}

// ---- save protection (v0.2) --------------------------------------------------------------

/** What changed in a backup since the one before it (incremental backups only). */
export interface BackupChange {
  id: string
  /** Null when there is no earlier backup to compare with. */
  files: { added: number; changed: number; removed: number } | null
  /** The PC that made it; only ever another PC (this PC's own are not named). */
  machine?: MachineTag
}

export interface ContentSource {
  index: number
  /** As the backup records it, e.g. `%APPDATA%\Studio\Game`. */
  stored: string
  /** The save folder on this PC it restores into; null when none matches. */
  local: string | null
}

export interface ContentFile {
  source: number
  /** Path inside its folder, forward slashes. */
  path: string
  size: number
  modifiedMs: number | null
  /** Its content is gone everywhere (only in a backup kept as incomplete): it cannot be restored or exported. */
  missing?: boolean
}

export interface BackupContents {
  sources: ContentSource[]
  files: ContentFile[]
}

/** A file, or a folder (everything under it), or a whole save folder (`path` empty). */
export interface RestorePick {
  source: number
  path: string
}

export type ExportFormat = 'folder' | 'zip'

export interface ExportOutcome {
  path: string
  files: number
  bytes: number
  /** Files left out because their content is gone everywhere (an incomplete backup). */
  skipped: number
}

export interface FolderStats {
  path: string
  /** `path` with `%APPDATA%`-style tokens. */
  displayPath: string
  exists: boolean
  files: number
  bytes: number
  lastModified: string | null
}

export interface RestorableFolder {
  stored: string
  /** Where that is on this PC; null until the game's executable is known (`%GAMEDIR%`). */
  path: string | null
}

/** A game with backups at the destination that is not in the library. */
export interface RestorableGame {
  backupKey: string
  name: string
  backupCount: number
  latest: BackupSummary
  folders: RestorableFolder[]
}

export interface AdoptInput {
  backupKey: string
  name: string
  /** Empty: saves only; the executable is chosen later. */
  exePath: string
  folders: string[]
}

/** The newest backup is from another PC and newer than the saves here. */
export interface NewerSave {
  backup: BackupSummary
  machineName: string
}

/** A shortcut start held back for a newer save on another PC (event `play-held`), with that save. */
export interface PlayHeld {
  gameId: string
  newer: NewerSave
}
