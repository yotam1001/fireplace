import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { checkClientId, CLOUD_LINKS } from '../lib/drive'
import { usePrefs, type Accent, type CornerStyle, type Density, type Theme } from '../lib/prefs'
import { destinationUsable } from '../lib/library'
import { api, errorText } from '../api'
import { artworkApi, autoArtworkOf, setAutoArtwork } from '../lib/artwork'
import type { AppState, Diagnostics, PopupCorner, SettingsPatch } from '../types'
import { ConfirmDialog } from './dialogs'
import { WatchedFolders } from './WatchedFolders'
import { Chip, Field, Icon, Notice, Panel, Spinner, SwitchRow, TabIndicator, useAction, useGuard, useLoad, usePickerOpen, useSwitched, useToast, withPicker, type IconName } from './ui'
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
  const guard = useGuard()
  const [disconnecting, setDisconnecting] = useState(false)

  const clientId = useCommitField(settings.gdriveClientId, (value) => api.updateSettings({ gdriveClientId: value }), checkClientId)
  // The saved secret is never sent back to the interface, so its "saved value" is always empty.
  const secret = useCommitField('', async (value) => {
    await api.setDriveSecret(value)
    secret.setDraft('')
  })

  const [connect, starting] = useAction(
    async () => {
      if (drive.connecting) return
      // Nothing opens in the browser unless both values were accepted.
      if (!(await clientId.commit())) return
      if (!(await secret.commit())) return
      await api.connectDrive()
      notify('ok', 'Google Drive connected.')
    },
    (e) => {
      // A sign-in the user cancelled is not a failure, wherever in the app they cancelled it from.
      if (!/cancel/i.test(errorText(e))) notify('error', errorText(e))
    }
  )
  const cancel = () => guard(api.cancelConnectDrive)
  const [clearSecret, clearing] = useAction(() => api.setDriveSecret(''))

  const locked = drive.connecting || starting
  const hasSecret = drive.hasClientSecret || secret.draft.trim() !== ''
  const canConnect = clientId.draft.trim() !== '' && hasSecret && !locked

  const idDone = settings.gdriveClientId !== ''
  const secretDone = drive.hasClientSecret
  const signedIn = drive.connected && !drive.needsReconnect

  const disconnectDialog = disconnecting && (
    <ConfirmDialog
      title="Disconnect Google Drive?"
      confirmLabel="Disconnect"
      workingLabel="Disconnecting…"
      onClose={() => setDisconnecting(false)}
      onConfirm={api.disconnectDrive}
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
  const [switchTo, switching] = useAction((destination: 'gdrive' | 'local') => api.updateSettings({ destination }))
  const group = useRef<HTMLDivElement>(null)
  const current = state.settings.destination
  const choose = (destination: 'gdrive' | 'local') => (destination === current ? undefined : switchTo(destination))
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
  const [problem, setProblem] = useState<string | null>(null)
  const [choose, saving] = useAction(
    async () => {
      setProblem(null)
      const picked = await withPicker(() => api.pickFolder('Choose where backups are stored'))
      if (picked) await api.updateSettings({ localFolder: picked })
    },
    // e.g. a folder inside one of the save folders, or a network path.
    (e) => setProblem(errorText(e))
  )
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
  useLoad(api.getDiagnostics, [], setInfo)
  const [copy, copying] = useAction(
    async () => {
      // Fresh, so the log includes whatever just went wrong.
      const d = await api.getDiagnostics()
      setInfo(d)
      await navigator.clipboard.writeText(d.report)
      notify('ok', 'Diagnostics copied. Paste them into your bug report.')
    },
    (e) => notify('error', `Could not copy the diagnostics. ${errorText(e)}`)
  )
  return (
    <Panel id="set-about" title="About Fireplace" sub={<p className="muted">{info ? `Version ${info.version}` : ' '}</p>}>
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
    </Panel>
  )
}

// ---- appearance ----------------------------------------------------------------------------

const THEME_CHOICES: [Theme, string, string][] = [
  ['hearth', 'Hearth', 'Warm charcoal and firelight. The original.'],
  ['midnight', 'Midnight', 'Cool blue slate.'],
  ['forest', 'Forest', 'Deep green, low and calm.'],
  ['oled', 'Ember OLED', 'True black, for OLED screens and dark rooms.'],
  ['paper', 'Paper', 'Light and warm, for daytime.']
]
const ACCENT_CHOICES: [Accent, string][] = [
  ['ember', 'Ember'],
  ['brass', 'Brass'],
  ['garnet', 'Garnet'],
  ['moss', 'Moss'],
  ['lake', 'Lake'],
  ['heather', 'Heather']
]

