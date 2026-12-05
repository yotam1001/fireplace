import { useEffect, useState } from 'react'
import { api, errorText } from '../api'
import { formatDateTime, formatRelative } from '../format'
import type { Game, RestorableGame } from '../types'
import { Icon, Modal, Spinner, Working, useToast, withPicker } from './ui'

type RowState = { phase: 'new' } | { phase: 'adding' } | { phase: 'added'; game: Game } | { phase: 'restoring'; game: Game } | { phase: 'restored'; game: Game; files: number }

/**
 * Setting up a new PC: the games the backup destination holds that are not in the library. Each can be
 * added back (with its executable, or "saves only" until one is chosen), gets its save folders from what
 * the backups record, and is then restored with the normal, safe restore.
 */
export function RestorableGamesDialog({ found, destinationName, onClose }: { found: RestorableGame[]; destinationName: string; onClose: () => void }) {
  const notify = useToast()
  const [rows, setRows] = useState<Record<string, RowState>>({})
  const busy = Object.values(rows).some((r) => r.phase === 'adding' || r.phase === 'restoring')
  const set = (key: string, next: RowState) => setRows((prev) => ({ ...prev, [key]: next }))

  const add = async (g: RestorableGame, pickExe: boolean) => {
    let exePath = ''
    if (pickExe) {
      const picked = await withPicker(api.pickExe).catch(() => null)
      if (!picked) return
      exePath = picked
    }
    set(g.backupKey, { phase: 'adding' })
    try {
      const game = await api.adoptGame({ backupKey: g.backupKey, name: g.name, exePath, folders: g.folders.map((f) => f.stored) })
      set(g.backupKey, { phase: 'added', game })
    } catch (e) {
      notify('error', errorText(e))
      set(g.backupKey, { phase: 'new' })
    }
  }

  const restore = async (g: RestorableGame, game: Game) => {
    set(g.backupKey, { phase: 'restoring', game })
    try {
      const out = await api.restoreBackup(game.id, g.latest.id, true)
      set(g.backupKey, { phase: 'restored', game, files: out.filesWritten })
    } catch (e) {
      notify('error', errorText(e))
      set(g.backupKey, { phase: 'added', game })
    }
  }

  return (
    <Modal title="Games backed up from another PC" subtitle={`In ${destinationName}, not in this library yet`} size="wide" busy={busy} onClose={onClose} footer={<button className="btn" onClick={onClose} disabled={busy}>Done</button>}>
      <ul className="found-list">
        {found.map((g) => {
          const row = rows[g.backupKey] ?? { phase: 'new' }
          const game = 'game' in row ? row.game : null
          // Shown as the backups record them (%APPDATA%\…); the full path is in the tooltip.
          const folders = g.folders.filter((f) => f.path || game)
          const unknown = g.folders.filter((f) => !f.path).length
          return (
            <li key={g.backupKey} className="found-row">
              <div className="found-main">
                <strong>{g.name}</strong>
                <span className="muted small">
                  {g.backupCount} {g.backupCount === 1 ? 'backup' : 'backups'} · latest {formatRelative(g.latest.createdAt)}
                  {g.latest.machine?.name ? ` on ${g.latest.machine.name}` : ''} · {g.latest.fileCount} {g.latest.fileCount === 1 ? 'file' : 'files'}
                </span>
                {g.folders.length === 0 ? (
                  <span className="muted small">Older backups only: add the game, then choose its save folder on its page.</span>
                ) : (
                  <ul className="found-folders">
                    {folders.map((f) => (
                      <li key={f.stored} title={f.path ?? undefined}>
                        <Icon name="folder" size={13} />
                        <span className="mono path">{f.stored}</span>
                      </li>
                    ))}
                    {!game && unknown > 0 && (
                      <li className="muted small">
                        {unknown === 1 ? 'One folder is' : `${unknown} folders are`} inside the game’s own folder: choose its executable to restore {unknown === 1 ? 'it' : 'them'} too.
                      </li>
                    )}
                  </ul>
                )}
              </div>
              <div className="found-actions">
                {row.phase === 'new' && (
                  <>
                    <button className="btn btn-small" onClick={() => void add(g, false)} disabled={busy} title="Add it now and choose the executable later">
                      Saves only
                    </button>
                    <button className="btn btn-small btn-primary" onClick={() => void add(g, true)} disabled={busy}>
                      Choose executable…
                    </button>
                  </>
                )}
                {row.phase === 'adding' && (
                  <span className="found-status">
                    <Spinner /> Adding…
                  </span>
                )}
                {row.phase === 'added' && game && (
                  game.saveFolders.length > 0 ? (
                    <button className="btn btn-small btn-primary" onClick={() => void restore(g, game)} disabled={busy} title={`Restore the backup from ${formatDateTime(g.latest.createdAt)}`}>
                      Restore latest backup
                    </button>
                  ) : (
                    <span className="found-status">Added · set its save folder on its page</span>
                  )
                )}
                {row.phase === 'restoring' && (
                  <span className="found-status">
                    <Spinner /> Restoring…
                  </span>
                )}
                {row.phase === 'restored' && (
                  <span className="found-status is-done">
                    <Icon name="check" size={14} /> Restored {row.files} {row.files === 1 ? 'file' : 'files'}
                  </span>
                )}
              </div>
            </li>
          )
        })}
      </ul>
      <div className="safety">
        <Icon name="shield" size={18} />
        <p>Restoring writes only into the save folders listed. If any of them already holds files, those are backed up first, and the restore can be undone.</p>
      </div>
    </Modal>
  )
}

/**
 * "N games are backed up in Google Drive but not on this PC." Looks once when shown (one listing of the
 * backup folder), and offers the dialog above. Says nothing when there is nothing to set up.
 */
export function FoundBackups({ destinationName, quiet = false }: { destinationName: string; /** Only a link when nothing was found yet. */ quiet?: boolean }) {
  const [found, setFound] = useState<RestorableGame[] | null>(null)
  const [looking, setLooking] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const [open, setOpen] = useState(false)

  const look = async () => {
    setLooking(true)
    setProblem(null)
    try {
      setFound(await api.findRestorableGames())
    } catch (e) {
      setProblem(errorText(e))
    } finally {
      setLooking(false)
    }
  }

  useEffect(() => {
    if (!quiet) void look()
  }, [quiet])

  if (found === null) {
    if (!quiet) return looking ? <Working label={`Looking for games backed up in ${destinationName}…`} /> : null
    return (
      <p className="found-link">
        <button className="link" onClick={() => void look()} disabled={looking}>
          {looking ? 'Looking…' : 'Set up games backed up from another PC'}
        </button>
        {problem && <span className="field-error"> {problem}</span>}
      </p>
    )
  }
  if (found.length === 0) return quiet ? <p className="found-link muted small">No other games are backed up in {destinationName}.</p> : null
  return (
    <>
      <div className="found-card">
        <Icon name="monitor" size={20} />
        <p>
          <strong>
            {found.length} {found.length === 1 ? 'game is' : 'games are'} backed up in {destinationName}
          </strong>{' '}
          but not in this library: {found.slice(0, 3).map((g) => g.name).join(', ')}
          {found.length > 3 ? ` and ${found.length - 3} more` : ''}.
        </p>
        <button className="btn btn-primary" onClick={() => setOpen(true)}>
          Set them up
        </button>
      </div>
      {open && (
        <RestorableGamesDialog
          found={found}
          destinationName={destinationName}
          onClose={() => {
            setOpen(false)
            void look()
          }}
        />
      )}
    </>
  )
}
