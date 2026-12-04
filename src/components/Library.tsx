import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type RefObject } from 'react'
import { formatPlaytime, formatRelative, formatSession, relativeInSentence } from '../format'
import { FILTER_LABEL, SORT_LABEL, filterGames, saveHealth, sortGames, visibleGames, type FilterKey, type SaveHealth, type SortKey } from '../lib/library'
import { usePrefs } from '../lib/prefs'
import { useNow, useVirtualRows, useWidth } from '../lib/virtual'
import type { AppState, Game } from '../types'
import { Backdrop, Cover, GameTitle, Thumb, WideArt, usePoster, useTint } from './Cover'
import { useGameActions, useLaunching } from './GameActions'
import { AppIcon } from './Mark'
import { Chip, Ember, Icon, Menu, Spinner, usePickerOpen } from './ui'

interface Props {
  games: Game[]
  state: AppState
  query: string
  onQuery: (q: string) => void
  /** The element that scrolls the page; the long lists are windowed against it. */
  scroller: RefObject<HTMLElement | null>
  /** Scroll position to come back to (returning from a game page). */
  initialScroll: number
  /** The game whose cover should morph into (or out of) its page. */
  morphId: string | null
  onAddExe: () => void
  onScan: () => void
}

const FILTERS: FilterKey[] = ['all', 'favorites', 'running', 'unplayed', 'attention']
const SORTS: SortKey[] = ['recent', 'name', 'playtime', 'added', 'achievements']
/** Three steps instead of a slider: nobody needs a cover 4px wider. */
const COVER_SIZES: [string, number][] = [
  ['Small', 136],
  ['Medium', 168],
  ['Large', 224]
]
const coverSizeName = (size: number) => (size < 152 ? 'Small' : size < 196 ? 'Medium' : 'Large')

const EMPTY_FILTER: Record<Exclude<FilterKey, 'all'>, { title: string; body: string }> = {
  favorites: { title: 'No favourites yet', body: 'Star a game on its cover or its page and it is pinned here and at the top of the sidebar.' },
  running: { title: 'Nothing is running', body: 'A game shows up here from the moment you press Play until it closes.' },
  unplayed: { title: 'Nothing left unplayed', body: 'Every game on the shelf has been started at least once.' },
  attention: { title: 'Every save is backed up', body: 'No game is missing a save folder, a destination or a finished backup.' }
}

function playedLine(game: Game, running: boolean): string {
  if (running) return 'Running now'
  if (!game.lastPlayedAt) return 'Not played yet'
  return `Played ${relativeInSentence(game.lastPlayedAt)}`
}

