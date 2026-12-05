import { useCallback, useEffect, useRef, useState, type CSSProperties, type KeyboardEvent } from 'react'
import { api, errorText } from '../api'
import { formatBytes, formatDateTime, formatPlaytime, formatRelative, formatSession } from '../format'
import { destinationUsable, saveHealth, uploadingIds } from '../lib/library'
import { progressFraction, progressText, useProgress } from '../lib/progress'
import { useNow } from '../lib/virtual'
import type { AppState, BackupList, BackupSummary, Game, SaveSuggestion } from '../types'
import { AchievementsCard, AchievementsPanel } from './Achievements'
import { ActivityCard, ActivityPanel } from './Activity'
import { Backdrop, Cover, GameTitle, useTint } from './Cover'
import { ConfirmDialog } from './dialogs'
import { useGameActions, useLaunching } from './GameActions'
import { PlayButton } from './PlayButton'
import { Chip, Icon, Menu, Notice, Spinner, Working, usePickerOpen, useToast, withPicker } from './ui'

interface Props {
  game: Game
  state: AppState
  /** This page was opened by pressing the game's cover in the grid: the cover travels into it (and back). */
  morph: boolean
  onBack: () => void
  onOpenSettings: () => void
  /** Development deep link: open the restore confirmation for the newest backup. */
  restoreOnOpen?: boolean
  /** Ask the page to show a tab (an unlock toast was pressed, a deep link). A new `n` asks again. */
  tabRequest?: { tab: GameTab; n: number }
}

export type GameTab = 'overview' | 'saves' | 'achievements' | 'activity'
const TABS: [GameTab, string][] = [
  ['overview', 'Overview'],
  ['saves', 'Saves'],
  ['achievements', 'Achievements'],
  ['activity', 'Activity']
]

const KIND_LABEL: Record<BackupSummary['kind'], string> = { manual: 'Manual', auto: 'After playing', safety: 'Before a restore' }

type Op = 'backup' | 'restore' | 'upload'

