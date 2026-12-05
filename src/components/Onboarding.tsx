import { useState } from 'react'
import { api, errorText } from '../api'
import { destinationUsable, sortGames } from '../lib/library'
import { applyAllLabel, applySuggestions, isConfident, useSuggestions } from '../lib/suggestions'
import type { AppState, Game, SaveSuggestion } from '../types'
import { AppIcon } from './Mark'
import { DestinationChoice, DriveBadge, DriveConnect, LocalFolderPicker } from './SettingsPage'
import { PathText, SuggestionSource } from './SuggestionBits'
import { Chip, Icon, Spinner, usePickerOpen, useToast } from './ui'
import { FoundBackups } from './NewPcSetup'

interface Props {
  state: AppState
  onAddExe: () => void
  onScan: () => void
  onFinish: () => void
}

/**
 * First run: three steps (games, where saves go, which saves), on one screen. The Google credentials
 * form stays folded until asked for, and the way forward is always in view.
 */
export function Onboarding({ state, onAddExe, onScan, onFinish }: Props) {
  const picking = usePickerOpen()
  const count = state.games.length
  const usesDrive = state.settings.destination === 'gdrive'
  const destReady = destinationUsable(state)
  const driveStarted = state.drive.connecting || state.drive.needsReconnect || (state.settings.gdriveClientId !== '' && !state.drive.connected)

  return (
    <div className="page welcome">
      <header className="welcome-head">
        <div className="welcome-glow" aria-hidden="true" />
        <AppIcon size={64} />
        <div>
          <h1>Pull up a chair.</h1>
          <p className="lede">One place to start the games you keep outside a launcher, with a copy of every save kept safe.</p>
        </div>
      </header>

      <ol className="welcome-steps">
        <li className={`welcome-step${count > 0 ? ' is-done' : ''}`}>
          <span className="step-num" aria-hidden="true">
            {count > 0 ? <Icon name="check" size={16} /> : '1'}
          </span>
          <div className="step-body">
            <div className="step-head">
              <h2>Add your games</h2>
              {count > 0 && <Chip tone="ok">{count === 1 ? '1 game added' : `${count} games added`}</Chip>}
            </div>
            <p className="muted">Point Fireplace at the folder your games live in and it proposes one game per subfolder.</p>
            <div className="row">
              <button className={`btn btn-large${count > 0 ? '' : ' btn-primary'}`} onClick={onScan} disabled={picking}>
                Scan a folder of games
              </button>
              <button className="btn btn-large" onClick={onAddExe} disabled={picking}>
                Choose a game’s .exe
              </button>
            </div>
          </div>
        </li>

        <li className={`welcome-step${destReady ? ' is-done' : ''}`}>
          <span className="step-num" aria-hidden="true">
            {destReady ? <Icon name="check" size={16} /> : '2'}
          </span>
          <div className="step-body">
            <div className="step-head">
              <h2>Choose where saves are kept</h2>
              {usesDrive ? <DriveBadge drive={state.drive} /> : destReady ? <Chip tone="ok">Ready</Chip> : null}
            </div>
            <DestinationChoice state={state} />
            {usesDrive ? (
              state.drive.connected && !state.drive.needsReconnect ? (
                <p className="muted">
                  Connected as <strong>{state.drive.accountEmail || 'your Google account'}</strong>.
                </p>
              ) : (
                <details className="more step-more" open={driveStarted}>
                  <summary>
                    <Icon name="chevron" size={14} /> Connect Google Drive now
                  </summary>
                  <div className="step-detail">
                    <p className="muted small">Google Drive needs a free client ID from your own Google Cloud project. You can also do this later in Settings; until then backups are kept on this PC.</p>
                    {/* The Cloud steps sit in the connect list itself: one level of folding, not a fold inside a fold. */}
                    <DriveConnect state={state} guide />
                  </div>
                </details>
              )
            ) : (
              <div className="step-detail">
                <LocalFolderPicker state={state} />
              </div>
            )}
            {/* A new PC: whatever the destination already holds can be set up again from here. */}
            {destReady && <FoundBackups destinationName={usesDrive ? 'Google Drive' : 'the backup folder'} />}
            <p className="muted small welcome-privacy">
              <Icon name="lock" size={13} /> Your saves go only where you choose: your own Google Drive or a folder you pick. Fireplace has no server of its own.
            </p>
          </div>
        </li>

        <ProtectStep games={state.games} />
      </ol>

      <footer className="welcome-foot">
        {count > 0 ? (
          <button className="btn btn-large btn-primary" onClick={onFinish}>
            Open my library
          </button>
        ) : (
          <button className="link welcome-skip" onClick={onFinish}>
            Skip for now
          </button>
        )}
        <span className="muted">{count > 0 && !destReady ? 'Until step 2 is done, backups are kept on this PC only.' : count === 0 ? 'You can add games and connect Drive at any time.' : ''}</span>
      </footer>
    </div>
  )
}

