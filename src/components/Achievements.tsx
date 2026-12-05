import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { formatRelative } from '../format'
import { api } from '../api'
import { dismissUnlock, refreshAchievements, setUnlockToasts, useAchievementList, useUnlockQueue } from '../lib/achievementStore'
import {
  ACHIEVEMENT_SORT_LABEL, completion, countsOf, filterAchievements, isMasked, isRare, latestUnlocks, rarityLabel, sortAchievements,
  type AchievementFilter, type AchievementSort
} from '../lib/achievements'
import type { Achievement, AppState, Game } from '../types'
import { achievementIconUrl } from '../lib/media'
import { isPerfect, PerfectMedal } from './Badge'
import { Thumb, useSeen } from './Cover'
import { useGameActions } from './GameActions'
import { Ember, Icon, Menu, Notice, Spinner } from './ui'

/** Rows shown before "Show more": a long list (some games have hundreds) is paged, not dumped. */
const PAGE = 60

// ---- pieces ----------------------------------------------------------------------------

/**
 * Progress drawn as the app's arch (the fireplace opening) filling from the left foot, over the
 * top, to the right foot. `children` sit inside it.
 */
export function ArchMeter({ fraction, size = 76, children, label }: { fraction: number | null; size?: number; children?: ReactNode; label: string }) {
  const value = fraction === null ? 0 : Math.min(1, Math.max(0, fraction))
  const path = 'M9 58V31a23 23 0 0 1 46 0v27'
  return (
    <span className={`arch${value >= 1 ? ' is-complete' : ''}`} style={{ width: size, height: size }} role="img" aria-label={label}>
      <svg viewBox="0 0 64 64" width={size} height={size} aria-hidden="true" focusable="false">
        <path d={path} className="arch-track" pathLength={100} />
        {value > 0 && <path d={path} className="arch-fill" pathLength={100} strokeDasharray={`${Math.max(1.5, value * 100)} 100`} />}
      </svg>
      {children && <span className="arch-inner">{children}</span>}
    </span>
  )
}

/** Icons that would not load this session: the trophy stands in, and they are not asked for again. */
const missingIcons = new Set<string>()

/**
 * An achievement's icon: colour when unlocked, grey when locked. It is only asked for once it
 * comes near the viewport. `appId` (the game's Steam app id) versions the URL, so the web view may
 * keep the image; without it the image is checked each time.
 */
export function AchievementIcon({ gameId, appId, achievement, masked = false, eager = false, className = '' }: { gameId: string; appId?: number | null; achievement: Achievement; masked?: boolean; eager?: boolean; className?: string }) {
  const [ref, seen] = useSeen<HTMLSpanElement>()
  const wanted = (eager || seen) && !masked
  const src = wanted ? achievementIconUrl(gameId, achievement.id, achievement.unlocked, appId) : null
  const [, setFailed] = useState(0)
  const usable = src && !missingIcons.has(src) ? src : null
  const fail = () => {
    if (!src) return
    missingIcons.add(src)
    setFailed((n) => n + 1)
  }
  return (
    <span ref={ref} className={`ach-icon${achievement.unlocked ? ' is-unlocked' : ''}${isRare(achievement.globalPercent) && achievement.unlocked ? ' is-rare' : ''} ${className}`} aria-hidden="true">
      {masked ? <Icon name="lock" size={18} /> : usable ? <img src={usable} alt="" draggable={false} decoding="async" onError={fail} /> : <Icon name="trophy" size={20} />}
    </span>
  )
}

function unlockedWhen(a: Achievement): string {
  if (!a.unlocked) return 'Locked'
  return a.unlockedAt ? `Unlocked ${formatRelative(a.unlockedAt).replace(/^(Just now|Yesterday)$/, (m) => m.toLowerCase())}` : 'Unlocked'
}