/** A radio group that is one tab stop; the arrow keys move between its options and choose them. */
function useRadioKeys<T extends string>(values: readonly T[], current: T, choose: (value: T) => void) {
  const group = useRef<HTMLDivElement>(null)
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const at = values.indexOf(current)
    let next = at
    if (e.key === 'ArrowRight' || e.key === 'ArrowDown') next = (at + 1) % values.length
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') next = (at - 1 + values.length) % values.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = values.length - 1
    else return
    e.preventDefault()
    const value = values[next] as T
    choose(value)
    group.current?.querySelector<HTMLElement>(`[data-value="${value}"]`)?.focus()
  }
  return { ref: group, onKeyDown }
}

/** Two or three words to pick between, as a row of segments. */
function Segmented<T extends string>(props: { label: string; options: [T, string][]; value: T; onChange: (value: T) => void }) {
  const keys = useRadioKeys(
    props.options.map(([v]) => v),
    props.value,
    props.onChange
  )
  return (
    <div className="seg-choice" role="radiogroup" aria-label={props.label} {...keys}>
      {props.options.map(([value, text]) => (
        <button key={value} role="radio" data-value={value} aria-checked={props.value === value} tabIndex={props.value === value ? 0 : -1} onClick={() => props.onChange(value)}>
          {text}
        </button>
      ))}
    </div>
  )
}

function AppearanceSection() {
  const [prefs, setPrefs] = usePrefs()
  const themeKeys = useRadioKeys(
    THEME_CHOICES.map(([v]) => v),
    prefs.theme,
    (theme) => setPrefs({ theme })
  )
  const accentKeys = useRadioKeys(
    ACCENT_CHOICES.map(([v]) => v),
    prefs.accent,
    (accent) => setPrefs({ accent })
  )
  return (
    <>
      <Panel id="set-theme" title="Theme" sub={<p className="muted">How the whole window looks. Artwork keeps its own colours in every theme.</p>}>
        <div className="theme-cards" role="radiogroup" aria-label="Theme" {...themeKeys}>
          {THEME_CHOICES.map(([value, name, note]) => (
            <button
              key={value}
              role="radio"
              data-value={value}
              aria-checked={prefs.theme === value}
              tabIndex={prefs.theme === value ? 0 : -1}
              className="theme-card"
              onClick={() => setPrefs({ theme: value })}
            >
              <span className="theme-preview" data-preview-theme={value} aria-hidden="true">
                <span className="tp-rail">
                  <span className="tp-line tp-line-on" />
                  <span className="tp-line" />
                  <span className="tp-line" />
                </span>
                <span className="tp-main">
                  <span className="tp-title" />
                  <span className="tp-cards">
                    <span className="tp-card" />
                    <span className="tp-card" />
                    <span className="tp-card" />
                  </span>
                  <span className="tp-bar">
                    <span className="tp-play" />
                    <span className="tp-line" />
                  </span>
                </span>
              </span>
              <span className="theme-card-text">
                <strong>{name}</strong>
                <small>{note}</small>
              </span>
              <span className="choice-mark" aria-hidden="true" />
            </button>
          ))}
        </div>
      </Panel>

      <Panel id="set-look" title="Look">
        <div className="look-row">
          <span>
            <strong>Accent</strong>
            <small>The colour of Play, switches and links.</small>
          </span>
          <div className="accent-swatches" role="radiogroup" aria-label="Accent colour" {...accentKeys}>
            {ACCENT_CHOICES.map(([value, name]) => (
              <button
                key={value}
                role="radio"
                data-value={value}
                data-preview-accent={value}
                aria-checked={prefs.accent === value}
                aria-label={name}
                title={name}
                tabIndex={prefs.accent === value ? 0 : -1}
                className="accent-swatch"
                onClick={() => setPrefs({ accent: value })}
              />
            ))}
          </div>
        </div>
        <div className="look-row">
          <span>
            <strong>Density</strong>
            <small>Compact fits more on screen with tighter spacing and smaller words.</small>
          </span>
          <Segmented<Density>
            label="Density"
            options={[
              ['comfortable', 'Comfortable'],
              ['compact', 'Compact']
            ]}
            value={prefs.density}
            onChange={(density) => setPrefs({ density })}
          />
        </div>
        <div className="look-row">
          <span>
            <strong>Corners</strong>
            <small>Rounded is soft; sharp is squared-off, like print.</small>
          </span>
          <Segmented<CornerStyle>
            label="Corners"
            options={[
              ['rounded', 'Rounded'],
              ['sharp', 'Sharp']
            ]}
            value={prefs.corners}
            onChange={(corners) => setPrefs({ corners })}
          />
        </div>
      </Panel>
    </>
  )
}

// ---- page ---------------------------------------------------------------------------------

