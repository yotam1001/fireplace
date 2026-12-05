import { useState } from 'react'
import { api, errorText } from '../api'
import { formatBytes, formatRelative } from '../format'
import { destinationUsable, saveHealth, savesSummary, sortGames, type SaveHealth } from '../lib/library'
import { progressFraction, progressText, useProgress } from '../lib/progress'
import { applyAllLabel, applySuggestions, confidenceLabel, isConfident, sourceLabel, useSuggestions } from '../lib/suggestions'
import type { AppState, Game, SaveSuggestion } from '../types'
import { Thumb } from './Cover'
import { useGameActions } from './GameActions'
import { PathText, SuggestionSource } from './SuggestionBits'
import { FoundBackups } from './NewPcSetup'
import { Chip, Ember, Icon, Menu, Notice, Spinner, useAction, usePickerOpen, useToast, withPicker } from './ui'

interface Props {
  games: Game[]
  state: AppState
  onOpenSettings: () => void
}

type Group = 'attention' | 'protected' | 'unset'

function groupOf(h: SaveHealth): Group {
  if (h.kind === 'none') return 'unset'
  if (h.kind === 'ok' || h.kind === 'nosaves' || h.kind === 'working') return 'protected'
  return 'attention'
}

const GROUP_HEAD: Record<Group, { title: string; note: string }> = {
  attention: { title: 'Needs attention', note: 'Saves that exist only on this PC right now.' },
  protected: { title: 'Backed up', note: 'Nothing newer is waiting on this PC.' },
  unset: { title: 'Not set up', note: 'Pick where each game keeps its saves to start backing it up.' }
}
/** Rows shown per group before "Show all". */
const PAGE = 40

