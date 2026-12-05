import type { Session } from '../types'

// Pure helpers that turn a list of play sessions into what the Activity panel shows.

export interface DayTotal {
  /** Local midnight at the start of the day. */
  date: Date
  seconds: number
  /** Sessions that started on this day. */
  sessions: number
}

/**
 * The sessions that count as play: a launch that closed within a second (a crash, a launcher that
 * hands off and exits) is not listed, counted or charted anywhere.
 */
export function playedSessions<T extends Session>(sessions: readonly T[]): T[] {
  return sessions.filter((s) => s.seconds >= 1 && !Number.isNaN(Date.parse(s.startedAt)))
}

const startOfDay = (ms: number) => {
  const d = new Date(ms)
  return new Date(d.getFullYear(), d.getMonth(), d.getDate())
}
const nextDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1)

/**
 * Play time per local day for the `days` days ending today, oldest first. A session that runs past
 * midnight is split, so each day gets the time that was actually played on it.
 */
export function dailyTotals(sessions: readonly Session[], days: number, now: Date = new Date()): DayTotal[] {
  const today = startOfDay(now.getTime())
  const first = new Date(today.getFullYear(), today.getMonth(), today.getDate() - (days - 1))
  const out: DayTotal[] = Array.from({ length: days }, (_, i) => ({ date: new Date(first.getFullYear(), first.getMonth(), first.getDate() + i), seconds: 0, sessions: 0 }))
  const index = (d: Date) => Math.round((d.getTime() - first.getTime()) / 86_400_000)
  for (const s of playedSessions(sessions)) {
    const start = Date.parse(s.startedAt)
    const end = start + s.seconds * 1000
    const startDay = startOfDay(start)
    const at = index(startDay)
    if (at >= 0 && at < days) (out[at] as DayTotal).sessions++
    let cursor = start
    let day = startDay
    while (cursor < end) {
      const boundary = Math.min(end, nextDay(day).getTime())
      const i = index(day)
      if (i >= 0 && i < days) (out[i] as DayTotal).seconds += (boundary - cursor) / 1000
      cursor = boundary
      day = nextDay(day)
    }
  }
  return out.map((d) => ({ ...d, seconds: Math.round(d.seconds) }))
}

export interface ActivitySummary {
  /** Today and the six days before it. */
  weekSeconds: number
  /** The seven days before that, for comparison. */
  previousWeekSeconds: number
  /** Mean length of the sessions in the last 30 days, or of all sessions if there were none. */
  averageSeconds: number
  longestSeconds: number
  /** Sessions started in the last 30 days. */
  recentCount: number
  /** Days with any play among the last 30. */
  activeDays: number
}

export function summarizeActivity(sessions: readonly Session[], now: Date = new Date()): ActivitySummary {
  const days = dailyTotals(sessions, 30, now)
  const sum = (list: DayTotal[]) => list.reduce((n, d) => n + d.seconds, 0)
  const cutoff = now.getTime() - 30 * 86_400_000
  const valid = playedSessions(sessions)
  const recent = valid.filter((s) => Date.parse(s.startedAt) >= cutoff)
  const basis = recent.length > 0 ? recent : valid
  return {
    weekSeconds: sum(days.slice(-7)),
    previousWeekSeconds: sum(days.slice(-14, -7)),
    averageSeconds: basis.length > 0 ? Math.round(basis.reduce((n, s) => n + s.seconds, 0) / basis.length) : 0,
    longestSeconds: valid.reduce((n, s) => Math.max(n, s.seconds), 0),
    recentCount: recent.length,
    activeDays: days.filter((d) => d.seconds > 0).length
  }
}

/** "2 h 05 min", "45 min", "Under a minute", "None": a value on its own, so capitalised. */
export function formatDuration(seconds: number): string {
  if (!(seconds > 0)) return 'None'
  const minutes = Math.round(seconds / 60)
  if (minutes < 1) return 'Under a minute'
  if (minutes < 60) return `${minutes} min`
  return `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, '0')} min`
}

/**
 * Clean axis ticks for a chart of play time: whole hours when the tallest day passes an hour,
 * otherwise round numbers of minutes. Returns the ticks in seconds, starting at 0.
 */
export function timeAxis(maxSeconds: number): { top: number; ticks: number[]; unit: 'h' | 'min' } {
  const hours = maxSeconds / 3600
  if (hours > 1) {
    const step = [1, 2, 3, 4, 6, 8, 12].find((s) => hours / s <= 3) ?? 12
    const top = Math.max(step, Math.ceil(hours / step) * step)
    return { top: top * 3600, ticks: Array.from({ length: top / step + 1 }, (_, i) => i * step * 3600), unit: 'h' }
  }
  const minutes = Math.max(1, maxSeconds / 60)
  const step = [5, 10, 15, 20, 30].find((s) => minutes / s <= 3) ?? 30
  const top = Math.max(step, Math.ceil(minutes / step) * step)
  return { top: top * 60, ticks: Array.from({ length: top / step + 1 }, (_, i) => i * step * 60), unit: 'min' }
}

export function axisLabel(seconds: number, unit: 'h' | 'min'): string {
  if (seconds === 0) return '0'
  return unit === 'h' ? `${seconds / 3600} h` : `${seconds / 60} min`
}
