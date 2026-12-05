import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { checkClientId, CLOUD_LINKS } from '../lib/drive'
import { describeFlush, destinationUsable } from '../lib/library'
import { api, errorText } from '../api'
import { artworkApi, autoArtworkOf, setAutoArtwork } from '../lib/artwork'
import type { AppState, Diagnostics, SettingsPatch } from '../types'
import { ConfirmDialog } from './dialogs'
import { Chip, Field, Icon, Notice, Spinner, usePickerOpen, useToast, withPicker, type IconName } from './ui'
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

/**
 * A Google Cloud page, opened in the browser. If the browser cannot be opened, the address is
 * copied instead so it can be pasted.
 */
function CloudLink({ url, children }: { url: string; children: ReactNode }) {
  const notify = useToast()
  const open = async () => {
    try {
      await api.openHelpLink(url)
    } catch (e) {
      try {
        await navigator.clipboard.writeText(url)
        notify('info', `Could not open your browser, so the address was copied: ${url}`)
      } catch {
        notify('error', `${errorText(e)} The address is ${url}`)
      }
    }
  }
  return (
    <button type="button" className="link cloud-link" onClick={() => void open()} title={url}>
      {children}
      <Icon name="external" size={13} />
    </button>
  )
}

/**
 * The Google Cloud half of the setup, as steps of the same list as the fields that follow. Each step
 * links straight to the page it happens on. Once a client ID is saved they are done, and only their
 * titles remain.
 */
function CloudSteps({ done }: { done: boolean }) {
  const step = (title: string, body: ReactNode) => (
    <li className={done ? 'is-done' : ''}>
      <strong className="step-title">{title}</strong>
      {!done && <div className="step-body">{body}</div>}
    </li>
  )
  return (
    <>
      {step(
        'Create a Google Cloud project',
        <>
          <p>Signed in with the Google account whose Drive you want to use. Any name will do.</p>
          <CloudLink url={CLOUD_LINKS.project}>New project</CloudLink>
        </>
      )}
      {step(
        'Turn on the Google Drive API',
        <>
          <p>Make sure the new project is selected, then press Enable.</p>
          <CloudLink url={CLOUD_LINKS.driveApi}>Google Drive API</CloudLink>
        </>
      )}
      {step(
        'Set up the sign-in screen',
        <>
          <p>
            Press <em>Get started</em>: any app name, your own email, audience <em>External</em>. Then add your own Google address under <em>Audience → Test users</em>.
          </p>
          <span className="row">
            <CloudLink url={CLOUD_LINKS.consent}>Sign-in setup</CloudLink>
            <CloudLink url={CLOUD_LINKS.audience}>Test users</CloudLink>
          </span>
        </>
      )}
      {step(
        'Create a Desktop app client',
        <>
          <p>
            Application type <em>Desktop app</em>. Google then shows a client ID and a client secret: paste them below.
          </p>
          <CloudLink url={CLOUD_LINKS.client}>Create client</CloudLink>
        </>
      )}
    </>
  )
}

