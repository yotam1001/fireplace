import type { AppState, Notice } from '../types'

/** How a notice is drawn: something that went wrong or needs a look is amber; one that could not be put right is red. */
export function noticeTone(kind: Notice['kind']): 'info' | 'warn' | 'error' {
  switch (kind) {
    case 'restoreRecoveryFailed':
      return 'error'
    case 'preUpdateBackupFailed':
    case 'restoreLeftovers':
    case 'sessionBackupFailed':
    case 'queuedBackupIncomplete':
    case 'queuedBackupHeld':
    case 'cleanupBlocked':
    case 'shortcutFailed':
      return 'warn'
    default:
      return 'info'
  }
}

/** The notices for the page being viewed: a game's spotted saves are already offered on that game's own page. */
export function shownNotices(notices: readonly Notice[], viewingGame: string | null): Notice[] {
  return notices.filter((n) => !(n.kind === 'savesSpotted' && n.gameId !== null && n.gameId === viewingGame))
}

/** What a notice says under the game's name. Spotted saves: one short line with the best folder, the name being shown already. */
export function noticeMessage(n: Notice, state: Pick<AppState, 'spottedSaves'>): string {
  if (n.kind !== 'savesSpotted' || !n.gameId) return n.message
  const best = state.spottedSaves?.[n.gameId]?.[0]
  return best ? `Spotted saves from your last session: ${best.displayPath}` : n.message
}
