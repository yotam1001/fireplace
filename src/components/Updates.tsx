import { useId, useState, type CSSProperties, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { api, errorText } from '../api'
import { formatBytes, formatDateTime, relativeInSentence } from '../format'
import { usePrefs } from '../lib/prefs'
import { acceptStatus, downloadFraction, showUpdateNotice, updateSummary, useUpdateStatus } from '../lib/updates'
import type { AppState, UpdateStatus } from '../types'
import { Hearth } from './Hearth'
import { Chip, Icon, Menu, Panel, Spinner, SwitchRow, useAction, useGuard, useToast } from './ui'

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

/** While Fireplace restarts to install, the whole window is the hearth, roaring. */
function Installing({ version }: { version?: string }) {
  return createPortal(
    <div className="hearth-overlay" role="status" aria-live="polite">
      <Hearth phase="installing" heat={1} size={300} />
      <strong>Updating Fireplace{version ? ` to ${version}` : ''}</strong>
      <p>It restarts by itself in a few seconds. Your library and saves are not touched.</p>
    </div>,
    document.body
  )
}

/** Restart / "when I'm done" / notes, for an update that is downloaded and verified. */
function ReadyActions({ status, onNotes, notesOpen, notesId }: { status: UpdateStatus; onNotes?: () => void; notesOpen?: boolean; notesId?: string }) {
  const { install, cancelWhenIdle, refused, working } = useInstall()
  const installing = working && <Installing version={status.available?.version} />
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
      {installing}
      <div className="update-actions">
        <button className="btn btn-small" onClick={() => void install(false)} disabled={working}>
          {working && <Spinner />} Restart to update
        </button>
        {onNotes && status.available?.notes && (
          <button className="link" aria-expanded={notesOpen} aria-controls={notesOpen ? notesId : undefined} onClick={onNotes}>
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

function Notes({ text, id }: { text: string; id?: string }) {
  return (
    <p className="update-notes" id={id}>
      {text}
    </p>
  )
}

/** The calm, dismissible app-wide notice for an update that is ready. Nothing is shown while checking or downloading. */
export function UpdateNotice() {
  const status = useUpdateStatus()
  const [prefs, setPrefs] = usePrefs()
  const [notesOpen, setNotesOpen] = useState(false)
  const notesId = useId()
  if (!showUpdateNotice(status, prefs.updateDismissed) || !status?.available) return null
  const { version, notes } = status.available
  return (
    <div className="notice notice-info" role="status">
      <Hearth phase="ready" heat={1} size={40} />
      <div className="notice-body">
        <strong>Fireplace {version} is ready</strong>
        <p>Restart to update. It takes a few seconds; your library and saves are not touched.</p>
        <ReadyActions status={status} notesOpen={notesOpen} notesId={notesId} onNotes={() => setNotesOpen((o) => !o)} />
        {notesOpen && notes && <Notes text={notes} id={notesId} />}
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
  const notesId = useId()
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

      {status.error && !busy && (
        <p className="update-error" role="alert">
          {status.error}
        </p>
      )}

      {status.available && status.download === 'none' && !busy && <Available version={status.available.version} notes={status.available.notes} />}

      {busy && status.download !== 'downloading' && (
        <UpdateFire phase="checking" heat={0.12}>
          <strong role="status">Looking for a new version…</strong>
        </UpdateFire>
      )}

      {status.download === 'downloading' && status.available && <Downloading version={status.available.version} fraction={downloadFraction(status)} downloaded={status.downloaded} total={status.total} />}

      {status.download === 'ready' && status.available && (
        <UpdateFire phase="ready" heat={1}>
          <div className="update-ready">
            <p>
              <strong>Fireplace {status.available.version}</strong> is downloaded and its signature checked
              {status.available.date ? ` (released ${formatDateTime(status.available.date)})` : ''}. It installs when you restart Fireplace.
            </p>
            <ReadyActions status={status} notesOpen={notesOpen} notesId={notesId} onNotes={() => setNotesOpen((o) => !o)} />
            {notesOpen && status.available.notes && <Notes text={status.available.notes} id={notesId} />}
          </div>
        </UpdateFire>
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

/** The fire beside what the updater is doing. */
function UpdateFire({ phase, heat, children }: { phase: 'checking' | 'downloading' | 'ready'; heat: number; children: ReactNode }) {
  return (
    <div className="update-hearth" style={{ '--heat': heat } as CSSProperties}>
      <Hearth phase={phase} heat={heat} size={132} />
      <div className="update-hearth-text">{children}</div>
    </div>
  )
}

/** The download: the fire's size is how much has arrived. With no size known yet, it burns low. */
function Downloading({ version, fraction, downloaded, total }: { version: string; fraction: number | null; downloaded: number; total: number }) {
  const label = `Downloading Fireplace ${version}`
  return (
    <UpdateFire phase="downloading" heat={fraction ?? 0.3}>
      <div role="status" aria-label={fraction === null ? label : `${label}, ${Math.round(fraction * 100)}%`}>
        <strong>{label}</strong>
        <p className="muted">{fraction === null ? 'Starting…' : `${Math.round(fraction * 100)}% · ${formatBytes(downloaded)} of ${formatBytes(total)}`}</p>
      </div>
    </UpdateFire>
  )
}

/**
 * The update button: a small fireplace at the foot of the sidebar, above "Add a game", there only while an
 * update is on its way. Found: an unlit fire (press to download). Downloading: the fire's size is the
 * progress. Ready: it blazes; press for Restart, "when I'm done" or What's new. Icon-only, so its
 * name says the version and state.
 */
export function UpdateButton({ onDetails }: { onDetails: () => void }) {
  const status = useUpdateStatus()
  const notify = useToast()
  const guard = useGuard()
  const [installing, setInstalling] = useState(false)
  if (!status?.available) return null
  const { version } = status.available

  // Found, not downloaded: only embers on the logs until the player starts the download.
  if (status.download === 'none') {
    const label = `Fireplace ${version} is available. Download it; it installs only when you restart.`
    return (
      <div className="update-fab">
        <button className="update-btn is-available" onClick={() => void guard(async () => acceptStatus(await api.downloadUpdate()))} aria-label={label} title={label}>
          <Hearth phase="checking" heat={0} size={27} compact />
        </button>
      </div>
    )
  }

  if (status.download === 'downloading') {
    const fraction = downloadFraction(status)
    const pct = fraction === null ? null : Math.round(fraction * 100)
    const label = `Downloading Fireplace ${version}${pct === null ? '' : `, ${pct}%`}. Show the details.`
    return (
      <div className="update-fab">
        <button className="update-btn is-downloading" onClick={onDetails} aria-label={label} title={label}>
          <Hearth phase="downloading" heat={fraction ?? 0.3} size={27} compact />
        </button>
      </div>
    )
  }
  if (status.download !== 'ready') return null

  const install = (whenIdle: boolean) =>
    guard(async () => {
      if (!whenIdle) setInstalling(true)
      try {
        acceptStatus(await api.installUpdate(whenIdle))
      } catch (e) {
        // Something would be cut short (a game is open, a backup is running): say what, and offer to wait.
        notify('info', `${errorText(e)} Choose “Update when I’m done” to install once it finishes.`)
      } finally {
        setInstalling(false)
      }
    })

  if (status.installWhenIdle) {
    const label = `Fireplace ${version} will install when you're done${status.blockedBy ? ` (${status.blockedBy.replace(/\.$/, '')})` : ''}.`
    return (
      <div className="update-fab">
        <Menu
          className="update-btn is-waiting"
          place="above-start"
          ariaLabel={label}
          title={label}
          label={<Hearth phase="ready" heat={0.6} size={27} compact />}
          items={[
            { key: 'now', label: 'Restart and update now', icon: 'refresh', onSelect: () => void install(false) },
            { key: 'cancel', label: 'Not yet', icon: 'x', onSelect: () => void guard(async () => acceptStatus(await api.cancelUpdateWhenIdle())) },
            { key: 'details', label: 'What’s new', icon: 'info', onSelect: onDetails }
          ]}
        />
      </div>
    )
  }

  const label = `Fireplace ${version} is ready. Restart to update.`
  return (
    <div className="update-fab">
      {installing && <Installing version={version} />}
      <Menu
        className="update-btn is-ready"
        place="above-start"
        ariaLabel={label}
        title={label}
        label={<Hearth phase="ready" heat={1} size={27} compact />}
        items={[
          { key: 'now', label: `Restart into ${version}`, icon: 'refresh', onSelect: () => void install(false) },
          { key: 'idle', label: 'Update when I’m done', icon: 'clock', onSelect: () => void install(true) },
          { key: 'details', label: 'What’s new', icon: 'info', onSelect: onDetails }
        ]}
      />
    </div>
  )
}

/** An update was found and waits for the player: the fire is laid but unlit until they start it. */
function Available({ version, notes }: { version: string; notes: string }) {
  const guard = useGuard()
  const [notesOpen, setNotesOpen] = useState(false)
  const notesId = useId()
  return (
    <UpdateFire phase="checking" heat={0}>
      <div className="update-ready">
        <p>
          <strong>Fireplace {version}</strong> is available. Download it when you like; it installs only when you restart Fireplace.
        </p>
        <div className="update-actions">
          <button className="btn btn-small btn-primary" onClick={() => void guard(async () => acceptStatus(await api.downloadUpdate()))}>
            <Icon name="download" /> Download {version}
          </button>
          {notes && (
            <button className="link" aria-expanded={notesOpen} aria-controls={notesOpen ? notesId : undefined} onClick={() => setNotesOpen((o) => !o)}>
              {notesOpen ? 'Hide release notes' : 'Release notes'}
            </button>
          )}
        </div>
        {notesOpen && notes && <Notes text={notes} id={notesId} />}
      </div>
    </UpdateFire>
  )
}