export function Library({ games, state, query, onQuery, scroller, initialScroll, morphId, onAddExe, onScan }: Props) {
  const [prefs, setPrefs] = usePrefs()
  const picking = usePickerOpen()
  const searching = query.trim() !== ''

  const recent = useMemo(() => sortGames(games, 'recent'), [games])
  const featured = games.find((g) => state.running.includes(g.id)) ?? recent[0]
  const shelf = useMemo(() => recent.filter((g) => g.lastPlayedAt && g.id !== featured?.id).slice(0, 12), [recent, featured?.id])

  const counts = useMemo(() => Object.fromEntries(FILTERS.map((f) => [f, filterGames(games, f, state).length])) as Record<FilterKey, number>, [games, state])
  const shown = useMemo(
    () => visibleGames(games, state, { filter: prefs.filter, sort: prefs.sort, reverse: prefs.sortReverse }, query),
    [games, prefs.filter, prefs.sort, prefs.sortReverse, state, query]
  )

  // Changing the filter, sort or layout from the sticky toolbar while scrolled deep would leave
  // the view mid-list (or clamped at the bottom of a shorter one): go back to the top of the list.
  // The position to come back to is used once, by the list that mounts with this page. A list that
  // mounts later (a search that found nothing, then cleared) must not be sent back there.
  const restoreTo = useRef(initialScroll)
  useEffect(() => {
    restoreTo.current = 0
  }, [])

  const collection = useRef<HTMLElement>(null)
  const viewKey = `${prefs.filter}|${prefs.sort}|${prefs.sortReverse}|${prefs.layout}|${query.trim().toLowerCase()}`
  const lastViewKey = useRef(viewKey)
  useLayoutEffect(() => {
    if (lastViewKey.current === viewKey) return
    lastViewKey.current = viewKey
    const s = scroller.current
    const c = collection.current
    if (!s || !c) return
    const top = c.getBoundingClientRect().top - s.getBoundingClientRect().top + s.scrollTop
    if (s.scrollTop > top) s.scrollTop = top
  }, [viewKey, scroller])

  if (games.length === 0) {
    return (
      <div className="page page-center">
        <div className="cold-empty">
          <AppIcon size={88} />
          <h1>The fireplace is cold</h1>
          <p>Add the games you keep outside a launcher. Fireplace starts them, counts the hours and keeps their saves backed up.</p>
          <div className="row row-center">
            <button className="btn btn-primary btn-large" onClick={onScan} disabled={picking}>
              Scan a folder of games
            </button>
            <button className="btn btn-large" onClick={onAddExe} disabled={picking}>
              Choose a game’s .exe
            </button>
          </div>
        </div>
      </div>
    )
  }

  const showFeature = !searching && prefs.filter === 'all' && featured
  const setSort = (sort: SortKey) => setPrefs(sort === prefs.sort ? { sortReverse: !prefs.sortReverse } : { sort, sortReverse: false })

  return (
    <div className="page library">
      {showFeature && <Feature game={featured} state={state} />}
      {showFeature && shelf.length > 0 && <Shelf games={shelf} state={state} />}

      <section className="collection" aria-labelledby="collection-head" ref={collection}>
        <h2 id="collection-head" className="section-head">
          {searching ? `Results for “${query.trim()}”` : 'All games'}
          <span className="section-count">{shown.length}</span>
        </h2>
        <div className="toolbar">
          {/* Words, not pills. Only "Needs backup" carries a number, because that number is a to-do list.
              "Running" appears only while something runs (or it is the current choice). */}
          <div className="filters" role="group" aria-label="Show">
            {FILTERS.filter((f) => f !== 'running' || counts.running > 0 || prefs.filter === 'running').map((f) => (
              <button key={f} className={`filter${prefs.filter === f ? ' is-on' : ''}`} aria-pressed={prefs.filter === f} onClick={() => setPrefs({ filter: f })}>
                {FILTER_LABEL[f]}
                {f === 'attention' && counts.attention > 0 && <span className="filter-count">{counts.attention}</span>}
              </button>
            ))}
          </div>
          <div className="toolbar-end">
            {/* Sorting and cover size are set once and left: one menu holds both. */}
            <Menu
              className="btn btn-quiet"
              place="below-end"
              ariaLabel={`View options. Sorted by ${SORT_LABEL[prefs.sort].toLowerCase()}${prefs.sortReverse ? ', reversed' : ''}`}
              title="Sort and cover size"
              label={
                <>
                  <span className="sort-icon">
                    <Icon name="sort" />
                  </span>
                  <span className="sort-label">{SORT_LABEL[prefs.sort]}</span> <Icon name="chevron" size={13} />
                </>
              }
              items={[
                { key: '###sort', label: 'Sort by', onSelect: () => undefined },
                ...SORTS.map((s) => ({ key: s, label: SORT_LABEL[s], checked: prefs.sort === s, onSelect: () => setPrefs({ sort: s, sortReverse: false }) })),
                ...(prefs.layout === 'grid'
                  ? [
                      { key: '---size', label: '', onSelect: () => undefined },
                      { key: '###size', label: 'Cover size', onSelect: () => undefined },
                      ...COVER_SIZES.map(([label, size]) => ({ key: `size-${label}`, label, checked: coverSizeName(prefs.coverSize) === label, onSelect: () => setPrefs({ coverSize: size }) }))
                    ]
                  : [])
              ]}
            />
            <div className="segmented" role="group" aria-label="Layout">
              <button aria-pressed={prefs.layout === 'grid'} aria-label="Grid" title="Grid" onClick={() => setPrefs({ layout: 'grid' })}>
                <Icon name="grid" />
              </button>
              <button aria-pressed={prefs.layout === 'list'} aria-label="List" title="List" onClick={() => setPrefs({ layout: 'list' })}>
                <Icon name="list" />
              </button>
            </div>
          </div>
        </div>

        {shown.length === 0 ? (
          <div className="quiet-empty">
            {searching ? (
              <>
                <strong>No game called “{query.trim()}”</strong>
                <p>{prefs.filter === 'all' ? 'Check the spelling, or add it to your library.' : `Nothing under “${FILTER_LABEL[prefs.filter]}” matches. It may be in the rest of your library.`}</p>
                <div className="row row-center">
                  <button className="btn" onClick={() => onQuery('')}>
                    Clear search
                  </button>
                  {prefs.filter !== 'all' && (
                    <button className="btn" onClick={() => setPrefs({ filter: 'all' })}>
                      Search all games
                    </button>
                  )}
                </div>
              </>
            ) : prefs.filter !== 'all' ? (
              <>
                <strong>{EMPTY_FILTER[prefs.filter].title}</strong>
                <p>{EMPTY_FILTER[prefs.filter].body}</p>
                <div className="row row-center">
                  <button className="btn" onClick={() => setPrefs({ filter: 'all' })}>
                    Show all games
                  </button>
                </div>
              </>
            ) : null}
          </div>
        ) : prefs.layout === 'grid' ? (
          <CoverGrid games={shown} state={state} scroller={scroller} initialScroll={restoreTo.current} coverSize={prefs.coverSize} morphId={morphId} />
        ) : (
          <GameList games={shown} state={state} scroller={scroller} initialScroll={restoreTo.current} sort={prefs.sort} reverse={prefs.sortReverse} onSort={setSort} />
        )}
      </section>
    </div>
  )
}