function AchievementRow({ gameId, appId, a, revealed }: { gameId: string; appId?: number; a: Achievement; revealed: boolean }) {
  const masked = isMasked(a, revealed)
  const rarity = rarityLabel(a.globalPercent)
  const progress = !a.unlocked && a.progress && a.progress.max > 0 ? a.progress : null
  return (
    <li className={`ach${a.unlocked ? ' is-unlocked' : ' is-locked'}${masked ? ' is-masked' : ''}`}>
      <AchievementIcon gameId={gameId} appId={appId} achievement={a} masked={masked} />
      <div className="ach-text">
        <strong className="ach-name">{masked ? 'Hidden achievement' : a.name}</strong>
        <span className="ach-desc">{masked ? 'Its details are kept back until you earn it.' : a.description || (a.hidden ? 'A hidden achievement; Steam gives no description.' : '')}</span>
        {progress && !masked && (
          <span className="ach-progress">
            <progress value={progress.current} max={progress.max} aria-label={`${a.name}: ${progress.current} of ${progress.max}`} />
            <span>
              {progress.current.toLocaleString()} / {progress.max.toLocaleString()}
            </span>
          </span>
        )}
      </div>
      <div className="ach-meta">
        <span className="ach-when">{unlockedWhen(a)}</span>
        {rarity && !masked && <span className={`ach-rarity${isRare(a.globalPercent) ? ' is-rare' : ''}`}>{rarity}</span>}
      </div>
    </li>
  )
}

const stampOf = (game: Game) => `${game.achievements?.updatedAt ?? ''}|${game.artwork?.appId ?? ''}`

// ---- the Achievements tab --------------------------------------------------------------

