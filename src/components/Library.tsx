import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type RefObject } from 'react'
import { formatPlaytime, formatRelative, formatSession, relativeInSentence } from '../format'
import { isPerfect, perfectLine, PerfectMedal } from './Badge'
import { headline } from '../lib/achievements'
import { FILTER_LABEL, SORT_LABEL, achievementsOn, appliedView, continueGames, destinationUsable, filterGames, gamesAfterContinue, gridFollowsContinue, rowAlert, saveHealth, showContinueRow, tabStop, visibleGames, type FilterKey, type SaveHealth, type SortKey } from '../lib/library'
import { usePrefs } from '../lib/prefs'
import { reducedMotion } from '../lib/motion'
import { useNow, useVirtualRows, useWidth } from '../lib/virtual'
import type { AppState, Game } from '../types'
import { Cover, Thumb, WideArt } from './Cover'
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

const FILTERS: FilterKey[] = ['all', 'favorites', 'unplayed', 'attention', 'perfect']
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
  unplayed: { title: 'Nothing left unplayed', body: 'Every game on the shelf has been started at least once.' },
  attention: { title: 'Every save is backed up', body: 'No game is missing a save folder, a destination or a finished backup.' },
  perfect: { title: 'No 100% games yet', body: 'Earn every achievement in a game and it gets a gold badge, and a place here.' }
}

function playedLine(game: Game, running: boolean): string {
  if (running) return 'Running now'
  if (!game.lastPlayedAt) return 'Not played yet'
  return `Played ${relativeInSentence(game.lastPlayedAt)}`
}

