import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { destinationUsable } from '../lib/library'
import { api, errorText } from '../api'
import { artworkApi, autoArtworkOf, setAutoArtwork } from '../lib/artwork'
import type { AppState } from '../types'
import { ConfirmDialog } from './dialogs'
import { Chip, Field, Icon, Notice, Spinner, usePickerOpen, useToast, withPicker } from './ui'
import { UpdatesSection } from './Updates'

// ---- one way to save a text setting -----------------------------------------------------
// Every text field in Settings behaves the same: Enter or leaving the field saves it, Escape
// puts the saved value back, and the field itself says "Saving…", "Saved" or what went wrong.

type CommitStatus = 'idle' | 'saving' | 'saved' | 'error'

interface CommitField {
  draft: string
  setDraft: (value: string) => void
  status: CommitStatus
  error: string | null
  /** Saves if needed. Resolves true when the saved value now matches the draft. */
  commit: () => Promise<boolean>
  bind: {
    value: string
    onChange: (e: { target: { value: string } }) => void
    onBlur: () => void
    onKeyDown: (e: KeyboardEvent<HTMLInputElement>) => void
    'aria-invalid': boolean
  }
}

function useCommitField(saved: string, save: (value: string) => Promise<unknown>, validate?: (value: string) => string | null): CommitField {
  const [draft, setDraftState] = useState(saved)
  const [status, setStatus] = useState<CommitStatus>('idle')
  const [error, setError] = useState<string | null>(null)
  const inFlight = useRef<Promise<boolean> | null>(null)
  const latest = useRef({ draft, saved, save, validate })
  latest.current = { draft, saved, save, validate }
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    return () => void (alive.current = false)
  }, [])

  // Follow the saved value when it changes underneath us.
  useEffect(() => {
    setDraftState(saved)
    setError(null)
  }, [saved])

  useEffect(() => {
    if (status !== 'saved') return
    const t = window.setTimeout(() => setStatus('idle'), 2400)
    return () => window.clearTimeout(t)
  }, [status])

  const setDraft = useCallback((value: string) => {
    setDraftState(value)
    latest.current.draft = value
    setError(null)
    setStatus((s) => (s === 'error' ? 'idle' : s))
  }, [])

  const commit = useCallback((): Promise<boolean> => {
    if (inFlight.current) return inFlight.current
    const { draft: value, saved: was, save: run, validate: check } = latest.current
    const next = value.trim()
    if (next === was) {
      if (value !== was) setDraftState(was)
      return Promise.resolve(true)
    }
    const problem = check?.(next) ?? null
    if (problem) {
      setError(problem)
      setStatus('error')
      return Promise.resolve(false)
    }
    setStatus('saving')
    setError(null)
    const work = run(next)
      .then(() => {
        if (alive.current) setStatus('saved')
        return true
      })
      .catch((e: unknown) => {
        if (alive.current) {
          setError(errorText(e))
          setStatus('error')
        }
        return false
      })
      .finally(() => {
        inFlight.current = null
      })
    inFlight.current = work
    return work
  }, [])

  return {
    draft,
    setDraft,
    status,
    error,
    commit,
    bind: {
      value: draft,
      onChange: (e) => setDraft(e.target.value),
      onBlur: () => void commit(),
      onKeyDown: (e) => {
        if (e.key === 'Enter') {
          e.preventDefault()
          void commit()
        } else if (e.key === 'Escape' && latest.current.draft !== latest.current.saved) {
          e.preventDefault()
          e.stopPropagation()
          setDraft(latest.current.saved)
        }
      },
      'aria-invalid': status === 'error'
    }
  }
}

function SaveState({ field, savedText = 'Saved' }: { field: CommitField; savedText?: string }): ReactNode {
  if (field.status === 'saving')
    return (
      <span className="save-state" role="status">
        <Spinner size={11} /> Saving…
      </span>
    )
  if (field.status === 'saved')
    return (
      <span className="save-state is-saved" role="status">
        <Icon name="check" size={12} /> {savedText}
      </span>
    )
  return null
}

