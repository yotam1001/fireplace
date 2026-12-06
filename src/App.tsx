import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { api, errorText } from './api'
import { pruneCoverCache, warmGamePage } from './components/Cover'
import { BackgroundActivity } from './components/BackgroundActivity'
import { AddGameDialog, ScanDialog } from './components/dialogs'
import { GameActionsProvider, useGameActions } from './components/GameActions'
import { GameDetail, type GameTab } from './components/GameDetail'
import { Library } from './components/Library'
import { LibraryFindings } from './components/LibraryFindings'
import { SpottedNoticeActions } from './components/Spotted'
import { Onboarding } from './components/Onboarding'
import { ProfilePage } from './components/ProfilePage'
import { SavesPage } from './components/SavesPage'
import { SettingsPage } from './components/SettingsPage'
import { Sidebar } from './components/Sidebar'
import { TitleBar } from './components/TitleBar'
import { Icon, ToastProvider, useAction, useGuard, useToast, withPicker } from './components/ui'
import { attentionCount, searchGames, sortGames, uploadingIds, visibleGames } from './lib/library'
import { useAppState } from './lib/appState'
import { getPrefs, setPrefs as writePrefs, usePrefs } from './lib/prefs'
import { noticeMessage, noticeTone, shownNotices } from './lib/notices'
import { retainProgress } from './lib/progress'
import type { AppState, Game, ScanCandidate } from './types'

export type View = { kind: 'library' } | { kind: 'game'; id: string } | { kind: 'saves' } | { kind: 'settings' } | { kind: 'profile' } | { kind: 'welcome' }

/** Development only: `?view=game:<name>&modal=edit&q=…&scroll=<id>&layout=list` opens the app in a given place. */
function devLink(): { view?: string; modal?: string; q?: string; scroll?: string; layout?: string; tab?: string } {
  if (!import.meta.env.DEV) return {}
  const p = new URLSearchParams(window.location.search)
  return { view: p.get('view') ?? undefined, modal: p.get('modal') ?? undefined, q: p.get('q') ?? undefined, scroll: p.get('scroll') ?? undefined, layout: p.get('layout') ?? undefined, tab: p.get('tab') ?? undefined }
}

/** True while the window is too narrow for the full game list, so the sidebar becomes a rail. */
function useNarrowWindow(): boolean {
  const [narrow, setNarrow] = useState(() => window.matchMedia('(max-width: 900px)').matches)
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 900px)')
    const on = () => setNarrow(mq.matches)
    mq.addEventListener('change', on)
    return () => mq.removeEventListener('change', on)
  }, [])
  return narrow
}

const reducedMotion = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches
/** The longest a game page waits for its art before it opens anyway, in ms. */
const WARM_WAIT_MS = 200

