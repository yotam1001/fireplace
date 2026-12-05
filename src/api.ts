import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type {
  Diagnostics,
  AchievementList, AchievementUnlocked, AppState, ArtKind, ArtworkMatch, BackupList, Progress, Session, BackupOutcome, CoverArt, DriveStatus, FlushReport, Game, GameInput, GamePatch,
  RestoreOutcome, SaveSuggestion, ScanCandidate, Settings, SettingsPatch, UpdateStatus
} from './types'

/** Every call into the Rust backend. The UI holds no logic of its own beyond presentation. */
export const api = {
  getState: () => invoke<AppState>('get_state'),
  onStateChanged: (handler: (state: AppState) => void) => listen<AppState>('state-changed', (e) => handler(e.payload)),
  /** Progress of backups, restores and uploads (at most ~10 events a second per operation). */
  onProgress: (handler: (progress: Progress) => void) => listen<Progress>('progress', (e) => handler(e.payload)),
  dismissNotice: (id: string) => invoke<void>('dismiss_notice', { id }),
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

  getCover: (id: string) => invoke<CoverArt | null>('get_cover', { id }),
  pickCover: (id: string) => invoke<Game | null>('pick_cover', { id }),
  clearCover: (id: string) => invoke<Game>('clear_cover', { id }),

  /** Search Steam by title (sent to Steam; nothing else is). At most 8 results. */
  searchArtwork: (query: string) => invoke<ArtworkMatch[]>('search_artwork', { query }),
  applyArtwork: (gameId: string, appId: number) => invoke<Game>('apply_artwork', { gameId, appId }),
  clearArtwork: (gameId: string) => invoke<Game>('clear_artwork', { gameId }),
  /** Data URL of a stored Steam image, or null if the game has none of that kind. */
  getArt: (gameId: string, kind: ArtKind) => invoke<string | null>('get_art', { gameId, kind }),
  /** Look up artwork for every game that has none, in the background. Resolves with how many were queued (0 if autoArtwork is off). */
  matchAllArtwork: () => invoke<number>('match_all_artwork'),

  /** Play sessions of a game, newest first (the most recent 500). */
  listSessions: (gameId: string) => invoke<Session[]>('list_sessions', { gameId }),

  /** Achievements of a game: Steam's list merged with the local unlock files. Never rejects for "no data"; see `error`. */
  getAchievements: (gameId: string) => invoke<AchievementList>('get_achievements', { gameId }),
  /** The same, re-reading the local files and re-fetching Steam's list. */
  refreshAchievements: (gameId: string) => invoke<AchievementList>('refresh_achievements', { gameId }),
  /** Data URL of an achievement's icon (colour when `unlocked`, grey otherwise), or null if there is none. */
  getAchievementIcon: (gameId: string, achievementId: string, unlocked: boolean) =>
    invoke<string | null>('get_achievement_icon', { gameId, achievementId, unlocked }),
  /** Fired for each achievement earned while a game runs (never for ones already earned). */
  onAchievementUnlocked: (handler: (event: AchievementUnlocked) => void) =>
    listen<AchievementUnlocked>('achievement-unlocked', (e) => handler(e.payload)),

  launchGame: (id: string) => invoke<void>('launch_game', { id }),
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
  /**
   * Install the downloaded update; Fireplace closes and the new version starts. Rejects with the reason while a game
   * runs or a backup, restore or upload is in flight, unless `whenIdle`: then it installs by itself once that is done.
   */
  installUpdate: (whenIdle: boolean) => invoke<UpdateStatus>('install_update', { whenIdle }),
  cancelUpdateWhenIdle: () => invoke<UpdateStatus>('cancel_update_when_idle'),

  /** Versions, a summary of the setup and the recent log, redacted, for a bug report. */
  getDiagnostics: () => invoke<Diagnostics>('get_diagnostics'),
  /** Writes an error the interface caught to fireplace.log. */
  logClientError: (message: string) => invoke<void>('log_client_error', { message }),
  /** Opens one of the Google Cloud setup pages in the browser (the backend allows only those). */
  openHelpLink: (url: string) => invoke<void>('open_help_link', { url })
}

/** Rust commands reject with a plain string. */
export function errorText(err: unknown): string {
  if (typeof err === 'string') return err
  if (err instanceof Error) return err.message
  return 'Something went wrong.'
}
