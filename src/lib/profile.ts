import { useCallback, useSyncExternalStore } from 'react'
import type { Game } from '../types'

// The player's profile: a name and the cosmetics chosen for it. There is no account; the name is all
// that identifies it. It belongs to this PC, like the window's prefs. Everything else on the profile
// (level, badges, stats) is worked out from the library each time, so it can never drift from it.

// ---- cosmetics -----------------------------------------------------------------------------

export type FrameId = 'none' | 'hearth' | 'ash' | 'gilded' | 'aurora' | 'collector' | 'marathon'
export type ThemeId = 'hearth' | 'midnight' | 'moss' | 'dusk' | 'steel' | 'gold'
/** The avatar: the name's initial on the theme's colours, a game's cover, or the player's own picture (`photo`). */
export type Avatar = { kind: 'monogram' } | { kind: 'game'; gameId: string } | { kind: 'photo' }

/** The longest picture kept (a data URL; a 256px square is far smaller). */
export const PHOTO_MAX_CHARS = 400_000
const isPhoto = (v: unknown): v is string => typeof v === 'string' && v.length <= PHOTO_MAX_CHARS && /^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/=]+$/.test(v)
/**
 * Behind the profile's header: a scene made from the art of the games played most (the default),
 * the theme's plain wash, or one game's banner.
 */
export type Background = { kind: 'games' } | { kind: 'wash' } | { kind: 'game'; gameId: string }

export interface Profile {
  name: string
  avatar: Avatar
  /** The player's own picture, a square image as a data URL, kept even while another avatar is chosen. */
  photo: string | null
  frame: FrameId
  background: Background
  theme: ThemeId
  /** The badge shown beside the name, or null. */
  featuredBadge: BadgeId | null
  /** The game in the showcase, or null for the most played. */
  favoriteGame: string | null
}

export const NAME_MAX = 32

/** What unlocks a cosmetic: nothing (free), or a badge. */
type Unlock = { badge: BadgeId } | null

export const FRAMES: { id: FrameId; label: string; unlock: Unlock }[] = [
  { id: 'none', label: 'None', unlock: null },
  { id: 'hearth', label: 'Hearth', unlock: null },
  { id: 'ash', label: 'Ash', unlock: null },
  { id: 'aurora', label: 'Aurora', unlock: { badge: 'achiever-1' } },
  { id: 'collector', label: 'Collector', unlock: { badge: 'collector-2' } },
  { id: 'marathon', label: 'Marathon', unlock: { badge: 'hours-2' } },
  { id: 'gilded', label: 'Gilded', unlock: { badge: 'perfect-1' } }
]

export const THEMES: { id: ThemeId; label: string; accent: string; deep: string; unlock: Unlock }[] = [
  { id: 'hearth', label: 'Hearth', accent: '#f26a2e', deep: '#3a1a0c', unlock: null },
  { id: 'midnight', label: 'Midnight', accent: '#7aa7ff', deep: '#121a33', unlock: null },
  { id: 'moss', label: 'Moss', accent: '#8fce8a', deep: '#14281a', unlock: null },
  { id: 'dusk', label: 'Dusk', accent: '#c59bff', deep: '#24163a', unlock: null },
  { id: 'steel', label: 'Steel', accent: '#b9c3cc', deep: '#1c2126', unlock: { badge: 'hours-1' } },
  { id: 'gold', label: 'Gold', accent: '#f5c542', deep: '#33270a', unlock: { badge: 'perfect-1' } }
]

const DEFAULTS: Profile = { name: '', avatar: { kind: 'monogram' }, photo: null, frame: 'hearth', background: { kind: 'games' }, theme: 'hearth', featuredBadge: null, favoriteGame: null }
const KEY = 'fireplace.profile.v1'

/** A stored profile, with anything missing or unknown put back to its default. */
export function cleanProfile(raw: unknown): Profile {
  if (!raw || typeof raw !== 'object') return DEFAULTS
  const p = raw as Record<string, unknown>
  const id = (v: unknown) => (typeof v === 'string' && v.length > 0 && v.length < 200 ? v : null)
  const pick = <T extends string>(v: unknown, from: readonly { id: T }[], fallback: T): T => (from.some((x) => x.id === v) ? (v as T) : fallback)
  const avatar = p.avatar as Record<string, unknown> | undefined
  const background = p.background as Record<string, unknown> | undefined
  const avatarGame = avatar?.kind === 'game' ? id(avatar.gameId) : null
  const backgroundGame = background?.kind === 'game' ? id(background.gameId) : null
  return {
    name: typeof p.name === 'string' ? cleanName(p.name) : '',
    avatar: avatarGame ? { kind: 'game', gameId: avatarGame } : avatar?.kind === 'photo' && isPhoto(p.photo) ? { kind: 'photo' } : { kind: 'monogram' },
    photo: isPhoto(p.photo) ? p.photo : null,
    frame: pick(p.frame, FRAMES, DEFAULTS.frame),
    background: backgroundGame ? { kind: 'game', gameId: backgroundGame } : background?.kind === 'wash' ? { kind: 'wash' } : { kind: 'games' },
    theme: pick(p.theme, THEMES, DEFAULTS.theme),
    featuredBadge: BADGES.some((b) => b.id === p.featuredBadge) ? (p.featuredBadge as BadgeId) : null,
    favoriteGame: id(p.favoriteGame)
  }
}

