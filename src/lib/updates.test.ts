import { describe, expect, it, vi } from 'vitest'
import type { UpdateStatus } from '../types'

// The store subscribes to the backend on first use; these tests only exercise the pure rules.
vi.mock('../api', () => ({ api: {} }))
const { downloadFraction, showUpdateNotice, updateSummary } = await import('./updates')

const base: UpdateStatus = {
  currentVersion: '0.1.1',
  checking: false,
  lastChecked: null,
  error: null,
  available: null,
  download: 'none',
  downloaded: 0,
  total: 0,
  installWhenIdle: false,
  blockedBy: null,
  testEndpoint: false
}
const ready: UpdateStatus = { ...base, available: { version: '0.1.2', notes: 'Notes', date: null }, download: 'ready' }

describe('update notice', () => {
  it('shows only for a downloaded, verified update that was not dismissed', () => {
    expect(showUpdateNotice(null, null)).toBe(false)
    expect(showUpdateNotice(base, null)).toBe(false)
    expect(showUpdateNotice({ ...ready, download: 'downloading' }, null)).toBe(false)
    expect(showUpdateNotice(ready, null)).toBe(true)
    expect(showUpdateNotice(ready, '0.1.2')).toBe(false)
    // Dismissing one version does not hide the next.
    expect(showUpdateNotice(ready, '0.1.1')).toBe(true)
  })
})

describe('update summary', () => {
  it('describes each state in a few words', () => {
    expect(updateSummary(base).text).toBe('Not checked yet')
    expect(updateSummary({ ...base, lastChecked: '2026-12-04T10:00:00Z' })).toEqual({ tone: 'ok', text: 'Up to date' })
    // Found but not downloaded: waits for the player.
    expect(updateSummary({ ...base, available: { version: '0.3.0', notes: '', date: null } })).toEqual({ tone: 'info', text: '0.3.0 available' })
    expect(updateSummary({ ...base, lastChecked: '2026-12-04T10:00:00Z', error: 'offline' }).text).toBe('Could not check')
    expect(updateSummary({ ...base, checking: true }).tone).toBe('info')
    expect(updateSummary({ ...ready, download: 'downloading' }).text).toBe('Downloading 0.1.2')
    expect(updateSummary(ready).text).toBe('0.1.2 ready to install')
  })

  it('reports download progress only when the size is known', () => {
    expect(downloadFraction({ ...base, downloaded: 50, total: 0 })).toBeNull()
    expect(downloadFraction({ ...base, downloaded: 25, total: 100 })).toBe(0.25)
    expect(downloadFraction({ ...base, downloaded: 120, total: 100 })).toBe(1)
  })
})