function Shell() {
  const { state, error } = useAppState()
  const guard = useGuard()
  const [prefs, setPrefs] = usePrefs()
  const [view, setView] = useState<View>({ kind: 'library' })
  const [query, setQuery] = useState('')
  const [adding, setAdding] = useState<string | null>(null)
  const [scanning, setScanning] = useState<string | null>(null)
  // A watched folder's new games, found already: the scan checklist opens with them instead of scanning again.
  const [scanPreset, setScanPreset] = useState<ScanCandidate[] | undefined>(undefined)
  const [morphId, setMorphId] = useState<string | null>(null)
  const [startDialog, setStartDialog] = useState<{ kind: 'edit' | 'artwork' | 'remove' | 'stop'; id: string } | undefined>(undefined)
  const [restoreOnOpen, setRestoreOnOpen] = useState(false)
  const [tabRequest, setTabRequest] = useState<{ tab: GameTab; n: number } | undefined>(undefined)
  const narrow = useNarrowWindow()
  const searchRef = useRef<HTMLInputElement>(null)
  const mainRef = useRef<HTMLElement>(null)
  const libraryScroll = useRef(0)
  const trail = useRef<View[]>([])
  const [started, setStarted] = useState(false)

  const games = useMemo(() => sortGames(state?.games ?? [], 'name'), [state?.games])
  const selected = view.kind === 'game' ? games.find((g) => g.id === view.id) : undefined
  const viewRef = useRef(view)
  viewRef.current = view
  const gamesRef = useRef(games)
  gamesRef.current = games
  // The latest move asked for. A move still waiting for its art is dropped when another is asked for.
  const moveSeq = useRef(0)
  const heading = useRef<View | null>(null)

  // Moving between places. Covers morph between the grid and the game page where the engine supports it.
  // `fromCover`: the game was opened by pressing its cover in the grid. Only then does a cover
  // travel into the page (and back out again); opening from the shelf, the sidebar or a menu
  // cross-fades, because no cover was under the pointer.
  const show = useCallback((next: View, fromCover = false) => {
    const seq = ++moveSeq.current
    heading.current = null
    const from = viewRef.current
    if (from.kind === 'library' && next.kind !== 'library') libraryScroll.current = mainRef.current?.scrollTop ?? 0
    const morph = next.kind === 'game' ? (fromCover ? next.id : null) : undefined
    const apply = () => {
      // Where we came from, for the new page's entrance (styles.css: no rise-in after a game page).
      // Set here, as the page is swapped, and never earlier: the page still showing would match the
      // entrance rule again and restart it from invisible, so a view transition would capture a
      // blank page and the cover would have nothing to grow from.
      if (mainRef.current) mainRef.current.dataset.from = from.kind
      if (morph !== undefined) setMorphId(morph)
      setView(next)
    }
    const involvesGame = next.kind === 'game' || from.kind === 'game'
    if (!involvesGame || reducedMotion() || typeof document.startViewTransition !== 'function') {
      apply()
      return
    }
    const start = () => {
      if (seq !== moveSeq.current) return
      heading.current = null
      if (morph !== undefined) flushSync(() => setMorphId(morph))
      // Opening a game, the page opens out from where it came from: the cover that was pressed, or,
      // from the sidebar's list or a menu, the middle of the library screen (never the sidebar).
      const root = document.documentElement
      const opening = next.kind === 'game'
      if (opening) {
        const cover = morph ? document.querySelector<HTMLElement>('.main [style*="game-cover"]') : null
        const box = (cover ?? mainRef.current)?.getBoundingClientRect()
        if (box) {
          root.style.setProperty('--vt-x', `${Math.round(box.left + box.width / 2)}px`)
          root.style.setProperty('--vt-y', `${Math.round(box.top + box.height / 2)}px`)
        }
        root.dataset.vt = 'open'
      }
      const transition = document.startViewTransition(() => flushSync(apply))
      if (opening) void transition.finished.finally(() => delete root.dataset.vt)
    }
    // Opening a game: get the art at the top of its page loaded and decoded first (briefly, at most),
    // so the transition captures the page with its banner or cover already drawn. Otherwise the
    // picture the cover morphs into is blank, or fades in while it moves, and the morph stutters.
    const game = next.kind === 'game' ? gamesRef.current.find((g) => g.id === next.id) : undefined
    if (!game) {
      start()
      return
    }
    heading.current = next
    let waited: number | undefined
    Promise.race([warmGamePage(game), new Promise<void>((done) => (waited = window.setTimeout(done, WARM_WAIT_MS)))]).then(() => {
      window.clearTimeout(waited)
      start()
    })
  }, [])

  const go = useCallback(
    (next: View, fromCover = false) => {
      const from = viewRef.current
      const same = (a: View) => a.kind === next.kind && (a.kind !== 'game' || (next.kind === 'game' && a.id === next.id))
      // Already there, or already on the way there (a second click while the page's art loads).
      if (same(from) || (heading.current && same(heading.current))) return
      if (from.kind !== 'welcome') trail.current = [...trail.current.slice(-20), from]
      show(next, fromCover)
    },
    [show]
  )
  const back = useCallback(() => {
    const from = viewRef.current
    if (from.kind === 'welcome' || from.kind === 'library') return
    const previous = trail.current.pop()
    show(previous ?? { kind: 'library' })
  }, [show])
  const openGame = useCallback(
    (id: string, fromCover?: boolean, tab?: GameTab) => {
      // An ordinary open starts on the Overview, whatever tab was last asked for.
      setTabRequest(tab ? { tab, n: Date.now() } : undefined)
      go({ kind: 'game', id }, fromCover)
    },
    [go]
  )

  useLayoutEffect(() => {
    if (mainRef.current) mainRef.current.scrollTop = view.kind === 'library' ? libraryScroll.current : 0
  }, [view])
  // The saved position is for this one return to the library. Once the library has mounted with it,
  // it is cleared, so nothing that re-renders or remounts later is handed a stale position.
  useEffect(() => {
    if (view.kind === 'library') libraryScroll.current = 0
  }, [view])

  useEffect(() => {
    if (!state || started) return
    const link = devLink()
    if (link.q) setQuery(link.q)
    if (link.layout === 'list' || link.layout === 'grid') setPrefs({ layout: link.layout })
    if (link.view) {
      const [kind, arg] = link.view.split(':')
      const wanted = arg?.toLowerCase() ?? ''
      const target = kind === 'game' ? (state.games.find((g) => g.id === arg) ?? state.games.find((g) => g.name.toLowerCase().includes(wanted))) : undefined
      if (target) {
        setView({ kind: 'game', id: target.id })
        if (link.modal === 'edit' || link.modal === 'remove' || link.modal === 'stop') setStartDialog({ kind: link.modal, id: target.id })
        if (link.modal === 'cover') setStartDialog({ kind: 'artwork', id: target.id })
        if (link.modal === 'restore') setRestoreOnOpen(true)
        if (link.tab === 'saves' || link.tab === 'achievements' || link.tab === 'activity') setTabRequest({ tab: link.tab, n: 1 })
      } else if (kind === 'saves' || kind === 'settings' || kind === 'profile' || kind === 'welcome' || kind === 'library') setView({ kind })
    } else if (!prefs.welcomed && state.games.length === 0) {
      setView({ kind: 'welcome' })
    }
    if (link.modal === 'add') setAdding('D:\\Games\\Hollow Lantern\\HollowLantern.exe')
    if (link.modal === 'scan') setScanning('D:\\Games\\')
    if (link.scroll) window.setTimeout(() => document.getElementById(link.scroll as string)?.scrollIntoView({ block: 'start' }), 900)
    setStarted(true)
  }, [state, started, prefs.welcomed, setPrefs])

  // The selected game was removed: fall back to the library. A game that has never been in the
  // state is different: it was added a moment ago and its state event has not arrived yet, so the
  // page waits for it instead of bouncing away.
  const known = useRef(new Set<string>())
  useEffect(() => {
    if (!state) return
    for (const g of state.games) known.current.add(g.id)
    if (view.kind === 'game' && !selected && known.current.has(view.id)) setView({ kind: 'library' })
  }, [state, view, selected])

  useEffect(() => {
    if (state) pruneCoverCache(state.games)
  }, [state?.games]) // eslint-disable-line react-hooks/exhaustive-deps
  // Progress is kept for anything still being worked on: held games and background uploads alike.
  useEffect(() => {
    if (state) retainProgress([...state.busy, ...uploadingIds(state)])
  }, [state]) // eslint-disable-line react-hooks/exhaustive-deps

  // Ctrl+F or "/" puts the caret in the search box. Alt+Left or the mouse's back button goes back.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // A closing dialog's fading copy has no role, so it does not hold the shortcuts.
      if (document.querySelector('.modal[role="dialog"]')) return
      if (e.altKey && !e.ctrlKey && !e.metaKey && e.key === 'ArrowLeft') {
        e.preventDefault()
        back()
        return
      }
      // Ctrl+B shows or hides the game list, as the title-bar button does.
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'b') {
        e.preventDefault()
        if (!window.matchMedia('(max-width: 900px)').matches) writePrefs({ railCollapsed: !getPrefs().railCollapsed })
        return
      }
      const t = e.target as HTMLElement | null
      const typing = t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement || Boolean(t?.isContentEditable)
      const find = (e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f'
      const slash = e.key === '/' && !e.ctrlKey && !e.metaKey && !e.altKey && !typing
      if (!find && !slash) return
      e.preventDefault()
      searchRef.current?.focus()
      searchRef.current?.select()
    }
    const onMouse = (e: MouseEvent) => {
      if (e.button !== 3 || document.querySelector('.modal[role="dialog"]')) return
      e.preventDefault()
      back()
    }
    window.addEventListener('keydown', onKey)
    window.addEventListener('mouseup', onMouse)
    return () => {
      window.removeEventListener('keydown', onKey)
      window.removeEventListener('mouseup', onMouse)
    }
  }, [back])

  if (error) {
    return (
      <div className="app app-plain">
        <TitleBar />
        <main className="main">
          <div className="boot boot-error" role="alert">
            <Icon name="alert" size={28} />
            <h1>Fireplace could not start</h1>
            <p>{error}</p>
          </div>
        </main>
      </div>
    )
  }
  if (!state) return <BootSkeleton />

  const addByExe = () =>
    guard(async () => {
      const exe = await withPicker(() => api.pickExe())
      if (exe) setAdding(exe)
    })
  const addByScan = () =>
    guard(async () => {
      const folder = await withPicker(() => api.pickFolder('Choose the folder that holds your games'))
      if (folder) {
        setScanPreset(undefined)
        setScanning(folder)
      }
    })
  const reviewFolder = (folder: string, candidates: ScanCandidate[]) => {
    setScanPreset(candidates)
    setScanning(folder)
  }

  // Away from the library, the search offers the matching games in a list under the field instead of
  // leaving the page; the sidebar there stays the whole library.
  const searchResults = view.kind === 'library' ? undefined : searchGames(games, query)
  const pickResult = (id: string) => {
    setQuery('')
    searchRef.current?.blur()
    openGame(id)
  }
  // On the library, Enter opens the first result as the library shows it (its filter and sort), then clears the search.
  const openFirstMatch = () => {
    if (!query.trim()) return
    const first = visibleGames(state.games, state, { filter: prefs.filter, sort: prefs.sort, reverse: prefs.sortReverse }, query)[0]
    if (!first) return
    setQuery('')
    searchRef.current?.blur()
    go({ kind: 'game', id: first.id })
  }

  const attention = attentionCount(state.games, state)
  const welcome = view.kind === 'welcome'
  const collapsed = prefs.railCollapsed || narrow

  return (
    <GameActionsProvider state={state} onOpen={openGame} initialDialog={startDialog}>
      <div className={`app${welcome ? ' app-plain' : ''}`}>
        <TitleBar
          search={welcome ? undefined : { query, onQuery: setQuery, onSubmit: openFirstMatch, inputRef: searchRef, gameCount: games.length, results: searchResults, onPick: pickResult }}
          rail={welcome ? undefined : { collapsed, locked: narrow, onToggle: () => setPrefs({ railCollapsed: !prefs.railCollapsed }) }}
          activity={
            welcome ? undefined : (
              <BackgroundActivity state={state} onOpen={openGame} />
            )
          }
        />
        {!welcome && <Sidebar games={games} state={state} view={view} query={view.kind === 'library' ? query : ''} collapsed={collapsed} attentionCount={attention} onNavigate={(v) => go(v)} onAddExe={addByExe} onScan={addByScan} />}
        <main className="main" ref={mainRef} tabIndex={-1}>
          <Notices state={state} onOpen={openGame} viewing={view.kind === 'game' ? view.id : null} />
          {view.kind === 'library' && <LibraryFindings state={state} onReview={reviewFolder} />}
          {view.kind === 'welcome' && (
            <Onboarding
              state={state}
              onAddExe={addByExe}
              onScan={addByScan}
              onFinish={() => {
                setPrefs({ welcomed: true })
                setView({ kind: 'library' })
              }}
            />
          )}
          {view.kind === 'library' && <Library games={state.games} state={state} query={query} onQuery={setQuery} scroller={mainRef} initialScroll={libraryScroll.current} morphId={morphId} onAddExe={addByExe} onScan={addByScan} />}
          {view.kind === 'game' && selected && <GameDetail key={selected.id} game={selected} state={state} morph={morphId === selected.id} onBack={back} onOpenSettings={() => go({ kind: 'settings' })} restoreOnOpen={restoreOnOpen} tabRequest={tabRequest} />}
          {view.kind === 'saves' && <SavesPage games={state.games} state={state} onOpenSettings={() => go({ kind: 'settings' })} />}
          {view.kind === 'settings' && <SettingsPage state={state} />}
          {view.kind === 'profile' && <ProfilePage games={state.games} state={state} />}
        </main>
        <Adding exePath={adding} folder={scanning} preset={scanPreset} watched={state.settings.watchedFolders} welcome={welcome} onDoneAdding={() => setAdding(null)} onDoneScanning={() => setScanning(null)} onOpen={openGame} />
      </div>
    </GameActionsProvider>
  )
}

