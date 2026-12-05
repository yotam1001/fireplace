import { useEffect, useSyncExternalStore } from 'react'
import { api, errorText } from '../api'
import type { Achievement, AchievementList, AchievementUnlocked } from '../types'

// What is known about each game's achievements. It lives outside React so the
// `achievement-unlocked` event can update an open game page from one place.

interface Entry {
  list: AchievementList | null
  loading: boolean
  /** A failure of the request itself (not the informational `list.error`). */
  failed: string | null
  /** The summary stamp this list was fetched for; a newer stamp means fetch again. */
  stamp: string
}

const entries = new Map<string, Entry>()
const listeners = new Set<() => void>()
let version = 0
const changed = () => {
  version++
  listeners.forEach((l) => l())
}
const subscribe = (l: () => void) => {
  listeners.add(l)
  return () => void listeners.delete(l)
}

async function fetchList(gameId: string, stamp: string, refresh: boolean): Promise<void> {
  const before = entries.get(gameId)
  entries.set(gameId, { list: before?.list ?? null, loading: true, failed: null, stamp })
  changed()
  try {
    const list = await (refresh ? api.refreshAchievements(gameId) : api.getAchievements(gameId))
    if (entries.get(gameId)?.stamp === stamp) entries.set(gameId, { list, loading: false, failed: null, stamp })
  } catch (e) {
    if (entries.get(gameId)?.stamp === stamp) entries.set(gameId, { list: before?.list ?? null, loading: false, failed: errorText(e), stamp })
  }
  changed()
}

/** Ask the backend to re-read the unlock files and Steam's list. */
export function refreshAchievements(gameId: string): Promise<void> {
  return fetchList(gameId, entries.get(gameId)?.stamp ?? '', true)
}

/**
 * A game's achievements. `stamp` is anything that changes when the list may have changed (the
 * summary's `updatedAt`, the Steam match); a new stamp fetches again while the old list stays up.
 */
export function useAchievementList(gameId: string, enabled: boolean, stamp: string): { list: AchievementList | null; loading: boolean; failed: string | null } {
  useSyncExternalStore(subscribe, () => version)
  useEffect(() => {
    if (!enabled) return
    const entry = entries.get(gameId)
    if (!entry || (entry.stamp !== stamp && !entry.loading)) void fetchList(gameId, stamp, false)
  }, [gameId, enabled, stamp])
  const entry = enabled ? entries.get(gameId) : undefined
  return { list: entry?.list ?? null, loading: entry ? entry.loading : enabled, failed: entry?.failed ?? null }
}

/** Unlocks seen live, by game and achievement, with when; an open tab marks them as they arrive. */
const fresh = new Map<string, number>()
const freshKey = (gameId: string, id: string) => `${gameId}
${id}`
/** How long an unlock counts as just arrived (its row's highlight is a little shorter). */
export const FRESH_MS = 1500

/** True for a moment after `recordUnlock` first saw this achievement unlock. */
export function isFreshUnlock(gameId: string, id: string, now = Date.now()): boolean {
  const at = fresh.get(freshKey(gameId, id))
  if (at === undefined) return false
  if (now - at < FRESH_MS) return true
  fresh.delete(freshKey(gameId, id))
  return false
}

/**
 * Called for every `achievement-unlocked` event: an open Achievements tab or Overview shows the
 * unlock straight away, without waiting for the next fetch. (The pop-up over the game announces
 * it; the window itself shows no toast.)
 */
export function recordUnlock(event: AchievementUnlocked, now = Date.now()): void {
  // Marked even when the list already has it: the game's state change can bring a fresh list
  // (with the unlock in it) a moment before this event arrives.
  fresh.set(freshKey(event.gameId, event.achievement.id), now)
  const entry = entries.get(event.gameId)
  if (!entry?.list) return
  const unlocked: Achievement = { ...event.achievement, unlocked: true, unlockedAt: event.achievement.unlockedAt ?? new Date().toISOString() }
  const known = entry.list.items.some((a) => a.id === unlocked.id)
  const items = known ? entry.list.items.map((a) => (a.id === unlocked.id ? { ...a, ...unlocked } : a)) : [...entry.list.items, unlocked]
  entries.set(event.gameId, { ...entry, list: { ...entry.list, items } })
  changed()
}
