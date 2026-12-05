import { useEffect, useId, useRef, useState } from 'react'
import { api } from '../api'
import { formatBytes } from '../format'
import { activitySummary, describeFlush, destinationUsable } from '../lib/library'
import { progressFraction, progressText, useProgress } from '../lib/progress'
import type { AppState, Game } from '../types'
import { EXIT_MS, useExitRef } from '../lib/motion'
import { Thumb } from './Cover'
import { Icon, Spinner, useAction, useToast } from './ui'

/**
 * Backups at work, in the title bar: like Steam's downloads, a small indicator that is only there
 * while something is being backed up or uploaded, is waiting to upload, or failed. Pressing it
 * opens what is going on, with Retry for the waiting queue. Everything comes from the app's state.
 */
/** "Retry now" for the upload queue, with what came of it as a toast. */
export function useRetryUploads(state: AppState): [retry: () => Promise<void>, retrying: boolean] {
  const notify = useToast()
  return useAction(async () => {
    const report = await api.retryUploads()
    const name = (key: string) => state.games.find((g) => g.backupKey === key)?.name ?? key
    const { kind, text } = describeFlush(report, destinationUsable(state), name)
    notify(kind, text)
  })
}

export function BackgroundActivity({ state, onOpen }: { state: AppState; onOpen: (id: string) => void }) {
  const [open, setOpen] = useState(false)
  const [retry, retrying] = useRetryUploads(state)
  const wrap = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const panelRef = useExitRef(EXIT_MS.menu, panel)
  const panelId = useId()
  const { active, waiting, failed, pending } = activitySummary(state)
  const shown = active.length > 0 || pending > 0 || waiting.length > 0 || failed.length > 0
  const usable = destinationUsable(state)
  const where = state.settings.destination === 'gdrive' ? 'Google Drive' : 'the backup folder'

  // Nothing left to show: close, so it does not reopen by itself the next time work starts.
  useEffect(() => {
    if (!shown) setOpen(false)
  }, [shown])

  useEffect(() => {
    if (!open) return
    const onDown = (e: PointerEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false)
    }
    document.addEventListener('pointerdown', onDown, true)
    panel.current?.querySelector<HTMLElement>('button:not(:disabled)')?.focus()
    return () => document.removeEventListener('pointerdown', onDown, true)
  }, [open])

  if (!shown) return null

  const go = (id: string) => {
    setOpen(false)
    onOpen(id)
  }

  const tone = failed.length > 0 ? 'error' : active.length > 0 ? 'active' : 'waiting'
  const count = active.length > 0 ? active.length : pending || waiting.length || failed.length
  const summary = [
    active.length > 0 ? `${active.length} ${active.length === 1 ? 'game is' : 'games are'} being backed up or uploaded` : null,
    pending > 0 ? `${pending} ${pending === 1 ? 'backup is' : 'backups are'} waiting to upload` : null,
    failed.length > 0 ? `${failed.length} ${failed.length === 1 ? 'backup' : 'backups'} failed` : null
  ]
    .filter(Boolean)
    .join(', ')

  return (
    <div
      className="bg-activity"
      ref={wrap}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && open) {
          e.preventDefault()
          e.stopPropagation()
          setOpen(false)
          trigger.current?.focus()
        }
      }}
    >
      <button
        ref={trigger}
        className={`bg-activity-btn bg-activity-${tone}`}
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        aria-label={`Backups: ${summary}`}
        title={summary}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="bg-activity-glyph" aria-hidden="true">
          <Icon name={tone === 'error' ? 'alert' : 'upload'} size={15} />
        </span>
        <span className="bg-activity-count">{count}</span>
      </button>
      {open && (
        <div ref={panelRef} id={panelId} className="bg-activity-panel" role="dialog" aria-label="Backups at work">
          {active.length > 0 && (
            <section>
              <h3 className="bg-activity-head">Now</h3>
              <ul className="bg-activity-list">
                {active.map((g) => (
                  <ActiveRow key={g.id} game={g} state={state} where={where} onOpen={go} />
                ))}
              </ul>
            </section>
          )}
          {(pending > 0 || waiting.length > 0) && (
            <section>
              <div className="bg-activity-head-row">
                <h3 className="bg-activity-head">
                  Waiting on this PC
                  {state.queueBytes > 0 && <span className="bg-activity-head-sub"> · {formatBytes(state.queueBytes)}</span>}
                </h3>
                <button className="btn btn-small" onClick={() => void retry()} disabled={retrying || !usable} title={usable ? `Try uploading to ${where} now` : `${where === 'Google Drive' ? 'Google Drive is not connected' : 'No backup folder is set'}`}>
                  {retrying && <Spinner />}
                  {retrying ? 'Uploading…' : 'Retry now'}
                </button>
              </div>
              <p className="bg-activity-note">
                {!usable
                  ? state.settings.destination === 'gdrive' && state.drive.needsReconnect
                    ? 'Google Drive needs to be reconnected. The backups are safe on this PC until then.'
                    : `They upload once ${state.settings.destination === 'gdrive' ? 'Google Drive is connected' : 'a backup folder is chosen'}. Until then they are safe on this PC.`
                  : `Safe on this PC. Fireplace retries every few minutes.`}
              </p>
              {waiting.length > 0 && (
                <ul className="bg-activity-list">
                  {waiting.map((g) => (
                    <li key={g.id}>
                      <button className="bg-activity-row" onClick={() => go(g.id)}>
                        <Thumb game={g} />
                        <span className="bg-activity-name">{g.name}</span>
                        <span className="bg-activity-meta">{g.pendingUploads > 1 ? `${g.pendingUploads} backups` : '1 backup'}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}
          {failed.length > 0 && (
            <section>
              <h3 className="bg-activity-head">Failed</h3>
              <ul className="bg-activity-list">
                {failed.map((g) => (
                  <li key={g.id}>
                    <button className="bg-activity-row" onClick={() => go(g.id)} title={g.lastBackup?.message}>
                      <Thumb game={g} />
                      <span className="bg-activity-name">{g.name}</span>
                      <span className="bg-activity-meta bg-activity-meta-error">{g.lastBackup?.message || 'Backup failed'}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
        </div>
      )}
    </div>
  )
}

function ActiveRow({ game, state, where, onOpen }: { game: Game; state: AppState; where: string; onOpen: (id: string) => void }) {
  const progress = useProgress(game.id)
  const fraction = progress ? progressFraction(progress) : null
  const uploading = (state.uploading ?? []).includes(game.id) && !state.busy.includes(game.id)
  const label = progress ? progressText(progress, where) : uploading ? `Uploading to ${where}…` : 'Working on the saves…'
  return (
    <li>
      <button className="bg-activity-row bg-activity-row-live" onClick={() => onOpen(game.id)}>
        <Thumb game={game} />
        <span className="bg-activity-text">
          <span className="bg-activity-name">{game.name}</span>
          <span className="bg-activity-meta">{label}</span>
          <span className={`bg-activity-bar${fraction === null ? ' is-indeterminate' : ''}`} aria-hidden="true">
            <span style={fraction === null ? undefined : { width: `${Math.round(fraction * 100)}%` }} />
          </span>
        </span>
        {fraction !== null ? <span className="bg-activity-pct">{Math.round(fraction * 100)}%</span> : <Spinner size={13} />}
      </button>
    </li>
  )
}