/** The three steps that connect Google Drive (seven with `guide`, which adds the Google Cloud steps first). Used in Settings and in the first-run flow. */
export function DriveConnect({ state, guide = false }: { state: AppState; guide?: boolean }) {
  const { settings, drive } = state
  const notify = useToast()
  const [starting, setStarting] = useState(false)
  const [disconnecting, setDisconnecting] = useState(false)
  const [clearing, setClearing] = useState(false)

  const clientId = useCommitField(settings.gdriveClientId, (value) => api.updateSettings({ gdriveClientId: value }), checkClientId)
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

  const disconnectDialog = disconnecting && (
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
  )

  // Connected and working: one card says so. The setup steps are only needed again after a disconnect.
  if (signedIn && !drive.connecting) {
    return (
      <>
        <div className="drive-summary">
          <span className="drive-summary-icon" aria-hidden="true">
            <Icon name="cloud" size={20} />
          </span>
          <div className="drive-summary-text">
            <strong>Connected as {drive.accountEmail || 'your Google account'}</strong>
            <span className="muted">
              Backups go to <span className="mono">My Drive / {settings.gdriveRootFolder}</span>. Fireplace can only see the files it creates there.
            </span>
          </div>
          <button className="btn btn-quiet" onClick={() => setDisconnecting(true)} disabled={locked}>
            Disconnect
          </button>
        </div>
        {disconnectDialog}
      </>
    )
  }

  return (
    <>
      {drive.needsReconnect && (
        <Notice tone="error" title="Google Drive needs to be reconnected">
          {drive.problem} New backups are kept on this PC and upload once you reconnect.
        </Notice>
      )}

      <ol className="steps">
        {guide && <CloudSteps done={idDone} />}
        <li className={idDone ? 'is-done' : ''}>
          <Field
            label="Paste the client ID"
            status={<SaveState field={clientId} />}
            error={clientId.error}
            hint="It ends in .apps.googleusercontent.com and is not a secret. Changing it clears the saved client secret."
          >
            <input type="text" {...clientId.bind} placeholder="1234567890-abc123.apps.googleusercontent.com" className="mono" spellCheck={false} autoComplete="off" disabled={locked} />
          </Field>
        </li>
        <li className={secretDone ? 'is-done' : ''}>
          <Field
            label="Paste the client secret"
            group
            status={<SaveState field={secret} savedText="Saved to Windows Credential Manager" />}
            error={secret.error}
            hint={
              drive.hasClientSecret
                ? 'A secret is saved in Windows Credential Manager. Type a new one to replace it.'
                : 'It starts with GOCSPX-. It is kept in Windows Credential Manager, never in a file.'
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
                  Signed in before as <strong>{drive.accountEmail || 'your Google account'}</strong>
                </span>
                <button className="btn btn-primary" onClick={connect} disabled={!canConnect}>
                  {starting && <Spinner />}
                  Reconnect
                </button>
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
                  {!clientId.draft.trim() ? 'Paste the client ID first.' : !hasSecret ? 'Paste the client secret first.' : 'Opens your browser. Google says the app is unverified: that is expected for your own client, so choose Continue, and leave the Drive box ticked.'}
                </span>
              </div>
            )}
          </div>
        </li>
      </ol>

      {disconnectDialog}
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
    <Field label="Backup folder" group error={problem} hint="One subfolder per game. Unchanged files are stored once.">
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

// ---- about & diagnostics -------------------------------------------------------------------

function AboutSection() {
  const notify = useToast()
  const [info, setInfo] = useState<Diagnostics | null>(null)
  const [copying, setCopying] = useState(false)
  useEffect(() => {
    let alive = true
    api
      .getDiagnostics()
      .then((d) => alive && setInfo(d))
      .catch(() => undefined)
    return () => {
      alive = false
    }
  }, [])
  const copy = async () => {
    if (copying) return
    setCopying(true)
    try {
      // Fresh, so the log includes whatever just went wrong.
      const d = await api.getDiagnostics()
      setInfo(d)
      await navigator.clipboard.writeText(d.report)
      notify('ok', 'Diagnostics copied. Paste them into your bug report.')
    } catch (e) {
      notify('error', `Could not copy the diagnostics. ${errorText(e)}`)
    } finally {
      setCopying(false)
    }
  }
  return (
    <section className="panel" aria-labelledby="set-about">
      <header className="panel-head">
        <div className="panel-titles">
          <h2 id="set-about">About Fireplace</h2>
          <p className="muted">{info ? `Version ${info.version}` : ' '}</p>
        </div>
      </header>
      <dl className="facts">
        <div>
          <dt>Library and settings</dt>
          <dd className="mono path">{info?.dataDir ?? '…'}</dd>
        </div>
        <div>
          <dt>Log</dt>
          <dd className="mono path">{info?.logPath ?? '…'}</dd>
        </div>
      </dl>
      <div className="fact-row">
        <Icon name="shield" size={18} />
        <span>
          <strong>Diagnostics for a bug report</strong>
          <small>Versions, a setup summary (no game names) and the recent log, with tokens, secrets, emails and your user name removed.</small>
        </span>
      </div>
      <div className="row">
        <button className="btn" onClick={() => void copy()} disabled={copying}>
          {copying ? <Spinner /> : <Icon name="copy" size={15} />}
          Copy diagnostics
        </button>
      </div>
    </section>
  )
}

// ---- page ---------------------------------------------------------------------------------

type SectionKey = 'backups' | 'drive' | 'library' | 'achievements' | 'updates' | 'about'
const SECTIONS: [SectionKey, string, IconName][] = [
  ['backups', 'Backups', 'shield'],
  ['drive', 'Google Drive', 'cloud'],
  ['library', 'Library & artwork', 'image'],
  ['achievements', 'Achievements', 'trophy'],
  ['updates', 'Updates', 'refresh'],
  ['about', 'About & diagnostics', 'info']
]
/** The label in the narrow layout, where the sections are a row of words above the section. */
const SHORT: Partial<Record<SectionKey, string>> = { library: 'Library', about: 'About' }
/** The section last open, for coming back to Settings in the same session. */
let lastSection: SectionKey = 'backups'

/** True while the section list is laid out as a row above the section (see the 1000px rule in styles.css). */
function useNarrowSettings(): boolean {
  const query = '(max-width: 1000px)'
  const [narrow, setNarrow] = useState(() => window.matchMedia(query).matches)
  useEffect(() => {
    const mq = window.matchMedia(query)
    const on = () => setNarrow(mq.matches)
    mq.addEventListener('change', on)
    return () => mq.removeEventListener('change', on)
  }, [])
  return narrow
}

export function SettingsPage({ state }: { state: AppState }) {
  const { settings, drive } = state
  const notify = useToast()
  const [section, setSectionState] = useState<SectionKey>(lastSection)
  const setSection = (key: SectionKey) => {
    lastSection = key
    setSectionState(key)
  }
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
  // Pop-ups, progress and the chime: one switch each, saved as it is flipped.
  const [popupSaving, setPopupSaving] = useState(false)
  const setPopupSetting = async (patch: Pick<SettingsPatch, 'achievementPopups' | 'achievementProgress' | 'achievementSound'>) => {
    if (popupSaving) return
    setPopupSaving(true)
    try {
      await api.updateSettings(patch)
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setPopupSaving(false)
    }
  }
  const [previewing, setPreviewing] = useState(false)
  const previewPopups = async () => {
    setPreviewing(true)
    try {
      await api.previewPopups()
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      // The button rests while the examples play, so a second press does not queue them twice.
      window.setTimeout(() => setPreviewing(false), 4000)
    }
  }
  const popupsOn = settings.achievementPopups !== false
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

  const [sessionToggling, setSessionToggling] = useState(false)
  const setSession = async (patch: { sessionBackups?: boolean; sessionBackupMinutes?: number }) => {
    if (sessionToggling) return
    setSessionToggling(true)
    try {
      await api.updateSettings(patch)
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setSessionToggling(false)
    }
  }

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
      const { kind, text } = describeFlush(report, destinationUsable(state), (key) => state.games.find((g) => g.backupKey === key)?.name ?? key)
      notify(kind, text)
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setRetrying(false)
    }
  }

  const usesDrive = settings.destination === 'gdrive'
  const flags: Partial<Record<SectionKey, 'warn' | 'error'>> = {
    backups: state.pendingUploads > 0 || !destinationUsable(state) ? 'warn' : undefined,
    drive: usesDrive && drive.needsReconnect ? 'error' : usesDrive && !drive.connected ? 'warn' : undefined
  }

  // The section list is one tab stop; the arrow keys move along it and open what they land on.
  const nav = useRef<HTMLDivElement>(null)
  const across = useNarrowSettings()
  const onNavKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const at = SECTIONS.findIndex(([key]) => key === section)
    let next = at
    if (e.key === 'ArrowDown' || e.key === 'ArrowRight') next = (at + 1) % SECTIONS.length
    else if (e.key === 'ArrowUp' || e.key === 'ArrowLeft') next = (at - 1 + SECTIONS.length) % SECTIONS.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = SECTIONS.length - 1
    else return
    e.preventDefault()
    const key = (SECTIONS[next] as [SectionKey, string, IconName])[0]
    setSection(key)
    nav.current?.querySelector<HTMLElement>(`#settab-${key}`)?.focus()
  }

  return (
    <div className="page settings">
      <header className="page-head">
        <div>
          <h1>Settings</h1>
        </div>
      </header>

      <div className="settings-layout">
        <div className="settings-nav" role="tablist" aria-orientation={across ? 'horizontal' : 'vertical'} aria-label="Settings sections" ref={nav} onKeyDown={onNavKey}>
          {SECTIONS.map(([key, label, icon]) => (
            <button
              key={key}
              id={`settab-${key}`}
              role="tab"
              className="settings-tab"
              aria-selected={section === key}
              aria-controls={`setpanel-${key}`}
              tabIndex={section === key ? 0 : -1}
              onClick={() => setSection(key)}
            >
              <Icon name={icon} size={17} />
              <span className="settings-tab-label">
                <span className="label-full">{label}</span>
                {SHORT[key] && (
                  <span className="label-short" aria-hidden="true">
                    {SHORT[key]}
                  </span>
                )}
              </span>
              {flags[key] && <span className={`tab-dot tab-dot-${flags[key]}`} aria-label={flags[key] === 'error' ? 'Needs attention' : 'Not finished'} />}
            </button>
          ))}
        </div>

        <div className="settings-body tabpanel" role="tabpanel" id={`setpanel-${section}`} aria-labelledby={`settab-${section}`}>
          {section === 'backups' && (
            <>
              <section className="panel" aria-labelledby="set-dest">
                <header className="panel-head">
                  <div className="panel-titles">
                    <h2 id="set-dest">Where backups go</h2>
                  </div>
                  {usesDrive ? <DriveBadge drive={drive} /> : destinationUsable(state) ? <Chip tone="ok">Ready</Chip> : <Chip tone="warn">No folder chosen</Chip>}
                </header>
                <DestinationChoice state={state} />
                {usesDrive ? (
                  !drive.connected || drive.needsReconnect ? (
                    <p className="muted">
                      {drive.needsReconnect ? 'Google Drive needs to be reconnected.' : 'Google Drive is not connected yet.'}{' '}
                      <button className="link" onClick={() => setSection('drive')}>
                        {drive.needsReconnect ? 'Reconnect' : 'Set it up'}
                      </button>
                    </p>
                  ) : null
                ) : (
                  <LocalFolderPicker state={state} />
                )}
              </section>

              {state.pendingUploads > 0 && (
                <section className="panel" aria-labelledby="set-queue">
                  <header className="panel-head">
                    <div className="panel-titles">
                      <h2 id="set-queue">Waiting to upload</h2>
                      <p className="muted">
                        {state.pendingUploads} backup{state.pendingUploads === 1 ? ' is' : 's are'} on this PC until the destination can be reached. Fireplace retries every few minutes.
                      </p>
                    </div>
                    <button className="btn" onClick={retryUploads} disabled={retrying || !destinationUsable(state)} title={!destinationUsable(state) ? 'The destination has to be ready first' : undefined}>
                      {retrying && <Spinner />} {retrying ? 'Uploading…' : 'Retry now'}
                    </button>
                  </header>
                </section>
              )}

              <section className="panel" aria-labelledby="set-behaviour">
                <header className="panel-head">
                  <div className="panel-titles">
                    <h2 id="set-behaviour">When to back up</h2>
                  </div>
                </header>
                <label className="switch-row">
                  <span>
                    <strong>Back up when a game closes</strong>
                    <small>Only when its saves changed.</small>
                  </span>
                  <input type="checkbox" role="switch" className="switch" checked={settings.autoBackupOnExit} onChange={(e) => void setAuto(e.target.checked)} disabled={toggling} />
                </label>
                <label className="switch-row">
                  <span>
                    <strong>Back up during long sessions</strong>
                    <small>Every {settings.sessionBackupMinutes ?? 30} minutes while playing, once the saves are quiet. The last 3 are kept, apart from other backups.</small>
                  </span>
                  <input type="checkbox" role="switch" className="switch" checked={settings.sessionBackups ?? false} onChange={(e) => void setSession({ sessionBackups: e.target.checked })} disabled={sessionToggling} />
                </label>
                {settings.sessionBackups && (
                  <Field label="Minutes between backups while playing">
                    <select className="narrow" value={settings.sessionBackupMinutes ?? 30} onChange={(e) => void setSession({ sessionBackupMinutes: Number(e.target.value) })} disabled={sessionToggling}>
                      {[15, 30, 45, 60, 90, 120].map((m) => (
                        <option key={m} value={m}>
                          {m}
                        </option>
                      ))}
                    </select>
                  </Field>
                )}
                <div className="fact-row">
                  <Icon name="clock" size={18} />
                  <span>
                    <strong>Fireplace stays in the tray while it is needed</strong>
                    <small>Closing the window during a game or a backup hides it to the tray until they finish.</small>
                  </span>
                </div>
                <Field label="Backups to keep per game" status={<SaveState field={retention} />} error={retention.error} hint="1 to 200. Older ones are removed; pinned ones are kept.">
                  <input type="text" inputMode="numeric" {...retention.bind} className="narrow" maxLength={3} />
                </Field>
              </section>
            </>
          )}

          {section === 'drive' && (
            <section className="panel" aria-labelledby="set-drive">
              <header className="panel-head">
                <div className="panel-titles">
                  <h2 id="set-drive">Google Drive</h2>
                  <p className="muted">Uses an OAuth client from your own Google Cloud project, and sees only the files Fireplace creates.</p>
                </div>
                <DriveBadge drive={drive} />
              </header>
              {!usesDrive && (
                <Notice
                  tone="info"
                  title="Backups go to a folder on this PC"
                  action={
                    <button className="btn" onClick={() => setSection('backups')}>
                      Change
                    </button>
                  }
                >
                  You can still set up Google Drive here; switch to it under Backups when you are ready.
                </Notice>
              )}
              <DriveConnect state={state} guide />
              <Field label="Drive folder" status={<SaveState field={rootFolder} />} error={rootFolder.error} hint="In My Drive, one subfolder per game.">
                <input type="text" {...rootFolder.bind} maxLength={80} className="narrow" spellCheck={false} />
              </Field>
              <p className="muted small">
                Sign-ins for a project in <em>Testing</em> expire after 7 days. <em>Publish app</em> under <em>Audience</em> removes the limit (no review needed).
              </p>
            </section>
          )}

          {section === 'library' && (
            <section className="panel" aria-labelledby="set-art">
              <header className="panel-head">
                <div className="panel-titles">
                  <h2 id="set-art">Artwork</h2>
                </div>
              </header>
              {autoArtwork === undefined ? (
                <p className="muted">Artwork settings are not available in this version.</p>
              ) : (
                <>
                  <label className="switch-row">
                    <span>
                      <strong>Find artwork automatically</strong>
                      <small>Looks new games up on Steam for a cover, banner and logo. Only the title is sent.</small>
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
                </>
              )}
            </section>
          )}

          {section === 'achievements' && (
            <section className="panel" aria-labelledby="set-ach">
              <header className="panel-head">
                <div className="panel-titles">
                  <h2 id="set-ach">Achievements</h2>
                </div>
              </header>
              <label className="switch-row">
                <span>
                  <strong>Show achievements</strong>
                  <small>Reads the achievement files games write on this PC, and asks Steam for names and icons by app ID. Nothing about you is sent.</small>
                </span>
                <input type="checkbox" role="switch" className="switch" checked={settings.achievements !== false} onChange={(e) => void setAchievements(e.target.checked)} disabled={achToggling} />
              </label>
              {settings.achievements !== false && (
                <>
                  <h3 className="settings-subhead">While you play</h3>
                  <label className="switch-row">
                    <span>
                      <strong>Pop up over the game</strong>
                      <small>When you earn one, it appears in the corner of the screen for a few seconds. It never takes focus or a click from the game. Windowed and borderless games show it; a game in exclusive full-screen mode covers it, and you see it in Fireplace afterwards.</small>
                    </span>
                    <input type="checkbox" role="switch" className="switch" checked={popupsOn} onChange={(e) => void setPopupSetting({ achievementPopups: e.target.checked })} disabled={popupSaving} />
                  </label>
                  <label className={`switch-row${popupsOn ? '' : ' is-disabled'}`}>
                    <span>
                      <strong>Show progress</strong>
                      <small>Also pops up when an achievement that counts something (kills, pages, hours) gets a quarter of the way further.</small>
                    </span>
                    <input type="checkbox" role="switch" className="switch" checked={popupsOn && settings.achievementProgress !== false} onChange={(e) => void setPopupSetting({ achievementProgress: e.target.checked })} disabled={popupSaving || !popupsOn} />
                  </label>
                  <label className="switch-row">
                    <span>
                      <strong>Play a sound</strong>
                      <small>A short chime with each unlock, a brighter one for rare achievements, and a longer one when you earn every achievement in a game.</small>
                    </span>
                    <input type="checkbox" role="switch" className="switch" checked={settings.achievementSound !== false} onChange={(e) => void setPopupSetting({ achievementSound: e.target.checked })} disabled={popupSaving} />
                  </label>
                  <div className="row">
                    <button className="btn" onClick={() => void previewPopups()} disabled={!popupsOn || previewing}>
                      <Icon name="trophy" /> {previewing ? 'Look in the corner of your screen…' : 'Show an example'}
                    </button>
                  </div>
                </>
              )}
            </section>
          )}

          {section === 'updates' && <UpdatesSection state={state} />}

          {section === 'about' && <AboutSection />}
        </div>
      </div>
    </div>
  )
}
