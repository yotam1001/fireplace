import { memo, useMemo, useRef, type ReactNode } from 'react'
import type { View } from '../App'
import { formatSession } from '../format'
import { destinationUsable, matchesQuery } from '../lib/library'
import { useNow, useVirtualRows } from '../lib/virtual'
import type { AppState, Game } from '../types'
import { Thumb } from './Cover'
import { useGameActions } from './GameActions'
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

type Item = { kind: 'head'; label: string } | { kind: 'game'; game: Game; running: boolean }

const GameRow = memo(function GameRow({ game, running, active, session }: { game: Game; running: boolean; active: boolean; session: string | null }) {
  const actions = useGameActions()
  return (
    <button
      className={`game-row${active ? ' is-active' : ''}${running ? ' is-running' : ''}`}
      aria-current={active ? 'page' : undefined}
      onClick={() => actions.open(game.id)}
      onContextMenu={(e) => actions.menu(e, game)}
      title={running && session ? `${game.name}. Running, ${session}` : game.name}
    >
      <Thumb game={game} />
      <span className="game-row-name">{game.name}</span>
      {game.favorite && !running && (
        <span className="game-row-star" aria-hidden="true">
          <Icon name="star" size={11} fill />
        </span>
      )}
      {running && (
        <>
          {session && session !== 'just started' && <span className="game-row-time">{session}</span>}
          <Ember />
          <span className="sr-only">Running</span>
        </>
      )}
    </button>
  )
})

export function Sidebar({ games, state, view, query, collapsed, attentionCount, onNavigate, onAddExe, onScan }: Props) {
  const picking = usePickerOpen()
  const scroller = useRef<HTMLElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const now = useNow(30_000, state.running.length > 0)

  // One flat list of same-height rows (group headings included), so it can be windowed.
  const items = useMemo(() => {
    const shown = games.filter((g) => matchesQuery(g, query))
    const running = shown.filter((g) => state.running.includes(g.id))
    const rest = shown.filter((g) => !state.running.includes(g.id))
    const favorites = rest.filter((g) => g.favorite)
    const others = rest.filter((g) => !g.favorite)
    const out: Item[] = []
    const group = (label: string, members: Game[], isRunning: boolean) => {
      if (members.length === 0) return
      out.push({ kind: 'head', label })
      for (const game of members) out.push({ kind: 'game', game, running: isRunning })
    }
    group('Running now', running, true)
    group('Favourites', favorites, false)
    group(query.trim() ? 'Matches' : running.length + favorites.length > 0 ? 'Other games' : 'Games', others, false)
    return out
  }, [games, query, state.running])

  const rowHeight = collapsed ? 40 : 36
  const range = useVirtualRows({ scroller, list, count: items.length, rowHeight, overscan: 8 })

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

  return (
    <aside className={`sidebar${collapsed ? ' is-collapsed' : ''}`}>
      <nav className="nav" aria-label="Sections">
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

      <nav className="game-list" aria-label="Games" ref={scroller}>
        {items.length === 0 ? (
          <p className="list-empty">{games.length === 0 ? 'Games you add appear here.' : 'No game by that name.'}</p>
        ) : (
          <div ref={list} style={{ height: range.total }}>
            <ul style={{ transform: `translateY(${range.offset}px)` }}>
              {items.slice(range.start, range.end).map((item) =>
                item.kind === 'head' ? (
                  <li key={`h-${item.label}`} className="list-head" style={{ height: rowHeight }}>
                    <span>{item.label}</span>
                  </li>
                ) : (
                  <li key={item.game.id} style={{ height: rowHeight }}>
                    <GameRow game={item.game} running={item.running} active={view.kind === 'game' && view.id === item.game.id} session={item.running ? formatSession(state.runningSince?.[item.game.id], now) : null} />
                  </li>
                )
              )}
            </ul>
          </div>
        )}
      </nav>

      {/* Adding a game is a quiet row, like the rest of the sidebar. The backup destination is only
          mentioned here when it needs something; when all is well the Saves page says so. */}
      <div className="sidebar-foot">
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
      </div>
    </aside>
  )
}
