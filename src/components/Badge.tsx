import { formatRelative } from '../format'
import type { AchievementSummary, Game } from '../types'
import { Icon } from './ui'

/** Every achievement earned, against Steam's full list (the backend only then sets `completedAt`). */
export function isPerfect(summary: AchievementSummary | null | undefined): summary is AchievementSummary & { completedAt: string } {
  return Boolean(summary?.completedAt)
}

export function perfectLine(summary: AchievementSummary & { completedAt: string }): string {
  return `Every achievement earned (${summary.total}), ${formatRelative(summary.completedAt).toLowerCase()}`
}

/** The gold 100% medal. Decorative: say what it means in the text around it, or pass `label`. */
export function PerfectMedal({ size = 24, label }: { size?: number; label?: string }) {
  return (
    <span className="medal" style={{ width: size, height: size }} role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : true} title={label}>
      <Icon name="trophy" size={Math.round(size * 0.58)} />
    </span>
  )
}

/** The badge on a game's page: the medal, "100%", and when it was earned. */
export function PerfectBadge({ game }: { game: Game }) {
  const summary = game.achievements
  if (!isPerfect(summary)) return null
  return (
    <span className="perfect-badge" title={perfectLine(summary)}>
      <PerfectMedal size={22} />
      <span className="perfect-badge-text">
        <strong>100%</strong>
        <span>All {summary.total} achievements · {formatRelative(summary.completedAt)}</span>
      </span>
    </span>
  )
}
