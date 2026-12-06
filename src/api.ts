import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type {
  AchievementList, AchievementPopup, AchievementUnlocked, Chime, AppState, ArtworkMatch, BackupList, Progress, Session, BackupOutcome, Diagnostics, DriveStatus, FlushReport, Game, GameInput, GamePatch,
  RestoreOutcome, SaveSuggestion, ScanCandidate, Settings, SettingsPatch, UpdateStatus, GamesChanged, StatusChanged, LaunchCommand, LaunchProfileInput, DetectedApp,
  AdoptInput, BackupChange, BackupContents, BackupSummary, ExportFormat, ExportOutcome, FolderStats, NewerSave, PlayHeld, RestorableGame, RestorePick, LibraryCheck, ShortcutPlace
} from './types'

/** Every call into the Rust backend. The UI holds no logic of its own beyond presentation. */
export const api = {
  /** The whole state, with the `seq` of the last change it includes. Changes after it arrive as the two events below. */
  getState: () => invoke<AppState>('get_state'),
  /** Games that changed (whole), ids removed, and the new order when it changed. See lib/appState.ts. */
  onGamesChanged: (handler: (change: GamesChanged) => void) => listen<GamesChanged>('games-changed', (e) => handler(e.payload)),
  /** Everything in the state that is not a game, whenever any of it changed. */
  onStatusChanged: (handler: (change: StatusChanged) => void) => listen<StatusChanged>('status-changed', (e) => handler(e.payload)),
  /** Progress of backups, restores and uploads (at most ~10 events a second per operation). */
  onProgress: (handler: (progress: Progress) => void) => listen<Progress>('progress', (e) => handler(e.payload)),
  dismissNotice: (id: string) => invoke<void>('dismiss_notice', { id }),
  /** A game's shortcut did not start it because a newer save (given) is on another PC; the window asks what to do. */
  onPlayHeld: (handler: (held: PlayHeld) => void) => listen<PlayHeld>('play-held', (e) => handler(e.payload)),
  /**
   * Give up on undoing an interrupted restore that keeps failing (notice kind `restoreRecoveryFailed`): the
   * saves stay as they are now and the restore's leftovers are set aside, not deleted. Resolves with the
   * folders they were moved to. The game can then be played, backed up and restored again.
   */
  abandonInterruptedRestore: (gameId: string) => invoke<string[]>('abandon_interrupted_restore', { gameId }),

  pickExe: () => invoke<string | null>('pick_exe'),
  pickFolder: (title?: string) => invoke<string | null>('pick_folder', { title }),
  defaultNameForExe: (exePath: string) => invoke<string>('default_name_for_exe', { exePath }),

  addGame: (input: GameInput) => invoke<Game>('add_game', { input }),
  updateGame: (id: string, patch: GamePatch) => invoke<Game>('update_game', { id, patch }),
  removeGame: (id: string) => invoke<void>('remove_game', { id }),
  scanFolder: (folder: string) => invoke<ScanCandidate[]>('scan_folder', { folder }),
  suggestSaveFolders: (id: string) => invoke<SaveSuggestion[]>('suggest_save_folders', { id }),

  pickCover: (id: string) => invoke<Game | null>('pick_cover', { id }),
  clearCover: (id: string) => invoke<Game>('clear_cover', { id }),

  /** Search Steam by title (sent to Steam; nothing else is). At most 8 results. */
  searchArtwork: (query: string) => invoke<ArtworkMatch[]>('search_artwork', { query }),
  applyArtwork: (gameId: string, appId: number) => invoke<Game>('apply_artwork', { gameId, appId }),
  clearArtwork: (gameId: string) => invoke<Game>('clear_artwork', { gameId }),
  /** Look up artwork for every game that has none, in the background. Resolves with how many were queued (0 if autoArtwork is off). */
  matchAllArtwork: () => invoke<number>('match_all_artwork'),

  /** Play sessions of a game, newest first (the most recent 500). */
  listSessions: (gameId: string) => invoke<Session[]>('list_sessions', { gameId }),

  /** Achievements of a game: Steam's list merged with the local unlock files. Never rejects for "no data"; see `error`. */
  getAchievements: (gameId: string) => invoke<AchievementList>('get_achievements', { gameId }),
  /** The same, re-reading the local files and re-fetching Steam's list. */
  refreshAchievements: (gameId: string) => invoke<AchievementList>('refresh_achievements', { gameId }),
  /** The pop-up window takes what is waiting for it. */
  takePopups: () => invoke<AchievementPopup[]>('take_popups'),
  /** The pop-up window has nothing left on screen after pop-up `lastShown` (it is closed unless more came). */
  popupsDone: (lastShown: number) => invoke<void>('popups_done', { lastShown }),
  /** Play an achievement chime (nothing when sound is off in Settings). */
  playChime: (chime: Chime) => invoke<void>('play_chime', { chime }),
  /** Show example pop-ups in the corner of the screen. */
  previewPopups: () => invoke<void>('preview_popups'),
  /** Fired for each achievement earned while a game runs (never for ones already earned). */
  onAchievementUnlocked: (handler: (event: AchievementUnlocked) => void) =>
    listen<AchievementUnlocked>('achievement-unlocked', (e) => handler(e.payload)),

  /** Start the game, with one of its launch profiles when `profile` (an id) is given. */
  launchGame: (id: string, profile?: string) => invoke<void>('launch_game', { id, profile: profile ?? null }),
  /** End a running game (and everything it started). Playtime and the exit backup then run as usual. */
  stopGame: (gameId: string) => invoke<void>('stop_game', { gameId }),
  setFavorite: (gameId: string, favorite: boolean) => invoke<Game>('set_favorite', { gameId, favorite }),
  openGameFolder: (id: string) => invoke<void>('open_game_folder', { id }),
  openSaveFolder: (id: string, index: number) => invoke<void>('open_save_folder', { id, index }),

  backupNow: (id: string) => invoke<BackupOutcome>('backup_now', { id }),
  listBackups: (id: string) => invoke<BackupList>('list_backups', { id }),
  restoreBackup: (id: string, backupId: string, confirmed: boolean) =>
    invoke<RestoreOutcome>('restore_backup', { id, backupId, confirmed }),
  deleteBackup: (id: string, backupId: string) => invoke<void>('delete_backup', { id, backupId }),
  retryUploads: () => invoke<FlushReport>('retry_uploads'),

  updateSettings: (patch: SettingsPatch) => invoke<Settings>('update_settings', { patch }),
  setDriveSecret: (secret: string) => invoke<DriveStatus>('set_drive_secret', { secret }),
  connectDrive: () => invoke<DriveStatus>('connect_drive'),
  cancelConnectDrive: () => invoke<void>('cancel_connect_drive'),
  disconnectDrive: () => invoke<DriveStatus>('disconnect_drive'),

  getUpdateStatus: () => invoke<UpdateStatus>('get_update_status'),
  onUpdateChanged: (handler: (status: UpdateStatus) => void) => listen<UpdateStatus>('update-changed', (e) => handler(e.payload)),
  /** Look for a newer version now, and download it if there is one. Never installs. Failures are in `error`, not a rejection. */
  checkForUpdates: () => invoke<UpdateStatus>('check_for_updates'),
  /** Download the update a check found. Only ever started by the user. */
  downloadUpdate: () => invoke<UpdateStatus>('download_update'),
  /**
   * Install the downloaded update; Fireplace closes and the new version starts. Rejects with the reason while a game
   * runs or a backup, restore or upload is in flight, unless `whenIdle`: then it installs by itself once that is done.
   */
  installUpdate: (whenIdle: boolean) => invoke<UpdateStatus>('install_update', { whenIdle }),
  cancelUpdateWhenIdle: () => invoke<UpdateStatus>('cancel_update_when_idle'),

  /** Save folders for a game not in the library yet (add and scan dialogs). Best first, at most 4. */
  suggestSaveFoldersForExe: (name: string, exePath: string) => invoke<SaveSuggestion[]>('suggest_save_folders_for_exe', { name, exePath }),
  /** Steam's name and capsule for an app id found in a game's files. Null when automatic artwork is off or Steam has no such app. */
  steamAppPreview: (appId: number) => invoke<ArtworkMatch | null>('steam_app_preview', { appId }),
  /** The Steam app id named by the files around an executable (steam_appid.txt and the like), or null. Reads local files only. */
  detectSteamApp: (exePath: string) => invoke<DetectedApp | null>('detect_steam_app', { exePath }),
  /** Replace a game's launch profiles and its pre-launch program (null or an empty exePath: none). */
  setLaunchOptions: (id: string, profiles: LaunchProfileInput[], preLaunch: LaunchCommand | null) => invoke<Game>('set_launch_options', { id, profiles, preLaunch }),

  /** Versions, a summary of the setup and the recent log, redacted, for a bug report. */
  getDiagnostics: () => invoke<Diagnostics>('get_diagnostics'),
  /** Writes an error the interface caught to fireplace.log. */
  logClientError: (message: string) => invoke<void>('log_client_error', { message }),
  /** Opens one of the Google Cloud setup pages in the browser (the backend allows only those). */
  openHelpLink: (url: string) => invoke<void>('open_help_link', { url }),
  /** `listBackups`, asking the destination afresh. `listBackups` may show what it listed in the last few minutes. */
  refreshBackups: (id: string) => invoke<BackupList>('refresh_backups', { id }),

  /** Pin (retention never removes it) or unpin a backup, and set its label (at most 40 characters; empty: none). */
  setBackupNote: (id: string, backupId: string, pinned: boolean, label: string) => invoke<BackupSummary>('set_backup_note', { id, backupId, pinned, label }),
  /** The files in one backup. Rejects for older (zip) backups, which cannot be browsed. */
  backupContents: (id: string, backupId: string) => invoke<BackupContents>('backup_contents', { id, backupId }),
  /** Restore only the chosen files and folders, with the same safety backup and all-or-nothing swap as a whole restore. */
  restoreFiles: (id: string, backupId: string, picks: RestorePick[], confirmed: boolean) => invoke<RestoreOutcome>('restore_files', { id, backupId, picks, confirmed }),
  /** Write a backup's files as a new folder or .zip inside `dest`. Never writes anywhere else. */
  exportBackup: (id: string, backupId: string, dest: string, format: ExportFormat) => invoke<ExportOutcome>('export_backup', { id, backupId, dest, format }),
  /** For each incremental backup, what changed since the one before it. */
  backupChanges: (id: string) => invoke<BackupChange[]>('backup_changes', { id }),
  /** Size, file count and newest change of each save folder. */
  saveFolderStats: (id: string) => invoke<FolderStats[]>('save_folder_stats', { id }),
  /** Games with backups at the destination that are not in the library (setting up a new PC). */
  findRestorableGames: () => invoke<RestorableGame[]>('find_restorable_games'),
  /** Add one of those games; it takes over its backups. Nothing is restored by this. */
  adoptGame: (input: AdoptInput) => invoke<Game>('adopt_game', { input }),
  /** Before Play: the newest backup, if it is from another PC and newer than the saves here. Null when not (or not known quickly). */
  checkNewerSave: (id: string) => invoke<NewerSave | null>('check_newer_save', { id }),

  /** Set a folder spotted after play (one of `state.spottedSaves[id]`) as the save folder, then take the first backup. */
  useSpottedSave: (id: string, path: string) => invoke<BackupOutcome>('use_spotted_save', { id, path }),
  /** "Not these": forget the folders spotted for a game. */
  dismissSpotted: (id: string) => invoke<void>('dismiss_spotted', { id }),
  /** A shortcut that plays the game through Fireplace. Resolves with the shortcut's path. */
  createShortcut: (id: string, place: ShortcutPlace) => invoke<string>('create_shortcut', { id, place }),
  /** Look through the watched folders for new games and check every game's executable. */
  checkLibrary: () => invoke<LibraryCheck>('check_library'),
  /** Do not bring a finding up again: the new games in a watched folder, or a game's missing executable. */
  dismissLibraryFinding: (kind: 'new' | 'missing', target: string) => invoke<void>('dismiss_library_finding', { kind, target })
}

/** Rust commands reject with a plain string. */
export function errorText(err: unknown): string {
  if (typeof err === 'string') return err
  if (err instanceof Error) return err.message
  return 'Something went wrong.'
}
