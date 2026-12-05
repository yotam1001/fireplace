import { getCurrentWindow } from '@tauri-apps/api/window'
import { useEffect, useState, type ReactNode, type RefObject } from 'react'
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

export interface TitleBarSearch {
  query: string
  onQuery: (q: string) => void
  onSubmit: () => void
  inputRef: RefObject<HTMLInputElement | null>
  gameCount: number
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
        {search && (
          // Pressing anywhere on the field (the icon, the shortcut hint, the padding) puts the caret in it.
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
              role="searchbox"
              placeholder={search.gameCount === 1 ? 'Search your game' : search.gameCount > 1 ? `Search ${search.gameCount} games` : 'Search games'}
              value={search.query}
              onChange={(e) => search.onQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  e.preventDefault()
                  if (search.query) search.onQuery('')
                  else e.currentTarget.blur()
                } else if (e.key === 'Enter') {
                  e.preventDefault()
                  search.onSubmit()
                }
              }}
              aria-label="Search games"
              aria-keyshortcuts="Control+F /"
              spellCheck={false}
              autoComplete="off"
            />
            {search.query ? (
              <button
                className="icon-btn icon-btn-small"
                aria-label="Clear search"
                onClick={() => {
                  search.onQuery('')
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
        )}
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