export function Library({ games, state, query, onQuery, scroller, initialScroll, morphId, onAddExe, onScan }: Props) {
  const [prefs, setPrefs] = usePrefs()
  const achOn = achievementsOn(state)
  const applied = appliedView(prefs, achOn)
  const picking = usePickerOpen()
  const searching = query.trim() !== ''

  const resume = useMemo(() => continueGames(games, state.running), [games, state.running])
  // How many of `resume` the Continue row has room for at its current width (it reports this).
  const [continueCount, setContinueCount] = useState(0)

  const counts = useMemo(() => Object.fromEntries(FILTERS.map((f) => [f, filterGames(games, f, state).length])) as Record<FilterKey, number>, [games, state])
  const shown = useMemo(
    () => visibleGames(games, state, { filter: applied.filter, sort: applied.sort, reverse: prefs.sortReverse }, query),
    [games, applied.filter, applied.sort, prefs.sortReverse, state, query]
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
  const viewKey = `${applied.filter}|${applied.sort}|${prefs.sortReverse}|${prefs.layout}|${query.trim().toLowerCase()}`
  const lastViewKey = useRef(viewKey)
  useLayoutEffect(() => {
    if (lastViewKey.current === viewKey) return
    lastViewKey.current = viewKey
    const s = scroller.current
    const c = collection.current
    if (!s || !c) return
    const top = c.getBoundingClientRect().top - s.getBoundingClientRect().top + s.scrollTop
    if (s.scrollTop > top) s.scrollTop = top
    // The new set comes up through a short fade: the results as a whole, never card by card. The
    // results are the section's last child (the grid, the list or the empty note).
    const results = c.lastElementChild
    if (results && results !== c.firstElementChild && !reducedMotion()) results.animate?.([{ opacity: 0.35 }, { opacity: 1 }], { duration: 120, easing: 'ease-out' })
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

  const view = { filter: applied.filter, sort: applied.sort, reverse: prefs.sortReverse, layout: prefs.layout }
  const showContinue = showContinueRow(view, query, resume.length, games.length)
  // In the default order the row is the head of the grid: the grid carries on after the games it shows.
  const follows = showContinue && gridFollowsContinue(view)
  const gridGames = follows ? gamesAfterContinue(shown, resume.slice(0, continueCount)) : shown
  const setSort = (sort: SortKey) => setPrefs(sort === applied.sort ? { sortReverse: !prefs.sortReverse } : { sort, sortReverse: false })

  return (
    <div className="page library">
      {showContinue && <ContinueRow games={resume} state={state} onShown={setContinueCount} />}

      <section className="collection" aria-labelledby="collection-head" ref={collection}>
        <h2 id="collection-head" className="section-head">
          {searching ? `Results for “${query.trim()}”` : follows ? 'More games' : 'All games'}
          <span className="section-count">{follows ? gridGames.length : shown.length}</span>
        </h2>
        <div className="toolbar">
          {/* Words, not pills. Only "Needs attention" carries a number, because that number is a to-do list.
              What is running is in the sidebar and the Continue row, so it is not a filter. */}
          <div className="filters" role="group" aria-label="Show">
            {/* "100%" only appears once a game has earned its badge (or while it is the chosen filter). */}
            {FILTERS.filter((f) => f !== 'perfect' || (achOn && (counts.perfect > 0 || applied.filter === 'perfect'))).map((f) => (
              <button key={f} className={`filter${applied.filter === f ? ' is-on' : ''}`} aria-pressed={applied.filter === f} onClick={() => setPrefs({ filter: f })}>
                {f === 'perfect' && <PerfectMedal size={15} />}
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
              ariaLabel={`View options. Sorted by ${SORT_LABEL[applied.sort].toLowerCase()}${prefs.sortReverse ? ', reversed' : ''}`}
              title="Sort and cover size"
              label={
                <>
                  <span className="sort-icon">
                    <Icon name="sort" />
                  </span>
                  <span className="sort-label">{SORT_LABEL[applied.sort]}</span> <Icon name="chevron" size={13} />
                </>
              }
              items={[
                { key: '###sort', label: 'Sort by', onSelect: () => undefined },
                ...SORTS.filter((s) => achOn || s !== 'achievements').map((s) => ({ key: s, label: SORT_LABEL[s], checked: applied.sort === s, onSelect: () => setPrefs({ sort: s, sortReverse: false }) })),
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
                <p>{applied.filter === 'all' ? 'Check the spelling, or add it to your library.' : `Nothing under “${FILTER_LABEL[applied.filter]}” matches. It may be in the rest of your library.`}</p>
                <div className="row row-center">
                  <button className="btn" onClick={() => onQuery('')}>
                    Clear search
                  </button>
                  {applied.filter !== 'all' && (
                    <button className="btn" onClick={() => setPrefs({ filter: 'all' })}>
                      Search all games
                    </button>
                  )}
                </div>
              </>
            ) : applied.filter !== 'all' ? (
              <>
                <strong>{EMPTY_FILTER[applied.filter].title}</strong>
                <p>{EMPTY_FILTER[applied.filter].body}</p>
                <div className="row row-center">
                  <button className="btn" onClick={() => setPrefs({ filter: 'all' })}>
                    Show all games
                  </button>
                </div>
              </>
            ) : null}
          </div>
        ) : prefs.layout === 'grid' ? (
          <CoverGrid games={gridGames} state={state} scroller={scroller} initialScroll={restoreTo.current} coverSize={prefs.coverSize} morphId={morphId} />
        ) : (
          <GameList games={shown} state={state} scroller={scroller} initialScroll={restoreTo.current} sort={applied.sort} reverse={prefs.sortReverse} onSort={setSort} />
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
  /** Holds the grid's one Tab stop (arrow keys move it). */
  tabbable: boolean
  running: boolean
  starting: boolean
  busy: boolean
  alert: SaveHealth | null
  morph: boolean
  /** Achievements are on: the 100% medal and the count may show. */
  ach: boolean
}

/** One cover in the grid. Memoised: a state event about another game does not touch it. */
const GameCard = memo(
  function GameCard({ game, index, tabbable, running, starting, busy, alert, morph, ach }: CardProps) {
    const actions = useGameActions()
    const perfect = ach && isPerfect(game.achievements)
    return (
      <li className={`card${running ? ' is-running' : ''}${game.favorite ? ' is-favorite' : ''}`} onContextMenu={(e) => actions.menu(e, game)}>
        <button
          className="card-open"
          data-index={index}
          tabIndex={tabbable ? 0 : -1}
          onClick={() => actions.open(game.id, true)}
          aria-label={`${game.name}. ${playedLine(game, running)}. ${formatPlaytime(game.playtimeSeconds)}.${ach && game.achievements ? ` ${headline(game.achievements, game.achievements).unlocked} of ${game.achievements.total} achievements.` : ''}${perfect ? ' 100% badge.' : ''}${game.favorite ? ' Favourite.' : ''}`}
          aria-keyshortcuts="P"
        >
          <Cover game={game} eager={morph} style={morph ? { viewTransitionName: 'game-cover' } : undefined} />
        </button>
        {!running && perfect && (
          <span className="card-medal">
            <PerfectMedal size={26} />
          </span>
        )}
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
    a.game === b.game && a.index === b.index && a.tabbable === b.tabbable && a.running === b.running && a.starting === b.starting && a.busy === b.busy && a.morph === b.morph && a.ach === b.ach && a.alert?.label === b.alert?.label && a.alert?.detail === b.alert?.detail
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
  // The grid is one Tab stop: Tab in lands on the cover last used, Tab out leaves the grid.
  const [lastFocus, setLastFocus] = useState(0)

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
  const stop = tabStop(lastFocus, first, first + visible.length)
  const ready = destinationUsable(state)
  const ach = achievementsOn(state)
  return (
    <div
      className="vgrid"
      ref={list}
      style={style}
      onKeyDown={onKeyDown}
      onFocus={(e) => {
        const at = Number((e.target as HTMLElement).dataset.index ?? NaN)
        if (!Number.isNaN(at)) setLastFocus(at)
      }}
    >
      <ul className="grid" style={{ transform: `translateY(${range.offset}px)` }} aria-label={`${games.length} games. Arrow keys move, Enter opens, P plays.`}>
        {visible.map((g, i) => {
          const health = saveHealth(g, state)
          // The sidebar's rule: only this game's own problem, never one the whole library shares.
          const alert = rowAlert(health, ready) ? health : null
          return (
            <GameCard key={g.id} game={g} index={first + i} tabbable={first + i === stop} running={state.running.includes(g.id)} starting={launching.includes(g.id)} busy={state.busy.includes(g.id)} alert={alert} morph={morphId === g.id} ach={ach} />
          )
        })}
      </ul>
    </div>
  )
}

// ---- list ------------------------------------------------------------------------------

const LIST_ROW = 54

const ListRow = memo(
  function ListRow({ game, index, tabbable, running, starting, busy, health, ach }: { game: Game; index: number; tabbable: boolean; running: boolean; starting: boolean; busy: boolean; health: SaveHealth; ach: boolean }) {
    const actions = useGameActions()
    const shown = game.achievements ? headline(game.achievements, game.achievements) : null
    return (
      <li className={`lrow${running ? ' is-running' : ''}`} onContextMenu={(e) => actions.menu(e, game)}>
        <Thumb game={game} />
        <button className="lrow-name" data-index={index} tabIndex={tabbable ? 0 : -1} onClick={() => actions.open(game.id)} aria-keyshortcuts="P">
          <span>{game.name}</span>
        </button>
        <button className={`lrow-star${game.favorite ? ' is-on' : ''}`} tabIndex={tabbable ? 0 : -1} onClick={() => actions.toggleFavorite(game)} aria-pressed={game.favorite} aria-label={game.favorite ? `Remove ${game.name} from favourites` : `Add ${game.name} to favourites`}>
          <Icon name="star" size={15} fill={game.favorite} />
        </button>
        <span className="lrow-played">
          {running && <Ember />}
          {running ? 'Running now' : formatRelative(game.lastPlayedAt)}
        </span>
        <span className="lrow-time">{game.playtimeSeconds > 0 ? formatPlaytime(game.playtimeSeconds) : '—'}</span>
        {ach && (
          <span className="lrow-ach" title={shown ? (isPerfect(game.achievements) ? perfectLine(game.achievements) : `${shown.unlocked} of ${shown.total} achievements`) : undefined}>
            {shown && (
              <>
                {/* The medal beside the count, the bar under both. */}
                <span className="lrow-ach-top">
                  {isPerfect(game.achievements) && <PerfectMedal size={16} />}
                  <span className="lrow-ach-count">
                    {shown.unlocked}/{shown.total}
                  </span>
                </span>
                <span className="lrow-ach-bar" aria-hidden="true">
                  <span style={{ width: `${shown.percent}%` }} />
                </span>
              </>
            )}
          </span>
        )}
        <span className="lrow-saves">
          <Chip tone={health.tone} title={health.detail}>
            {health.label}
          </Chip>
        </span>
        {running ? (
          <button className="icon-btn lrow-play lrow-stop" tabIndex={tabbable ? 0 : -1} onClick={() => actions.stop(game)} aria-label={`Stop ${game.name}`} title={`Stop ${game.name}`}>
            <Icon name="stop" size={14} />
          </button>
        ) : (
          <button className="icon-btn lrow-play" tabIndex={tabbable ? 0 : -1} onClick={() => actions.play(game.id)} disabled={starting || busy} aria-label={`Play ${game.name}`} title={busy ? 'Wait for the backup to finish' : `Play ${game.name} (P)`}>
            {starting ? <Spinner /> : <Icon name="play" size={18} />}
          </button>
        )}
      </li>
    )
  },
  (a, b) => a.game === b.game && a.index === b.index && a.tabbable === b.tabbable && a.running === b.running && a.starting === b.starting && a.busy === b.busy && a.ach === b.ach && a.health.label === b.health.label && a.health.detail === b.health.detail
)

function GameList({ games, state, scroller, initialScroll, sort, reverse, onSort }: { games: Game[]; state: AppState; scroller: RefObject<HTMLElement | null>; initialScroll: number; sort: SortKey; reverse: boolean; onSort: (s: SortKey) => void }) {
  const actions = useGameActions()
  const launching = useLaunching()
  const list = useRef<HTMLDivElement>(null)
  const range = useVirtualRows({ scroller, list, count: games.length, rowHeight: LIST_ROW, overscan: 6, initialScroll })
  const [wantFocus, setWantFocus] = useState<number | null>(null)
  const [lastFocus, setLastFocus] = useState(0)
  const stop = tabStop(lastFocus, range.start, range.end)
  const ach = achievementsOn(state)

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
    <div
      className={`vlist${ach ? '' : ' no-ach'}`}
      role="table"
      aria-label={`${games.length} games`}
      onKeyDown={onKeyDown}
      onFocus={(e) => {
        const at = Number((e.target as HTMLElement).dataset.index ?? NaN)
        if (!Number.isNaN(at)) setLastFocus(at)
      }}
    >
      <div className="lhead" role="row">
        <span />
        {head('name', 'Name', 'lhead-name')}
        <span />
        {head('recent', 'Last played', 'lrow-played')}
        {head('playtime', 'Time played', 'lrow-time')}
        {ach && head('achievements', 'Achievements', 'lrow-ach')}
        <span className="lrow-saves" role="columnheader">
          Saves
        </span>
        <span />
      </div>
      <div ref={list} style={{ height: range.total }}>
        <ul className="rows" style={{ transform: `translateY(${range.offset}px)` }}>
          {games.slice(range.start, range.end).map((g, i) => (
            <ListRow key={g.id} game={g} index={range.start + i} tabbable={range.start + i === stop} running={state.running.includes(g.id)} starting={launching.includes(g.id)} busy={state.busy.includes(g.id)} health={saveHealth(g, state)} ach={ach} />
          ))}
        </ul>
      </div>
    </div>
  )
}

// ---- continue row ------------------------------------------------------------------------

const TILE_MIN = 212
const TILE_GAP = 12

/**
 * One short row of what you were playing, above the grid: like Steam's "Recent games", but a
 * single line that never pushes the library below the fold. As many tiles as fit (up to six);
 * the rest of the library is one scroll away in the grid. In the default (recently played) order
 * the grid carries on after this row's games, so it reports how many it shows.
 */
function ContinueRow({ games, state, onShown }: { games: Game[]; state: AppState; onShown: (count: number) => void }) {
  const actions = useGameActions()
  const launching = useLaunching()
  const now = useNow(30_000, games.some((g) => state.running.includes(g.id)))
  const row = useRef<HTMLUListElement>(null)
  const width = useWidth(row)
  // As many tiles as fit at their minimum width, never a partial one; the rest are in the grid below.
  const cols = width > 0 ? Math.max(2, Math.floor((width + TILE_GAP) / (TILE_MIN + TILE_GAP))) : games.length
  const shown = games.slice(0, cols)
  // Before paint, so the grid below never flashes the games this row already shows.
  useLayoutEffect(() => onShown(shown.length), [onShown, shown.length])
  return (
    <section className="continue" aria-labelledby="continue-head">
      <h2 id="continue-head" className="section-head">
        Continue
      </h2>
      <ul className="continue-row" ref={row} style={{ '--tiles': Math.min(cols, Math.max(shown.length, 3)) } as CSSProperties}>
        {shown.map((g) => {
          const running = state.running.includes(g.id)
          const starting = launching.includes(g.id)
          const session = running ? formatSession(state.runningSince?.[g.id], now) : null
          return (
            <li key={g.id} className={`tile${running ? ' is-running' : ''}`} onContextMenu={(e) => actions.menu(e, g)}>
              <button className="tile-open" onClick={() => actions.open(g.id)} aria-label={`${g.name}. ${playedLine(g, running)}.${g.playtimeSeconds >= 60 ? ` ${formatPlaytime(g.playtimeSeconds)}.` : ''}`}>
                <WideArt game={g} />
                <span className="tile-shade" aria-hidden="true" />
                <span className="tile-text" aria-hidden="true">
                  <span className="tile-name">{g.name}</span>
                  <span className="tile-sub">
                    {running && <Ember />}
                    {running
                      ? session && session !== 'just started'
                        ? `Running · ${session}`
                        : 'Running'
                      : g.playtimeSeconds >= 60
                        ? `${formatRelative(g.lastPlayedAt)} · ${formatPlaytime(g.playtimeSeconds)}`
                        : formatRelative(g.lastPlayedAt)}
                  </span>
                </span>
              </button>
              {!running && (
                <button className="tile-play" onClick={() => actions.play(g.id)} disabled={starting || state.busy.includes(g.id)} aria-label={`Play ${g.name}`} title={state.busy.includes(g.id) ? 'Wait for the backup to finish' : `Play ${g.name}`} tabIndex={-1}>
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
