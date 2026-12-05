import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { formatSession } from '../format'
import type { AppState, Game, SaveSuggestion } from '../types'
import type { GameTab } from './GameDetail'
import { ArtworkDialog, ConfirmDialog, EditGameDialog, ProtectSavesDialog } from './dialogs'
import { FloatingMenu, useToast, type MenuItem } from './ui'

/**
 * Everything that can be done to a game, from anywhere a game appears: the cover grid, the list,
 * the sidebar, the shelf, the game page and the right-click menu all call the same functions,
 * and the dialogs those actions need are rendered here once.
 */
export interface GameActions {
  /** `fromCover`: opened by pressing a cover in the grid, so that cover may grow into the page. `tab`: start on that tab. */
  open: (id: string, fromCover?: boolean, tab?: GameTab) => void
  /** `profile`: a launch profile's id; the game's own settings when left out. */
  play: (id: string, profile?: string) => void
  /** Asks first. */
  stop: (game: Game) => void
  backup: (game: Game) => Promise<void>
  toggleFavorite: (game: Game) => void
  edit: (game: Game) => void
  artwork: (game: Game) => void
  remove: (game: Game) => void
  openFolder: (game: Game) => void
  /**
   * Offer the detected save folders for games that were just added. Looks the folders up first and
   * only opens the dialog if at least one game has a suggestion. Resolves once that is decided.
   */
  protect: (games: Game[]) => Promise<void>
  /** Opens the right-click menu for a game at the pointer. */
  menu: (event: MouseEvent, game: Game) => void
}

const noop = () => undefined
const ActionsContext = createContext<GameActions>({
  open: noop, play: noop, stop: noop, backup: async () => undefined, toggleFavorite: noop, edit: noop, artwork: noop, remove: noop, openFolder: noop, protect: async () => undefined, menu: noop
})
const LaunchingContext = createContext<readonly string[]>([])

export const useGameActions = () => useContext(ActionsContext)
/** Ids of games whose launch has been requested and not yet confirmed. */
export const useLaunching = () => useContext(LaunchingContext)

export interface ProtectItem {
  /** The game as `addGame` returned it: it may not be in the app state yet. */
  game: Game
  suggestions: SaveSuggestion[]
}

type Dialog = { kind: 'edit' | 'artwork' | 'remove' | 'stop'; id: string } | { kind: 'protect'; items: ProtectItem[]; added: number }

