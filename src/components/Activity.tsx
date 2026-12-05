import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { api, errorText } from '../api'
import { formatPlaytime, relativeInSentence } from '../format'
import { axisLabel, dailyTotals, formatDuration, playedSessions, summarizeActivity, timeAxis, type DayTotal } from '../lib/sessions'
import { useWidth } from '../lib/virtual'
import type { Game, Session } from '../types'
import { Notice } from './ui'

const sessionCache = new Map<string, { stamp: string; sessions: Session[] }>()

/** A game's sessions that count as play (see `playedSessions`), newest first. Fetched again when the game has been played since. */
function useSessions(game: Game, running: boolean): { sessions: Session[] | null; failed: string | null } {
  const stamp = `${game.lastPlayedAt ?? ''}|${game.playtimeSeconds}|${running}`
  const cached = sessionCache.get(game.id)
  const [state, setState] = useState<{ id: string; sessions: Session[] | null; failed: string | null }>({ id: game.id, sessions: cached?.sessions ?? null, failed: null })
  useEffect(() => {
    let alive = true
    if (sessionCache.get(game.id)?.stamp === stamp) return
    api
      .listSessions(game.id)
      .then((all) => {
        const sessions = playedSessions(all)
        sessionCache.set(game.id, { stamp, sessions })
        if (alive) setState({ id: game.id, sessions, failed: null })
      })
      .catch((e) => alive && setState((s) => ({ id: game.id, sessions: s.id === game.id ? s.sessions : null, failed: errorText(e) })))
    return () => {
      alive = false
    }
  }, [game.id, stamp])
  return state.id === game.id ? { sessions: state.sessions, failed: state.failed } : { sessions: cached?.sessions ?? null, failed: null }
}

/** What to say while there is no session to show, in line with the "Last played" and "Play time" facts above. */
function noSessions(game: Game, running: boolean): { title: string; text: string } {
  if (running) return { title: 'Playing now', text: 'This session is listed here when the game closes.' }
  if (game.playtimeSeconds > 0) return { title: 'No sessions on record', text: `The ${formatPlaytime(game.playtimeSeconds)} already counted were played before Fireplace kept a session history. New sessions appear here.` }
  if (game.lastPlayedAt) return { title: 'No play time yet', text: `It was started ${relativeInSentence(game.lastPlayedAt)} but closed within a second, so no session was counted.` }
  return { title: 'Not played yet', text: 'Press Play and Fireplace times the session. Each one is listed here, with a chart of the days you played.' }
}

const dayName = (d: Date, now: Date) => {
  const days = Math.round((new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() - d.getTime()) / 86_400_000)
  if (days === 0) return 'Today'
  if (days === 1) return 'Yesterday'
  return d.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' })
}
const shortDate = (d: Date) => d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })

// ---- chart -----------------------------------------------------------------------------

/**
 * Play time per day as columns. One series, so no legend: the heading says what is plotted.
 * Each day's column is a hover and keyboard target with a tooltip; the tallest day is the only
 * one labelled directly; the same numbers are in a table for screen readers.
 */
