import { useState } from 'react'
import { api, errorText } from '../api'
import { formatDateTime, relativeInSentence } from '../format'
import { usePrefs } from '../lib/prefs'
import { acceptStatus, downloadFraction, showUpdateNotice, updateSummary, useUpdateStatus } from '../lib/updates'
import type { AppState, UpdateStatus } from '../types'
import { Chip, Icon, Panel, Spinner, SwitchRow, useAction, useGuard, useToast, Working } from './ui'

/**
 * "Restart to update", shared by the notice and Settings. While something would be cut short (a game is open, a backup
 * is running), asking explains why and offers to update as soon as it is done, instead of restarting.
 */
function useInstall() {
  const guard = useGuard()
  const [refused, setRefused] = useState<string | null>(null)
  const [install, working] = useAction(
    async (whenIdle: boolean) => {
      // On success Fireplace closes here and the new version starts; there is nothing more to do.
      acceptStatus(await api.installUpdate(whenIdle))
      setRefused(null)
    },
    // Refused because something is still going on: say so, next to the button.
    (e) => setRefused(errorText(e))
  )
  const cancelWhenIdle = () => guard(async () => acceptStatus(await api.cancelUpdateWhenIdle()))
  return { install, cancelWhenIdle, refused, working }
}

/** Restart / "when I'm done" / notes, for an update that is downloaded and verified. */
function ReadyActions({ status, onNotes, notesOpen }: { status: UpdateStatus; onNotes?: () => void; notesOpen?: boolean }) {
  const { install, cancelWhenIdle, refused, working } = useInstall()
  if (status.installWhenIdle) {
    return (
      <div className="update-actions">
        <span className="update-wait">
          <Spinner size={12} /> Fireplace will update by itself once {status.blockedBy ? 'that is' : 'everything is'} done.
        </span>
        <button className="link" onClick={() => void cancelWhenIdle()}>
          Not yet
        </button>
      </div>
    )
  }
  return (
    <>
      <div className="update-actions">
        <button className="btn btn-small" onClick={() => void install(false)} disabled={working}>
          {working && <Spinner />} Restart to update
        </button>
        {onNotes && status.available?.notes && (
          <button className="link" aria-expanded={notesOpen} onClick={onNotes}>
            {notesOpen ? 'Hide release notes' : 'Release notes'}
          </button>
        )}
      </div>
      {refused && (
        <div className="update-refused" role="status">
          <p>{refused}</p>
          <button className="btn btn-small" onClick={() => void install(true)} disabled={working}>
            Update when I’m done
          </button>
        </div>
      )}
    </>
  )
}

function Notes({ text }: { text: string }) {
  return <p className="update-notes">{text}</p>
}

/** The calm, dismissible app-wide notice for an update that is ready. Nothing is shown while checking or downloading. */
export function UpdateNotice() {
  const status = useUpdateStatus()
  const [prefs, setPrefs] = usePrefs()
  const [notesOpen, setNotesOpen] = useState(false)
  if (!showUpdateNotice(status, prefs.updateDismissed) || !status?.available) return null
  const { version, notes } = status.available
  return (
    <div className="notice notice-info" role="status">
      <Icon name="refresh" size={18} />
      <div className="notice-body">
        <strong>Fireplace {version} is ready</strong>
        <p>Restart to update. It takes a few seconds; your library and saves are not touched.</p>
        <ReadyActions status={status} notesOpen={notesOpen} onNotes={() => setNotesOpen((o) => !o)} />
        {notesOpen && notes && <Notes text={notes} />}
      </div>
      <div className="notice-action">
        <button className="icon-btn" aria-label="Dismiss" title="Dismiss (it stays available in Settings)" onClick={() => setPrefs({ updateDismissed: version })}>
          <Icon name="x" />
        </button>
      </div>
    </div>
  )
}

/** The Updates section of Settings: version, last check, the toggle and "Check for updates". */
export function UpdatesSection({ state }: { state: AppState }) {
  const status = useUpdateStatus()
  const notify = useToast()
  const [notesOpen, setNotesOpen] = useState(false)
  const [check, checking] = useAction(async () => {
    const next = await api.checkForUpdates()
    acceptStatus(next)
    // A failure is shown in this section, not as an alarm.
    if (!next.error && !next.available) notify('ok', `Fireplace ${next.currentVersion} is up to date.`)
  })
  const [setAuto, toggling] = useAction((on: boolean) => api.updateSettings({ autoUpdateCheck: on }))
  if (!status) return null
  const summary = updateSummary(status)
  const busy = checking || status.checking

  return (
    <Panel
      id="set-updates"
      title="Updates"
      sub={
        <p className="muted">
          Fireplace {status.currentVersion}. {status.lastChecked ? `Last checked ${relativeInSentence(status.lastChecked)}.` : 'Not checked yet.'}
        </p>
      }
      aside={
        summary.tone === 'info' ? (
          <Chip tone="info">{summary.text}</Chip>
        ) : summary.tone === 'quiet' && status.download === 'ready' ? (
          <Chip tone="quiet" icon="refresh">
            {summary.text}
          </Chip>
        ) : (
          <Chip tone={summary.tone}>{summary.text}</Chip>
        )
      }
    >

      {status.error && !busy && <p className="update-error">{status.error}</p>}

      {status.download === 'downloading' && status.available && <Working label={`Downloading Fireplace ${status.available.version}`} fraction={downloadFraction(status)} />}

      {status.download === 'ready' && status.available && (
        <div className="update-ready">
          <p>
            <strong>Fireplace {status.available.version}</strong> is downloaded and its signature checked
            {status.available.date ? ` (released ${formatDateTime(status.available.date)})` : ''}. It installs when you restart Fireplace.
          </p>
          <ReadyActions status={status} notesOpen={notesOpen} onNotes={() => setNotesOpen((o) => !o)} />
          {notesOpen && status.available.notes && <Notes text={status.available.notes} />}
        </div>
      )}

      <SwitchRow
        title="Automatically check for updates"
        note="At start and every six hours, from GitHub; nothing about you is sent. Installs only when you restart."
        checked={state.settings.autoUpdateCheck !== false}
        onChange={(on) => void setAuto(on)}
        disabled={toggling}
      />
      <div className="row">
        <button className="btn" onClick={() => void check()} disabled={busy}>
          {busy && <Spinner />} {busy ? 'Checking…' : 'Check for updates'}
        </button>
        {status.testEndpoint && <span className="muted">Using a local test update source.</span>}
      </div>
    </Panel>
  )
}