/** A name as it is kept: one line, no control characters, trimmed, at most NAME_MAX characters. */
export function cleanName(name: string): string {
  return Array.from(name.replace(/[\p{Cc}\p{Cf}]/gu, '').replace(/\s+/g, ' ').trim())
    .slice(0, NAME_MAX)
    .join('')
}

function read(): Profile {
  try {
    const raw = window.localStorage.getItem(KEY)
    return raw ? cleanProfile(JSON.parse(raw)) : DEFAULTS
  } catch {
    return DEFAULTS
  }
}

let current: Profile | null = null
const listeners = new Set<() => void>()
const subscribe = (l: () => void) => {
  listeners.add(l)
  return () => void listeners.delete(l)
}

export function getProfile(): Profile {
  if (!current) current = read()
  return current
}

export function setProfile(patch: Partial<Profile>): void {
  current = cleanProfile({ ...getProfile(), ...patch })
  try {
    window.localStorage.setItem(KEY, JSON.stringify(current))
  } catch {
    // Storage can be unavailable; the profile still holds for this session.
  }
  listeners.forEach((l) => l())
}

export function useProfile(): [Profile, (patch: Partial<Profile>) => void] {
  const profile = useSyncExternalStore(subscribe, getProfile)
  return [profile, useCallback((patch: Partial<Profile>) => setProfile(patch), [])]
}

// ---- the games behind the profile -----------------------------------------------------------

/** Played: any time on record, or a last-played date. */
export const isPlayed = (g: Game): boolean => g.playtimeSeconds > 0 || Boolean(g.lastPlayedAt)

/** Has a picture of its own (Steam's or the user's), not generated art. */
export const hasArt = (g: Game): boolean => Boolean(g.coverFile || g.artwork?.cover || g.artwork?.hero)

/** The games played, most time first (then most recent). */
export function playedGames(games: readonly Game[]): Game[] {
  return games.filter(isPlayed).sort((a, b) => b.playtimeSeconds - a.playtimeSeconds || (b.lastPlayedAt ?? '').localeCompare(a.lastPlayedAt ?? ''))
}

/** The games played, most recent first. */
export function recentlyPlayed(games: readonly Game[], count: number): Game[] {
  return games
    .filter(isPlayed)
    .sort((a, b) => (b.lastPlayedAt ?? '').localeCompare(a.lastPlayedAt ?? '') || b.playtimeSeconds - a.playtimeSeconds)
    .slice(0, count)
}

/** The played games whose art makes the profile's header: most played first, at most `count`. */
export function sceneGames(games: readonly Game[], count: number): Game[] {
  return playedGames(games).filter(hasArt).slice(0, count)
}

// ---- stats ----------------------------------------------------------------------------------

export interface Stats {
  games: number
  /** Games with any time played. */
  played: number
  seconds: number
  achievements: number
  achievementsTotal: number
  perfect: number
  /** The most time in one game. */
  longestSeconds: number
  /** Games whose saves are backed up (the last backup went through). */
  backedUp: number
}

export function profileStats(games: readonly Game[]): Stats {
  const s: Stats = { games: games.length, played: 0, seconds: 0, achievements: 0, achievementsTotal: 0, perfect: 0, longestSeconds: 0, backedUp: 0 }
  for (const g of games) {
    if (isPlayed(g)) s.played++
    s.seconds += Math.max(0, g.playtimeSeconds)
    s.longestSeconds = Math.max(s.longestSeconds, g.playtimeSeconds)
    if (g.achievements) {
      s.achievements += g.achievements.unlocked
      s.achievementsTotal += g.achievements.total
      if (g.achievements.completedAt) s.perfect++
    }
    if (g.lastBackup?.state === 'ok') s.backedUp++
  }
  return s
}

// ---- level -----------------------------------------------------------------------------------

/** Experience: from achievements, hours played, games finished to 100% and games played. */
export function experience(s: Stats): number {
  return s.achievements * 10 + Math.floor(s.seconds / 3600) * 5 + s.perfect * 150 + s.played * 25 + badgesEarned(s).length * 50
}

/** Experience one level takes: 100 for levels 1-10, 200 for 11-20, and so on. */
const costOf = (level: number) => 100 * (Math.floor(level / 10) + 1)

export function levelOf(xp: number): { level: number; into: number; need: number } {
  let level = 0
  let left = Math.max(0, Math.floor(xp))
  while (left >= costOf(level)) {
    left -= costOf(level)
    level++
  }
  return { level, into: left, need: costOf(level) }
}

// ---- badges ----------------------------------------------------------------------------------