// ---- cover grid ------------------------------------------------------------------------

const GAP = 16
const ROW_GAP = 22
const META = 46

interface CardProps {
  game: Game
  index: number
  running: boolean
  starting: boolean
  busy: boolean
  alert: SaveHealth | null
  morph: boolean
}

/** One cover in the grid. Memoised: a state event about another game does not touch it. */
const GameCard = memo(
  function GameCard({ game, index, running, starting, busy, alert, morph }: CardProps) {
    const actions = useGameActions()
    return (
      <li className={`card${running ? ' is-running' : ''}${game.favorite ? ' is-favorite' : ''}`} onContextMenu={(e) => actions.menu(e, game)}>
        <button
          className="card-open"
          data-index={index}
          onClick={() => actions.open(game.id, true)}
          aria-label={`${game.name}. ${playedLine(game, running)}. ${formatPlaytime(game.playtimeSeconds)}.${game.achievements ? ` ${game.achievements.unlocked} of ${game.achievements.total} achievements.` : ''}${game.favorite ? ' Favourite.' : ''}`}
          aria-keyshortcuts="P"
        >
          <Cover game={game} style={morph ? { viewTransitionName: 'game-cover' } : undefined} />
        </button>
        {running ? (
          <span className="card-flag">
            <Ember /> Running
          </span>
        ) : (
          <button className="card-play" onClick={() => actions.play(game.id)} disabled={starting || busy} aria-label={`Play ${game.name}`} title={busy ? 'Wait for the backup to finish' : `Play ${game.name} (P)`} tabIndex={-1}>
            {starting ? <Spinner size={16} /> : <Icon name="play" size={20} />}
          </button>
        )}
        <button className="card-star" onClick={() => actions.toggleFavorite(game)} aria-pressed={game.favorite} aria-label={game.favorite ? `Remove ${game.name} from favourites` : `Add ${game.name} to favourites`} title={game.favorite ? 'Remove from favourites' : 'Add to favourites'} tabIndex={-1}>
          <Icon name="star" size={15} fill={game.favorite} />
        </button>
        {alert && (
          <span className={`card-alert card-alert-${alert.tone}`} title={`${alert.label}. ${alert.detail}`}>
            <Icon name="alert" size={13} />
            <span className="sr-only">{alert.label}</span>
          </span>
        )}
        <div className="card-meta">
          <span className="card-name">{game.name}</span>
          <span className="card-sub">
            <span>{running ? 'Running now' : game.lastPlayedAt ? formatRelative(game.lastPlayedAt) : 'Not played yet'}</span>
            {game.playtimeSeconds >= 60 && <span>{formatPlaytime(game.playtimeSeconds)}</span>}
          </span>
        </div>
      </li>
    )
  },
  (a, b) =>
    a.game === b.game && a.index === b.index && a.running === b.running && a.starting === b.starting && a.busy === b.busy && a.morph === b.morph && a.alert?.label === b.alert?.label && a.alert?.detail === b.alert?.detail
)