// ---- Google Drive connection -----------------------------------------------------------

export function DriveBadge({ drive }: { drive: AppState['drive'] }) {
  if (drive.connecting) return <Chip tone="info">Connecting</Chip>
  if (drive.needsReconnect) return <Chip tone="error">Reconnect needed</Chip>
  if (drive.connected) return <Chip tone="ok">Connected</Chip>
  return <Chip tone="warn">Not connected</Chip>
}

/** The three steps that connect Google Drive. Used in Settings and in the first-run flow. */
export function DriveConnect({ state }: { state: AppState }) {
  const { settings, drive } = state
  const notify = useToast()
  const [starting, setStarting] = useState(false)
  const [disconnecting, setDisconnecting] = useState(false)
  const [clearing, setClearing] = useState(false)

  const clientId = useCommitField(settings.gdriveClientId, (value) => api.updateSettings({ gdriveClientId: value }))
  // The saved secret is never sent back to the interface, so its "saved value" is always empty.
  const secret = useCommitField('', async (value) => {
    await api.setDriveSecret(value)
    secret.setDraft('')
  })

  const locked = drive.connecting || starting
  const hasSecret = drive.hasClientSecret || secret.draft.trim() !== ''
  const canConnect = clientId.draft.trim() !== '' && hasSecret && !locked

  const connect = async () => {
    if (locked) return
    setStarting(true)
    try {
      // Nothing opens in the browser unless both values were accepted.
      if (!(await clientId.commit())) return
      if (!(await secret.commit())) return
      try {
        await api.connectDrive()
        notify('ok', 'Google Drive connected.')
      } catch (e) {
        // A sign-in the user cancelled is not a failure, wherever in the app they cancelled it from.
        if (!/cancel/i.test(errorText(e))) notify('error', errorText(e))
      }
    } finally {
      setStarting(false)
    }
  }

  const cancel = async () => {
    try {
      await api.cancelConnectDrive()
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  const clearSecret = async () => {
    if (clearing) return
    setClearing(true)
    try {
      await api.setDriveSecret('')
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setClearing(false)
    }
  }

  const idDone = settings.gdriveClientId !== ''
  const secretDone = drive.hasClientSecret
  const signedIn = drive.connected && !drive.needsReconnect

  return (
    <>
      {drive.needsReconnect && (
        <Notice tone="error" title="Google Drive needs to be reconnected">
          {drive.problem} New backups are kept on this PC and upload once you reconnect.
        </Notice>
      )}

      <ol className="steps">
        <li className={idDone ? 'is-done' : ''}>
          <Field
            label="OAuth client ID"
            status={<SaveState field={clientId} />}
            error={clientId.error}
            hint="From Google Cloud Console, under Credentials. It ends in .apps.googleusercontent.com and is not a secret. Changing it clears the saved client secret."
          >
            <input type="text" {...clientId.bind} placeholder="1234567890-abc123.apps.googleusercontent.com" className="mono" spellCheck={false} autoComplete="off" disabled={locked} />
          </Field>
        </li>
        <li className={secretDone ? 'is-done' : ''}>
          <Field
            label="Client secret"
            group
            status={<SaveState field={secret} savedText="Saved to Windows Credential Manager" />}
            error={secret.error}
            hint={
              drive.hasClientSecret
                ? 'A secret is saved in Windows Credential Manager. Type a new one to replace it.'
                : 'Google issues one for “Desktop app” clients and expects it at sign-in. It is kept in Windows Credential Manager, never in a file.'
            }
          >
            <div className="input-row">
              <input
                type="password"
                aria-label="Client secret"
                {...secret.bind}
                placeholder={drive.hasClientSecret ? 'Saved. Type to replace it' : 'GOCSPX-…'}
                className="mono"
                autoComplete="off"
                spellCheck={false}
                disabled={locked}
              />
              {drive.hasClientSecret && (
                <button className="btn btn-quiet" onClick={clearSecret} disabled={locked || clearing}>
                  {clearing && <Spinner />}
                  Forget secret
                </button>
              )}
            </div>
          </Field>
        </li>
        <li className={signedIn ? 'is-done' : ''}>
          <div className="field">
            <span className="field-head">
              <span className="field-label">Sign in with Google</span>
            </span>
            {drive.connecting ? (
              <div className="signin signin-waiting" role="status">
                <Spinner size={16} />
                <span>Waiting for you to finish signing in in your browser…</span>
                <button className="btn" onClick={cancel}>
                  Cancel
                </button>
              </div>
            ) : drive.connected ? (
              <div className="signin">
                <span className="signin-who">
                  {drive.needsReconnect ? 'Signed in before as ' : 'Connected as '}
                  <strong>{drive.accountEmail || 'your Google account'}</strong>
                </span>
                {drive.needsReconnect && (
                  <button className="btn btn-primary" onClick={connect} disabled={!canConnect}>
                    {starting && <Spinner />}
                    Reconnect
                  </button>
                )}
                <button className="btn btn-quiet" onClick={() => setDisconnecting(true)} disabled={locked}>
                  Disconnect
                </button>
              </div>
            ) : (
              <div className="signin">
                <button className="btn btn-primary" onClick={connect} disabled={!canConnect}>
                  {starting && <Spinner />}
                  {starting ? 'Checking…' : 'Connect Google Drive'}
                </button>
                <span className="field-hint">
                  {!clientId.draft.trim() ? 'Enter the client ID first.' : !hasSecret ? 'Enter the client secret first.' : 'Opens your browser. Fireplace asks only for access to files it creates.'}
                </span>
              </div>
            )}
          </div>
        </li>
      </ol>

      {disconnecting && (
        <ConfirmDialog
          title="Disconnect Google Drive?"
          confirmLabel="Disconnect"
          workingLabel="Disconnecting…"
          onClose={() => setDisconnecting(false)}
          onConfirm={async () => {
            try {
              await api.disconnectDrive()
              setDisconnecting(false)
            } catch (e) {
              notify('error', errorText(e))
            }
          }}
        >
          <p>Fireplace will forget its sign-in and ask Google to revoke it. Backups already in your Drive stay where they are.</p>
          <p className="muted">Until you connect again, saves are not backed up.</p>
        </ConfirmDialog>
      )}
    </>
  )
}

// ---- destination choice ------------------------------------------------------------------

export function DestinationChoice({ state }: { state: AppState }) {
  const notify = useToast()
  const [switching, setSwitching] = useState(false)
  const group = useRef<HTMLDivElement>(null)
  const current = state.settings.destination
  const choose = async (destination: 'gdrive' | 'local') => {
    if (switching || destination === state.settings.destination) return
    setSwitching(true)
    try {
      await api.updateSettings({ destination })
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setSwitching(false)
    }
  }
  // A radio group is one tab stop; the arrow keys move between (and choose) its options.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp'].includes(e.key)) return
    e.preventDefault()
    const next = current === 'gdrive' ? 'local' : 'gdrive'
    group.current?.querySelector<HTMLElement>(`[data-value="${next}"]`)?.focus()
    void choose(next)
  }
  const option = (value: 'gdrive' | 'local', icon: 'cloud' | 'folder', title: string, text: string) => (
    <button role="radio" data-value={value} aria-checked={current === value} tabIndex={current === value ? 0 : -1} className="choice" onClick={() => choose(value)} aria-disabled={switching}>
      <Icon name={icon} size={22} />
      <span>
        <strong>{title}</strong>
        <small>{text}</small>
      </span>
      <span className="choice-mark" aria-hidden="true" />
    </button>
  )
  return (
    <div className="choices" role="radiogroup" aria-label="Backup destination" ref={group} onKeyDown={onKeyDown}>
      {option('gdrive', 'cloud', 'Google Drive', 'Uploads to your own Drive through Google’s API. Recommended.')}
      {option('local', 'folder', 'A folder on this PC', 'Any folder, including one synced by another cloud app.')}
    </div>
  )
}

const CONSOLE_URL = 'https://console.cloud.google.com/'

/** The app may not open links itself, so the address is offered as something to copy. */
function CopyAddress({ url }: { url: string }) {
  const [state, setState] = useState<'idle' | 'copied' | 'failed'>('idle')
  useEffect(() => {
    if (state === 'idle') return
    const t = window.setTimeout(() => setState('idle'), 2600)
    return () => window.clearTimeout(t)
  }, [state])
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url)
      setState('copied')
    } catch {
      setState('failed')
    }
  }
  return (
    <button type="button" className="copy-link" onClick={copy} title="Copy this address, then paste it into your browser">
      <span className="mono">{url.replace(/^https:\/\//, '').replace(/\/$/, '')}</span>
      <span className="copy-link-state" role="status">
        {state === 'copied' ? (
          <>
            <Icon name="check" size={12} /> Copied
          </>
        ) : state === 'failed' ? (
          'Select and copy it by hand'
        ) : (
          'Copy'
        )}
      </span>
    </button>
  )
}

/** The Google Cloud steps, inside the app: the packaged app has no README to point at. */
export function DriveGuide({ open = false }: { open?: boolean }) {
  return (
    <details className="guide" open={open}>
      <summary>
        <Icon name="chevron" size={14} /> How to get a client ID and secret (about five minutes, once)
      </summary>
      <ol className="guide-steps">
        <li>
          <strong>Create a project.</strong> Open <CopyAddress url={CONSOLE_URL} /> in your browser, signed in with the Google account whose Drive you want to use. In the project picker choose <em>New project</em>,
          give it any name, and make sure it is selected.
        </li>
        <li>
          <strong>Enable the Drive API.</strong> Go to <em>APIs &amp; Services → Library</em>, find <em>Google Drive API</em> and press <em>Enable</em>.
        </li>
        <li>
          <strong>Set up the consent screen.</strong> Open <em>OAuth consent screen</em> (Google also calls it <em>Google Auth Platform</em>) and press <em>Get started</em>. Any app name, your own email, audience{' '}
          <em>External</em>. Then, under <em>Audience → Test users</em>, add your own Google address.
        </li>
        <li>
          <strong>Create the client.</strong> Under <em>Clients</em> choose <em>Create client</em>, application type <em>Desktop app</em>. Copy the <em>Client ID</em> and the <em>Client secret</em> into the two
          fields here.
        </li>
        <li>
          <strong>Connect.</strong> Press <em>Connect Google Drive</em> and pick your account. Google warns that the app is not verified; that is expected for a personal client, so choose <em>Continue</em>. On the next
          screen leave the Google Drive access box <em>ticked</em> (Fireplace cannot back up without it), then choose <em>Continue</em> again.
        </li>
      </ol>
      <p className="muted small">
        Sign-ins for a project left in <em>Testing</em> expire after 7 days; Fireplace then asks you to reconnect and keeps backups on this PC until you do. Pressing <em>Publish app</em> under <em>Audience</em> removes
        that limit, and Google does not ask for a review for the single permission Fireplace uses. That permission only covers files Fireplace creates.
      </p>
    </details>
  )
}

export function LocalFolderPicker({ state }: { state: AppState }) {
  const picking = usePickerOpen()
  const [saving, setSaving] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const choose = async () => {
    if (saving) return
    setSaving(true)
    setProblem(null)
    try {
      const picked = await withPicker(() => api.pickFolder('Choose where backups are stored'))
      if (picked) await api.updateSettings({ localFolder: picked })
    } catch (e) {
      // e.g. a folder inside one of the save folders, or a network path.
      setProblem(errorText(e))
    } finally {
      setSaving(false)
    }
  }
  return (
    <Field label="Backup folder" group error={problem} hint="Backups are written here, one subfolder per game. Files that did not change are stored once, not in every backup.">
      <div className="input-row">
        <input type="text" aria-label="Backup folder" value={state.settings.localFolder} readOnly placeholder="No folder chosen" className="mono" />
        <button className="btn" onClick={choose} disabled={saving || picking}>
          {saving && <Spinner />}
          Browse…
        </button>
      </div>
    </Field>
  )
}

// ---- page ---------------------------------------------------------------------------------

export function SettingsPage({ state }: { state: AppState }) {
  const { settings, drive } = state
  const notify = useToast()
  const [retrying, setRetrying] = useState(false)
  const [toggling, setToggling] = useState(false)
  const [artToggling, setArtToggling] = useState(false)
  const autoArtwork = autoArtworkOf(settings)
  const [achToggling, setAchToggling] = useState(false)
  const setAchievements = async (on: boolean) => {
    if (achToggling) return
    setAchToggling(true)
    try {
      await api.updateSettings({ achievements: on })
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setAchToggling(false)
    }
  }
  const [matching, setMatching] = useState(false)
  const withoutArt = state.games.filter((g) => !g.artwork && !g.coverFile).length
  const matchAll = async () => {
    if (matching) return
    setMatching(true)
    try {
      const queued = await artworkApi.matchAll()
      notify('info', queued > 0 ? `Looking up artwork for ${queued} ${queued === 1 ? 'game' : 'games'}. Covers appear as they are found.` : 'There is nothing to look up.')
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setMatching(false)
    }
  }
  const setArtwork = async (on: boolean) => {
    if (artToggling) return
    setArtToggling(true)
    try {
      await setAutoArtwork(on)
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setArtToggling(false)
    }
  }

  const rootFolder = useCommitField(settings.gdriveRootFolder, (value) => api.updateSettings({ gdriveRootFolder: value }), (v) => (v === '' ? 'Give the folder a name.' : null))
  const retention = useCommitField(
    String(settings.retention),
    (value) => api.updateSettings({ retention: Number(value) }),
    (v) => (/^\d+$/.test(v) && Number(v) >= 1 && Number(v) <= 200 ? null : 'Enter a whole number from 1 to 200.')
  )

  const setAuto = async (on: boolean) => {
    if (toggling) return
    setToggling(true)
    try {
      await api.updateSettings({ autoBackupOnExit: on })
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setToggling(false)
    }
  }

  const retryUploads = async () => {
    if (retrying) return
    setRetrying(true)
    try {
      const report = await api.retryUploads()
      const failed = report.failures?.length ?? 0
      if (failed > 0) notify('error', `${failed} ${failed === 1 ? 'game' : 'games'} could not be uploaded: ${report.failures.map((f) => `${f.gameKey}: ${f.message}`).join(' ')}`)
      else if (report.error && report.uploaded === 0) notify(destinationUsable(state) ? 'error' : 'info', report.error)
      else if (report.uploaded > 0) notify('ok', `Uploaded ${report.uploaded} waiting backup${report.uploaded === 1 ? '' : 's'}.`)
      else notify('info', report.remaining > 0 ? `${report.remaining} still waiting to upload.` : 'Nothing was waiting to upload.')
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setRetrying(false)
    }
  }

  const usesDrive = settings.destination === 'gdrive'

  return (
    <div className="page settings">
      <header className="page-head">
        <div>
          <h1>Settings</h1>
          <p className="lede">Changes save as you make them. A text field saves when you press Enter or leave it; Escape puts back the saved value.</p>
        </div>
      </header>

      <section className="panel" aria-labelledby="set-dest">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="set-dest">Where backups go</h2>
          </div>
        </header>
        <DestinationChoice state={state} />
      </section>

      {usesDrive ? (
        <section className="panel" aria-labelledby="set-drive">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="set-drive">Google Drive</h2>
              <p className="muted">
                Fireplace signs in with an OAuth client you create in your own Google Cloud project, so no one else’s credentials are involved. It can only see the files it creates.
              </p>
            </div>
            <DriveBadge drive={drive} />
          </header>
          <DriveGuide open={!drive.connected && !settings.gdriveClientId} />
          <DriveConnect state={state} />
          <Field label="Drive folder" status={<SaveState field={rootFolder} />} error={rootFolder.error} hint="Backups go into this folder in My Drive, one subfolder per game.">
            <input type="text" {...rootFolder.bind} maxLength={80} className="narrow" spellCheck={false} />
          </Field>
        </section>
      ) : (
        <section className="panel" aria-labelledby="set-folder">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="set-folder">Folder on this PC</h2>
            </div>
            {destinationUsable(state) ? <Chip tone="ok">Ready</Chip> : <Chip tone="warn">No folder chosen</Chip>}
          </header>
          <LocalFolderPicker state={state} />
        </section>
      )}

      <section className="panel" aria-labelledby="set-behaviour">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="set-behaviour">Backup behaviour</h2>
          </div>
        </header>
        <label className="switch-row">
          <span>
            <strong>Back up when a game closes</strong>
            <small>Runs for every game that has a save folder. Nothing is uploaded if the saves have not changed.</small>
          </span>
          <input type="checkbox" role="switch" className="switch" checked={settings.autoBackupOnExit} onChange={(e) => void setAuto(e.target.checked)} disabled={toggling} />
        </label>
        <div className="fact-row">
          <Icon name="clock" size={18} />
          <span>
            <strong>Fireplace stays in the tray while it is needed</strong>
            <small>Closing the window while a game is running or a backup is in flight hides Fireplace to the notification area, so the session is still timed and the backup still finishes. It closes fully once nothing is running.</small>
          </span>
        </div>
        <Field label="Backups to keep per game" status={<SaveState field={retention} />} error={retention.error} hint="Older backups are removed once there are more than this (1 to 200).">
          <input type="text" inputMode="numeric" {...retention.bind} className="narrow" maxLength={3} />
        </Field>
      </section>

      {autoArtwork !== undefined && (
        <section className="panel" aria-labelledby="set-art">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="set-art">Artwork</h2>
            </div>
          </header>
          <label className="switch-row">
            <span>
              <strong>Find artwork automatically</strong>
              <small>
                When you add a game, Fireplace looks it up on Steam for a cover, banner and logo. Looking up artwork sends the game’s title to Steam, and nothing else. Games without a match
                keep a generated cover, and you can change any game’s artwork from its page.
              </small>
            </span>
            <input type="checkbox" role="switch" className="switch" checked={autoArtwork} onChange={(e) => void setArtwork(e.target.checked)} disabled={artToggling} />
          </label>
          {autoArtwork && withoutArt > 0 && (
            <div className="row">
              <button className="btn" onClick={matchAll} disabled={matching}>
                {matching && <Spinner />}
                Look up the {withoutArt} {withoutArt === 1 ? 'game' : 'games'} without artwork
              </button>
            </div>
          )}
        </section>
      )}

      <section className="panel" aria-labelledby="set-ach">
        <header className="panel-head">
          <div className="panel-titles">
            <h2 id="set-ach">Achievements</h2>
          </div>
        </header>
        <label className="switch-row">
          <span>
            <strong>Show achievements</strong>
            <small>
              Turning this on reads the achievement files your games write on this PC, and sends each matched game’s Steam ID to Steam to fetch achievement names and icons. Nothing about you is sent. While it
              is off, no files are read and Steam is not asked.
            </small>
          </span>
          <input type="checkbox" role="switch" className="switch" checked={settings.achievements !== false} onChange={(e) => void setAchievements(e.target.checked)} disabled={achToggling} />
        </label>
      </section>

      <UpdatesSection state={state} />

      {state.pendingUploads > 0 && (
        <section className="panel" aria-labelledby="set-queue">
          <header className="panel-head">
            <div className="panel-titles">
              <h2 id="set-queue">Waiting to upload</h2>
              <p className="muted">
                {state.pendingUploads} backup{state.pendingUploads === 1 ? ' is' : 's are'} saved on this PC because the destination could not be reached. Fireplace retries every few minutes
                and when it starts.
              </p>
            </div>
            <button className="btn" onClick={retryUploads} disabled={retrying || !destinationUsable(state)} title={!destinationUsable(state) ? 'The destination has to be ready first' : undefined}>
              {retrying && <Spinner />} {retrying ? 'Uploading…' : 'Retry now'}
            </button>
          </header>
        </section>
      )}
    </div>
  )
}