export function AchievementsPanel({ game, state, onOpenSettings }: { game: Game; state: AppState; onOpenSettings: () => void }) {
  const actions = useGameActions()
  const enabled = state.settings.achievements !== false
  const { list, loading, failed } = useAchievementList(game.id, enabled, stampOf(game))
  const [filter, setFilter] = useState<AchievementFilter>('all')
  const [sort, setSort] = useState<AchievementSort>('recent')
  const [revealed, setRevealed] = useState(false)
  const [shown, setShown] = useState(PAGE)
  const [refreshing, setRefreshing] = useState(false)
  const running = state.running.includes(game.id)

  const items = list?.items ?? []
  const counts = countsOf(items)
  const visible = useMemo(() => sortAchievements(filterAchievements(items, filter), sort), [items, filter, sort])
  const latest = useMemo(() => latestUnlocks(items, 4), [items])
  const hiddenLocked = items.filter((a) => a.hidden && !a.unlocked).length
  useEffect(() => setShown(PAGE), [filter, sort, game.id])

  const refresh = async () => {
    if (refreshing) return
    setRefreshing(true)
    await refreshAchievements(game.id)
    setRefreshing(false)
  }

  const head = (body: ReactNode, tools?: ReactNode) => (
    <header className="panel-head ach-head">
      {body}
      {tools && <div className="panel-tools">{tools}</div>}
    </header>
  )
  const plainTitle = (
    <div className="panel-titles">
      <h2 id="ach-head">Achievements</h2>
    </div>
  )

  if (!enabled) {
    return (
      <section className="panel ach-panel" aria-labelledby="ach-head">
        {head(plainTitle)}
        <div className="quiet-empty">
          <strong>Achievements are turned off</strong>
          <p>While this is off, Fireplace reads no achievement files and asks Steam for nothing.</p>
          <div className="row row-center">
            <button className="btn" onClick={onOpenSettings}>
              Open Settings
            </button>
          </div>
        </div>
      </section>
    )
  }

  if (!list) {
    return (
      <section className="panel ach-panel" aria-labelledby="ach-head" aria-busy={loading}>
        {head(plainTitle)}
        {failed ? (
          <Notice
            tone="error"
            title="The achievements could not be read"
            action={
              <button className="btn" onClick={refresh} disabled={refreshing}>
                Try again
              </button>
            }
          >
            {failed}
          </Notice>
        ) : (
          <ul className="ach-list" aria-label="Loading achievements">
            {[0, 1, 2, 3, 4, 5].map((i) => (
              <li key={i} className="ach ach-skeleton">
                <span className="skeleton ach-icon" />
                <span className="skeleton" style={{ width: `${70 - i * 7}%` }} />
              </li>
            ))}
          </ul>
        )}
      </section>
    )
  }

  if (list.appId === null) {
    return (
      <section className="panel ach-panel" aria-labelledby="ach-head">
        {head(plainTitle)}
        <div className="quiet-empty">
          <strong>This game is not matched to Steam</strong>
          <p>Achievement names, icons and the list itself come from the game’s Steam page. Match the game in the Artwork dialog and its achievements appear here. {list.error && list.error !== 'no Steam match' ? list.error : ''}</p>
          <div className="row row-center">
            <button className="btn" onClick={() => actions.artwork(game)}>
              Find this game on Steam
            </button>
          </div>
        </div>
      </section>
    )
  }

  if (items.length === 0) {
    return (
      <section className="panel ach-panel" aria-labelledby="ach-head">
        {head(plainTitle)}
        <div className="quiet-empty">
          <strong>No achievements to show</strong>
          <p>
            {list.error ?? 'Steam lists no achievements for this game.'}{' '}
            <button className="link" onClick={refresh} disabled={refreshing}>
              {refreshing ? 'Checking…' : 'Check again'}
            </button>
          </p>
        </div>
      </section>
    )
  }

  const fraction = completion({ total: counts.total, unlocked: counts.unlocked, updatedAt: '' })
  const percent = Math.round((fraction ?? 0) * 100)
  const rest = Math.max(0, visible.length - shown)

  return (
    <section className="panel ach-panel" aria-labelledby="ach-head">
      {head(
        <>
          <ArchMeter fraction={fraction} label={`${counts.unlocked} of ${counts.total} achievements unlocked`}>
            <span className="arch-count">{counts.unlocked}</span>
            <span className="arch-total">of {counts.total}</span>
          </ArchMeter>
          <div className="panel-titles">
            <h2 id="ach-head">Achievements</h2>
            <p className="ach-sub">
              {isPerfect(game.achievements) ? (
                <span className="ach-perfect">
                  <PerfectMedal size={18} /> 100%: every achievement is yours.
                </span>
              ) : counts.unlocked === counts.total ? 'Every one unlocked.' : counts.unlocked === 0 ? 'None unlocked yet.' : `${percent}% complete, ${counts.total - counts.unlocked} to go.`}
              {running && (
                <span className="ach-live">
                  <Ember /> Updating as you play
                </span>
              )}
            </p>
            {/* Re-reading is a rare, small step, so it is a word at the end of the line that says where the list came from. */}
            <p className="ach-source muted small">
              {list.source ? `Read from ${list.source}` : 'No achievement file found on this PC'}
              {game.achievements?.updatedAt ? `, checked ${formatRelative(game.achievements.updatedAt).toLowerCase()}` : ''}.{' '}
              {refreshing || loading ? (
                <span className="ach-checking">
                  <Spinner size={11} /> Checking…
                </span>
              ) : (
                <button className="link" onClick={refresh} aria-label="Read the achievement files again">
                  Check again
                </button>
              )}
            </p>
          </div>
        </>
      )}

      {list.source === null && (
        <Notice tone="info" title="This copy doesn’t record achievements">
          Fireplace found Steam’s list for this game, but no achievement file from this copy on this PC, so everything shows as locked. Some copies never write one; others only do after the first unlock.
        </Notice>
      )}
      {list.error && (
        <Notice tone="info" title="Some details are missing">
          {list.error}
        </Notice>
      )}
      {failed && (
        <Notice tone="error" title="The latest check failed">
          {failed} What is shown is from the check before.
        </Notice>
      )}

      {latest.length > 0 && (
        <div className="ach-latest" aria-label="Latest unlocks">
          <h3>Latest unlocks</h3>
          <ul>
            {latest.map((a) => (
              <li key={a.id} className="ach-latest-item" title={a.description}>
                <AchievementIcon gameId={game.id} appId={game.artwork?.appId} achievement={a} eager />
                <span className="ach-latest-text">
                  <strong>{a.name}</strong>
                  <span>{a.unlockedAt ? formatRelative(a.unlockedAt) : 'Unlocked'}</span>
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}

      <div className="ach-controls">
        {/* The counts are in the heading above, so the filter is three words. */}
        <div className="filters" role="group" aria-label="Show">
          {(['all', 'unlocked', 'locked'] as const).map((f) => (
            <button key={f} className={`filter${filter === f ? ' is-on' : ''}`} aria-pressed={filter === f} onClick={() => setFilter(f)}>
              {f === 'all' ? 'All' : f === 'unlocked' ? 'Unlocked' : 'Locked'}
            </button>
          ))}
        </div>
        <div className="toolbar-end">
          {hiddenLocked > 0 && filter !== 'unlocked' && (
            <button className="btn btn-quiet" onClick={() => setRevealed((r) => !r)} aria-pressed={revealed}>
              {revealed ? 'Hide' : 'Reveal'} {hiddenLocked} hidden
            </button>
          )}
          <Menu
            radio
            className="btn btn-quiet"
            place="below-end"
            ariaLabel={`Sort: ${ACHIEVEMENT_SORT_LABEL[sort]}`}
            label={
              <>
                <span className="sort-icon">
                    <Icon name="sort" />
                  </span>
                  <span className="sort-label">{ACHIEVEMENT_SORT_LABEL[sort]}</span> <Icon name="chevron" size={13} />
              </>
            }
            items={(['recent', 'rarest', 'name'] as const).map((s) => ({ key: s, label: ACHIEVEMENT_SORT_LABEL[s], checked: sort === s, onSelect: () => setSort(s) }))}
          />
        </div>
      </div>

      {visible.length === 0 ? (
        <div className="quiet-empty">
          <strong>{filter === 'unlocked' ? 'Nothing unlocked yet' : 'Nothing left locked'}</strong>
          <p>{filter === 'unlocked' ? 'The first one you earn shows up here, and Fireplace tells you when it happens.' : 'Every achievement in this game is yours.'}</p>
        </div>
      ) : (
        <ul className="ach-list">
          {visible.slice(0, shown).map((a) => (
            <AchievementRow key={a.id} gameId={game.id} appId={game.artwork?.appId} a={a} revealed={revealed} />
          ))}
        </ul>
      )}
      {rest > 0 && (
        <button className="btn btn-quiet show-all" onClick={() => setShown((n) => n + PAGE)}>
          Show {Math.min(PAGE, rest)} more <span className="muted">({rest} left)</span>
        </button>
      )}
    </section>
  )
}

// ---- the Overview card -----------------------------------------------------------------

export function AchievementsCard({ game, state }: { game: Game; state: AppState }) {
  const enabled = state.settings.achievements !== false
  const summary = game.achievements
  // The full list is only fetched here when there is something unlocked to show from it.
  const { list } = useAchievementList(game.id, enabled && Boolean(summary && summary.unlocked > 0), stampOf(game))
  const latest = useMemo(() => latestUnlocks(list?.items ?? [], 3), [list])
  const fraction = completion(summary)
  return (
    <section className="panel card-panel" aria-labelledby="ach-card-head">
      <header className="panel-head">
        <div className="panel-titles">
          <h2 id="ach-card-head">Achievements</h2>
        </div>
      </header>
      {!enabled ? (
        <p className="muted">Turned off in Settings.</p>
      ) : !summary ? (
        <p className="muted">{game.artwork ? 'None found for this game.' : 'Match this game to Steam to see its achievements.'}</p>
      ) : (
        <>
          <div className="ach-summary">
            <ArchMeter fraction={fraction} size={64} label={`${summary.unlocked} of ${summary.total} achievements unlocked`}>
              <span className="arch-count">{summary.unlocked}</span>
              <span className="arch-total">of {summary.total}</span>
            </ArchMeter>
            <p>
              {isPerfect(summary) ? (
                <strong className="ach-perfect">
                  <PerfectMedal size={18} /> 100% badge
                </strong>
              ) : (
                <strong>{summary.unlocked === summary.total ? 'All unlocked' : `${Math.round((fraction ?? 0) * 100)}% complete`}</strong>
              )}
              <span className="muted">{isPerfect(summary) ? `Every achievement earned, ${formatRelative(summary.completedAt).toLowerCase()}.` : summary.unlocked === 0 ? 'None unlocked yet.' : summary.unlocked === summary.total ? `All ${summary.total} are yours.` : `${summary.total - summary.unlocked} still to earn.`}</span>
            </p>
          </div>
          {latest.length > 0 && (
            <ul className="ach-mini">
              {latest.map((a) => (
                <li key={a.id} title={a.description}>
                  <AchievementIcon gameId={game.id} appId={game.artwork?.appId} achievement={a} eager />
                  <span className="ach-latest-text">
                    <strong>{a.name}</strong>
                    <span>{a.unlockedAt ? formatRelative(a.unlockedAt) : 'Unlocked'}</span>
                  </span>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  )
}

// ---- the unlock moment -----------------------------------------------------------------

const SHOW_MS = 6500

/**
 * The announcement when an achievement is earned. One at a time: several earned together wait
 * their turn (with a count of how many are waiting) instead of stacking into a wall.
 */
export function UnlockToasts({ games, onOpen, enabled }: { games: readonly Game[]; onOpen: (gameId: string) => void; enabled: boolean }) {
  const queue = useUnlockQueue()
  const current = queue[0]
  const [paused, setPaused] = useState(false)
  useEffect(() => setUnlockToasts(enabled), [enabled])
  // Each one rings as it appears (the backend stays silent when sound is off in Settings).
  const ringing = current?.key
  useEffect(() => {
    if (ringing === undefined || !current) return
    void api.playChime(isRare(current.achievement.globalPercent) ? 'rare' : 'unlock').catch(() => undefined)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ringing])

  useEffect(() => {
    if (!current || paused) return
    const t = window.setTimeout(() => dismissUnlock(current.key), SHOW_MS)
    return () => window.clearTimeout(t)
  }, [current, paused])

  if (!current) return null
  const game = games.find((g) => g.id === current.gameId)
  const a = current.achievement
  const rarity = rarityLabel(a.globalPercent)
  return createPortal(
    <div className="unlocks" role="status" aria-live="polite">
      <div key={current.key} className={`unlock${isRare(a.globalPercent) ? ' is-rare' : ''}`} onMouseEnter={() => setPaused(true)} onMouseLeave={() => setPaused(false)}>
        <button
          className="unlock-main"
          onClick={() => {
            dismissUnlock(current.key)
            onOpen(current.gameId)
          }}
          title="Open this game’s achievements"
        >
          <AchievementIcon gameId={current.gameId} appId={game?.artwork?.appId} achievement={a} eager className="unlock-icon" />
          <span className="unlock-text">
            <span className="unlock-kicker">
              Achievement unlocked
              {game && (
                <span className="unlock-game">
                  in <Thumb game={game} /> {game.name}
                </span>
              )}
            </span>
            <strong>{a.name}</strong>
            {a.description && <span className="unlock-desc">{a.description}</span>}
            {rarity && <span className="unlock-rarity">{rarity}</span>}
          </span>
        </button>
        <div className="unlock-side">
          <button className="icon-btn icon-btn-small" aria-label="Dismiss" onClick={() => dismissUnlock(current.key)}>
            <Icon name="x" size={13} />
          </button>
          {queue.length > 1 && <span className="unlock-more">+{queue.length - 1}</span>}
        </div>
        {!paused && <span className="unlock-timer" aria-hidden="true" style={{ animationDuration: `${SHOW_MS}ms` }} />}
      </div>
    </div>,
    document.body
  )
}