function CoverGrid({ games, state, scroller, initialScroll, coverSize, morphId }: { games: Game[]; state: AppState; scroller: RefObject<HTMLElement | null>; initialScroll: number; coverSize: number; morphId: string | null }) {
  const actions = useGameActions()
  const launching = useLaunching()
  const list = useRef<HTMLDivElement>(null)
  const width = useWidth(list)
  const cols = Math.max(2, Math.floor((width + GAP) / (coverSize + GAP)))
  const cell = width > 0 ? (width - GAP * (cols - 1)) / cols : coverSize
  // Not rounded: a half pixel per row would add up to a visible drift a few hundred rows down.
  const rowHeight = cell * 1.5 + META + ROW_GAP
  const rowCount = Math.ceil(games.length / cols)
  const range = useVirtualRows({ scroller, list, count: rowCount, rowHeight, overscan: 2, initialScroll, ready: width > 0 })
  const [wantFocus, setWantFocus] = useState<number | null>(null)

  const first = range.start * cols
  const visible = games.slice(first, range.end * cols)

  useLayoutEffect(() => {
    if (wantFocus === null) return
    const el = list.current?.querySelector<HTMLElement>(`[data-index="${wantFocus}"]`)
    if (el) {
      el.focus({ preventScroll: true })
      setWantFocus(null)
    }
  }, [wantFocus, range.start, range.end])

  // Arrow keys move across the grid; Enter opens (the cover is a button); P plays.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const at = Number((e.target as HTMLElement).closest<HTMLElement>('[data-index]')?.dataset.index ?? NaN)
    if (Number.isNaN(at) || e.altKey || e.ctrlKey || e.metaKey) return
    if (e.key.toLowerCase() === 'p') {
      const game = games[at]
      if (game && !state.running.includes(game.id) && !state.busy.includes(game.id)) actions.play(game.id)
      return
    }
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? rowHeight) / rowHeight)) * cols
    const step: Record<string, number> = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: cols, ArrowUp: -cols, PageDown: page, PageUp: -page }
    let next = at
    if (e.key in step) next = at + (step[e.key] as number)
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = games.length - 1
    else return
    e.preventDefault()
    next = Math.max(0, Math.min(games.length - 1, next))
    if (next === at) return
    // Bring the target row into view (it may not be rendered yet), then focus it.
    const s = scroller.current
    const l = list.current
    if (s && l) {
      const top = l.getBoundingClientRect().top - s.getBoundingClientRect().top + s.scrollTop + Math.floor(next / cols) * rowHeight
      const head = 64
      if (top < s.scrollTop + head) s.scrollTop = top - head
      else if (top + rowHeight > s.scrollTop + s.clientHeight) s.scrollTop = top + rowHeight - s.clientHeight
    }
    setWantFocus(next)
  }

  const style = { height: range.total, '--cols': cols } as CSSProperties
  return (
    <div className="vgrid" ref={list} style={style} onKeyDown={onKeyDown}>
      <ul className="grid" style={{ transform: `translateY(${range.offset}px)` }} aria-label={`${games.length} games`}>
        {visible.map((g, i) => {
          const health = saveHealth(g, state)
          const alert = health.kind === 'failed' || health.kind === 'queued' || health.kind === 'nodest' ? health : null
          return (
            <GameCard key={g.id} game={g} index={first + i} running={state.running.includes(g.id)} starting={launching.includes(g.id)} busy={state.busy.includes(g.id)} alert={alert} morph={morphId === g.id} />
          )
        })}
      </ul>
    </div>
  )
}

// ---- list ------------------------------------------------------------------------------

const LIST_ROW = 54

