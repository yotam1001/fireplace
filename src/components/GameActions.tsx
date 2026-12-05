import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { formatSession } from '../format'
import type { AppState, Game, NewerSave, ShortcutPlace } from '../types'
import type { GameTab } from './GameDetail'
import { ArtworkDialog, ConfirmDialog, EditGameDialog } from './dialogs'
import { formatDateTime, formatRelative } from '../format'
import { progressFraction, progressText, useProgress } from '../lib/progress'
import { FloatingMenu, Icon, Modal, Spinner, Working, useGuard, useToast, type MenuItem } from './ui'

/**
 * Everything that can be done to a game, from anywhere a game appears: the cover grid, the list,
 * the sidebar, the shelf, the game page and the right-click menu all call the same functions,
 * and the dialogs those actions need are rendered here once.
 */
interface GameActions {
  /** `fromCover`: opened by pressing a cover in the grid, so that cover may grow into the page. `tab`: start on that tab. */
  open: (id: string, fromCover?: boolean, tab?: GameTab) => void
  /** `profile`: a launch profile's id; the game's own settings when left out. */
  play: (id: string, profile?: string) => void
  /** Ask about a newer save already found on another PC (a shortcut start held for it), then play. */
  offerNewer: (id: string, newer: NewerSave) => void
  /** Asks first. */
  stop: (game: Game) => void
  backup: (game: Game) => Promise<void>
  toggleFavorite: (game: Game) => void
  edit: (game: Game) => void
  artwork: (game: Game) => void
  remove: (game: Game) => void
  openFolder: (game: Game) => void
  /** A desktop or Start menu shortcut that starts the game through Fireplace. Only for a game with an .exe. */
  shortcut: (game: Game, place: ShortcutPlace) => void
  /**
   * Opens the right-click menu for a game at the pointer. `onPage`: opened on the game's own page,
   * whose action bar already has Play, Back up now and the favourite star, so the menu leaves them out.
   */
  menu: (event: MouseEvent, game: Game, onPage?: boolean) => void
}

const noop = () => undefined
const ActionsContext = createContext<GameActions>({
  open: noop, play: noop, offerNewer: noop, stop: noop, backup: async () => undefined, toggleFavorite: noop, edit: noop, artwork: noop, remove: noop, openFolder: noop, shortcut: noop, menu: noop
})
const LaunchingContext = createContext<readonly string[]>([])

export const useGameActions = () => useContext(ActionsContext)
/** Ids of games whose launch has been requested and not yet confirmed. */
export const useLaunching = () => useContext(LaunchingContext)

type Dialog =
  | { kind: 'edit' | 'artwork' | 'remove' | 'stop' | 'noexe'; id: string }
  | { kind: 'newer'; id: string; newer: NewerSave; profile?: string }