function DayChart({ days, now, compact = false }: { days: DayTotal[]; now: Date; compact?: boolean }) {
  const box = useRef<HTMLDivElement>(null)
  const width = useWidth(box)
  const [active, setActive] = useState<number | null>(null)

  const height = compact ? 64 : 188
  const left = compact ? 0 : 46
  const top = compact ? 4 : 22
  const bottom = compact ? 0 : 24
  const plotW = Math.max(0, width - left - 6)
  const plotH = height - top - bottom
  const max = days.reduce((m, d) => Math.max(m, d.seconds), 0)
  const axis = timeAxis(max)
  const band = days.length > 0 ? plotW / days.length : 0
  // Columns are capped at 24px and never fill their band: the leftover is air, and touching
  // columns keep a 2px gap of surface between them.
  const barW = Math.max(2, Math.min(24, band - 2))
  const y = (seconds: number) => top + plotH - (seconds / axis.top) * plotH
  const peak = max > 0 ? days.findIndex((d) => d.seconds === max) : -1

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (days.length === 0) return
    const at = active ?? days.length - 1
    let next = at
    if (e.key === 'ArrowLeft') next = Math.max(0, at - 1)
    else if (e.key === 'ArrowRight') next = Math.min(days.length - 1, at + 1)
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = days.length - 1
    else if (e.key === 'Escape') {
      setActive(null)
      return
    } else return
    e.preventDefault()
    setActive(next)
  }

  const tip = active !== null ? days[active] : undefined
  const tipX = active !== null ? left + band * active + band / 2 : 0

  return (
    <div
      className={`daychart${compact ? ' is-compact' : ''}`}
      ref={box}
      tabIndex={compact ? undefined : 0}
      role={compact ? undefined : 'group'}
      aria-label={compact ? undefined : `Play time per day for the last ${days.length} days. Use the left and right arrow keys to read each day.`}
      onKeyDown={compact ? undefined : onKeyDown}
      onMouseLeave={() => setActive(null)}
      onBlur={() => setActive(null)}
    >
      {width > 0 && (
        <svg width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true" focusable="false">
          {!compact &&
            axis.ticks.map((t) => (
              <g key={t}>
                <line className="chart-grid" x1={left} x2={width - 6} y1={Math.round(y(t)) + 0.5} y2={Math.round(y(t)) + 0.5} />
                <text className="chart-tick" x={left - 8} y={y(t) + 4} textAnchor="end">
                  {axisLabel(t, axis.unit)}
                </text>
              </g>
            ))}
          {compact && <line className="chart-grid" x1={0} x2={width} y1={height - 0.5} y2={height - 0.5} />}
          {days.map((d, i) => {
            const x = left + band * i + (band - barW) / 2
            const h = d.seconds > 0 ? Math.max(2, (d.seconds / axis.top) * plotH) : 0
            const r = Math.min(4, barW / 2, h)
            const yTop = top + plotH - h
            return (
              <g key={i}>
                {h > 0 && (
                  // Rounded at the data end, square on the baseline.
                  <path className={`chart-bar${active === i ? ' is-active' : ''}`} d={`M${x} ${top + plotH}V${yTop + r}a${r} ${r} 0 0 1 ${r} ${-r}h${barW - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}V${top + plotH}Z`} />
                )}
                {!compact && i === peak && active === null && (
                  // Kept clear of the axis labels on the left and the edge on the right.
                  <text className="chart-value" x={x + barW / 2 > width - 60 ? width - 6 : x + barW / 2 < left + 44 ? x : x + barW / 2} y={yTop - 6} textAnchor={x + barW / 2 > width - 60 ? 'end' : x + barW / 2 < left + 44 ? 'start' : 'middle'}>
                    {formatDuration(d.seconds)}
                  </text>
                )}
                {/* The hit target is the whole band, top to bottom: far bigger than a thin column. */}
                {!compact && <rect x={left + band * i} y={0} width={band} height={height - bottom} fill="transparent" onMouseEnter={() => setActive(i)} />}
                {!compact && (days.length - 1 - i) % 7 === 0 && (
                  <text className="chart-tick" x={left + band * i + band / 2} y={height - 6} textAnchor={i === days.length - 1 ? 'end' : 'middle'} dx={i === days.length - 1 ? band / 2 : 0}>
                    {i === days.length - 1 ? 'Today' : shortDate(d.date)}
                  </text>
                )}
              </g>
            )
          })}
        </svg>
      )}
      {tip && !compact && (
        <div className={`chart-tip${tipX > width - 110 ? ' is-end' : tipX < 110 ? ' is-start' : ''}`} style={{ left: tipX }} role="status">
          <strong>{tip.seconds > 0 ? formatDuration(tip.seconds) : 'Not played'}</strong>
          <span>
            {dayName(tip.date, now)}
            {tip.sessions > 0 ? `, ${tip.sessions} ${tip.sessions === 1 ? 'session' : 'sessions'}` : ''}
          </span>
        </div>
      )}
      {!compact && (
        <table className="sr-only">
          <caption>Play time per day</caption>
          <thead>
            <tr>
              <th scope="col">Day</th>
              <th scope="col">Time played</th>
              <th scope="col">Sessions</th>
            </tr>
          </thead>
          <tbody>
            {days
              .filter((d) => d.seconds > 0)
              .map((d) => (
                <tr key={d.date.getTime()}>
                  <th scope="row">{d.date.toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' })}</th>
                  <td>{formatDuration(d.seconds)}</td>
                  <td>{d.sessions}</td>
                </tr>
              ))}
          </tbody>
        </table>
      )}
    </div>
  )
}

// ---- the Activity tab ------------------------------------------------------------------

const SESSION_PAGE = 12

