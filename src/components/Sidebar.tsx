import { memo, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import type { View } from '../App'
import { formatPlaytime, formatSession, relativeInSentence } from '../format'
import { cleanName, destinationUsable, matchesQuery, rowAlert, saveHealth, type SaveHealth } from '../lib/library'
import { railLook, useRailMotion } from '../lib/motion'
import { useNow, useVirtualRows } from '../lib/virtual'
import type { AppState, Game } from '../types'
import { useProfile } from '../lib/profile'
import { Thumb } from './Cover'
import { ProfileAvatar } from './ProfilePage'
import { useGameActions } from './GameActions'
import { requestSettingsSection } from './SettingsPage'
import { UpdateButton } from './Updates'
import { Ember, Icon, Menu, usePickerOpen, type IconName } from './ui'

interface Props {
  games: Game[]
  state: AppState
  view: View
  query: string
  collapsed: boolean
  attentionCount: number
  onNavigate: (view: View) => void
  onAddExe: () => void
  onScan: () => void
}

export type Item = { kind: 'head'; label: string; count?: number } | { kind: 'game'; key: string; game: Game; running: boolean }

/**
 * The game list as one flat run of same-height rows (group headings included), so it can be windowed.
 * "All games" is the whole library, favourites first and the rest by name; a running game is marked
 * where it is (ember and time), not listed a second time. `games` comes in sorted by name.
 */
export function sidebarItems(games: readonly Game[], query: string, running: readonly string[]): Item[] {
  const shown = games.filter((g) => matchesQuery(g, query))
  const ordered = [...shown.filter((g) => g.favorite), ...shown.filter((g) => !g.favorite)]
  const out: Item[] = []
  const group = (id: string, label: string, members: Game[], count?: number) => {
    if (members.length === 0) return
    out.push({ kind: 'head', label, count })
    for (const game of members) out.push({ kind: 'game', key: `${id}-${game.id}`, game, running: running.includes(game.id) })
  }
  if (query.trim()) group('m', 'Matches', ordered, shown.length)
  else group('a', 'All games', ordered, shown.length)
  return out
}

/** What the row says on hover: the full name (the row shows it cleaned), time played and when. */
function rowTitle(game: Game, running: boolean, session: string | null, health: SaveHealth): string {
  const parts = [game.name]
  if (running) parts.push(session ? `Running, ${session}` : 'Running')
  else parts.push(game.lastPlayedAt ? `Played ${relativeInSentence(game.lastPlayedAt)}` : 'Not played yet')
  if (game.playtimeSeconds >= 60) parts.push(`${formatPlaytime(game.playtimeSeconds)} played`)
  if (health.tone === 'warn' || health.tone === 'error') parts.push(`Saves: ${health.label.toLowerCase()}`)
  return parts.join(' · ')
}

const GameRow = memo(function GameRow({ game, index, tabbable, running, active, session, health, alert }: { game: Game; index: number; tabbable: boolean; running: boolean; active: boolean; session: string | null; health: SaveHealth; alert: 'warn' | 'error' | null }) {
  const actions = useGameActions()
  return (
    <button
      className={`game-row${active ? ' is-active' : ''}${running ? ' is-running' : ''}`}
      data-index={index}
      tabIndex={tabbable ? 0 : -1}
      aria-current={active ? 'page' : undefined}
      onClick={() => actions.open(game.id)}
      onContextMenu={(e) => actions.menu(e, game)}
      title={rowTitle(game, running, session, health)}
    >
      <Thumb game={game} />
      <span className="game-row-name">{cleanName(game.name)}</span>
      {game.favorite && (
        <span className="game-row-star">
          <Icon name="star" size={12} fill />
          <span className="sr-only">Favourite</span>
        </span>
      )}
      {running ? (
        <>
          {session && session !== 'just started' && <span className="game-row-time">{session}</span>}
          <Ember />
          <span className="sr-only">Running</span>
        </>
      ) : alert ? (
        <span className={`game-row-dot game-row-dot-${alert}`}>
          <span className="sr-only">Saves: {health.label}</span>
        </span>
      ) : null}
    </button>
  )
},
// The health object is rebuilt on every state event; only what the row shows of it matters.
(a, b) => a.game === b.game && a.index === b.index && a.tabbable === b.tabbable && a.running === b.running && a.active === b.active && a.session === b.session && a.health.tone === b.health.tone && a.health.label === b.health.label && a.alert === b.alert)

export function Sidebar({ games, state, view, query, collapsed: wanted, attentionCount, onNavigate, onAddExe, onScan }: Props) {
  // Folding to the rail and back is animated in steps; `collapsed` is the layout drawn right now.
  const motion = useRailMotion(wanted)
  const look = railLook(motion.phase, motion.shown)
  const collapsed = look.layout === 'rail'
  const picking = usePickerOpen()
  const scroller = useRef<HTMLElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const now = useNow(30_000, state.running.length > 0)

  const items = useMemo(() => sidebarItems(games, query, state.running), [games, query, state.running])

  const rowHeight = collapsed ? 40 : 36
  const range = useVirtualRows({ scroller, list, count: items.length, rowHeight, overscan: 8 })

  // The game list is one Tab stop; Up and Down move along it (skipping the group headings).
  const [lastFocus, setLastFocus] = useState(-1)
  const [wantFocus, setWantFocus] = useState<number | null>(null)
  const firstGame = items.findIndex((it, i) => i >= range.start && it.kind === 'game')
  const activeIndex = items.findIndex((it) => it.kind === 'game' && view.kind === 'game' && it.game.id === view.id)
  const preferred = lastFocus >= 0 ? lastFocus : activeIndex
  const stop = items[preferred]?.kind === 'game' && preferred >= range.start && preferred < range.end ? preferred : firstGame
  useLayoutEffect(() => {
    if (wantFocus === null) return
    const el = list.current?.querySelector<HTMLElement>(`[data-index="${wantFocus}"]`)
    if (el) {
      el.focus({ preventScroll: true })
      setWantFocus(null)
    }
  }, [wantFocus, range.start, range.end])
  const onListKey = (e: KeyboardEvent<HTMLElement>) => {
    const at = Number((e.target as HTMLElement).closest<HTMLElement>('.game-row')?.dataset.index ?? NaN)
    if (Number.isNaN(at) || e.altKey || e.ctrlKey || e.metaKey) return
    const games = items.map((it, i) => (it.kind === 'game' ? i : -1)).filter((i) => i >= 0)
    const pos = games.indexOf(at)
    let next: number | undefined
    if (e.key === 'ArrowDown') next = games[Math.min(games.length - 1, pos + 1)]
    else if (e.key === 'ArrowUp') next = games[Math.max(0, pos - 1)]
    else if (e.key === 'Home') next = games[0]
    else if (e.key === 'End') next = games[games.length - 1]
    else return
    e.preventDefault()
    if (next === undefined || next === at) return
    const s = scroller.current
    if (s) {
      const top = next * rowHeight
      if (top < s.scrollTop) s.scrollTop = top - rowHeight
      else if (top + rowHeight > s.scrollTop + s.clientHeight) s.scrollTop = top + rowHeight - s.clientHeight
    }
    setLastFocus(next)
    setWantFocus(next)
  }

  const [profile] = useProfile()
  const usesDrive = state.settings.destination === 'gdrive'
  const { drive } = state
  const ready = destinationUsable(state)
  const driveLine = !usesDrive
    ? { tone: ready ? 'ok' : 'warn', icon: 'folder' as IconName, title: ready ? 'Backing up to a folder' : 'No backup folder set', sub: ready ? state.settings.localFolder : 'Saves are not being backed up' }
    : drive.connecting
      ? { tone: 'info', icon: 'cloud' as IconName, title: 'Connecting to Drive', sub: 'Finish signing in in your browser' }
      : drive.needsReconnect
        ? { tone: 'error', icon: 'cloudOff' as IconName, title: 'Reconnect Google Drive', sub: 'New backups are waiting on this PC' }
        : drive.connected
          ? { tone: 'ok', icon: 'cloud' as IconName, title: 'Google Drive connected', sub: drive.accountEmail || state.settings.gdriveRootFolder }
          : { tone: 'warn', icon: 'cloudOff' as IconName, title: 'Connect Google Drive', sub: 'Saves are not being backed up' }

  const nav = (target: View, icon: IconName, label: string, badge?: ReactNode) => (
    <button className={`nav-item${view.kind === target.kind ? ' is-active' : ''}`} aria-current={view.kind === target.kind ? 'page' : undefined} onClick={() => onNavigate(target)} title={collapsed ? label : undefined}>
      <Icon name={icon} size={18} />
      <span className="nav-label">{label}</span>
      {badge}
    </button>
  )

  // A plain function, not a component: the rows must keep their identity between renders (focus, memo).
  const gameRow = (item: Extract<Item, { kind: 'game' }>, index: number) => {
    const health = saveHealth(item.game, state)
    return (
      <li key={item.key} style={{ height: rowHeight }}>
        <GameRow game={item.game} index={index} tabbable={index === stop} running={item.running} active={index === activeIndex} session={item.running ? formatSession(state.runningSince?.[item.game.id], now) : null} health={health} alert={rowAlert(health, ready)} />
      </li>
    )
  }

  return (
    <div className={`sidebar-slot${look.slot === 'narrow' ? ' is-narrow' : ''}${motion.phase ? ' is-moving' : ''}`}>
    <aside className={`sidebar${collapsed ? ' is-collapsed' : ''}${look.panel === 'narrow' ? ' is-narrow' : ''}${look.quiet ? ' is-quiet' : ''}`}>
      <nav className="nav" aria-label="Sections">
        {/* The player's profile heads the sidebar, as their name heads Steam's. */}
        <button className={`nav-item nav-profile${view.kind === 'profile' ? ' is-active' : ''}`} aria-current={view.kind === 'profile' ? 'page' : undefined} onClick={() => onNavigate({ kind: 'profile' })} title={collapsed ? profile.name || 'Profile' : undefined}>
          {profile.name ? <ProfileAvatar profile={profile} games={games} size={collapsed ? 26 : 24} frame="none" /> : <Icon name="user" size={18} />}
          <span className="nav-label">{profile.name || 'Make a profile'}</span>
        </button>
        {/* Only a number that asks for something is shown: the library's size is in the search box already. */}
        {nav({ kind: 'library' }, 'grid', 'Library')}
        {nav(
          { kind: 'saves' },
          'shield',
          'Saves',
          state.pendingUploads > 0 || attentionCount > 0 ? (
            <span className="count count-warn" title={`${attentionCount} ${attentionCount === 1 ? 'game needs' : 'games need'} attention`}>
              {attentionCount || state.pendingUploads}
            </span>
          ) : undefined
        )}
        {nav({ kind: 'settings' }, 'gear', 'Settings')}
      </nav>

      <nav
        className="game-list"
        aria-label="Games"
        ref={scroller}
        onKeyDown={onListKey}
        onFocus={(e) => {
          const at = Number((e.target as HTMLElement).dataset.index ?? NaN)
          if (!Number.isNaN(at)) setLastFocus(at)
        }}
      >
        {items.length === 0 ? (
          <p className="list-empty">{games.length === 0 ? 'Games you add appear here.' : 'No game by that name.'}</p>
        ) : (
          <div ref={list} style={{ height: range.total }}>
            <ul style={{ transform: `translateY(${range.offset}px)` }}>
              {items.slice(range.start, range.end).map((item, offset) =>
                item.kind === 'head' ? (
                  <li key={`h-${item.label}`} className="list-head" style={{ height: rowHeight }}>
                    <span>{item.label}</span>
                    {item.count !== undefined && <span className="list-head-count">{item.count}</span>}
                  </li>
                ) : (
                  gameRow(item, range.start + offset)
                )
              )}
            </ul>
          </div>
        )}
      </nav>

      {/* Adding a game is a quiet row, like the rest of the sidebar. The backup destination is only
          mentioned here when it needs something; when all is well the Saves page says so. */}
      <div className="sidebar-foot">
        {/* A small fireplace, there only while an update is coming, above "Add a game". */}
        <UpdateButton
          onDetails={() => {
            requestSettingsSection('updates')
            onNavigate({ kind: 'settings' })
          }}
        />
        {driveLine.tone !== 'ok' && (
        <button className={`dest dest-${driveLine.tone}`} onClick={() => onNavigate({ kind: usesDrive && (!drive.connected || drive.needsReconnect) ? 'settings' : 'saves' })} title={`${driveLine.title}. ${driveLine.sub}`}>
          <span className="dest-icon">
            <Icon name={driveLine.icon} size={16} />
          </span>
          <span className="dest-text">
            <span className="dest-title">{driveLine.title}</span>
            <span className="dest-sub">{driveLine.sub}</span>
          </span>
        </button>
        )}
        {/* "Add a game" is always the last row, set off from whatever stands above it. Hidden when
            nothing does (the footer's own top border already separates it from the game list). */}
        <hr className="sidebar-foot-rule" aria-hidden="true" />
        <Menu
          className="nav-item add-btn"
          place="above-start"
          ariaLabel="Add a game"
          title={collapsed ? 'Add a game' : undefined}
          disabled={picking}
          label={
            <>
              <Icon name="plus" size={18} /> <span className="nav-label">Add a game</span>
            </>
          }
          items={[
            { key: 'exe', label: 'Choose a game’s .exe…', onSelect: onAddExe },
            { key: 'scan', label: 'Scan a folder of games…', onSelect: onScan }
          ]}
        />
      </div>
    </aside>
    </div>
  )
}
