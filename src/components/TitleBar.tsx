import { getCurrentWindow } from '@tauri-apps/api/window'
import { useEffect, useId, useState, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { cleanName } from '../lib/library'
import { EXIT_MS, useExitRef } from '../lib/motion'
import type { Game } from '../types'
import { Thumb } from './Cover'
import { Mark } from './Mark'
import { Icon } from './ui'

/**
 * How the bar should present itself:
 *  - 'custom': the window has no native frame (`decorations: false`); we draw the caption buttons
 *    and the bar is the drag region.
 *  - 'native': Windows is still drawing its own title bar (or the window API is not permitted);
 *    the bar stays as an app header with the mark and search, without caption buttons.
 */
type Chrome = 'custom' | 'native'

function useWindowChrome(): { chrome: Chrome; maximized: boolean } {
  const [chrome, setChrome] = useState<Chrome>('native')
  const [maximized, setMaximized] = useState(false)
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    const win = (() => {
      try {
        return getCurrentWindow()
      } catch {
        return null
      }
    })()
    if (!win) return
    // Any failure here (most likely: the window permissions are not granted) leaves us in 'native'.
    win
      .isDecorated()
      .then((decorated) => {
        if (!alive || decorated) return
        setChrome('custom')
        const sync = () =>
          win
            .isMaximized()
            .then((m) => alive && setMaximized(m))
            .catch(() => undefined)
        void sync()
        win
          .onResized(() => void sync())
          .then((fn) => {
            if (alive) unlisten = fn
            else fn()
          })
          .catch(() => undefined)
      })
      .catch(() => undefined)
    return () => {
      alive = false
      unlisten?.()
    }
  }, [])
  return { chrome, maximized }
}

function windowAction(action: 'minimize' | 'toggleMaximize' | 'close') {
  try {
    void getCurrentWindow()
      [action]()
      .catch(() => undefined)
  } catch {
    // Not running inside the desktop shell.
  }
}

interface TitleBarSearch {
  query: string
  onQuery: (q: string) => void
  onSubmit: () => void
  inputRef: RefObject<HTMLInputElement | null>
  gameCount: number
  /** Away from the library: the games that match, offered in a list under the field. On the library the grid filters instead. */
  results?: Game[]
  onPick: (id: string) => void
}

/**
 * The search field. On the library it filters the grid as you type; anywhere else it is a combobox
 * whose list of matching games opens under it (arrows move, Enter opens, Escape closes).
 */