/** The two ways in: one executable, or a scanned folder. Both dialogs offer each game's detected save folder themselves. */
function Adding(props: { exePath: string | null; folder: string | null; preset?: ScanCandidate[]; watched?: string[]; welcome: boolean; onDoneAdding: () => void; onDoneScanning: () => void; onOpen: (id: string) => void }) {
  return (
    <>
      {props.exePath && (
        <AddGameDialog
          exePath={props.exePath}
          onClose={props.onDoneAdding}
          onAdded={(game: Game) => {
            props.onDoneAdding()
            // During first run, stay in the flow; otherwise go straight to the new game.
            if (!props.welcome) props.onOpen(game.id)
          }}
        />
      )}
      {props.folder && (
        <ScanDialog
          folder={props.folder}
          preset={props.preset}
          watched={props.watched}
          onClose={props.onDoneScanning}
          onImported={() => props.onDoneScanning()}
        />
      )}
    </>
  )
}

/** Things the app did by itself that the user should be told once (a restore it recovered, a session it closed out). */
function Notices({ state, onOpen, viewing }: { state: AppState; onOpen: (id: string) => void; viewing: string | null }) {
  const notify = useToast()
  // A ready update is announced by the title bar's update button alone (one call to action, not two).
  // A shortcut start held back for a newer save on another PC: open the game and ask about that save, as
  // Play does. Asked straight from what the backend found: looking again could fail and start the game unasked.
  const actions = useGameActions()
  const live = useRef({ onOpen, offerNewer: actions.offerNewer })
  live.current = { onOpen, offerNewer: actions.offerNewer }
  useEffect(() => {
    const stop = api.onPlayHeld(({ gameId, newer }) => {
      live.current.onOpen(gameId)
      live.current.offerNewer(gameId, newer)
    })
    return () => void stop.then((f) => f())
  }, [])
  const notices = shownNotices(state.notices ?? [], viewing)
  if (notices.length === 0) return null
  return (
    <div className="app-notices">
      {notices.map((n) => {
        const game = n.gameId ? state.games.find((g) => g.id === n.gameId) : undefined
        const tone = noticeTone(n.kind)
        return (
          <div key={n.id} className={`notice notice-${tone}`} role={tone === 'error' ? 'alert' : 'status'}>
            <Icon name={tone === 'info' ? 'history' : 'alert'} size={18} />
            <div className="notice-body">
              {game && <strong>{game.name}</strong>}
              <p>{noticeMessage(n, state)}</p>
              {n.detail && <p className="notice-detail">{n.detail}</p>}
            </div>
            <div className="notice-action">
              {n.kind === 'restoreRecoveryFailed' && n.gameId && <AbandonRestore gameId={n.gameId} />}
              {n.kind === 'savesSpotted' && game && <SpottedNoticeActions game={game} state={state} />}
              {n.kind === 'newerSaveHeld' && game && (
                <HeldPlayButton gameId={game.id} />
              )}
              {game && game.id !== viewing && (
                <button className="btn btn-small" onClick={() => onOpen(game.id)}>
                  Open
                </button>
              )}
              <button className="icon-btn" aria-label="Dismiss" onClick={() => void api.dismissNotice(n.id).catch((e) => notify('error', errorText(e)))}>
                <Icon name="x" />
              </button>
            </div>
          </div>
        )
      })}
    </div>
  )
}

