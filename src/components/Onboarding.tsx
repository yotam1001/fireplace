import { destinationUsable } from '../lib/library'
import type { AppState } from '../types'
import { AppIcon } from './Mark'
import { DestinationChoice, DriveBadge, DriveConnect, DriveGuide, LocalFolderPicker } from './SettingsPage'
import { Chip, Icon, usePickerOpen } from './ui'

interface Props {
  state: AppState
  onAddExe: () => void
  onScan: () => void
  onFinish: () => void
}

/**
 * First run: two real steps (games, then where saves go), on one screen. The Google credentials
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
                <Icon name="folder" /> Scan a folder of games
              </button>
              <button className="btn btn-large" onClick={onAddExe} disabled={picking}>
                <Icon name="plus" /> Choose a game’s .exe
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
                    <DriveGuide />
                    <DriveConnect state={state} />
                  </div>
                </details>
              )
            ) : (
              <div className="step-detail">
                <LocalFolderPicker state={state} />
              </div>
            )}
          </div>
        </li>
      </ol>

      <footer className="welcome-foot">
        <button className={`btn btn-large${count > 0 ? ' btn-primary' : ''}`} onClick={onFinish}>
          {count > 0 ? 'Open my library' : 'Skip for now'}
        </button>
        <span className="muted">{count > 0 && !destReady ? 'Until step 2 is done, backups are kept on this PC only.' : count === 0 ? 'You can add games and connect Drive at any time.' : ''}</span>
      </footer>
    </div>
  )
}
