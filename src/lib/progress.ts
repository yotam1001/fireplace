import { useSyncExternalStore } from 'react'
import { formatBytes } from '../format'
import type { Progress } from '../types'

// The latest `progress` event per game. App subscribes to the backend once and feeds this store;
// anything that shows work in flight reads from it.

const latest = new Map<string, Progress>()
const listeners = new Set<() => void>()
let version = 0

export function recordProgress(p: Progress): void {
  latest.set(p.gameId, p)
  version++
  listeners.forEach((l) => l())
}

/** Forget progress for games that are no longer being worked on (busy, or uploading in the background). */
export function retainProgress(activeIds: readonly string[]): void {
  let changed = false
  for (const id of latest.keys()) {
    if (!activeIds.includes(id)) {
      latest.delete(id)
      changed = true
    }
  }
  if (changed) {
    version++
    listeners.forEach((l) => l())
  }
}

const subscribe = (l: () => void) => {
  listeners.add(l)
  return () => void listeners.delete(l)
}

export function useProgress(gameId: string | null): Progress | null {
  useSyncExternalStore(subscribe, () => version)
  return gameId ? (latest.get(gameId) ?? null) : null
}

const STAGE: Record<Progress['stage'], string> = {
  zipping: 'Zipping the save folders',
  uploading: 'Uploading',
  downloading: 'Downloading the backup',
  verifying: 'Checking the files'
}

/** "Uploading to Google Drive · 3.2 MB of 14 MB" */
export function progressText(p: Progress, destinationName: string): string {
  const stage = p.stage === 'uploading' ? `Uploading to ${destinationName}` : STAGE[p.stage]
  return p.total > 0 ? `${stage} · ${formatBytes(p.done)} of ${formatBytes(p.total)}` : `${stage}…`
}

export function progressFraction(p: Progress): number | null {
  return p.total > 0 ? Math.min(1, Math.max(0, p.done / p.total)) : null
}
