import type { Achievement, AchievementSummary } from '../types'

// Pure helpers for achievements: ordering, filtering and the words used to describe them.

export type AchievementFilter = 'all' | 'unlocked' | 'locked'
export type AchievementSort = 'recent' | 'rarest' | 'name'

export const ACHIEVEMENT_SORT_LABEL: Record<AchievementSort, string> = {
  recent: 'Latest unlocks first',
  rarest: 'Rarest first',
  name: 'Name'
}

/** 0–1, or null when there is nothing to complete. */
export function completion(summary: AchievementSummary | null | undefined): number | null {
  if (!summary || summary.total <= 0) return null
  return Math.min(1, Math.max(0, summary.unlocked / summary.total))
}

export function countsOf(items: readonly Achievement[]): { total: number; unlocked: number } {
  return { total: items.length, unlocked: items.filter((a) => a.unlocked).length }
}

const byName = (a: Achievement, b: Achievement) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true })
const time = (a: Achievement) => (a.unlockedAt ? Date.parse(a.unlockedAt) || 0 : 0)
const progressOf = (a: Achievement) => (a.progress && a.progress.max > 0 ? Math.min(1, a.progress.current / a.progress.max) : 0)

export function sortAchievements(items: readonly Achievement[], sort: AchievementSort): Achievement[] {
  const out = [...items]
  switch (sort) {
    case 'name':
      return out.sort(byName)
    case 'rarest':
      // Rarest first; achievements Steam gave no figure for go last.
      return out.sort((a, b) => {
        if (a.globalPercent === null || b.globalPercent === null) return (a.globalPercent === null ? 1 : 0) - (b.globalPercent === null ? 1 : 0) || byName(a, b)
        return a.globalPercent - b.globalPercent || byName(a, b)
      })
    case 'recent':
      // Unlocked ones newest first. Then the locked ones, closest to done first: furthest along,
      // then the ones most players get. Hidden locked ones sink to the end.
      return out.sort((a, b) => {
        if (a.unlocked !== b.unlocked) return a.unlocked ? -1 : 1
        if (a.unlocked) return time(b) - time(a) || byName(a, b)
        if (a.hidden !== b.hidden) return a.hidden ? 1 : -1
        return progressOf(b) - progressOf(a) || (b.globalPercent ?? -1) - (a.globalPercent ?? -1) || byName(a, b)
      })
  }
}

export function filterAchievements(items: readonly Achievement[], filter: AchievementFilter): Achievement[] {
  if (filter === 'unlocked') return items.filter((a) => a.unlocked)
  if (filter === 'locked') return items.filter((a) => !a.unlocked)
  return [...items]
}

/** The most recently earned, newest first. Ones without a recorded time come after those with one. */
export function latestUnlocks(items: readonly Achievement[], count: number): Achievement[] {
  return items
    .filter((a) => a.unlocked)
    .sort((a, b) => time(b) - time(a) || byName(a, b))
    .slice(0, count)
}

/** Under one player in ten: worth a little emphasis. */
export function isRare(percent: number | null): boolean {
  return percent !== null && percent < 10
}

/** "3.4% of players", "41% of players", "Under 0.1% of players". */
export function rarityLabel(percent: number | null): string | null {
  if (percent === null || !Number.isFinite(percent)) return null
  if (percent < 0.1) return 'Under 0.1% of players'
  return `${percent < 10 ? percent.toFixed(1) : Math.round(percent)}% of players`
}

/** A locked, hidden achievement keeps its secret until the user asks. */
export function isMasked(a: Achievement, revealed: boolean): boolean {
  return a.hidden && !a.unlocked && !revealed
}
