import { useSyncExternalStore } from 'react'
import { api } from '../api'
import type { UpdateStatus } from '../types'

// The update status lives in one place for the whole window: the notice and the Settings section
// read the same copy, kept current by the `update-changed` event.

let current: UpdateStatus | null = null
let started = false
const listeners = new Set<() => void>()

function accept(status: UpdateStatus): void {
  current = status
  listeners.forEach((l) => l())
}

function start(): void {
  if (started) return
  started = true
  // Updates are a convenience: if any of this is unavailable the interface simply shows nothing about them.
  api.onUpdateChanged(accept).catch(() => undefined)
  api.getUpdateStatus().then(accept).catch(() => undefined)
}

function subscribe(listener: () => void): () => void {
  start()
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

/** The current update status, or null until the first answer arrives. */
export function useUpdateStatus(): UpdateStatus | null {
  return useSyncExternalStore(subscribe, () => current)
}

/** Commands answer with the new status; take it at once rather than waiting for the event. */
export function acceptStatus(status: UpdateStatus): void {
  accept(status)
}

// ---- presentation rules (pure, tested) --------------------------------------------------------

/** The app-wide notice shows only for a downloaded, verified update the user has not dismissed. */
export function showUpdateNotice(status: UpdateStatus | null, dismissedVersion: string | null): boolean {
  return Boolean(status && status.download === 'ready' && status.available && status.available.version !== dismissedVersion)
}

/** Download progress 0..1, or null when the size is not known. */
export function downloadFraction(status: UpdateStatus): number | null {
  return status.total > 0 ? Math.min(1, status.downloaded / status.total) : null
}

/** One line for the Settings section's heading. */
export function updateSummary(status: UpdateStatus): { tone: 'ok' | 'info' | 'warn' | 'quiet'; text: string } {
  if (status.checking && status.download !== 'downloading') return { tone: 'info', text: 'Checking…' }
  if (status.download === 'downloading' && status.available) return { tone: 'info', text: `Downloading ${status.available.version}` }
  if (status.download === 'ready' && status.available) return { tone: 'quiet', text: `${status.available.version} ready to install` }
  if (status.available) return { tone: 'info', text: `${status.available.version} available` }
  if (status.error) return { tone: 'quiet', text: 'Could not check' }
  if (status.lastChecked) return { tone: 'ok', text: 'Up to date' }
  return { tone: 'quiet', text: 'Not checked yet' }
}
