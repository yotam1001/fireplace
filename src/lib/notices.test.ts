import { describe, expect, it } from 'vitest'
import { noticeTone } from './notices'

describe('noticeTone', () => {
  it('draws failures and things that need a look in amber, not as information', () => {
    for (const kind of ['preUpdateBackupFailed', 'restoreLeftovers', 'sessionBackupFailed', 'queuedBackupIncomplete', 'queuedBackupHeld', 'cleanupBlocked', 'shortcutFailed'] as const) {
      expect(noticeTone(kind)).toBe('warn')
    }
    expect(noticeTone('restoreRecoveryFailed')).toBe('error')
    expect(noticeTone('restoreRecovered')).toBe('info')
    expect(noticeTone('preUpdateBackup')).toBe('info')
    expect(noticeTone('savesSpotted')).toBe('info')
  })
})