/** How many games step 3 lists before pointing to the Saves page. */
const SHOWN = 6

/**
 * Step 3: the save folders found for the games just added, each with where it was found and how sure Fireplace is.
 * Nothing is set until the user presses "Use" or "Use the N suggested folders".
 */
function ProtectStep({ games }: { games: Game[] }) {
  const notify = useToast()
  const suggested = useSuggestions(games)
  const [applying, setApplying] = useState<{ done: number; total: number } | null>(null)
  const [one, setOne] = useState<string | null>(null)
  const unset = sortGames(games.filter((g) => g.saveFolders.length === 0), 'name')
  const covered = games.length - unset.length
  const picks = unset.flatMap((game) => {
    const best = suggested[game.id]?.[0]
    return isConfident(best) ? [{ game, suggestion: best }] : []
  })
  const looking = unset.some((g) => suggested[g.id] === null)
  const done = games.length > 0 && unset.length === 0

  const useAll = async () => {
    if (applying || picks.length === 0) return
    setApplying({ done: 0, total: picks.length })
    const { applied, problems } = await applySuggestions(picks, (d) => setApplying({ done: d, total: picks.length }))
    setApplying(null)
    if (problems.length > 0) notify('error', `${applied > 0 ? `Set up ${applied}. ` : ''}${problems.length} could not be set up. ${problems.slice(0, 3).join(' ')}`)
  }

  const useOne = async (game: Game, s: SaveSuggestion) => {
    if (one || applying) return
    setOne(game.id)
    try {
      await api.updateGame(game.id, { saveFolders: [s.path] })
    } catch (e) {
      notify('error', `${game.name}: ${errorText(e)}`)
    } finally {
      setOne(null)
    }
  }

  return (
    <li className={`welcome-step${done ? ' is-done' : ''}`}>
      <span className="step-num" aria-hidden="true">
        {done ? <Icon name="check" size={16} /> : '3'}
      </span>
      <div className="step-body">
        <div className="step-head">
          <h2>Protect your saves</h2>
          {games.length > 0 && <Chip tone={done ? 'ok' : 'quiet'}>{`${covered} of ${games.length} set up`}</Chip>}
        </div>
        {games.length === 0 ? (
          <p className="muted">Once games are added, Fireplace looks for their save folders here, in emulator folders too, and you pick which to back up.</p>
        ) : done ? (
          <p className="muted">Every game has a save folder. Each is backed up whenever the game closes.</p>
        ) : (
          <>
            <p className="muted">Found by looking in the usual places, and in emulator folders for games whose files name their Steam app. Nothing is backed up until you choose.</p>
            <ul className="protect-step-list">
              {unset.slice(0, SHOWN).map((game) => {
                const list = suggested[game.id]
                const best = list?.[0]
                return (
                  <li key={game.id} className="protect-step-row">
                    <strong className="protect-step-name">{game.name}</strong>
                    {list === null ? (
                      <span className="muted small">
                        <Spinner size={11} /> Looking…
                      </span>
                    ) : best ? (
                      <span className="protect-step-found">
                        <SuggestionSource suggestion={best} />
                        <PathText path={best.displayPath} full={best.path} />
                      </span>
                    ) : (
                      <span className="muted small">Nothing yet. Games often make their save folder on first play.</span>
                    )}
                    {best && (
                      <button className="btn btn-small" onClick={() => useOne(game, best)} disabled={one !== null || applying !== null}>
                        {one === game.id && <Spinner size={11} />}
                        Use
                      </button>
                    )}
                  </li>
                )
              })}
            </ul>
            {unset.length > SHOWN && <p className="muted small">{unset.length - SHOWN} more on the Saves page, once you open your library.</p>}
            {/* Only when there is something to apply (or it is still being looked for). */}
            {(applying || picks.length > 0 || looking) && (
              <div className="row">
                <button className="btn btn-large" onClick={useAll} disabled={applying !== null || picks.length === 0}>
                  {applying && <Spinner />}
                  {applying ? `Setting up ${applying.done + 1} of ${applying.total}…` : looking && picks.length === 0 ? 'Looking for save folders…' : applyAllLabel(picks.length)}
                </button>
              </div>
            )}
          </>
        )}
      </div>
    </li>
  )
}