const ListRow = memo(
  function ListRow({ game, index, running, starting, busy, health }: { game: Game; index: number; running: boolean; starting: boolean; busy: boolean; health: SaveHealth }) {
    const actions = useGameActions()
    return (
      <li className={`lrow${running ? ' is-running' : ''}`} onContextMenu={(e) => actions.menu(e, game)}>
        <Thumb game={game} />
        <button className="lrow-name" data-index={index} onClick={() => actions.open(game.id)} aria-keyshortcuts="P">
          <span>{game.name}</span>
        </button>
        <button className={`lrow-star${game.favorite ? ' is-on' : ''}`} onClick={() => actions.toggleFavorite(game)} aria-pressed={game.favorite} aria-label={game.favorite ? `Remove ${game.name} from favourites` : `Add ${game.name} to favourites`}>
          <Icon name="star" size={15} fill={game.favorite} />
        </button>
        <span className="lrow-played">
          {running && <Ember />}
          {running ? 'Running now' : formatRelative(game.lastPlayedAt)}
        </span>
        <span className="lrow-time">{game.playtimeSeconds > 0 ? formatPlaytime(game.playtimeSeconds) : '—'}</span>
        <span className="lrow-ach" title={game.achievements ? `${game.achievements.unlocked} of ${game.achievements.total} achievements` : undefined}>
          {game.achievements && (
            <>
              <span className="lrow-ach-count">
                {game.achievements.unlocked}/{game.achievements.total}
              </span>
              <span className="lrow-ach-bar" aria-hidden="true">
                <span style={{ width: `${game.achievements.total > 0 ? (game.achievements.unlocked / game.achievements.total) * 100 : 0}%` }} />
              </span>
            </>
          )}
        </span>
        <span className="lrow-saves">
          <Chip tone={health.tone} title={health.detail}>
            {health.label}
          </Chip>
        </span>
        {running ? (
          <button className="icon-btn lrow-play lrow-stop" onClick={() => actions.stop(game)} aria-label={`Stop ${game.name}`} title={`Stop ${game.name}`}>
            <Icon name="stop" size={14} />
          </button>
        ) : (
          <button className="icon-btn lrow-play" onClick={() => actions.play(game.id)} disabled={starting || busy} aria-label={`Play ${game.name}`} title={busy ? 'Wait for the backup to finish' : `Play ${game.name} (P)`}>
            {starting ? <Spinner /> : <Icon name="play" size={18} />}
          </button>
        )}
      </li>
    )
  },
  (a, b) => a.game === b.game && a.index === b.index && a.running === b.running && a.starting === b.starting && a.busy === b.busy && a.health.label === b.health.label && a.health.detail === b.health.detail
)