type SectionKey = 'backups' | 'drive' | 'library' | 'appearance' | 'achievements' | 'updates' | 'about'
const SECTIONS: [SectionKey, string, IconName][] = [
  ['backups', 'Backups', 'shield'],
  ['drive', 'Google Drive', 'cloud'],
  ['library', 'Library & artwork', 'image'],
  ['appearance', 'Appearance', 'palette'],
  ['achievements', 'Achievements', 'trophy'],
  ['updates', 'Updates', 'refresh'],
  ['about', 'About & diagnostics', 'info']
]
/** The label in the narrow layout, where the sections are a row of words above the section. */
const SHORT: Partial<Record<SectionKey, string>> = { library: 'Library', appearance: 'Look', about: 'About' }
const CORNERS: [PopupCorner, string][] = [
  ['bottomRight', 'Bottom right'],
  ['bottomLeft', 'Bottom left'],
  ['topRight', 'Top right'],
  ['topLeft', 'Top left']
]
/** The section last open, for coming back to Settings in the same session. */
let lastSection: SectionKey = 'backups'
const SECTION_EVENT = 'fireplace:settings-section'

/** Opens Settings at a section next time it shows, or now if it is showing (the title bar's update button uses it). */
export function requestSettingsSection(key: SectionKey): void {
  lastSection = key
  window.dispatchEvent(new CustomEvent(SECTION_EVENT, { detail: key }))
}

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
  const guard = useGuard()
  const [section, setSectionState] = useState<SectionKey>(lastSection)
  useEffect(() => {
    const on = (e: Event) => setSectionState((e as CustomEvent<SectionKey>).detail)
    window.addEventListener(SECTION_EVENT, on)
    return () => window.removeEventListener(SECTION_EVENT, on)
  }, [])
  const setSection = (key: SectionKey) => {
    lastSection = key
    setSectionState(key)
  }
  const autoArtwork = autoArtworkOf(settings)
  const [setAchievements, achToggling] = useAction((on: boolean) => api.updateSettings({ achievements: on }))
  // Pop-ups, progress and the chime: one switch each, saved as it is flipped.
  const [setPopupSetting, popupSaving] = useAction((patch: Pick<SettingsPatch, 'achievementPopups' | 'achievementProgress' | 'achievementSound' | 'achievementPopupCorner'>) => api.updateSettings(patch))
  const [previewing, setPreviewing] = useState(false)
  const previewPopups = async () => {
    setPreviewing(true)
    await guard(api.previewPopups)
    // The button rests while the examples play, so a second press does not queue them twice.
    window.setTimeout(() => setPreviewing(false), 4000)
  }
  const popupsOn = settings.achievementPopups !== false
  const withoutArt = state.games.filter((g) => !g.artwork && !g.coverFile).length
  const [matchAll, matching] = useAction(async () => {
    const queued = await artworkApi.matchAll()
    notify('info', queued > 0 ? `Looking up artwork for ${queued} ${queued === 1 ? 'game' : 'games'}. Covers appear as they are found.` : 'There is nothing to look up.')
  })
  const [setArtwork, artToggling] = useAction(setAutoArtwork)

  const rootFolder = useCommitField(settings.gdriveRootFolder, (value) => api.updateSettings({ gdriveRootFolder: value }), (v) => (v === '' ? 'Give the folder a name.' : null))
  const retention = useCommitField(
    String(settings.retention),
    (value) => api.updateSettings({ retention: Number(value) }),
    (v) => (/^\d+$/.test(v) && Number(v) >= 1 && Number(v) <= 200 ? null : 'Enter a whole number from 1 to 200.')
  )

  const [setSession, sessionToggling] = useAction((patch: { sessionBackups?: boolean; sessionBackupMinutes?: number }) => api.updateSettings(patch))
  const [setAuto, toggling] = useAction((on: boolean) => api.updateSettings({ autoBackupOnExit: on }))

  const usesDrive = settings.destination === 'gdrive'
  const flags: Partial<Record<SectionKey, 'warn' | 'error'>> = {
    backups: !destinationUsable(state) ? 'warn' : undefined,
    drive: usesDrive && drive.needsReconnect ? 'error' : usesDrive && !drive.connected ? 'warn' : undefined
  }

  // The section list is one tab stop; the arrow keys move along it and open what they land on.
  const nav = useRef<HTMLDivElement>(null)
  const across = useNarrowSettings()
  const panelIn = useSwitched(section) ? ' tab-enter' : ''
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
              {flags[key] && <span className={`tab-dot tab-dot-${flags[key]}`} role="img" aria-label={flags[key] === 'error' ? 'Needs attention' : 'Not finished'} />}
            </button>
          ))}
          <TabIndicator selected={section} />
        </div>

        <div key={section} className={`settings-body tabpanel${panelIn}`} role="tabpanel" id={`setpanel-${section}`} aria-labelledby={`settab-${section}`}>
          {section === 'backups' && (
            <>
              <Panel id="set-dest" title="Where backups go" aside={usesDrive ? <DriveBadge drive={drive} /> : destinationUsable(state) ? <Chip tone="ok">Ready</Chip> : <Chip tone="warn">No folder chosen</Chip>}>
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
              </Panel>

              <Panel id="set-behaviour" title="When to back up">
                <SwitchRow title="Back up when a game closes" note="Only when its saves changed." checked={settings.autoBackupOnExit} onChange={(on) => void setAuto(on)} disabled={toggling} />
                <SwitchRow
                  title="Back up during long sessions"
                  note={`Every ${settings.sessionBackupMinutes ?? 30} minutes while playing, once the saves are quiet. The last 3 are kept, apart from other backups.`}
                  checked={settings.sessionBackups ?? false}
                  onChange={(on) => void setSession({ sessionBackups: on })}
                  disabled={sessionToggling}
                />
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
                <Field label="Backups to keep per game" status={<SaveState field={retention} />} error={retention.error} hint="1 to 200. Older ones are removed; pinned ones are kept.">
                  <input type="text" inputMode="numeric" {...retention.bind} className="narrow" maxLength={3} />
                </Field>
              </Panel>
            </>
          )}

          {section === 'drive' && (
            <Panel id="set-drive" title="Google Drive" sub={<p className="muted">Uses an OAuth client from your own Google Cloud project, and sees only the files Fireplace creates.</p>} aside={<DriveBadge drive={drive} />}>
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
            </Panel>
          )}

          {section === 'library' && (
            <Panel id="set-art" title="Artwork">
              {autoArtwork === undefined ? (
                <p className="muted">Artwork settings are not available in this version.</p>
              ) : (
                <>
                  <SwitchRow title="Find artwork automatically" note="Looks new games up on Steam for a cover, banner and logo. Only the title is sent." checked={autoArtwork} onChange={(on) => void setArtwork(on)} disabled={artToggling} />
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
            </Panel>
          )}
          {section === 'library' && <WatchedFolders state={state} />}

          {section === 'achievements' && (
            <Panel id="set-ach" title="Achievements">
              <SwitchRow
                title="Show achievements"
                note="Reads the achievement files games write on this PC, and asks Steam for names and icons by app ID. Nothing about you is sent."
                checked={settings.achievements !== false}
                onChange={(on) => void setAchievements(on)}
                disabled={achToggling}
              />
              {settings.achievements !== false && (
                <>
                  <h3 className="settings-subhead">While you play</h3>
                  <SwitchRow
                    title="Pop up over the game"
                    note="When you earn one, it appears in the corner of the screen for a few seconds. It never takes focus or a click from the game. Windowed and borderless games show it; a game in exclusive full-screen mode covers it, and you see it in Fireplace afterwards."
                    checked={popupsOn}
                    onChange={(on) => void setPopupSetting({ achievementPopups: on })}
                    disabled={popupSaving}
                  />
                  <SwitchRow
                    title="Show progress"
                    note="Also pops up when an achievement that counts something (kills, pages, hours) gets a quarter of the way further."
                    checked={popupsOn && settings.achievementProgress !== false}
                    onChange={(on) => void setPopupSetting({ achievementProgress: on })}
                    disabled={popupSaving || !popupsOn}
                    dimmed={!popupsOn}
                  />
                  <SwitchRow
                    title="Play a sound"
                    note="A short chime with each unlock, a brighter one for rare achievements, and a longer one when you earn every achievement in a game."
                    checked={settings.achievementSound !== false}
                    onChange={(on) => void setPopupSetting({ achievementSound: on })}
                    disabled={popupSaving}
                  />
                  <Field label="Corner of the screen">
                    <select
                      className="narrow"
                      value={settings.achievementPopupCorner ?? 'bottomRight'}
                      onChange={(e) => void setPopupSetting({ achievementPopupCorner: e.target.value as PopupCorner })}
                      disabled={popupSaving || !popupsOn}
                    >
                      {CORNERS.map(([value, label]) => (
                        <option key={value} value={value}>
                          {label}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <div className="row">
                    <button className="btn" onClick={() => void previewPopups()} disabled={!popupsOn || previewing}>
                      <Icon name="trophy" /> {previewing ? 'Look in the corner of your screen…' : 'Show an example'}
                    </button>
                  </div>
                </>
              )}
            </Panel>
          )}

          {section === 'appearance' && <AppearanceSection />}

          {section === 'updates' && <UpdatesSection state={state} />}

          {section === 'about' && <AboutSection />}
        </div>
      </div>
    </div>
  )
}
