import type { Achievement, AchievementSummary } from '../types'

// Pure helpers for achievements: Steam's ordering, the headline and the words used to describe them.

const byName = (a: Achievement, b: Achievement) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true })
const time = (a: Achievement) => (a.unlockedAt ? Date.parse(a.unlockedAt) || 0 : 0)
/** Most players first; achievements Steam gave no figure for go last. */
const byCommon = (a: Achievement, b: Achievement) => (b.globalPercent ?? -1) - (a.globalPercent ?? -1) || byName(a, b)

export interface AchievementGroups {
  /** Newest first; ones without a recorded time come after those with one. */
  unlocked: Achievement[]
  /** Locked and not hidden, the ones most players have first. */
  locked: Achievement[]
  /** Locked and hidden: collapsed into one row until revealed. Same order as `locked`. */
  hidden: Achievement[]
}

/** The Achievements tab's order, as on Steam. */
export function groupAchievements(items: readonly Achievement[]): AchievementGroups {
  const unlocked = items.filter((a) => a.unlocked).sort((a, b) => time(b) - time(a) || byName(a, b))
  const locked = items.filter((a) => !a.unlocked).sort(byCommon)
  return { unlocked, locked: locked.filter((a) => !a.hidden), hidden: locked.filter((a) => a.hidden) }
}

export interface Headline {
  unlocked: number
  total: number
  /** Whole percent, rounded down: 100 only when every one is earned. */
  percent: number
  /** The 100% badge is kept but the unlock files are not on this PC now (a reinstall, another PC). */
  earnedBefore: boolean
}

/**
 * "You've unlocked X/Y (Z%)". `summary` is the game's cached summary: when its badge is kept but
 * the files are gone, the line says Y/Y instead of contradicting the badge.
 */
export function headline(counts: { unlocked: number; total: number }, summary: AchievementSummary | null | undefined): Headline {
  const earnedBefore = Boolean(summary?.completedAt) && summary?.total === counts.total && counts.unlocked < counts.total
  const unlocked = earnedBefore ? counts.total : counts.unlocked
  const percent = counts.total > 0 ? Math.floor((unlocked / counts.total) * 100) : 0
  return { unlocked, total: counts.total, percent, earnedBefore }
}

export function headlineText(h: Headline): string {
  return `You’ve unlocked ${h.unlocked}/${h.total} (${h.percent}%)`
}

export const EARNED_BEFORE = 'Earned before; the achievement files aren’t on this PC now.'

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

/** "Unlocked 3 Dec 2026 @ 9:41 pm", in local time. */
export function unlockedLine(a: Achievement): string {
  if (!a.unlockedAt) return 'Unlocked'
  const at = new Date(a.unlockedAt)
  if (Number.isNaN(at.getTime())) return 'Unlocked'
  const date = at.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' })
  const clock = at.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  return `Unlocked ${date} @ ${clock}`
}