/**
 * The way out when an interrupted restore cannot be undone: keep the saves as they are now and set the older
 * files aside. It asks twice, because the game stays held until one or the other happens.
 */
function AbandonRestore({ gameId }: { gameId: string }) {
  const notify = useToast()
  const [armed, setArmed] = useState(false)
  const [abandon, working] = useAction(async () => {
    const folders = await api.abandonInterruptedRestore(gameId)
    notify('info', folders.length > 0 ? `Kept the current saves. The older files are in ${folders.join(', ')}` : 'Kept the current saves.')
  })
  const run = async () => {
    if (!armed) {
      setArmed(true)
      return
    }
    await abandon()
    setArmed(false)
  }
  return (
    <button className="btn btn-small" disabled={working} onClick={() => void run()} onBlur={() => setArmed(false)}>
      {working ? 'Working…' : armed ? 'Confirm: keep saves as they are' : 'Keep current saves'}
    </button>
  )
}

/** The window's shape while the first state loads, so nothing jumps when it arrives. */
function BootSkeleton() {
  return (
    <div className="app app-boot" aria-busy="true">
      <span className="sr-only" role="status">
        Loading your library
      </span>
      <TitleBar />
      <aside className="sidebar">
        <div className="boot-rows">
          {Array.from({ length: 9 }, (_, i) => (
            <span key={i} className="skeleton" style={{ width: `${88 - ((i * 37) % 45)}%` }} />
          ))}
        </div>
      </aside>
      <main className="main">
        <div className="page">
          <div className="skeleton boot-continue" />
          <div className="boot-grid">
            {Array.from({ length: 12 }, (_, i) => (
              <span key={i} className="skeleton boot-card" />
            ))}
          </div>
        </div>
      </main>
    </div>
  )
}

export function App() {
  return (
    <ToastProvider>
      <Shell />
    </ToastProvider>
  )
}

/**
 * "Play…" on a start held back for a newer save on another PC. The newer save is looked for again
 * here, and strictly: if that look fails the game is not started (Play would treat a failed look as
 * "nothing newer"), so the hold can never turn into starting over the newer save unasked.
 */
function HeldPlayButton({ gameId }: { gameId: string }) {
  const actions = useGameActions()
  const notify = useToast()
  const [busy, setBusy] = useState(false)
  const go = async () => {
    setBusy(true)
    try {
      const newer = await api.checkNewerSave(gameId)
      if (newer) actions.offerNewer(gameId, newer)
      else actions.play(gameId)
    } catch (e) {
      notify('error', `Could not check for a newer save, so the game was not started: ${errorText(e)}`)
    } finally {
      setBusy(false)
    }
  }
  return (
    <button className="btn btn-small btn-primary" onClick={() => void go()} disabled={busy}>
      Play…
    </button>
  )
}