export function ActivityPanel({ game, running }: { game: Game; running: boolean }) {
  const { sessions, failed } = useSessions(game, running)
  const head = useRef<HTMLDivElement>(null)
  const width = useWidth(head)
  const [shown, setShown] = useState(SESSION_PAGE)
  // Thirty days where there is room; at narrow widths fourteen wider columns read better.
  const span = width > 0 && width < 560 ? 14 : 30
  const now = useMemo(() => new Date(), [sessions]) // eslint-disable-line react-hooks/exhaustive-deps
  const days = useMemo(() => dailyTotals(sessions ?? [], span, now), [sessions, span, now])
  const summary = useMemo(() => summarizeActivity(sessions ?? [], now), [sessions, now])
  useEffect(() => setShown(SESSION_PAGE), [game.id])

  if (!sessions) {
    return (
      <section className="panel" aria-labelledby="act-head" aria-busy={!failed}>
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="act-head">Activity</h2>
          </div>
        </header>
        {failed ? (
          <Notice tone="error" title="The session history could not be read">
            {failed}
          </Notice>
        ) : (
          <span className="skeleton" style={{ height: 160 }} />
        )}
      </section>
    )
  }

  if (sessions.length === 0) {
    const empty = noSessions(game, running)
    return (
      <section className="panel" aria-labelledby="act-head">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="act-head">Activity</h2>
          </div>
        </header>
        <div className="quiet-empty">
          <strong>{empty.title}</strong>
          <p>{empty.text}</p>
        </div>
      </section>
    )
  }

  const delta = summary.weekSeconds - summary.previousWeekSeconds
  const playedInSpan = days.some((d) => d.seconds > 0)

  return (
    <div className="activity" ref={head}>
      <section className="panel" aria-labelledby="act-head">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="act-head">Activity</h2>
          </div>
        </header>
        <dl className="tiles">
          <div>
            <dt>Last 7 days</dt>
            <dd>{summary.weekSeconds > 0 ? formatDuration(summary.weekSeconds) : 'Not played'}</dd>
            <dd className="tile-note">
              {summary.previousWeekSeconds === 0 && summary.weekSeconds === 0
                ? 'Nor the week before'
                : delta === 0
                  ? 'Same as the week before'
                  : `${formatDuration(Math.abs(delta))} ${delta > 0 ? 'more' : 'less'} than the week before`}
            </dd>
          </div>
          <div>
            <dt>Average session</dt>
            <dd>{formatDuration(summary.averageSeconds)}</dd>
            <dd className="tile-note">{summary.recentCount > 0 ? `Over ${summary.recentCount} ${summary.recentCount === 1 ? 'session' : 'sessions'} in 30 days` : 'Over every session on record'}</dd>
          </div>
          <div>
            <dt>Longest session</dt>
            <dd>{formatDuration(summary.longestSeconds)}</dd>
            <dd className="tile-note">{summary.activeDays > 0 ? `Played on ${summary.activeDays} of the last 30 days` : 'Not played in the last 30 days'}</dd>
          </div>
        </dl>
        <div className="chart-block">
          <h3>Play time per day, last {span} days</h3>
          {playedInSpan ? <DayChart days={days} now={now} /> : <p className="muted chart-none">Nothing played in the last {span} days. The older sessions are listed below.</p>}
        </div>
      </section>

      <section className="panel" aria-labelledby="sessions-head">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="sessions-head">
              Sessions <span className="section-count">{sessions.length}</span>
            </h2>
          </div>
        </header>
        <table className="sessions">
          <thead>
            <tr>
              <th scope="col">Day</th>
              <th scope="col">Started</th>
              <th scope="col" className="num">
                Length
              </th>
            </tr>
          </thead>
          <tbody>
            {sessions.slice(0, shown).map((s) => {
              const start = new Date(s.startedAt)
              return (
                <tr key={s.startedAt}>
                  <th scope="row">{dayName(new Date(start.getFullYear(), start.getMonth(), start.getDate()), now)}</th>
                  <td>{start.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}</td>
                  <td className="num">{formatDuration(s.seconds)}</td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {sessions.length > shown && (
          <button className="btn btn-quiet show-all" onClick={() => setShown((n) => n + 40)}>
            Show older sessions <span className="muted">({sessions.length - shown} left)</span>
          </button>
        )}
      </section>
    </div>
  )
}

// ---- the Overview card -----------------------------------------------------------------

export function ActivityCard({ game, running }: { game: Game; running: boolean }) {
  const { sessions } = useSessions(game, running)
  const now = useMemo(() => new Date(), [sessions]) // eslint-disable-line react-hooks/exhaustive-deps
  const days = useMemo(() => dailyTotals(sessions ?? [], 14, now), [sessions, now])
  const summary = useMemo(() => summarizeActivity(sessions ?? [], now), [sessions, now])
  const last = sessions?.[0]
  return (
    <section className="panel card-panel" aria-labelledby="act-card-head">
      <header className="panel-head">
        <div className="panel-titles">
          <h2 id="act-card-head">Activity</h2>
        </div>
      </header>
      {!sessions ? (
        <span className="skeleton" style={{ height: 64 }} />
      ) : sessions.length === 0 ? (
        <p className="muted">{noSessions(game, running).title}.</p>
      ) : (
        <>
          <div className="act-summary">
            <p>
              <span className="muted">Last 7 days</span>
              <strong>{summary.weekSeconds > 0 ? formatDuration(summary.weekSeconds) : 'Not played'}</strong>
            </p>
            <p>
              <span className="muted">Last session</span>
              <strong>{last ? formatDuration(last.seconds) : 'None'}</strong>
            </p>
          </div>
          {/* A sketch of the last two weeks; the Activity tab has the readable chart. */}
          <div aria-hidden="true">
            <DayChart days={days} now={now} compact />
          </div>
          <p className="muted small">Each column is a day; the last 14 are shown.</p>
        </>
      )}
    </section>
  )
}