function GameList({ games, state, scroller, initialScroll, sort, reverse, onSort }: { games: Game[]; state: AppState; scroller: RefObject<HTMLElement | null>; initialScroll: number; sort: SortKey; reverse: boolean; onSort: (s: SortKey) => void }) {
  const actions = useGameActions()
  const launching = useLaunching()
  const list = useRef<HTMLDivElement>(null)
  const range = useVirtualRows({ scroller, list, count: games.length, rowHeight: LIST_ROW, overscan: 6, initialScroll })
  const [wantFocus, setWantFocus] = useState<number | null>(null)

  useLayoutEffect(() => {
    if (wantFocus === null) return
    const el = list.current?.querySelector<HTMLElement>(`[data-index="${wantFocus}"]`)
    if (el) {
      el.focus({ preventScroll: true })
      setWantFocus(null)
    }
  }, [wantFocus, range.start, range.end])

  // Same keys as the grid: arrows move between rows, Enter opens (the name is a button), P plays.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const from = (e.target as HTMLElement).closest<HTMLElement>('.lrow-name[data-index]')
    if (!from || e.altKey || e.ctrlKey || e.metaKey) return
    const at = Number(from.dataset.index)
    if (e.key.toLowerCase() === 'p') {
      const game = games[at]
      if (game && !state.running.includes(game.id) && !state.busy.includes(game.id)) actions.play(game.id)
      return
    }
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? LIST_ROW) / LIST_ROW) - 2)
    const step: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page }
    let next = at
    if (e.key in step) next = at + (step[e.key] as number)
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = games.length - 1
    else return
    e.preventDefault()
    next = Math.max(0, Math.min(games.length - 1, next))
    if (next === at) return
    const s = scroller.current
    const l = list.current
    if (s && l) {
      const top = l.getBoundingClientRect().top - s.getBoundingClientRect().top + s.scrollTop + next * LIST_ROW
      const head = 64
      if (top < s.scrollTop + head) s.scrollTop = top - head
      else if (top + LIST_ROW > s.scrollTop + s.clientHeight) s.scrollTop = top + LIST_ROW - s.clientHeight
    }
    setWantFocus(next)
  }
  const head = (key: SortKey, label: string, className: string) => {
    const on = sort === key
    // Each column's first click gives its natural order (A to Z, newest first, most played first).
    const descending = key === 'name' ? reverse : !reverse
    return (
      <span className={className} role="columnheader" aria-sort={on ? (descending ? 'descending' : 'ascending') : 'none'}>
        <button className={`lhead-btn${on ? ' is-on' : ''}`} onClick={() => onSort(key)} title={on ? 'Reverse the order' : `Sort by ${label.toLowerCase()}`}>
          {label}
          {on && (
            <span className={`lhead-arrow${descending ? '' : ' is-up'}`} aria-hidden="true">
              <Icon name="chevron" size={12} />
            </span>
          )}
        </button>
      </span>
    )
  }
  return (
    <div className="vlist" role="table" aria-label={`${games.length} games`} onKeyDown={onKeyDown}>
      <div className="lhead" role="row">
        <span />
        {head('name', 'Name', 'lhead-name')}
        <span />
        {head('recent', 'Last played', 'lrow-played')}
        {head('playtime', 'Time played', 'lrow-time')}
        {head('achievements', 'Achievements', 'lrow-ach')}
        <span className="lrow-saves" role="columnheader">
          Saves
        </span>
        <span />
      </div>
      <div ref={list} style={{ height: range.total }}>
        <ul className="rows" style={{ transform: `translateY(${range.offset}px)` }}>
          {games.slice(range.start, range.end).map((g, i) => (
            <ListRow key={g.id} game={g} index={range.start + i} running={state.running.includes(g.id)} starting={launching.includes(g.id)} busy={state.busy.includes(g.id)} health={saveHealth(g, state)} />
          ))}
        </ul>
      </div>
    </div>
  )
}

// ---- recently played shelf ---------------------------------------------------------------

function Shelf({ games, state }: { games: Game[]; state: AppState }) {
  const actions = useGameActions()
  const launching = useLaunching()
  const row = useRef<HTMLUListElement>(null)
  const [edges, setEdges] = useState({ prev: false, next: false })

  const sync = useCallback(() => {
    const el = row.current
    if (!el) return
    const prev = el.scrollLeft > 4
    const next = el.scrollLeft + el.clientWidth < el.scrollWidth - 4
    setEdges((e) => (e.prev === prev && e.next === next ? e : { prev, next }))
  }, [])

  useEffect(() => {
    const el = row.current
    if (!el) return
    sync()
    // A mouse wheel scrolls the shelf sideways while it has somewhere to go; at either end the
    // wheel goes back to scrolling the page, so the shelf never traps it.
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return
      const room = e.deltaY > 0 ? el.scrollLeft + el.clientWidth < el.scrollWidth - 1 : el.scrollLeft > 0
      if (!room) return
      e.preventDefault()
      el.scrollLeft += e.deltaY
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    el.addEventListener('scroll', sync, { passive: true })
    const observer = new ResizeObserver(sync)
    observer.observe(el)
    return () => {
      el.removeEventListener('wheel', onWheel)
      el.removeEventListener('scroll', sync)
      observer.disconnect()
    }
  }, [sync, games.length])

  const page = (direction: 1 | -1) => {
    const el = row.current
    if (el) el.scrollBy({ left: direction * Math.max(240, el.clientWidth * 0.8), behavior: 'smooth' })
  }

  return (
    <section className="shelf" aria-labelledby="shelf-head">
      <header className="shelf-head">
        <h2 id="shelf-head" className="section-head">
          Recently played
        </h2>
        {(edges.prev || edges.next) && (
          <div className="paddles">
            <button className="icon-btn" onClick={() => page(-1)} disabled={!edges.prev} aria-label="Earlier games">
              <Icon name="back" />
            </button>
            <button className="icon-btn paddle-next" onClick={() => page(1)} disabled={!edges.next} aria-label="More games">
              <Icon name="back" />
            </button>
          </div>
        )}
      </header>
      <ul className={`shelf-row${edges.prev ? ' fade-start' : ''}${edges.next ? ' fade-end' : ''}`} ref={row}>
        {games.map((g) => {
          const running = state.running.includes(g.id)
          const starting = launching.includes(g.id)
          return (
            <li key={g.id} className="capsule-wrap" onContextMenu={(e) => actions.menu(e, g)}>
              <button className="capsule" onClick={() => actions.open(g.id)}>
                <WideArt game={g} />
                <span className="capsule-shade" aria-hidden="true" />
                <span className="capsule-text">
                  <span className="capsule-name">{g.name}</span>
                  <span className="capsule-sub">
                    {running && <Ember />}
                    {running ? 'Running now' : `${formatRelative(g.lastPlayedAt)} · ${formatPlaytime(g.playtimeSeconds)}`}
                  </span>
                </span>
              </button>
              {!running && (
                <button className="capsule-play" onClick={() => actions.play(g.id)} disabled={starting || state.busy.includes(g.id)} aria-label={`Play ${g.name}`} title={`Play ${g.name}`} tabIndex={-1}>
                  {starting ? <Spinner size={14} /> : <Icon name="play" size={18} />}
                </button>
              )}
            </li>
          )
        })}
      </ul>
    </section>
  )
}

