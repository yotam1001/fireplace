import { useCallback, useSyncExternalStore } from 'react'
import type { FilterKey, SortKey } from './library'

export const THEMES = ['hearth', 'midnight', 'forest', 'oled', 'paper'] as const
export const ACCENTS = ['ember', 'brass', 'garnet', 'moss', 'lake', 'heather'] as const
export const DENSITIES = ['comfortable', 'compact'] as const
export const CORNER_STYLES = ['rounded', 'sharp'] as const
export type Theme = (typeof THEMES)[number]
export type Accent = (typeof ACCENTS)[number]
export type Density = (typeof DENSITIES)[number]
export type CornerStyle = (typeof CORNER_STYLES)[number]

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
  /** How the whole app looks (Settings > Appearance); applied as attributes on <html>, see appearance.ts. */
  theme: Theme
  accent: Accent
  density: Density
  corners: CornerStyle
}

const COVER_MIN = 124
const COVER_MAX = 280

export const DEFAULTS: Prefs = {
  layout: 'grid',
  coverSize: 168,
  sort: 'recent',
  sortReverse: false,
  filter: 'all',
  welcomed: false,
  railCollapsed: false,
  updateDismissed: null,
  theme: 'hearth',
  accent: 'ember',
  density: 'comfortable',
  corners: 'rounded'
}
const KEY = 'fireplace.prefs.v1'

function oneOf<T extends string>(list: readonly T[], value: unknown, fallback: T): T {
  return list.includes(value as T) ? (value as T) : fallback
}

function read(): Prefs {
  try {
    return parsePrefs(window.localStorage.getItem(KEY))
  } catch {
    return DEFAULTS
  }
}

/** The saved prefs, with anything missing, unknown or malformed replaced by its default. */
export function parsePrefs(raw: string | null): Prefs {
  try {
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
    merged.theme = oneOf(THEMES, merged.theme, DEFAULTS.theme)
    merged.accent = oneOf(ACCENTS, merged.accent, DEFAULTS.accent)
    merged.density = oneOf(DENSITIES, merged.density, DEFAULTS.density)
    merged.corners = oneOf(CORNER_STYLES, merged.corners, DEFAULTS.corners)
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

/** Calls `listener` after every change; returns the unsubscribe. */
export function onPrefsChange(listener: () => void): () => void {
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

export function usePrefs(): [Prefs, (patch: Partial<Prefs>) => void] {
  const subscribe = useCallback((l: () => void) => {
    listeners.add(l)
    return () => void listeners.delete(l)
  }, [])
  return [useSyncExternalStore(subscribe, getPrefs), setPrefs]
}
