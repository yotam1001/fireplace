import { useCallback, useSyncExternalStore } from 'react'
import type { FilterKey, SortKey } from './library'

/** Presentation choices that belong to this PC's window, not to the library. */
export interface Prefs {
  layout: 'grid' | 'list'
  coverSize: number
  sort: SortKey
  /** Reverses the natural direction of `sort` (set from the list view's column headers). */
  sortReverse: boolean
  filter: FilterKey
  welcomed: boolean
  railCollapsed: boolean
  /** The update notice was dismissed for this version; Settings still offers it. */
  updateDismissed: string | null
}

export const COVER_MIN = 124
export const COVER_MAX = 280

const DEFAULTS: Prefs = { layout: 'grid', coverSize: 168, sort: 'recent', sortReverse: false, filter: 'all', welcomed: false, railCollapsed: false, updateDismissed: null }
const KEY = 'fireplace.prefs.v1'

function read(): Prefs {
  try {
    const raw = window.localStorage.getItem(KEY)
    if (!raw) return DEFAULTS
    const parsed = JSON.parse(raw) as Partial<Prefs>
    const merged = { ...DEFAULTS, ...parsed }
    merged.coverSize = Math.min(COVER_MAX, Math.max(COVER_MIN, Number(merged.coverSize) || DEFAULTS.coverSize))
    if (!['grid', 'list'].includes(merged.layout)) merged.layout = DEFAULTS.layout
    if (!['recent', 'name', 'playtime', 'added', 'achievements'].includes(merged.sort)) merged.sort = DEFAULTS.sort
    // 'running' was a filter before 0.2; a saved choice of it falls back to all games.
    if (!['all', 'favorites', 'unplayed', 'attention', 'perfect'].includes(merged.filter)) merged.filter = DEFAULTS.filter
    merged.sortReverse = Boolean(merged.sortReverse)
    if (typeof merged.updateDismissed !== 'string') merged.updateDismissed = null
    return merged
  } catch {
    return DEFAULTS
  }
}

let current: Prefs | null = null
const listeners = new Set<() => void>()

export function getPrefs(): Prefs {
  if (!current) current = read()
  return current
}

export function setPrefs(patch: Partial<Prefs>): void {
  current = { ...getPrefs(), ...patch }
  try {
    window.localStorage.setItem(KEY, JSON.stringify(current))
  } catch {
    // Storage can be unavailable; the choice still holds for this session.
  }
  listeners.forEach((l) => l())
}

export function usePrefs(): [Prefs, (patch: Partial<Prefs>) => void] {
  const subscribe = useCallback((l: () => void) => {
    listeners.add(l)
    return () => void listeners.delete(l)
  }, [])
  return [useSyncExternalStore(subscribe, getPrefs), setPrefs]
}