export function GameActionsProvider({ state, onOpen, initialDialog, children }: { state: AppState; onOpen: (id: string, fromCover?: boolean, tab?: GameTab) => void; initialDialog?: Dialog; children: ReactNode }) {
  const notify = useToast()
  const [launching, setLaunching] = useState<string[]>([])
  const [dialog, setDialog] = useState<Dialog | null>(initialDialog ?? null)
  const [menu, setMenu] = useState<{ x: number; y: number; id: string; anchor: HTMLElement } | null>(null)
  const live = useRef({ state, onOpen, launching })
  live.current = { state, onOpen, launching }

  // A dialog asked for from outside (a development deep link).
  useEffect(() => {
    if (initialDialog) setDialog(initialDialog)
  }, [initialDialog])

  const actions = useMemo<GameActions>(() => {
    const guard = async (work: () => Promise<unknown>) => {
      try {
        await work()
      } catch (e) {
        notify('error', errorText(e))
      }
    }
    return {
      open: (id, fromCover, tab) => live.current.onOpen(id, fromCover, tab),
      play: (id, profile) => {
        if (live.current.launching.includes(id)) return
        setLaunching((l) => [...l, id])
        void guard(() => api.launchGame(id, profile)).finally(() => setLaunching((l) => l.filter((x) => x !== id)))
      },
      stop: (game) => setDialog({ kind: 'stop', id: game.id }),
      backup: (game) =>
        guard(async () => {
          const out = await api.backupNow(game.id)
          // "Queued" means the backup exists on this PC and is waiting for the destination: not a failure.
          notify(out.state === 'ok' ? 'ok' : out.state === 'error' ? 'error' : 'info', `${game.name}: ${out.message}`)
        }),
      toggleFavorite: (game) => void guard(() => api.setFavorite(game.id, !game.favorite)),
      edit: (game) => setDialog({ kind: 'edit', id: game.id }),
      artwork: (game) => setDialog({ kind: 'artwork', id: game.id }),
      remove: (game) => setDialog({ kind: 'remove', id: game.id }),
      openFolder: (game) => void guard(() => api.openGameFolder(game.id)),
      protect: async (games) => {
        const items: ProtectItem[] = []
        for (const game of games) {
          if (game.saveFolders.length > 0) continue
          try {
            const suggestions = [...(await api.suggestSaveFolders(game.id))].sort((a, b) => b.score - a.score)
            if (suggestions.length > 0) items.push({ game, suggestions })
          } catch {
            // No suggestions for this one; its page still offers "Add a save folder".
          }
        }
        // Nothing found for any of them: no dialog. A single new game simply shows its page.
        if (items.length > 0) setDialog({ kind: 'protect', items, added: games.length })
      },
      menu: (event, game) => {
        event.preventDefault()
        event.stopPropagation()
        // A keyboard-opened menu (Shift+F10) has no pointer position: anchor it to the element.
        const keyboard = event.clientX === 0 && event.clientY === 0
        const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
        setMenu({ x: keyboard ? box.left + 24 : event.clientX, y: keyboard ? box.top + 24 : event.clientY, id: game.id, anchor: event.currentTarget as HTMLElement })
      }
    }
  }, [notify])

  const closeMenu = useCallback(() => setMenu(null), [])
  const find = (id: string) => state.games.find((g) => g.id === id)
  const target = dialog && dialog.kind !== 'protect' ? find(dialog.id) : undefined
  const close = () => setDialog(null)

  const menuGame = menu ? find(menu.id) : undefined
  const menuItems = (game: Game): MenuItem[] => {
    const running = state.running.includes(game.id)
    const busy = state.busy.includes(game.id)
    const starting = launching.includes(game.id)
    const noBackup = game.saveFolders.length === 0 ? 'Add a save folder first' : running ? 'Close the game first' : busy ? 'Already working' : undefined
    return [
      running
        ? { key: 'stop', label: 'Stop', icon: 'stop', onSelect: () => actions.stop(game) }
        : { key: 'play', label: 'Play', icon: 'play', disabled: busy || starting, hint: busy ? 'Wait for the backup to finish' : undefined, onSelect: () => actions.play(game.id) },
      { key: 'open', label: 'Open game page', icon: 'grid', onSelect: () => actions.open(game.id) },
      { key: '---1', label: '', onSelect: noop },
      { key: 'backup', label: 'Back up now', icon: 'upload', disabled: noBackup !== undefined, hint: noBackup, onSelect: () => void actions.backup(game) },
      { key: 'fav', label: game.favorite ? 'Remove from favourites' : 'Add to favourites', icon: 'star', onSelect: () => actions.toggleFavorite(game) },
      { key: 'art', label: 'Artwork…', icon: 'image', onSelect: () => actions.artwork(game) },
      { key: 'edit', label: 'Edit…', icon: 'pencil', onSelect: () => actions.edit(game) },
      { key: 'folder', label: 'Open game folder', icon: 'folder', onSelect: () => actions.openFolder(game) },
      { key: '---2', label: '', onSelect: noop },
      {
        key: 'remove',
        label: 'Remove from library…',
        icon: 'trash',
        danger: true,
        disabled: running || busy,
        hint: running ? 'Close the game first' : busy ? 'Wait for the backup to finish' : undefined,
        onSelect: () => actions.remove(game)
      }
    ]
  }

  const session = target && dialog?.kind === 'stop' ? formatSession(state.runningSince?.[target.id], Date.now()) : null

  return (
    <ActionsContext.Provider value={actions}>
      <LaunchingContext.Provider value={launching}>
        {children}
        {menu && menuGame && <FloatingMenu x={menu.x} y={menu.y} label={menuGame.name} items={menuItems(menuGame)} anchor={menu.anchor} onClose={closeMenu} />}

        {dialog?.kind === 'edit' && target && <EditGameDialog game={target} onClose={close} />}
        {dialog?.kind === 'artwork' && target && <ArtworkDialog game={target} autoSearch={state.settings.autoArtwork} onClose={close} />}
        {dialog?.kind === 'remove' && target && (
          <ConfirmDialog
            title={`Remove ${target.name}?`}
            confirmLabel="Remove from library"
            workingLabel="Removing…"
            danger
            onClose={close}
            onConfirm={async () => {
              try {
                await api.removeGame(target.id)
                close()
              } catch (e) {
                notify('error', errorText(e))
              }
            }}
          >
            <p>This removes the game from Fireplace, along with its playtime record.</p>
            <p className="muted">The game’s files, its saves and any existing backups are not touched.</p>
          </ConfirmDialog>
        )}
        {dialog?.kind === 'stop' && target && (
          <ConfirmDialog
            title={`Stop ${target.name}?`}
            confirmLabel="Stop the game"
            workingLabel="Stopping…"
            danger
            onClose={close}
            onConfirm={async () => {
              try {
                await api.stopGame(target.id)
                close()
              } catch (e) {
                notify('error', errorText(e))
              }
            }}
          >
            <p>
              Fireplace will end the game and everything it started{session && session !== 'just started' ? `, ${session} into this session` : ''}. <strong>Anything the game has not saved is lost.</strong>
            </p>
            <p className="muted">Use this for a game that has hung or will not close. Playtime is recorded and the usual backup still runs.</p>
          </ConfirmDialog>
        )}
        {dialog?.kind === 'protect' && <ProtectSavesDialog items={dialog.items} added={dialog.added} onClose={close} />}
      </LaunchingContext.Provider>
    </ActionsContext.Provider>
  )
}
