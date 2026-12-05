import type { Notice } from '../types'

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