export function GameActionsProvider({ state, onOpen, initialDialog, children }: { state: AppState; onOpen: (id: string, fromCover?: boolean, tab?: GameTab) => void; initialDialog?: Dialog; children: ReactNode }) {
  const notify = useToast()
  const guard = useGuard()
  const [launching, setLaunching] = useState<string[]>([])
  const [dialog, setDialog] = useState<Dialog | null>(initialDialog ?? null)
  const [menu, setMenu] = useState<{ x: number; y: number; id: string; anchor: HTMLElement; onPage: boolean } | null>(null)
  const live = useRef({ state, onOpen, launching })
  live.current = { state, onOpen, launching }

  // A dialog asked for from outside (a development deep link).
  useEffect(() => {
    if (initialDialog) setDialog(initialDialog)
  }, [initialDialog])

  const actions = useMemo<GameActions>(() => {
    return {
      open: (id, fromCover, tab) => live.current.onOpen(id, fromCover, tab),
      play: (id, profile) => {
        if (live.current.launching.includes(id)) return
        const game = live.current.state.games.find((g) => g.id === id)
        // Set up from its backups alone: there is nothing to start yet.
        if (game && !game.exePath && !profile) {
          setDialog({ kind: 'noexe', id })
          return
        }
        setLaunching((l) => [...l, id])
        void guard(async () => {
          // A newer save made on another PC is offered first (answered from a recent listing, or given
          // up on after a moment, so Play is never held up for long). Never restored without asking.
          if (game && game.saveFolders.length > 0) {
            const newer = await api.checkNewerSave(id).catch(() => null)
            if (newer) {
              setDialog({ kind: 'newer', id, newer, profile })
              return
            }
          }
          await api.launchGame(id, profile)
        }).finally(() => setLaunching((l) => l.filter((x) => x !== id)))
      },
      offerNewer: (id, newer) => setDialog({ kind: 'newer', id, newer }),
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
      shortcut: (game, place) =>
        void guard(async () => {
          await api.createShortcut(game.id, place)
          notify('ok', `${place === 'desktop' ? 'Shortcut created on the desktop' : 'Added to the Start menu'}. It starts ${game.name} through Fireplace, so play is timed and saves are backed up.`)
        }),
      menu: (event, game, onPage = false) => {
        event.preventDefault()
        event.stopPropagation()
        // A keyboard-opened menu (Shift+F10) has no pointer position: anchor it to the element.
        const keyboard = event.clientX === 0 && event.clientY === 0
        const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
        setMenu({ x: keyboard ? box.left + 24 : event.clientX, y: keyboard ? box.top + 24 : event.clientY, id: game.id, anchor: event.currentTarget as HTMLElement, onPage })
      }
    }
  }, [notify, guard])

  const closeMenu = useCallback(() => setMenu(null), [])
  const find = (id: string) => state.games.find((g) => g.id === id)
  const target = dialog ? find(dialog.id) : undefined
  const close = () => setDialog(null)

  const menuGame = menu ? find(menu.id) : undefined
  const menuItems = (game: Game, onPage: boolean): MenuItem[] => {
    const running = state.running.includes(game.id)
    const busy = state.busy.includes(game.id)
    const starting = launching.includes(game.id)
    const noBackup = game.saveFolders.length === 0 ? 'Add a save folder first' : running ? 'Close the game first' : busy ? 'Already working' : undefined
    const elsewhere: MenuItem[] = onPage
      ? []
      : [
          running
            ? { key: 'stop', label: 'Stop', icon: 'stop', onSelect: () => actions.stop(game) }
            : { key: 'play', label: 'Play', icon: 'play', disabled: busy || starting, hint: busy ? 'Wait for the backup to finish' : undefined, onSelect: () => actions.play(game.id) },
          { key: 'open', label: 'Open game page', icon: 'grid', onSelect: () => actions.open(game.id) },
          { key: '---1', label: '', onSelect: noop },
          { key: 'backup', label: 'Back up now', icon: 'upload', disabled: noBackup !== undefined, hint: noBackup, onSelect: () => void actions.backup(game) },
          { key: 'fav', label: game.favorite ? 'Remove from favourites' : 'Add to favourites', icon: 'star', onSelect: () => actions.toggleFavorite(game) }
        ]
    return [
      ...elsewhere,
      { key: 'art', label: 'Artwork…', icon: 'image', onSelect: () => actions.artwork(game) },
      { key: 'edit', label: 'Edit…', icon: 'pencil', onSelect: () => actions.edit(game) },
      // Set up from its backups alone (New PC setup): there is no game folder yet.
      ...(game.exePath
        ? [
            { key: 'folder', label: 'Open game folder', icon: 'folder' as const, onSelect: () => actions.openFolder(game) },
            { key: '---s', label: '', onSelect: noop },
            { key: 'desktop', label: 'Create desktop shortcut', onSelect: () => actions.shortcut(game, 'desktop') },
            { key: 'start', label: 'Add to Start menu', onSelect: () => actions.shortcut(game, 'startMenu') }
          ]
        : []),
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
        {menu && menuGame && <FloatingMenu x={menu.x} y={menu.y} label={menuGame.name} items={menuItems(menuGame, menu.onPage)} anchor={menu.anchor} onClose={closeMenu} />}

        {dialog?.kind === 'edit' && target && <EditGameDialog game={target} onClose={close} />}
        {dialog?.kind === 'artwork' && target && <ArtworkDialog game={target} autoSearch={state.settings.autoArtwork} onClose={close} />}
        {dialog?.kind === 'remove' && target && (
          <ConfirmDialog
            title={`Remove ${target.name}?`}
            confirmLabel="Remove from library"
            workingLabel="Removing…"
            danger
            onClose={close}
            onConfirm={() => api.removeGame(target.id)}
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
            onConfirm={() => api.stopGame(target.id)}
          >
            <p>
              Fireplace will end the game and everything it started{session && session !== 'just started' ? `, ${session} into this session` : ''}. <strong>Anything the game has not saved is lost.</strong>
            </p>
            <p className="muted">Use this for a game that has hung or will not close. Playtime is recorded and the usual backup still runs.</p>
          </ConfirmDialog>
        )}
        {dialog?.kind === 'newer' && target && (
          <NewerSaveDialog
            game={target}
            newer={dialog.newer}
            destinationName={state.settings.destination === 'gdrive' ? 'Google Drive' : 'the backup folder'}
            onClose={close}
            onPlay={async (restoreFirst) => {
              try {
                if (restoreFirst) {
                  const out = await api.restoreBackup(target.id, dialog.newer.backup.id, true)
                  notify('ok', `Restored the save from ${dialog.newer.machineName}. ${out.safetyMessage}`)
                }
                close()
                setLaunching((l) => [...l, target.id])
                await api.launchGame(target.id, dialog.profile)
              } catch (e) {
                notify('error', errorText(e))
              } finally {
                setLaunching((l) => l.filter((x) => x !== target.id))
              }
            }}
          />
        )}
        {dialog?.kind === 'noexe' && target && (
          // Confirming swaps this dialog for the editor, so the close that follows must leave that open.
          <ConfirmDialog title="Choose the game’s executable first" confirmLabel="Edit game…" onClose={() => setDialog((d) => (d?.kind === 'noexe' ? null : d))} onConfirm={() => setDialog({ kind: 'edit', id: target.id })}>
            <p>{target.name} was set up from its backups, so Fireplace does not know yet which program starts it.</p>
            <p className="muted">Its saves are backed up and can be restored meanwhile.</p>
          </ConfirmDialog>
        )}
      </LaunchingContext.Provider>
    </ActionsContext.Provider>
  )
}

/** "Just now" / "Yesterday" read lower-case mid-sentence. */
const lowerStart = (relative: string) => (relative === 'Just now' || relative === 'Yesterday' ? relative.toLowerCase() : relative)

/** Before Play: the newest backup came from another PC after the saves here last changed. */
function NewerSaveDialog({ game, newer, destinationName, onClose, onPlay }: { game: Game; newer: NewerSave; destinationName: string; onClose: () => void; onPlay: (restoreFirst: boolean) => Promise<void> }) {
  const [busy, setBusy] = useState<'restore' | 'play' | null>(null)
  const progress = useProgress(game.id)
  const go = async (restoreFirst: boolean) => {
    if (busy) return
    setBusy(restoreFirst ? 'restore' : 'play')
    await onPlay(restoreFirst)
    setBusy(null)
  }
  return (
    <Modal
      title={`A newer save is on ${newer.machineName}`}
      subtitle={game.name}
      size="small"
      busy={busy !== null}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose} disabled={busy !== null}>
            Cancel
          </button>
          <button className="btn" onClick={() => void go(false)} disabled={busy !== null}>
            {busy === 'play' && <Spinner />}
            Play anyway
          </button>
          <button className="btn btn-primary" onClick={() => void go(true)} disabled={busy !== null} data-autofocus>
            {busy === 'restore' && <Spinner />}
            {busy === 'restore' ? 'Restoring…' : 'Restore it first'}
          </button>
        </>
      }
    >
      <p>
        {newer.machineName} backed up {game.name} {lowerStart(formatRelative(newer.backup.createdAt))} (<strong>{formatDateTime(newer.backup.createdAt)}</strong>), after the saves on this PC last changed.
      </p>
      <div className="safety">
        <Icon name="shield" size={18} />
        <p>Restoring backs up the saves on this PC first, so playing on from them stays possible. Nothing is restored unless you choose to.</p>
      </div>
      {busy === 'restore' && <Working label={progress ? progressText(progress, destinationName) : 'Backing up the saves on this PC first, then restoring…'} fraction={progress ? progressFraction(progress) : null} />}
    </Modal>
  )
}