export function SavesPage({ games, state, onOpenSettings }: Props) {
  const notify = useToast()
  const actions = useGameActions()
  const [pending, setPending] = useState<string[]>([])
  const [sweep, setSweep] = useState<{ done: number; total: number; id: string; name: string } | null>(null)
  const [expanded, setExpanded] = useState<Group[]>([])
  const sweepProgress = useProgress(sweep?.id ?? null)

  const usesDrive = state.settings.destination === 'gdrive'
  const { drive } = state
  const destinationName = usesDrive ? 'Google Drive' : 'the backup folder'
  const destReady = destinationUsable(state)
  const rows = sortGames(games, 'name').map((game) => ({ game, health: saveHealth(game, state) }))
  const groups: Record<Group, typeof rows> = { attention: [], protected: [], unset: [] }
  for (const r of rows) groups[groupOf(r.health)].push(r)
  const withFolders = rows.filter((r) => r.health.kind !== 'none')
  // Suggestions for every game without a save folder, shared by the rows and "Use the N suggested folders".
  const suggested = useSuggestions(groups.unset.map((r) => r.game))
  const picks = groups.unset.flatMap(({ game }) => {
    const best = suggested[game.id]?.[0]
    return isConfident(best) ? [{ game, suggestion: best }] : []
  })
  const [applying, setApplying] = useState<{ done: number; total: number } | null>(null)
  const stillLooking = groups.unset.some(({ game }) => suggested[game.id] === null)

  const useAllSuggested = async () => {
    if (applying || picks.length === 0) return
    setApplying({ done: 0, total: picks.length })
    const { applied, problems } = await applySuggestions(picks, (done) => setApplying({ done, total: picks.length }))
    setApplying(null)
    if (problems.length > 0) notify('error', `${applied > 0 ? `Set up ${applied}. ` : ''}${problems.length} could not be set up. ${problems.slice(0, 4).join(' ')}${problems.length > 4 ? ' …' : ''}`)
    else notify('ok', `Set up ${applied} ${applied === 1 ? 'game' : 'games'}. ${applied === 1 ? 'Its saves are' : 'Their saves are'} backed up whenever ${applied === 1 ? 'it closes' : 'they close'}.`)
  }
  const eligible = withFolders.filter((r) => !state.running.includes(r.game.id) && !state.busy.includes(r.game.id))

  const backupOne = async (game: Game) => {
    if (pending.includes(game.id) || sweep) return
    setPending((p) => [...p, game.id])
    await actions.backup(game)
    setPending((p) => p.filter((id) => id !== game.id))
  }

  const backupAll = async () => {
    if (sweep || eligible.length === 0) return
    let ok = 0
    let unchanged = 0
    let waiting = 0
    const problems: string[] = []
    for (const [i, { game }] of eligible.entries()) {
      setSweep({ done: i, total: eligible.length, id: game.id, name: game.name })
      try {
        const out = await api.backupNow(game.id)
        if (out.state === 'ok') ok++
        else if (out.state === 'skipped') unchanged++
        else if (out.state === 'queued') waiting++
        else problems.push(`${game.name}: ${out.message}`)
      } catch (e) {
        problems.push(`${game.name}: ${errorText(e)}`)
      }
    }
    setSweep(null)
    if (problems.length > 0) notify('error', `${problems.length} of ${eligible.length} backups did not finish. ${problems.slice(0, 4).join(' ')}${problems.length > 4 ? ' …' : ''}`)
    else if (waiting > 0 && ok === 0) notify('info', `${waiting} ${waiting === 1 ? 'backup is' : 'backups are'} saved on this PC and will upload when ${destinationName} can be reached.`)
    else notify('ok', `Backed up ${ok} ${ok === 1 ? 'game' : 'games'}${unchanged > 0 ? `; ${unchanged} had no changes` : ''}${waiting > 0 ? `; ${waiting} waiting to upload` : ''}.`)
  }

  const [retryUploads, retrying] = useAction(async () => {
    const report = await api.retryUploads()
    const failed = report.failures?.length ?? 0
    if (failed > 0) {
      const named = report.failures.slice(0, 4).map((f) => `${games.find((g) => g.id === f.gameId)?.name ?? f.gameKey}: ${f.message}`)
      notify('error', `${report.uploaded > 0 ? `Uploaded ${report.uploaded}. ` : ''}${failed} ${failed === 1 ? 'game' : 'games'} could not be uploaded. ${named.join(' ')}`)
    } else if (report.error && report.uploaded === 0) notify(destReady ? 'error' : 'info', report.error)
    else if (report.uploaded > 0) notify('ok', `Uploaded ${report.uploaded} waiting backup${report.uploaded === 1 ? '' : 's'}.${report.skippedBusy > 0 ? ` ${report.skippedBusy} skipped while a backup is running.` : ''}`)
    else notify('info', report.remaining > 0 ? `${report.remaining} still waiting to upload.` : 'Nothing was waiting to upload.')
  })

  const summary = savesSummary({ protected: groups.protected.length, attention: groups.attention.length, unset: groups.unset.length })

  const sweepFraction = sweep ? (sweep.done + (sweepProgress ? (progressFraction(sweepProgress) ?? 0) : 0)) / sweep.total : 0

  return (
    <div className="page saves">
      <header className="page-head">
        <div>
          <h1>Saves</h1>
          <p className="lede">{summary}</p>
        </div>
        {/* The page's one filled button. While the destination is not set up, connecting it is the main step instead. */}
        <button className={`btn${destReady ? ' btn-primary' : ''}`} onClick={backupAll} disabled={sweep !== null || eligible.length === 0} title={eligible.length === 0 ? 'No game is ready to back up' : !destReady ? 'Backups are kept on this PC until the destination is ready' : undefined}>
          {sweep && <Spinner />}
          {sweep ? `Backing up ${sweep.done + 1} of ${sweep.total}…` : 'Back up everything now'}
        </button>
      </header>

      {sweep && (
        <div className="sweep" role="status">
          <span>
            <strong>{sweep.name}</strong>
            {sweepProgress ? ` · ${progressText(sweepProgress, usesDrive ? 'Google Drive' : 'the backup folder')}` : ''}
          </span>
          <progress value={sweepFraction} max={1} />
        </div>
      )}

      <section className={`dest-card dest-card-${destReady ? 'ok' : 'warn'}`} aria-label="Backup destination">
        <span className="dest-card-icon">
          <Icon name={usesDrive ? (destReady ? 'cloud' : 'cloudOff') : 'folder'} size={26} />
        </span>
        <div className="dest-card-body">
          <h2>
            {usesDrive ? 'Google Drive' : 'A folder on this PC'}
            {usesDrive ? (
              drive.connecting ? (
                <Chip tone="info">Connecting</Chip>
              ) : drive.needsReconnect ? (
                <Chip tone="error">Reconnect needed</Chip>
              ) : drive.connected ? (
                <Chip tone="ok">Connected</Chip>
              ) : (
                <Chip tone="warn">Not connected</Chip>
              )
            ) : destReady ? (
              <Chip tone="ok">Ready</Chip>
            ) : (
              <Chip tone="warn">No folder chosen</Chip>
            )}
          </h2>
          <dl className="dest-facts">
            {usesDrive && drive.connected && drive.accountEmail && (
              <div>
                <dt>Account</dt>
                <dd>{drive.accountEmail}</dd>
              </div>
            )}
            <div>
              <dt>{usesDrive ? 'Drive folder' : 'Folder'}</dt>
              <dd className="mono path">{usesDrive ? state.settings.gdriveRootFolder : state.settings.localFolder || 'None'}</dd>
            </div>
            <div>
              <dt>When a game closes</dt>
              <dd>{state.settings.autoBackupOnExit ? 'Back up automatically' : 'Do nothing'}</dd>
            </div>
            <div>
              <dt>Kept per game</dt>
              <dd>{state.settings.retention} backups</dd>
            </div>
          </dl>
          {usesDrive && drive.needsReconnect && drive.problem && <p className="dest-problem">{drive.problem}</p>}
        </div>
        {destReady ? (
          <button className="link dest-card-change" onClick={onOpenSettings}>
            Change in Settings
          </button>
        ) : (
          <button className="btn btn-primary" onClick={onOpenSettings}>
            {usesDrive ? (drive.needsReconnect ? 'Reconnect' : 'Connect Drive') : 'Choose a folder'}
          </button>
        )}
      </section>

      {destReady && <FoundBackups quiet destinationName={destinationName} />}

      {state.queueWarning && (
        <Notice tone="warn" title="Backups are piling up on this PC">
          {state.queueWarning}
        </Notice>
      )}

      {state.pendingUploads > 0 && (
        <Notice
          tone={destReady ? 'warn' : 'info'}
          title={`${state.pendingUploads} backup${state.pendingUploads === 1 ? ' is' : 's are'} waiting to upload${state.queueBytes > 0 ? ` (${formatBytes(state.queueBytes)})` : ''}`}
          action={
            <button className="btn" onClick={retryUploads} disabled={retrying || !destReady} title={!destReady ? 'The destination has to be ready first' : undefined}>
              {retrying && <Spinner />}
              {retrying ? 'Uploading…' : 'Retry now'}
            </button>
          }
        >
          {destReady
            ? `They are safe on this PC because ${destinationName} could not be reached. Fireplace retries every few minutes and when it starts.`
            : `They are safe on this PC and upload once ${usesDrive ? (drive.needsReconnect ? 'Google Drive is reconnected' : 'Google Drive is connected') : 'a backup folder is chosen'}.`}
        </Notice>
      )}

      {(['attention', 'unset', 'protected'] as const).map((group) => {
        const all = groups[group]
        if (all.length === 0) return null
        const open = expanded.includes(group)
        const visible = open ? all : all.slice(0, PAGE)
        return (
          <section key={group} className="save-group" aria-labelledby={`group-${group}`}>
            <header className="group-head">
              <h2 id={`group-${group}`} className="section-head">
                {GROUP_HEAD[group].title}
                <span className="section-count">{all.length}</span>
              </h2>
              <p className="muted">{GROUP_HEAD[group].note}</p>
              {group === 'unset' && (picks.length > 0 || stillLooking) && (
                <div className="unset-bulk">
                  <button className="btn" onClick={useAllSuggested} disabled={applying !== null || picks.length === 0} title="Sets each game’s best match shown below. Nothing changes until you press this.">
                    {applying && <Spinner />}
                    {applying ? `Setting up ${applying.done + 1} of ${applying.total}…` : picks.length > 0 ? applyAllLabel(picks.length) : 'Looking for save folders…'}
                  </button>
                  {picks.length > 0 && picks.length < all.length && !stillLooking && (
                    <span className="muted small">
                      {all.length - picks.length} {all.length - picks.length === 1 ? 'game has' : 'games have'} no likely match and {all.length - picks.length === 1 ? 'needs' : 'need'} a look of {all.length - picks.length === 1 ? 'its' : 'their'} own.
                    </span>
                  )}
                </div>
              )}
            </header>
            <ul className="save-rows">
              {visible.map(({ game, health }) => {
                const running = state.running.includes(game.id)
                const working = pending.includes(game.id) || health.kind === 'working' || sweep?.id === game.id
                if (health.kind === 'none') return <UnsetRow key={game.id} game={game} running={running} found={suggested[game.id] ?? null} locked={applying !== null} />
                return (
                  <li key={game.id} className="save-row" onContextMenu={(e) => actions.menu(e, game)}>
                    <Thumb game={game} />
                    <div className="save-row-main">
                      <button className="save-row-name" onClick={() => actions.open(game.id)}>
                        <span>{game.name}</span>
                      </button>
                      <p className="save-row-detail">
                        {running && (
                          <>
                            <Ember /> Running.{' '}
                          </>
                        )}
                        {health.kind === 'ok' ? `${game.saveFolders.length} save ${game.saveFolders.length === 1 ? 'folder' : 'folders'}` : health.detail}
                      </p>
                    </div>
                    <Chip tone={working ? 'info' : health.tone} title={health.detail}>
                      {working ? 'Backing up' : health.kind === 'ok' && game.lastBackup ? formatRelative(game.lastBackup.at) : health.label}
                    </Chip>
                    {/* A game that needs attention keeps its fix in sight; a backed-up game's "Back up now" waits for hover or focus. */}
                    <div className={`save-row-action${group === 'protected' && !working ? ' is-quiet' : ''}`}>
                      {health.kind === 'queued' && destReady ? (
                        <button className="btn btn-small" onClick={retryUploads} disabled={retrying}>
                          Retry upload
                        </button>
                      ) : (
                        <button className="btn btn-small" onClick={() => backupOne(game)} disabled={working || running || sweep !== null} title={running ? 'Close the game first' : undefined}>
                          Back up now
                        </button>
                      )}
                    </div>
                  </li>
                )
              })}
            </ul>
            {all.length > PAGE && (
              <button className="btn btn-quiet show-all" onClick={() => setExpanded((e) => (open ? e.filter((g) => g !== group) : [...e, group]))}>
                {open ? 'Show fewer' : `Show all ${all.length}`}
              </button>
            )}
          </section>
        )
      })}
    </div>
  )
}