function SearchBox({ search }: { search: TitleBarSearch }) {
  const listId = useId()
  const [focused, setFocused] = useState(false)
  const [dismissed, setDismissed] = useState(false)
  const [active, setActive] = useState(0)
  const { results, query } = search
  const open = results !== undefined && focused && !dismissed && query.trim() !== ''
  const popRef = useExitRef<HTMLDivElement>(EXIT_MS.menu)
  const optionId = (i: number) => `${listId}-${i}`

  const type = (q: string) => {
    search.onQuery(q)
    setDismissed(false)
    setActive(0)
  }
  const pick = (game: Game | undefined) => {
    if (!game) return
    setActive(0)
    search.onPick(game.id)
  }
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    const count = results?.length ?? 0
    if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && results && query.trim()) {
      e.preventDefault()
      if (!open) {
        setDismissed(false)
        return
      }
      if (count > 0) setActive((a) => (e.key === 'ArrowDown' ? (a + 1) % count : (a - 1 + count) % count))
    } else if (e.key === 'Escape') {
      e.preventDefault()
      if (open) setDismissed(true)
      else if (query) type('')
      else e.currentTarget.blur()
    } else if (e.key === 'Enter') {
      e.preventDefault()
      if (open) pick(results[Math.min(active, count - 1)])
      else if (!results) search.onSubmit()
    }
  }

  return (
    <div className="search-box">
      {/* Pressing anywhere on the field (the icon, the shortcut hint, the padding) puts the caret in it. */}
      <div
        className="search"
        onMouseDown={(e) => {
          if (e.target instanceof HTMLInputElement || (e.target as HTMLElement).closest('button')) return
          e.preventDefault()
          search.inputRef.current?.focus()
        }}
      >
        <Icon name="search" size={14} />
        <input
          ref={search.inputRef}
          type="text"
          role={results ? 'combobox' : 'searchbox'}
          aria-expanded={results ? open : undefined}
          aria-controls={open ? listId : undefined}
          aria-autocomplete={results ? 'list' : undefined}
          aria-activedescendant={open && results.length > 0 ? optionId(Math.min(active, results.length - 1)) : undefined}
          placeholder={search.gameCount === 1 ? 'Search your game' : search.gameCount > 1 ? `Search ${search.gameCount} games` : 'Search games'}
          value={query}
          onChange={(e) => type(e.target.value)}
          onKeyDown={onKeyDown}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          aria-label="Search games"
          aria-keyshortcuts="Control+F /"
          spellCheck={false}
          autoComplete="off"
        />
        {query ? (
          <button
            className="icon-btn icon-btn-small"
            aria-label="Clear search"
            onClick={() => {
              type('')
              search.inputRef.current?.focus()
            }}
          >
            <Icon name="x" size={13} />
          </button>
        ) : (
          <kbd className="search-key" aria-hidden="true">
            Ctrl F
          </kbd>
        )}
      </div>
      {open && (
        // Pressing in the list must not take focus from the field, or the list would close under the pointer.
        <div ref={popRef} className="search-pop" onMouseDown={(e) => e.preventDefault()}>
          {results.length === 0 ? (
            <p className="search-empty" role="status">
              No game by that name.
            </p>
          ) : (
            <ul id={listId} role="listbox" aria-label="Matching games">
              {results.map((game, i) => (
                <li
                  key={game.id}
                  id={optionId(i)}
                  role="option"
                  aria-selected={i === Math.min(active, results.length - 1)}
                  className="search-option"
                  onMouseMove={() => i !== active && setActive(i)}
                  onClick={() => pick(game)}
                  title={game.name}
                >
                  <Thumb game={game} />
                  <span className="search-option-name">{cleanName(game.name)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  )
}

interface Props {
  /** Left out on screens that have nothing to search: start-up, a start-up failure, first run. */
  search?: TitleBarSearch
  rail?: { collapsed: boolean; locked: boolean; onToggle: () => void }
  /** Backups at work (see BackgroundActivity): shown at the right end, before the caption buttons. */
  activity?: ReactNode
}

/**
 * The window's title bar. Every screen renders it, including the start-up and error screens, so a
 * frameless window can always be dragged, minimised and closed.
 */
export function TitleBar({ search, rail, activity }: Props) {
  const { chrome, maximized } = useWindowChrome()

  return (
    <header className={`titlebar titlebar-${chrome}`} data-tauri-drag-region>
      <div className="titlebar-lead" data-tauri-drag-region>
        {rail && (
          <button
            className="icon-btn titlebar-rail"
            onClick={rail.onToggle}
            disabled={rail.locked}
            aria-label={rail.collapsed ? 'Show the game list' : 'Hide the game list'}
            aria-pressed={!rail.collapsed}
            aria-keyshortcuts="Control+B"
            title={rail.locked ? 'Widen the window to show the game list' : rail.collapsed ? 'Show the game list (Ctrl+B)' : 'Hide the game list (Ctrl+B)'}
          >
            <Icon name="panel" />
          </button>
        )}
        {/* The mark and wordmark let pointer events through, so the whole lead area drags the window. */}
        <span className="brand" data-tauri-drag-region>
          <Mark size={18} />
          <span className="brand-name">Fireplace</span>
        </span>
      </div>

      <div className="titlebar-search" data-tauri-drag-region>
        {search && <SearchBox search={search} />}
      </div>

      <div className="titlebar-end" data-tauri-drag-region>
        {activity}
        {chrome === 'custom' && (
          // Pressing a caption button must not move focus: it would pull focus out of an open dialog,
          // blur (and so commit) a Settings field, or disarm a two-step confirmation.
          <div className="caption" onMouseDown={(e) => e.preventDefault()}>
            <button className="caption-btn" onClick={() => windowAction('minimize')} aria-label="Minimize" tabIndex={-1}>
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5h10" stroke="currentColor" strokeWidth="1" /></svg>
            </button>
            <button className="caption-btn" onClick={() => windowAction('toggleMaximize')} aria-label={maximized ? 'Restore' : 'Maximize'} tabIndex={-1}>
              {maximized ? (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M2.500 2.500V.5h7v7h-2M.5 2.500h7v7h-7z" fill="none" stroke="currentColor" strokeWidth="1" /></svg>
              ) : (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M.5.5h9v9h-9z" fill="none" stroke="currentColor" strokeWidth="1" /></svg>
              )}
            </button>
            <button className="caption-btn caption-close" onClick={() => windowAction('close')} aria-label="Close" tabIndex={-1}>
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 0l10 10M10 0L0 10" stroke="currentColor" strokeWidth="1" /></svg>
            </button>
          </div>
        )}
      </div>
    </header>
  )
}
