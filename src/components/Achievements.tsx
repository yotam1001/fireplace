import { useId, useMemo, useState, type ReactNode } from 'react'
import { formatRelative } from '../format'
import { isFreshUnlock, refreshAchievements, useAchievementList } from '../lib/achievementStore'
import { EARNED_BEFORE, groupAchievements, headline, headlineText, isRare, rarityLabel, unlockedLine, type Headline } from '../lib/achievements'
import type { Achievement, AppState, Game } from '../types'
import { achievementIconUrl } from '../lib/media'
import { isPerfect, PerfectMedal } from './Badge'
import { useSeen } from './Cover'
import { useGameActions } from './GameActions'
import { Ember, Icon, Notice, Panel, Spinner } from './ui'

// The game's achievements laid out as on Steam: one line saying how far along you are, the
// unlocked ones newest first, then the locked ones (most common first), hidden ones kept back.

/** Icons that would not load this session: the trophy stands in, and they are not asked for again. */
const missingIcons = new Set<string>()

/**
 * An achievement's icon: colour when unlocked, grey when locked. It is only asked for once it
 * comes near the viewport. `appId` (the game's Steam app id) versions the URL, so the web view may
 * keep the image; without it the image is checked each time.
 */
export function AchievementIcon({ gameId, appId, achievement, masked = false, className = '' }: { gameId: string; appId?: number | null; achievement: Achievement; masked?: boolean; className?: string }) {
  const [ref, seen] = useSeen<HTMLSpanElement>()
  const src = seen && !masked ? achievementIconUrl(gameId, achievement.id, achievement.unlocked, appId) : null
  const [, setFailed] = useState(0)
  const usable = src && !missingIcons.has(src) ? src : null
  const fail = () => {
    if (!src) return
    missingIcons.add(src)
    setFailed((n) => n + 1)
  }
  return (
    <span ref={ref} className={`ach-icon${achievement.unlocked ? ' is-unlocked' : ''} ${className}`} aria-hidden="true">
      {masked ? <Icon name="lock" size={18} /> : usable ? <img src={usable} alt="" draggable={false} decoding="async" onError={fail} /> : <Icon name="trophy" size={20} />}
    </span>
  )
}

/** "You've unlocked X/Y (Z%)" and its bar. */
function Overall({ h, perfect }: { h: Headline; perfect: boolean }) {
  return (
    <div className="ach-overall">
      <p className="ach-overall-line">
        {perfect && <PerfectMedal size={18} label="100% badge" />}
        <strong>{headlineText(h)}</strong>
      </p>
      <progress className="ach-bar" value={h.unlocked} max={Math.max(1, h.total)} aria-label={headlineText(h)} />
      {h.earnedBefore && <p className="muted small">{EARNED_BEFORE}</p>}
    </div>
  )
}

/** `earnedBefore`: counted as earned by the 100% badge though its unlock file is not on this PC now: shown as earned. */
function AchievementRow({ gameId, appId, a, earnedBefore = false }: { gameId: string; appId?: number; a: Achievement; earnedBefore?: boolean }) {
  const rarity = rarityLabel(a.globalPercent)
  const earned = a.unlocked || earnedBefore
  const progress = !earned && a.progress && a.progress.max > 0 ? a.progress : null
  // Unlocked while this tab is open: the row arrives at the top with a brief warm wash, its icon
  // turning from grey to colour. Kept once seen, so the class (and its one-off animation) stays put.
  const [fresh, setFresh] = useState(false)
  if (!fresh && a.unlocked && isFreshUnlock(gameId, a.id)) setFresh(true)
  return (
    <li className={`ach${earned ? ' is-unlocked' : ' is-locked'}${fresh ? ' is-fresh' : ''}`}>
      <AchievementIcon gameId={gameId} appId={appId} achievement={earned === a.unlocked ? a : { ...a, unlocked: true }} />
      <div className="ach-text">
        <strong className="ach-name">{a.name}</strong>
        <span className="ach-desc">{a.description || (a.hidden ? 'A hidden achievement; Steam gives no description.' : '')}</span>
        {progress && (
          <span className="ach-progress">
            <progress className="ach-bar" value={progress.current} max={progress.max} aria-label={`${a.name}: ${progress.current} of ${progress.max}`} />
            <span>
              {progress.current.toLocaleString()} / {progress.max.toLocaleString()}
            </span>
          </span>
        )}
      </div>
      <div className="ach-meta">
        {a.unlocked && <span className="ach-when">{unlockedLine(a)}</span>}
        {rarity && (
          <span className="ach-rarity">
            {isRare(a.globalPercent) && <span className="ach-rare">Rare</span>}
            {rarity}
          </span>
        )}
      </div>
    </li>
  )
}