export type BadgeId = 'first-light' | 'collector-1' | 'collector-2' | 'collector-3' | 'hours-1' | 'hours-2' | 'hours-3' | 'achiever-1' | 'achiever-2' | 'achiever-3' | 'perfect-1' | 'perfect-2' | 'devoted' | 'archivist'

export interface Badge {
  id: BadgeId
  name: string
  /** How it is earned, in a few words. */
  how: string
  /** Its look: the family decides the shape and colours, the tier the trim. */
  family: 'flame' | 'shelf' | 'clock' | 'trophy' | 'crown' | 'heart' | 'vault'
  tier: 1 | 2 | 3
  /** How far along: [now, needed]. */
  progress: (s: Stats) => [number, number]
}

const HOUR = 3600
export const BADGES: Badge[] = [
  { id: 'first-light', name: 'First Light', how: 'Play a game', family: 'flame', tier: 1, progress: (s) => [s.played, 1] },
  { id: 'collector-1', name: 'Shelf Starter', how: 'Have 10 games in the library', family: 'shelf', tier: 1, progress: (s) => [s.games, 10] },
  { id: 'collector-2', name: 'Collector', how: 'Have 25 games in the library', family: 'shelf', tier: 2, progress: (s) => [s.games, 25] },
  { id: 'collector-3', name: 'Curator', how: 'Have 50 games in the library', family: 'shelf', tier: 3, progress: (s) => [s.games, 50] },
  { id: 'hours-1', name: 'Settling In', how: 'Play for 10 hours in all', family: 'clock', tier: 1, progress: (s) => [Math.floor(s.seconds / HOUR), 10] },
  { id: 'hours-2', name: 'Marathon', how: 'Play for 100 hours in all', family: 'clock', tier: 2, progress: (s) => [Math.floor(s.seconds / HOUR), 100] },
  { id: 'hours-3', name: 'Lifer', how: 'Play for 500 hours in all', family: 'clock', tier: 3, progress: (s) => [Math.floor(s.seconds / HOUR), 500] },
  { id: 'achiever-1', name: 'Achiever', how: 'Earn 10 achievements', family: 'trophy', tier: 1, progress: (s) => [s.achievements, 10] },
  { id: 'achiever-2', name: 'Hunter', how: 'Earn 100 achievements', family: 'trophy', tier: 2, progress: (s) => [s.achievements, 100] },
  { id: 'achiever-3', name: 'Legend', how: 'Earn 500 achievements', family: 'trophy', tier: 3, progress: (s) => [s.achievements, 500] },
  { id: 'perfect-1', name: 'Perfectionist', how: 'Earn every achievement in a game', family: 'crown', tier: 2, progress: (s) => [s.perfect, 1] },
  { id: 'perfect-2', name: 'Completionist', how: 'Earn every achievement in 5 games', family: 'crown', tier: 3, progress: (s) => [s.perfect, 5] },
  { id: 'devoted', name: 'Devoted', how: 'Play one game for 50 hours', family: 'heart', tier: 2, progress: (s) => [Math.floor(s.longestSeconds / HOUR), 50] },
  { id: 'archivist', name: 'Archivist', how: 'Back up the saves of 10 games', family: 'vault', tier: 1, progress: (s) => [s.backedUp, 10] }
]

export function badgesEarned(s: Stats): Badge[] {
  return BADGES.filter((b) => {
    const [now, need] = b.progress(s)
    return now >= need
  })
}

/** True when the cosmetic's badge (if it needs one) has been earned. */
export function isUnlocked(unlock: Unlock, earned: readonly Badge[]): boolean {
  return unlock === null || earned.some((b) => b.id === unlock.badge)
}

export function badgeById(id: BadgeId | null): Badge | undefined {
  return id ? BADGES.find((b) => b.id === id) : undefined
}

/**
 * Turns a picture the player chose into their avatar: the centre square, scaled to 256px, as a
 * data URL (WebP where the web view can write it, else JPEG). Rejects what is not an image.
 */
export async function pictureToPhoto(file: Blob, size = 256): Promise<string> {
  if (!file.type.startsWith('image/')) throw new Error('That file is not a picture.')
  if (file.size > 25 * 1024 * 1024) throw new Error('That picture is too large (over 25 MB).')
  let bitmap: ImageBitmap
  try {
    bitmap = await createImageBitmap(file)
  } catch {
    throw new Error('That picture could not be read.')
  }
  const side = Math.min(bitmap.width, bitmap.height)
  const canvas = document.createElement('canvas')
  canvas.width = size
  canvas.height = size
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('That picture could not be read.')
  ctx.imageSmoothingQuality = 'high'
  ctx.drawImage(bitmap, (bitmap.width - side) / 2, (bitmap.height - side) / 2, side, side, 0, 0, size, size)
  bitmap.close()
  const webp = canvas.toDataURL('image/webp', 0.86)
  const url = webp.startsWith('data:image/webp') ? webp : canvas.toDataURL('image/jpeg', 0.88)
  if (!isPhoto(url)) throw new Error('That picture could not be used.')
  return url
}