export function GameDetail({ game, state, morph, onBack, onOpenSettings, restoreOnOpen = false, tabRequest }: Props) {
  const notify = useToast()
  const actions = useGameActions()
  const launching = useLaunching().includes(game.id)
  const picking = usePickerOpen()
  const running = state.running.includes(game.id)
  const busy = state.busy.includes(game.id)
  // A queued backup of this game is going up in the background. The game is not held (it can be
  // played), but its backups are not to be restored or deleted until the upload is done.
  const uploading = uploadingIds(state).includes(game.id) && !busy
  const usesDrive = state.settings.destination === 'gdrive'
  const destinationName = usesDrive ? 'Google Drive' : 'the backup folder'
  // Known from the game record, so the page takes its final shape before any image has loaded.
  const hasBanner = Boolean(game.artwork?.hero)
  const hasCoverArt = Boolean(game.coverFile || game.artwork?.cover)
  const tint = useTint(game)
  const health = saveHealth(game, state)
  const progress = useProgress(game.id)
  const now = useNow(15_000, running)
  const session = running ? formatSession(state.runningSince?.[game.id], now) : null

  const [suggestions, setSuggestions] = useState<SaveSuggestion[]>([])
  const [backups, setBackups] = useState<BackupList | null>(null)
  const [loadingBackups, setLoadingBackups] = useState(false)
  const [restoreTarget, setRestoreTarget] = useState<BackupSummary | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<BackupSummary | null>(null)
  const [op, setOp] = useState<Op | null>(null)
  const [folderWork, setFolderWork] = useState(false)
  const [folderError, setFolderError] = useState<string | null>(null)
  const wantsRestore = useRef(restoreOnOpen)
  const [tab, setTab] = useState<GameTab>(restoreOnOpen ? 'saves' : (tabRequest?.tab ?? 'overview'))
  useEffect(() => {
    if (tabRequest) setTab(tabRequest.tab)
  }, [tabRequest?.n]) // eslint-disable-line react-hooks/exhaustive-deps

  // Tabs are one tab stop; the arrow keys move between them and show the one they land on.
  const onTabKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const at = TABS.findIndex(([key]) => key === tab)
    let next = at
    if (e.key === 'ArrowRight') next = (at + 1) % TABS.length
    else if (e.key === 'ArrowLeft') next = (at - 1 + TABS.length) % TABS.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = TABS.length - 1
    else return
    e.preventDefault()
    const key = (TABS[next] as [GameTab, string])[0]
    setTab(key)
    e.currentTarget.querySelector<HTMLElement>(`#tab-${key}`)?.focus()
  }

  const act = async (work: () => Promise<unknown>) => {
    try {
      await work()
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  const foldersKey = game.saveFolders.join('|')
  useEffect(() => {
    let alive = true
    api
      .suggestSaveFolders(game.id)
      .then((s) => alive && setSuggestions(s))
      .catch(() => alive && setSuggestions([]))
    return () => {
      alive = false
    }
  }, [game.id, game.name, game.exePath, foldersKey])

  // Each request takes a number; only the newest one may write its answer into state.
  const request = useRef(0)
  const loadBackups = useCallback(async () => {
    const mine = ++request.current
    setLoadingBackups(true)
    try {
      const list = await api.listBackups(game.id)
      if (request.current === mine) setBackups(list)
    } catch (e) {
      if (request.current === mine) setBackups({ backups: [], error: errorText(e), storageBytes: null })
    } finally {
      if (request.current === mine) setLoadingBackups(false)
    }
  }, [game.id])

  // Reload when the game's backup state changes (a backup finished, the queue drained, …).
  const statusKey = `${game.lastBackup?.at ?? ''}|${state.destinationReady}|${state.settings.destination}|${state.pendingUploads}|${game.backupKey}`
  const hasFolders = game.saveFolders.length > 0
  useEffect(() => {
    if (hasFolders) void loadBackups()
    else {
      request.current++
      setBackups(null)
      setLoadingBackups(false)
    }
    return () => {
      // Whatever is still in flight belongs to an older state of the game.
      request.current++
    }
  }, [loadBackups, statusKey, hasFolders])

  useEffect(() => {
    if (wantsRestore.current && backups?.backups[0]) {
      wantsRestore.current = false
      setRestoreTarget(backups.backups[0])
    }
  }, [backups])

  const changeFolders = async (work: () => Promise<unknown>) => {
    if (folderWork) return
    setFolderWork(true)
    setFolderError(null)
    try {
      await work()
    } catch (e) {
      // Rejected folders (inside the install folder, network paths, …) are explained in place.
      setFolderError(errorText(e))
    }
    setFolderWork(false)
  }
  const addFolder = (path: string) => changeFolders(() => api.updateGame(game.id, { saveFolders: [...game.saveFolders, path] }))
  const browseFolder = () =>
    changeFolders(async () => {
      const picked = await withPicker(() => api.pickFolder(`Choose a save folder for ${game.name}`))
      if (picked) await api.updateGame(game.id, { saveFolders: [...game.saveFolders, picked] })
    })
  const removeFolder = (index: number) => changeFolders(() => api.updateGame(game.id, { saveFolders: game.saveFolders.filter((_, i) => i !== index) }))

  const backupNow = async () => {
    if (op || busy) return
    setOp('backup')
    await act(async () => {
      const out = await api.backupNow(game.id)
      // "Queued" means the backup exists on this PC and is waiting for the destination: not a failure.
      notify(out.state === 'ok' ? 'ok' : out.state === 'error' ? 'error' : 'info', out.message)
    })
    setOp(null)
  }

  const retryUploads = async () => {
    if (op) return
    setOp('upload')
    await act(async () => {
      const report = await api.retryUploads()
      const mine = report.failures?.find((f) => f.gameId === game.id || f.gameKey === game.backupKey)
      if (mine) notify('error', mine.message)
      else if (report.error && report.uploaded === 0) notify(destinationUsable(state) ? 'error' : 'info', report.error)
      else if (report.skippedBusy > 0 && report.uploaded === 0) notify('info', 'A backup or restore is running for this game. Its waiting backups go up when that finishes.')
      else if (report.uploaded > 0) notify('ok', `Uploaded ${report.uploaded} waiting backup${report.uploaded === 1 ? '' : 's'}.${report.remaining > 0 ? ` ${report.remaining} still waiting.` : ''}`)
      else notify('info', report.remaining > 0 ? `${report.remaining} backup${report.remaining === 1 ? ' is' : 's are'} still waiting to upload.` : 'Nothing was waiting to upload.')
    })
    setOp(null)
  }

  const restore = async () => {
    if (!restoreTarget) return
    setOp('restore')
    try {
      const out = await api.restoreBackup(game.id, restoreTarget.id, true)
      const skipped = out.skippedSources.length > 0 ? ` ${out.skippedSources.length} folder(s) in the backup did not match this game's save folders and were skipped.` : ''
      notify('ok', `Restored ${out.filesWritten} file${out.filesWritten === 1 ? '' : 's'}. ${out.safetyMessage}${skipped}`)
      setRestoreTarget(null)
      void loadBackups()
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setOp(null)
    }
  }

  const deleteBackup = async () => {
    if (!deleteTarget) return
    try {
      await api.deleteBackup(game.id, deleteTarget.id)
      setDeleteTarget(null)
      void loadBackups()
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  const status = game.lastBackup
  const driveNeedsReconnect = usesDrive && state.drive.needsReconnect
  const noDestination = !state.destinationReady && !driveNeedsReconnect
  // `backupNow` only resolves after the upload, but the game is released as soon as zipping is done:
  // from then on it can be played, while the backup controls stay locked until the call returns.
  const working = busy || op === 'restore' || (op === 'backup' && !uploading)
  const backupsLocked = working || uploading || op === 'upload' || op === 'backup'
  // Real progress when the backend reports it; otherwise say which operation was started.
  const stage = progress
    ? progressText(progress, usesDrive ? 'Google Drive' : 'the backup folder')
    : op === 'backup'
      ? `Backing up the save folders to ${destinationName}…`
      : op === 'restore'
        ? 'Backing up the current saves first, then restoring…'
        : op === 'upload'
          ? `Uploading the backups waiting on this PC to ${destinationName}…`
          : busy
            ? 'Working on this game’s saves…'
            : uploading
              ? `Uploading a waiting backup to ${destinationName}…`
              : null
  const fraction = progress ? progressFraction(progress) : null

  const backupBlocked = !hasFolders
    ? 'Add a save folder first'
    : running
      ? 'Close the game first, so the saves are not changing mid-backup'
      : working
        ? 'Already working on this game’s saves'
        : uploading || op === 'upload'
          ? 'Wait for the upload to finish'
          : null
  const removeBlocked = running ? 'Close the game before removing it' : working ? 'Wait for the current backup or restore to finish' : null
  const list = backups?.backups ?? []
  const where = usesDrive ? `${state.settings.gdriveRootFolder}/${game.backupKey}` : `${state.settings.localFolder || 'No folder chosen'}\\${game.backupKey}`
  const queued = status?.state === 'queued' || game.pendingUploads > 0

  return (
    <div className="page game" style={{ '--tint': tint } as CSSProperties} onContextMenu={(e) => (e.target as HTMLElement).closest('.game-hero') && actions.menu(e, game)}>
      <section className={`game-hero${running ? ' is-running' : ''}${hasBanner ? ' has-banner' : ''}`}>
        {/* On a banner page the cover from the library grows into the banner itself. */}
        {/* The banner is the transition target, and Back, the title and Play travel as their own layers
            above it, so nothing is hidden under the cover while it grows. */}
        <Backdrop game={game} soft={!hasBanner && !hasCoverArt} style={hasBanner && morph ? ({ viewTransitionName: 'game-cover' } as CSSProperties) : undefined} />
        <button className="crumb" onClick={onBack} aria-keyshortcuts="Alt+ArrowLeft" title="Back (Alt+Left)" style={hasBanner && morph ? ({ viewTransitionName: 'game-crumb' } as CSSProperties) : undefined}>
          <Icon name="back" /> Back
        </button>
        <div className="game-hero-body" style={hasBanner && morph ? ({ viewTransitionName: 'game-hero-body' } as CSSProperties) : undefined}>
          {!hasBanner && (
            <button className="hero-cover" onClick={() => actions.artwork(game)} aria-label="Change the artwork" title="Change the artwork">
              {/* The name is set in type beside the cover, so the generated cover goes without it here. */}
              <Cover game={game} plain style={morph ? { viewTransitionName: 'game-cover' } : undefined} />
              <span className="hero-cover-hint" aria-hidden="true">
                <Icon name="image" /> Change artwork
              </span>
            </button>
          )}
          <div className="game-hero-info">
            <GameTitle game={game} className="game-title" />
          </div>
        </div>
      </section>

      {/* Steam's game-page bar, in Fireplace's terms: Play first, then the few facts worth a glance,
          then where the saves stand with the one thing to do about them, then the game's menu. */}
      <div className={`actionbar${running ? ' is-running' : ''}`} style={hasBanner && morph ? ({ viewTransitionName: 'game-actionbar' } as CSSProperties) : undefined}>
        <PlayButton game={game} running={running} launching={launching} held={working} session={session} />
        <dl className="actionbar-facts">
          <div>
            <dt>Last played</dt>
            <dd>{running ? 'Now' : game.lastPlayedAt ? formatRelative(game.lastPlayedAt) : 'Never'}</dd>
          </div>
          <div>
            <dt>Play time</dt>
            <dd>{game.playtimeSeconds >= 60 ? formatPlaytime(game.playtimeSeconds) : game.playtimeSeconds > 0 ? 'Under a minute' : 'None yet'}</dd>
          </div>
          {game.achievements && game.achievements.total > 0 && (
            <div>
              <dt>Achievements</dt>
              <dd>
                <button className="fact-link" onClick={() => setTab('achievements')} title="Show the achievements">
                  {game.achievements.unlocked}/{game.achievements.total}
                  <span className="fact-meter" aria-hidden="true">
                    <span style={{ width: `${(game.achievements.unlocked / game.achievements.total) * 100}%` }} />
                  </span>
                </button>
              </dd>
            </div>
          )}
          <div className="actionbar-saves">
            <dt>Saves</dt>
            <dd>
              <Chip tone={health.tone} title={health.detail}>
                {health.label}
              </Chip>
              {!hasFolders ? (
                <button className="link" onClick={() => setTab('saves')}>
                  Set up
                </button>
              ) : queued && destinationUsable(state) && !uploading && op !== 'upload' ? (
                <button className="link" onClick={retryUploads} disabled={op !== null}>
                  Retry upload
                </button>
              ) : health.kind !== 'working' && !uploading && op !== 'upload' ? (
                <button className="link" onClick={backupNow} disabled={backupBlocked !== null} title={backupBlocked ?? undefined}>
                  {op === 'backup' ? 'Backing up…' : 'Back up now'}
                </button>
              ) : null}
            </dd>
          </div>
        </dl>
        <div className="actionbar-end">
          <button className="icon-btn fav-toggle" onClick={() => actions.toggleFavorite(game)} aria-pressed={game.favorite} aria-label={game.favorite ? 'Remove from favourites' : 'Add to favourites'} title={game.favorite ? 'Remove from favourites' : 'Add to favourites'}>
            <Icon name="star" size={18} fill={game.favorite} />
          </button>
          {/* Everything else about the game, in one labelled menu (the same items as right-click). */}
          <Menu
            className="btn btn-quiet manage-btn"
            title="Edit, artwork, folders, remove"
            place="below-end"
            label={
              <>
                <Icon name="gear" /> <span className="manage-label">Manage</span> <Icon name="chevron" size={13} />
              </>
            }
            ariaLabel="Manage this game"
            items={[
              { key: 'edit', label: 'Edit name and launch options…', onSelect: () => actions.edit(game) },
              { key: 'cover', label: 'Artwork…', onSelect: () => actions.artwork(game) },
              { key: '---0', label: '', onSelect: () => undefined },
              { key: 'folder', label: 'Open game folder', onSelect: () => actions.openFolder(game) },
              ...(hasFolders ? [{ key: 'saves', label: game.saveFolders.length > 1 ? 'Open first save folder' : 'Open save folder', onSelect: () => void act(() => api.openSaveFolder(game.id, 0)) }] : []),
              { key: '---1', label: '', onSelect: () => undefined },
              { key: 'remove', label: 'Remove from library…', danger: true, disabled: removeBlocked !== null, hint: removeBlocked ?? undefined, onSelect: () => actions.remove(game) }
            ]}
          />
        </div>
      </div>

      <div className="tabs" role="tablist" aria-label="About this game" onKeyDown={onTabKey}>
        {TABS.map(([key, label]) => (
          <button key={key} role="tab" id={`tab-${key}`} className="tab" aria-selected={tab === key} aria-controls={`panel-${key}`} tabIndex={tab === key ? 0 : -1} onClick={() => setTab(key)}>
            {label}
            {/* A dot only when the saves need something; the achievement count is already in the action bar. */}
            {key === 'saves' && (health.tone === 'warn' || health.tone === 'error') && <span className={`tab-dot tab-dot-${health.tone}`} title={health.label} />}
          </button>
        ))}
      </div>

      {tab === 'overview' && (
        <div className="overview tabpanel" role="tabpanel" id="panel-overview" aria-labelledby="tab-overview">
          {/* Saves lead: keeping them safe is what this launcher is for. */}
          <section className="panel card-panel saves-card" aria-labelledby="saves-card-head">
            <header className="panel-head">
              <div className="panel-titles">
                <h2 id="saves-card-head">Saves</h2>
              </div>
            </header>
            {stage ? <Working label={stage} fraction={fraction} /> : <p className="saves-card-line">{health.detail}</p>}
            {hasFolders && (
              <dl className="facts facts-row">
                <div>
                  <dt>Latest backup</dt>
                  <dd>{list[0] ? formatRelative(list[0].createdAt) : backups ? 'None yet' : '…'}</dd>
                </div>
                <div>
                  <dt>Kept</dt>
                  <dd>{backups ? `${list.length} of ${state.settings.retention}` : '…'}</dd>
                </div>
                <div>
                  <dt>Save folders</dt>
                  <dd>{game.saveFolders.length}</dd>
                </div>
              </dl>
            )}
            {/* One action. Play stays the page's only filled button. */}
            <div className="row">
              {hasFolders ? (
                <>
                  <button className="btn" onClick={backupNow} disabled={backupBlocked !== null} title={backupBlocked ?? undefined}>
                    {op === 'backup' && <Spinner />}
                    {op === 'backup' ? 'Backing up…' : 'Back up now'}
                  </button>
                  <button className="link" onClick={() => setTab('saves')}>
                    Restore an older backup
                  </button>
                </>
              ) : suggestions.length > 0 ? (
                <button className="btn" onClick={() => setTab('saves')}>
                  Review {suggestions.length} likely {suggestions.length === 1 ? 'folder' : 'folders'}
                </button>
              ) : (
                <button className="btn" onClick={browseFolder} disabled={folderWork || picking}>
                  Add a save folder
                </button>
              )}
            </div>
            {folderError && (
              <p className="field-error" role="alert">
                {folderError}
              </p>
            )}
          </section>

          <AchievementsCard game={game} state={state} />
          <ActivityCard game={game} running={running} />

        <section className="panel" aria-labelledby="launch-head">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="launch-head">Launch details</h2>
            </div>
            {/* The one visible way into the Edit dialog, next to what it edits; it is also in "More actions" and on right-click. */}
            <button className="link" onClick={() => actions.edit(game)}>
              Edit
            </button>
          </header>
          <dl className="facts">
            <div>
              <dt>Executable</dt>
              <dd className="mono path">{game.exePath}</dd>
            </div>
            {game.args && (
              <div>
                <dt>Arguments</dt>
                <dd className="mono path">{game.args}</dd>
              </div>
            )}
            {game.cwd && (
              <div>
                <dt>Working directory</dt>
                <dd className="mono path">{game.cwd}</dd>
              </div>
            )}
          </dl>
        </section>
        </div>
      )}

      {tab === 'saves' && (
      <div className="game-cols tabpanel" role="tabpanel" id="panel-saves" aria-labelledby="tab-saves">
        <section className="panel saves-panel" id="saves" aria-labelledby="saves-head">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="saves-head">Backups</h2>
              <p className="where" title={where}>
                <Icon name={usesDrive ? 'cloud' : 'folder'} size={14} />
                <span className="mono path">{where}</span>
              </p>
            </div>
            {/* The list reloads itself whenever a backup lands or the queue drains; "Try again" covers a failed listing. */}
            {hasFolders && (
              <div className="panel-tools">
                <button className="btn" onClick={backupNow} disabled={backupBlocked !== null} title={backupBlocked ?? undefined}>
                  {op === 'backup' && <Spinner />}
                  {op === 'backup' ? 'Backing up…' : 'Back up now'}
                </button>
              </div>
            )}
          </header>

          {stage && <Working label={stage} fraction={fraction} />}

          {/* Only worth saying once there is something to back up. */}
          {noDestination && hasFolders && (
            <Notice
              tone="warn"
              title={usesDrive ? 'Google Drive is not connected' : 'No backup folder is set'}
              action={
                <button className="btn" onClick={onOpenSettings}>
                  {usesDrive ? 'Connect Drive' : 'Choose a folder'}
                </button>
              }
            >
              {usesDrive
                ? 'Backups you take now are kept on this PC and upload once Google Drive is connected.'
                : 'Backups you take now are kept on this PC and move to the backup folder once you choose one.'}
            </Notice>
          )}
          {driveNeedsReconnect && hasFolders && (
            <Notice
              tone="error"
              title="Google Drive needs to be reconnected"
              action={
                <button className="btn" onClick={onOpenSettings}>
                  Reconnect
                </button>
              }
            >
              {state.drive.problem} Backups you take now are kept on this PC and upload once you reconnect.
            </Notice>
          )}
          {status?.state === 'error' && (
            <Notice
              tone="error"
              title="The last backup failed"
              action={
                <button className="btn" onClick={backupNow} disabled={backupBlocked !== null} title={backupBlocked ?? undefined}>
                  Try again
                </button>
              }
            >
              {status.message} <span className="muted">({formatRelative(status.at)})</span>
            </Notice>
          )}
          {queued && !noDestination && !driveNeedsReconnect && (
            <Notice
              tone={status?.queueReason === 'storageFull' ? 'error' : 'warn'}
              title={
                status?.queueReason === 'storageFull'
                  ? `${usesDrive ? 'Google Drive' : 'The backup folder'} is full`
                  : game.pendingUploads > 1
                    ? `${game.pendingUploads} backups have not reached ${destinationName} yet`
                    : `The last backup has not reached ${destinationName} yet`
              }
              action={
                <button className="btn" onClick={retryUploads} disabled={op !== null || uploading}>
                  {(op === 'upload' || uploading) && <Spinner />}
                  {op === 'upload' || uploading ? 'Uploading…' : 'Retry upload'}
                </button>
              }
            >
              {status?.state === 'queued' ? `${status.message} ` : ''}
              {status?.queueReason === 'storageFull' ? 'The backups are safe on this PC. Free some space, then retry.' : 'They are safe on this PC and upload automatically; Fireplace retries every few minutes.'}
              {status && <span className="muted"> ({formatRelative(status.at)})</span>}
            </Notice>
          )}
          {/* A destination that is not set up is not an error of this list; the notice above covers it. */}
          {backups?.error && !noDestination && (
            <Notice
              tone="error"
              title={`Could not list backups in ${destinationName}`}
              action={
                <button className="btn" onClick={() => void loadBackups()} disabled={loadingBackups}>
                  Try again
                </button>
              }
            >
              {backups.error}
            </Notice>
          )}

          {!hasFolders ? (
            <div className="quiet-empty">
              <strong>Backups are off for this game</strong>
              <p>
                Tell Fireplace where this game keeps its saves and it backs them up every time the game closes.
                {suggestions.length > 0 ? ' It found a likely folder; check it under Save folders.' : ' Add one under Save folders.'}
              </p>
            </div>
          ) : !backups ? (
            <ul className="timeline" aria-busy="true" aria-label="Loading backups">
              {[0, 1, 2].map((i) => (
                <li key={i} className="bk bk-skeleton">
                  <span className="bk-node" />
                  <span className="skeleton" style={{ width: `${46 - i * 8}%` }} />
                  <span className="skeleton skeleton-short" />
                </li>
              ))}
            </ul>
          ) : list.length === 0 ? (
            (!backups.error || noDestination) && (
              <div className="quiet-empty">
                <strong>No backups yet</strong>
                <p>{state.settings.autoBackupOnExit ? 'The first one is taken when you next close the game, or right now with “Back up now”.' : 'Automatic backup is off. Use “Back up now” to take one.'}</p>
              </div>
            )
          ) : (
            <ol className="timeline">
              {list.map((b, i) => (
                <li key={b.id} className={`bk${i === 0 ? ' is-latest' : ''}${b.pending ? ' is-pending' : ''}`}>
                  <span className="bk-node" aria-hidden="true" />
                  <div className="bk-main">
                    <div className="bk-when">
                      <time dateTime={b.createdAt}>{formatDateTime(b.createdAt)}</time>
                      {i === 0 && <span className="tag tag-latest">Latest</span>}
                      {b.pending && (
                        <span className="tag tag-warn" title={`Saved on this PC; uploads to ${destinationName} automatically`}>
                          Waiting to upload
                        </span>
                      )}
                    </div>
                    <div className="bk-sub">
                      <span>{KIND_LABEL[b.kind]}</span>
                      <span>
                        {b.fileCount} {b.fileCount === 1 ? 'file' : 'files'}
                      </span>
                      {b.format === 'snapshot' && b.addedBytes < b.sizeBytes ? (
                        <span title={`Restoring it brings back ${formatBytes(b.sizeBytes)}. Files that did not change are shared with the other backups and stored only once.`}>
                          {formatBytes(b.addedBytes)} new
                        </span>
                      ) : (
                        <span>{formatBytes(b.sizeBytes)}</span>
                      )}
                    </div>
                  </div>
                  {/* Restore stays in sight on every row; deleting a backup is rare and destructive, so it waits in the row's menu. */}
                  <div className="bk-actions">
                    <button className="btn btn-small" onClick={() => setRestoreTarget(b)} disabled={backupsLocked || running} title={running ? 'Close the game first' : working ? 'Wait for the current work to finish' : backupsLocked ? 'Wait for the upload to finish' : undefined} aria-label={`Restore the backup from ${formatDateTime(b.createdAt)}`}>
                      Restore
                    </button>
                    <Menu
                      className="icon-btn row-more"
                      ariaLabel={`More for the backup from ${formatDateTime(b.createdAt)}`}
                      title="More"
                      place="below-end"
                      label={<Icon name="more" />}
                      items={[{ key: 'delete', label: 'Delete backup…', danger: true, disabled: backupsLocked, hint: backupsLocked ? 'Wait for the current work to finish' : undefined, onSelect: () => setDeleteTarget(b) }]}
                    />
                  </div>
                </li>
              ))}
            </ol>
          )}
          {hasFolders && (
            <p className="panel-note">
              {state.settings.autoBackupOnExit ? 'A backup is taken each time the game closes, if the saves changed.' : 'Automatic backup when a game closes is turned off in Settings.'} The newest {state.settings.retention} are kept.
              {backups?.storageBytes != null && backups.storageBytes > 0 && ` Together they take ${formatBytes(backups.storageBytes)} in ${destinationName}: files that did not change are stored once, not in every backup.`}
            </p>
          )}
        </section>

        <div className="game-side">
          <section className="panel" aria-labelledby="folders-head">
            <header className="panel-head">
              <div className="panel-titles">
                <h2 id="folders-head">Save folders</h2>
              </div>
              <button className="btn btn-small" onClick={browseFolder} disabled={folderWork || picking}>
                Add folder
              </button>
            </header>
            {hasFolders ? (
              <ul className="path-list">
                {game.saveFolders.map((folder, i) => (
                  // The path opens the folder; the one other action shows on hover or focus.
                  <li key={folder} className="folder-row">
                    <button className="folder-open" onClick={() => act(() => api.openSaveFolder(game.id, i))} title="Open in Explorer">
                      <Icon name="folder" />
                      <span className="mono path">{folder}</span>
                    </button>
                    <button className="icon-btn icon-btn-small row-reveal" aria-label={`Stop backing up ${folder}`} title="Stop backing up this folder (its files are not deleted)" onClick={() => removeFolder(i)} disabled={folderWork || working}>
                      <Icon name="x" size={14} />
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="muted">None yet. Only the folders listed here are backed up, and a restore only ever writes inside them.</p>
            )}
            {folderError && (
              <p className="field-error" role="alert">
                {folderError}
              </p>
            )}
            {suggestions.length > 0 && (
              <div className="suggestions">
                <h3>Likely save locations</h3>
                <p className="muted small">Matched by folder name. Check one is right before adding it.</p>
                <ul className="path-list">
                  {suggestions.map((s) => (
                    <li key={s.path} className="suggest">
                      {/* Where it was found and the button share a row; the path gets the full width below. */}
                      <span className="suggest-top">
                        <span className="tag">{s.origin}</span>
                        <button className="btn btn-small" onClick={() => addFolder(s.path)} disabled={folderWork} aria-label={`Add ${s.path}`}>
                          Add
                        </button>
                      </span>
                      <span className="mono path">{s.path}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </section>
        </div>
      </div>
      )}

      {tab === 'achievements' && (
        <div className="game-tab tabpanel" role="tabpanel" id="panel-achievements" aria-labelledby="tab-achievements">
          <AchievementsPanel game={game} state={state} onOpenSettings={onOpenSettings} />
        </div>
      )}

      {tab === 'activity' && (
        <div className="game-tab tabpanel" role="tabpanel" id="panel-activity" aria-labelledby="tab-activity">
          <ActivityPanel game={game} running={running} />
        </div>
      )}

      {restoreTarget && (
        <ConfirmDialog title="Restore this backup?" confirmLabel="Roll back to this backup" workingLabel="Restoring…" danger onClose={() => setRestoreTarget(null)} onConfirm={restore}>
          <p>
            The save folders will be put back exactly as they were on <strong>{formatDateTime(restoreTarget.createdAt)}</strong> ({restoreTarget.fileCount} {restoreTarget.fileCount === 1 ? 'file' : 'files'}).
          </p>
          <p>
            <strong>Files that are not in that backup are removed</strong>, including saves made since then. This applies to:
          </p>
          <ul className="path-list path-list-plain">
            {game.saveFolders.map((f) => (
              <li key={f}>
                <Icon name="folder" />
                <span className="mono path">{f}</span>
              </li>
            ))}
          </ul>
          <div className="safety">
            <Icon name="shield" size={18} />
            <p>Your current saves are backed up first, as a “Before a restore” backup, so this can be undone. If that safety backup cannot be made, nothing is changed.</p>
          </div>
          {op === 'restore' && <Working label={stage ?? 'Restoring…'} fraction={fraction} />}
        </ConfirmDialog>
      )}

      {deleteTarget && (
        <ConfirmDialog title="Delete this backup?" confirmLabel="Delete backup" workingLabel="Deleting…" danger onClose={() => setDeleteTarget(null)} onConfirm={deleteBackup}>
          <p>
            The backup from <strong>{formatDateTime(deleteTarget.createdAt)}</strong> will be removed
            {deleteTarget.pending ? ' from this PC. It has not been uploaded, so no other copy exists.' : usesDrive ? ' (moved to the Google Drive trash, where Google keeps it for 30 days).' : ' from the backup folder.'}
          </p>
        </ConfirmDialog>
      )}
    </div>
  )
}