const stampOf = (game: Game) => `${game.achievements?.updatedAt ?? ''}|${game.artwork?.appId ?? ''}`

// ---- the Achievements tab --------------------------------------------------------------

export function AchievementsPanel({ game, state }: { game: Game; state: AppState }) {
  const actions = useGameActions()
  const { list, loading, failed } = useAchievementList(game.id, true, stampOf(game))
  const [revealed, setRevealed] = useState(false)
  const restId = useId()
  const [refreshing, setRefreshing] = useState(false)
  const running = state.running.includes(game.id)

  const items = list?.items ?? []
  const groups = useMemo(() => groupAchievements(items), [items])

  const refresh = async () => {
    if (refreshing) return
    setRefreshing(true)
    await refreshAchievements(game.id)
    setRefreshing(false)
  }

  const shell = (body: ReactNode, sub?: ReactNode) => (
    <Panel id="ach-head" title="Achievements" className="ach-panel" sub={sub} busy={loading}>
      {body}
    </Panel>
  )

  if (!list) {
    return shell(
      failed ? (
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
        <ul className="ach-list" aria-label="Loading achievements" aria-busy="true">
          {[0, 1, 2, 3, 4, 5].map((i) => (
            <li key={i} className="ach ach-skeleton">
              <span className="skeleton ach-icon" />
              <span className="skeleton" style={{ width: `${70 - i * 7}%` }} />
            </li>
          ))}
        </ul>
      )
    )
  }

  if (list.appId === null) {
    return shell(
      <div className="quiet-empty">
        <strong>This game is not matched to Steam</strong>
        <p>Achievement names, icons and the list itself come from the game’s Steam page. Match the game in the Artwork dialog and its achievements appear here. {list.error && list.error !== 'no Steam match' ? list.error : ''}</p>
        <div className="row row-center">
          <button className="btn" onClick={() => actions.artwork(game)}>
            Find this game on Steam
          </button>
        </div>
      </div>
    )
  }

  if (items.length === 0) {
    return shell(
      <div className="quiet-empty">
        <strong>No achievements to show</strong>
        <p>
          {list.error ?? 'Steam lists no achievements for this game.'}{' '}
          <button className="link" onClick={refresh} disabled={refreshing}>
            {refreshing ? 'Checking…' : 'Check again'}
          </button>
        </p>
      </div>
    )
  }

  const h = headline({ unlocked: groups.unlocked.length, total: items.length }, game.achievements)
  const lockedCount = groups.locked.length + groups.hidden.length
  const row = (a: Achievement) => <AchievementRow key={a.id} gameId={game.id} appId={game.artwork?.appId} a={a} earnedBefore={h.earnedBefore} />
  // Earned before (the 100% badge stands, the files are gone): its own group, never "locked" under a 100% headline.
  const restLabel = h.earnedBefore ? 'Earned before' : 'Locked achievements'
  const hiddenCount = `${groups.hidden.length} hidden ${groups.hidden.length === 1 ? 'achievement' : 'achievements'}`

  return shell(
    <>
      {list.source === null && !h.earnedBefore && (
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

      <Overall h={h} perfect={isPerfect(game.achievements)} />

      {groups.unlocked.length > 0 && <ul className="ach-list" aria-label="Unlocked achievements">{groups.unlocked.map(row)}</ul>}

      {lockedCount > 0 && (
        <>
          <h3 className="ach-group">{restLabel}</h3>
          <ul className="ach-list" id={restId} aria-label={restLabel}>
            {groups.locked.map(row)}
            {groups.hidden.length > 0 && (
              <li className="ach ach-hidden">
                <span className={`ach-icon${h.earnedBefore ? ' is-unlocked' : ''}`} aria-hidden="true">
                  <Icon name={h.earnedBefore ? 'trophy' : 'lock'} size={18} />
                </span>
                <div className="ach-text">
                  <strong className="ach-name">{h.earnedBefore ? hiddenCount : `${hiddenCount} remaining`}</strong>
                  <span className="ach-desc">{h.earnedBefore ? 'Steam keeps their details hidden.' : 'Details for each are revealed once unlocked.'}</span>
                </div>
                <button className="btn btn-quiet" onClick={() => setRevealed((r) => !r)} aria-expanded={revealed} aria-controls={restId}>
                  {revealed ? 'Hide them' : 'Reveal'}
                </button>
              </li>
            )}
            {revealed && groups.hidden.map(row)}
          </ul>
        </>
      )}
    </>,
    <p className="ach-source muted small">
      {running && (
        <span className="ach-live">
          <Ember /> Updating as you play.
        </span>
      )}{' '}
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
  )
}

// ---- the Overview block ----------------------------------------------------------------

/** Icons in each of the Overview's two rows. */
const ROW_ICONS = 8

export function AchievementsBlock({ game, onView }: { game: Game; onView: () => void }) {
  const summary = game.achievements
  const { list } = useAchievementList(game.id, Boolean(summary && summary.total > 0), stampOf(game))
  const groups = useMemo(() => groupAchievements(list?.items ?? []), [list])
  // A game Steam lists no achievements for has no card (its tab still says so).
  if (summary?.total === 0 || (!summary && game.artwork)) return null
  if (!summary) {
    return (
      <Panel id="ach-card-head" title="Achievements" className="card-panel ach-block">
        <p className="muted">Match this game to Steam to see its achievements.</p>
      </Panel>
    )
  }
  const h = headline(list && list.items.length > 0 ? { unlocked: groups.unlocked.length, total: list.items.length } : summary, summary)
  const locked = [...groups.locked, ...groups.hidden]
  const more = locked.length - ROW_ICONS
  const appId = game.artwork?.appId
  return (
    <Panel id="ach-card-head" title="Achievements" className="card-panel ach-block">
      <Overall h={h} perfect={isPerfect(summary)} />
      {groups.unlocked.length > 0 && (
        <ul className="ach-icons" aria-label="Latest unlocks">
          {groups.unlocked.slice(0, ROW_ICONS).map((a) => (
            <li key={a.id} title={`${a.name}\n${unlockedLine(a)}`}>
              <AchievementIcon gameId={game.id} appId={appId} achievement={a} />
              <span className="sr-only">{`${a.name}, ${unlockedLine(a)}`}</span>
            </li>
          ))}
        </ul>
      )}
      {locked.length > 0 && !h.earnedBefore && (
        <ul className="ach-icons" aria-label="Locked achievements">
          {locked.slice(0, more > 0 ? ROW_ICONS - 1 : ROW_ICONS).map((a) => (
            <li key={a.id} title={a.hidden ? 'Hidden achievement' : a.name}>
              <AchievementIcon gameId={game.id} appId={appId} achievement={a} masked={a.hidden} />
              <span className="sr-only">{a.hidden ? 'Hidden achievement' : a.name}</span>
            </li>
          ))}
          {more > 0 && (
            <li className="ach-icons-more">
              <span aria-hidden="true">+{more + 1}</span>
              <span className="sr-only">{`${more + 1} more locked`}</span>
            </li>
          )}
        </ul>
      )}
      <div className="row">
        <button className="btn" onClick={onView}>
          View my achievements
        </button>
      </div>
    </Panel>
  )
}
