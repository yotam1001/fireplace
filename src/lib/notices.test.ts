import { describe, expect, it } from 'vitest'
import { noticeMessage, noticeTone, shownNotices } from './notices'
import type { Notice, SaveSuggestion } from '../types'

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

describe('spotted saves notice', () => {
  const spotted: Notice = { id: 's', kind: 'savesSpotted', gameId: 'g1', message: 'Spotted saves from your session of Lanternwake: %APPDATA%\Lanternwake' }
  const other: Notice = { id: 'r', kind: 'restoreRecovered', gameId: 'g1', message: 'Undone.' }
  it('is left out on that game’s own page, which offers the folders already', () => {
    expect(shownNotices([spotted, other], 'g1')).toEqual([other])
    expect(shownNotices([spotted, other], 'g2')).toEqual([spotted, other])
    expect(shownNotices([spotted, other], null)).toEqual([spotted, other])
  })
  it('says one short line with the best folder', () => {
    const state = { spottedSaves: { g1: [{ path: 'C:\Users\a\AppData\Roaming\Lanternwake', displayPath: '%APPDATA%\Lanternwake' } as SaveSuggestion] } }
    expect(noticeMessage(spotted, state)).toBe('Spotted saves from your last session: %APPDATA%\Lanternwake')
    expect(noticeMessage(spotted, {})).toBe(spotted.message)
    expect(noticeMessage(other, state)).toBe('Undone.')
  })
})