// ---- continue playing --------------------------------------------------------------------

function Feature({ game, state }: { game: Game; state: AppState }) {
  const actions = useGameActions()
  const launching = useLaunching().includes(game.id)
  const poster = usePoster(game)
  const tint = useTint(game)
  const busy = state.busy.includes(game.id)
  const running = state.running.includes(game.id)
  const now = useNow(15_000, running)
  const session = running ? formatSession(state.runningSince?.[game.id], now) : null
  const health = saveHealth(game, state)
  const played = Boolean(game.lastPlayedAt)
  const banner = Boolean(game.artwork?.hero)
  return (
    <section className={`feature${running ? ' is-running' : ''}`} style={{ '--tint': tint } as CSSProperties} aria-labelledby="feature-title" onContextMenu={(e) => actions.menu(e, game)}>
      <Backdrop game={game} />
      <div className="feature-body">
        <p className="feature-kicker">
          {running && <Ember />}
          {running ? (session ? `Running · ${session}` : 'Running now') : played ? 'Continue playing' : 'Newest in your library'}
        </p>
        {/* The title is the way to the game's page, as it is everywhere else a game appears. */}
        <GameTitle game={game} id="feature-title" className="feature-title" onOpen={() => actions.open(game.id)} />
        <p className="feature-meta">
          {played && !running && <span>Last played {relativeInSentence(game.lastPlayedAt)}</span>}
          <span>{game.playtimeSeconds > 0 ? `${formatPlaytime(game.playtimeSeconds)} played` : 'Not played yet'}</span>
          {game.achievements && (
            <span>
              {game.achievements.unlocked} of {game.achievements.total} achievements
            </span>
          )}
          <Chip tone={health.tone} title={health.detail}>
            {health.kind === 'ok' ? `Saves ${health.label.charAt(0).toLowerCase()}${health.label.slice(1)}` : `Saves: ${health.label.toLowerCase()}`}
          </Chip>
        </p>
        <div className="feature-actions">
          <button className={`btn-play${running ? ' is-running' : ''}`} onClick={() => actions.play(game.id)} disabled={running || launching || busy} title={busy && !running ? 'Wait for the backup to finish' : undefined}>
            {running ? <Ember /> : launching ? <Spinner size={16} /> : <Icon name="play" size={22} />}
            {running ? 'Running' : launching ? 'Starting…' : 'Play'}
          </button>
          {running && (
            <button className="btn btn-large" onClick={() => actions.stop(game)}>
              Stop
            </button>
          )}
        </div>
      </div>
      {poster.image && !banner && <Cover game={game} className="feature-cover" />}
    </section>
  )
}