/**
 * A game with no save folder, set up right here: its best detected folder with one button, the other
 * matches and a folder picker under "Choose another". Choosing is the user's confirmation; nothing is
 * applied without that click. Once the folder is set the game moves to another group, so the row goes.
 */
function UnsetRow({ game, running, found, locked }: { game: Game; running: boolean; found: SaveSuggestion[] | null; locked: boolean }) {
  const actions = useGameActions()
  const picking = usePickerOpen()
  const [saving, setSaving] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  const best = found?.[0]
  const others = found?.slice(1) ?? []
  /** Set the folder `choose` gives (null: the picker was cancelled). The row stays busy until it leaves the list. */
  const setUp = async (choose: () => Promise<string | null | undefined>) => {
    if (saving) return
    setSaving(true)
    setProblem(null)
    try {
      const path = await choose()
      if (path) await api.updateGame(game.id, { saveFolders: [path] })
      else setSaving(false)
    } catch (e) {
      setProblem(errorText(e))
      setSaving(false)
    }
  }
  const browse = () => setUp(() => withPicker(() => api.pickFolder(`Choose a save folder for ${game.name}`)))
  const disabled = saving || locked || picking

  const runningNote = running && (
    <>
      <Ember /> Running.{' '}
    </>
  )

  return (
    <li className={`save-row unset-row${saving ? ' is-busy' : ''}`} onContextMenu={(e) => actions.menu(e, game)} aria-busy={saving}>
      <Thumb game={game} />
      <div className="save-row-main">
        <button className="save-row-name" onClick={() => actions.open(game.id)}>
          <span>{game.name}</span>
        </button>
        {problem ? (
          <p className="save-row-detail">
            <span className="field-error">{problem}</span>
          </p>
        ) : saving ? (
          <p className="save-row-detail" role="status">
            <Spinner size={11} /> Setting up its save folder…
          </p>
        ) : found === null ? (
          <p className="save-row-detail">{runningNote}Looking for its save folder…</p>
        ) : best ? (
          <div className="unset-suggestion">
            <SuggestionSource suggestion={best} />
            <PathText path={best.displayPath} full={best.path} className="unset-path" />
            {others.length > 0 && (
              <span className="muted small">
                {others.length} other {others.length === 1 ? 'match' : 'matches'} under Choose another
              </span>
            )}
          </div>
        ) : (
          <p className="save-row-detail">{runningNote}No save folder found yet. Games often create one on first play.</p>
        )}
      </div>
      <div className="save-row-action">
        {best && (
          <button className="btn btn-small" onClick={() => setUp(async () => best.path)} disabled={disabled} title="Back up this folder for this game">
            Use this folder
          </button>
        )}
        {others.length > 0 ? (
          <Menu
            className="link"
            place="below-end"
            label="Choose another"
            ariaLabel={`Choose another save folder for ${game.name}`}
            disabled={disabled}
            items={[
              ...others.map((s) => ({ key: s.path, label: s.displayPath, hint: `${confidenceLabel(s.confidence)} · ${sourceLabel(s)}`, onSelect: () => void setUp(async () => s.path) })),
              { key: '---', label: '', onSelect: () => undefined },
              { key: 'browse', label: 'Browse for a folder…', onSelect: () => void browse() }
            ]}
          />
        ) : (
          <button className={best ? 'link' : 'btn btn-small'} onClick={() => void browse()} disabled={disabled} aria-label={`Choose a save folder for ${game.name}`}>
            {best ? 'Choose another' : 'Choose a folder…'}
          </button>
        )}
      </div>
    </li>
  )
}
