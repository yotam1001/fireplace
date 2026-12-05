import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { artworkApi, artworkOf, type ArtworkMatch } from '../lib/artwork'
import { relativeExe } from '../lib/library'
import { rankSuggestions } from '../lib/suggestions'
import type { DetectedApp, Game, LaunchProfileInput, SaveSuggestion, ScanCandidate } from '../types'
import { DetectedAppNote, PathText, SuggestionSource } from './SuggestionBits'
import { Cover } from './Cover'
import { Field, Icon, Modal, Notice, Spinner, usePickerOpen, useToast, withPicker } from './ui'

/** Submits on Enter from a single-line text input, and nowhere else. */
function onEnter(submit: () => void) {
  return (e: KeyboardEvent<HTMLElement>) => {
    const t = e.target as HTMLElement
    if (e.key === 'Enter' && t instanceof HTMLInputElement && (t.type === 'text' || t.type === 'number' || t.type === 'password') && !t.readOnly) {
      e.preventDefault()
      submit()
    }
  }
}

export function ConfirmDialog(props: {
  title: string
  confirmLabel: string
  /** Shown on the confirm button while the work runs, e.g. "Restoring…". */
  workingLabel?: string
  danger?: boolean
  /** Work started elsewhere that should also lock the dialog. */
  busy?: boolean
  /** May return a promise; the dialog stays locked until it settles. */
  onConfirm: () => void | Promise<unknown>
  onClose: () => void
  children: ReactNode
}) {
  const [pending, setPending] = useState(false)
  const alive = useRef(true)
  useEffect(() => () => void (alive.current = false), [])
  const busy = pending || Boolean(props.busy)

  const confirm = async () => {
    if (busy) return
    setPending(true)
    try {
      await props.onConfirm()
    } finally {
      if (alive.current) setPending(false)
    }
  }

  return (
    <Modal
      title={props.title}
      size="small"
      busy={busy}
      onClose={props.onClose}
      footer={
        <>
          <button className="btn" onClick={props.onClose} disabled={busy} data-autofocus>
            Cancel
          </button>
          <button className={`btn ${props.danger ? 'btn-danger' : 'btn-primary'}`} onClick={confirm} disabled={busy}>
            {busy && <Spinner />}
            {busy ? (props.workingLabel ?? 'Working…') : props.confirmLabel}
          </button>
        </>
      }
    >
      {props.children}
    </Modal>
  )
}

/** Steam's name and capsule for each app id, fetched once per session for the add dialogs. */
const previewCache = new Map<number, Promise<ArtworkMatch | null>>()
function steamPreview(appId: number): Promise<ArtworkMatch | null> {
  let hit = previewCache.get(appId)
  if (!hit) {
    hit = api.steamAppPreview(appId).catch(() => null)
    previewCache.set(appId, hit)
  }
  return hit
}

/** Run `work` over `items`, `width` at a time. */
async function eachLimited<T>(items: T[], width: number, work: (item: T) => Promise<void>, alive: () => boolean) {
  const queue = [...items]
  const lane = async () => {
    for (let item = queue.shift(); item !== undefined && alive(); item = queue.shift()) await work(item)
  }
  await Promise.all(Array.from({ length: Math.min(width, items.length) }, lane))
}

/** The Steam match found in a game's files: the store's capsule and name, or the bare app id while that loads (or when Steam is not asked). */
function SteamMatch({ app, preview }: { app: DetectedApp; preview: ArtworkMatch | null | undefined }) {
  return (
    <span className="steam-match">
      <Icon name="check" size={13} />
      <span>
        {preview ? (
          <>
            Matched to <strong>{preview.name}</strong> on Steam ·{' '}
          </>
        ) : (
          'Steam match · '
        )}
        <DetectedAppNote app={app} />
      </span>
    </span>
  )
}

/** "Back up saves from …": the best suggestion with a tickbox. Ticking it is the user's confirmation. */
function SaveChoice(props: { suggestions: SaveSuggestion[] | null; ticked: boolean; disabled: boolean; onTick: (on: boolean) => void }) {
  const best = props.suggestions?.[0]
  if (props.suggestions === null) {
    return (
      <span className="save-choice is-loading">
        <Spinner size={11} /> Looking for its saves…
      </span>
    )
  }
  if (!best) return <span className="save-choice is-none">No save folder found yet. You can add one from the game’s page after playing.</span>
  return (
    <label className="save-choice">
      <input type="checkbox" checked={props.ticked} disabled={props.disabled} onChange={(e) => props.onTick(e.target.checked)} />
      <span className="save-choice-body">
        <span className="save-choice-head">
          Back up saves from <SuggestionSource suggestion={best} />
        </span>
        <PathText path={best.displayPath} full={best.path} />
      </span>
    </label>
  )
}

export function AddGameDialog(props: { exePath: string; onClose: () => void; onAdded: (game: Game) => void }) {
  const notify = useToast()
  const picking = usePickerOpen()
  const [name, setName] = useState('')
  const [args, setArgs] = useState('')
  const [cwd, setCwd] = useState('')
  const [wantCover, setWantCover] = useState(false)
  const [stage, setStage] = useState<null | 'adding' | 'cover'>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [app, setApp] = useState<DetectedApp | null>(null)
  const [preview, setPreview] = useState<ArtworkMatch | null | undefined>(undefined)
  const [suggestions, setSuggestions] = useState<SaveSuggestion[] | null>(null)
  const [saveTicked, setSaveTicked] = useState(false)
  const busy = stage !== null

  useEffect(() => {
    let alive = true
    api
      .defaultNameForExe(props.exePath)
      .then((n) => alive && setName((current) => current || n))
      .catch(() => undefined)
    // What the game's own files say, then what that means: a Steam match and its likely save folder.
    api
      .detectSteamApp(props.exePath)
      .catch(() => null)
      .then((found) => {
        if (!alive) return
        setApp(found)
        if (found) void steamPreview(found.appId).then((p) => alive && setPreview(p))
      })
    api
      .suggestSaveFoldersForExe('', props.exePath)
      .catch(() => [] as SaveSuggestion[])
      .then((list) => {
        if (!alive) return
        const ranked = rankSuggestions(list)
        setSuggestions(ranked)
        setSaveTicked(ranked[0]?.confidence === 'high')
      })
    return () => {
      alive = false
    }
  }, [props.exePath])

  const submit = async () => {
    if (busy || !name.trim()) return
    setStage('adding')
    setProblem(null)
    const best = saveTicked ? suggestions?.[0] : undefined
    let game: Game
    try {
      game = await api.addGame({ name: name.trim(), exePath: props.exePath, args, cwd: cwd.trim() || undefined, saveFolders: best ? [best.path] : undefined })
    } catch (e) {
      // Shown in the dialog, next to what has to change.
      setProblem(errorText(e))
      setStage(null)
      return
    }
    if (wantCover) {
      // The backend attaches a cover to an existing game, so this happens once the game is in the library.
      setStage('cover')
      try {
        await withPicker(() => api.pickCover(game.id))
      } catch (e) {
        notify('error', `${game.name} was added, but the cover could not be set: ${errorText(e)}`)
      }
    }
    props.onAdded(game)
  }

  const browseCwd = async () => {
    try {
      const picked = await withPicker(() => api.pickFolder('Choose the working directory'))
      if (picked) setCwd(picked)
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  return (
    <Modal
      title="Add a game"
      busy={busy}
      onClose={props.onClose}
      footer={
        <>
          <button className="btn" onClick={props.onClose} disabled={busy}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={submit} disabled={busy || !name.trim()}>
            {busy && <Spinner />}
            {stage === 'adding' ? 'Adding…' : stage === 'cover' ? 'Waiting for a cover…' : 'Add to library'}
          </button>
        </>
      }
    >
      <div className="form" onKeyDown={onEnter(submit)}>
        {problem && <Notice tone="error" title="This game could not be added">{problem}</Notice>}
        <Field label="Name" status={app ? <SteamMatch app={app} preview={preview} /> : undefined}>
          <input type="text" data-autofocus value={name} onChange={(e) => setName(e.target.value)} maxLength={200} disabled={busy} />
        </Field>
        <Field label="Executable">
          <input type="text" value={props.exePath} readOnly className="mono" tabIndex={-1} />
        </Field>
        <div className="field" role="group" aria-label="Saves">
          <span className="field-head">
            <span className="field-label">Saves</span>
          </span>
          <SaveChoice suggestions={suggestions} ticked={saveTicked} disabled={busy} onTick={setSaveTicked} />
        </div>
        <Field label="Launch arguments" hint="Optional. Passed to the game exactly as typed.">
          <input type="text" value={args} onChange={(e) => setArgs(e.target.value)} placeholder="-windowed" className="mono" maxLength={2000} spellCheck={false} disabled={busy} />
        </Field>
        <details className="more">
          <summary>
            <Icon name="chevron" size={14} /> More options
          </summary>
          <div className="form">
            <Field label="Working directory" hint="Leave empty to use the executable's folder." group>
              <div className="input-row">
                <input type="text" aria-label="Working directory" value={cwd} onChange={(e) => setCwd(e.target.value)} className="mono" placeholder="Executable's folder" spellCheck={false} disabled={busy} />
                <button className="btn" type="button" onClick={browseCwd} disabled={busy || picking}>
                  Browse…
                </button>
              </div>
            </Field>
            <label className="check">
              <input type="checkbox" checked={wantCover} onChange={(e) => setWantCover(e.target.checked)} disabled={busy} />
              <span>
                <strong>Choose a cover image after adding</strong>
                <small>Opens a file picker once the game is in your library. Without an image, Fireplace generates a cover.</small>
              </span>
            </label>
          </div>
        </details>
      </div>
    </Modal>
  )
}

interface Row extends ScanCandidate {
  selected: boolean
  /** Suggestions for the row's current executable; null while being looked up. */
  suggestions: SaveSuggestion[] | null
  saveTicked: boolean
}

/**
 * Everything found in a folder, as a checklist: each game with its cleaned (editable) name, the executable to use,
 * the Steam match its files name, and the save folder to back up. One "Add N games" adds the ticked ones.
 */
export function ScanDialog(props: { folder: string; onClose: () => void; /** Called instead of onClose after an import, with the games that were added. */ onImported?: (added: Game[]) => void }) {
  const notify = useToast()
  const [rows, setRows] = useState<Row[] | null>(null)
  const [previews, setPreviews] = useState<Record<number, ArtworkMatch | null>>({})
  const [error, setError] = useState<string | null>(null)
  const [progress, setProgress] = useState<{ done: number; total: number; name: string } | null>(null)
  const busy = progress !== null
  const alive = useRef(true)
  useEffect(() => () => void (alive.current = false), [])

  const update = (index: number, patch: Partial<Row>) => setRows((all) => (all ? all.map((r, i) => (i === index ? { ...r, ...patch } : r)) : all))

  /** Look up save folders for rows (by index), a few at a time. Results only land if the row still has that executable. */
  const lookUpSaves = (targets: { index: number; name: string; exePath: string }[]) =>
    eachLimited(
      targets,
      3,
      async (t) => {
        const list = rankSuggestions(await api.suggestSaveFoldersForExe(t.name, t.exePath).catch(() => [] as SaveSuggestion[]))
        setRows((all) => (all ? all.map((r, i) => (i === t.index && r.exePath === t.exePath ? { ...r, suggestions: list, saveTicked: list[0]?.confidence === 'high' } : r)) : all))
      },
      () => alive.current
    )

  useEffect(() => {
    api
      .scanFolder(props.folder)
      .then((found) => {
        if (!alive.current) return
        // A row the scanner could not name starts unticked, and is flagged for a name if ticked.
        const initial: Row[] = found.map((c) => ({ ...c, selected: !c.alreadyInLibrary && c.name.trim() !== '', suggestions: c.alreadyInLibrary ? [] : null, saveTicked: false }))
        setRows(initial)
        void lookUpSaves(initial.flatMap((r, index) => (r.alreadyInLibrary ? [] : [{ index, name: r.name, exePath: r.exePath }])))
        const ids = [...new Set(initial.filter((r) => !r.alreadyInLibrary && r.steamApp).map((r) => r.steamApp!.appId))]
        void eachLimited(
          ids,
          2,
          async (id) => {
            const p = await steamPreview(id)
            if (alive.current) setPreviews((all) => ({ ...all, [id]: p }))
          },
          () => alive.current
        )
      })
      .catch((e) => alive.current && setError(errorText(e)))
  }, [props.folder]) // eslint-disable-line react-hooks/exhaustive-deps

  const switchExe = (index: number, row: Row, exePath: string) => {
    update(index, { exePath, suggestions: null, saveTicked: false })
    void lookUpSaves([{ index, name: row.name, exePath }])
  }

  const available = (rows ?? []).filter((r) => !r.alreadyInLibrary)
  const selected = available.filter((r) => r.selected)
  const unnamed = selected.filter((r) => !r.name.trim())
  const withSaves = selected.filter((r) => r.saveTicked && r.suggestions?.[0])
  const allSelected = available.length > 0 && selected.length === available.length

  const addAll = async () => {
    if (busy || selected.length === 0 || unnamed.length > 0) return
    let added = 0
    const games: Game[] = []
    const failures: string[] = []
    const noFolder: string[] = []
    for (const [i, row] of selected.entries()) {
      const name = row.name.trim()
      setProgress({ done: i, total: selected.length, name })
      const save = row.saveTicked ? row.suggestions?.[0] : undefined
      try {
        games.push(await api.addGame({ name, exePath: row.exePath, saveFolders: save ? [save.path] : undefined }))
        added++
      } catch (e) {
        if (!save) {
          failures.push(`${name}: ${errorText(e)}`)
          continue
        }
        // The save folder was the problem (say another game uses it): add the game without it.
        try {
          games.push(await api.addGame({ name, exePath: row.exePath }))
          added++
          noFolder.push(`${name}: ${errorText(e)}`)
        } catch (again) {
          failures.push(`${name}: ${errorText(again)}`)
        }
      }
    }
    if (added > 0) notify('ok', `Added ${added} ${added === 1 ? 'game' : 'games'} to your library.`)
    if (noFolder.length > 0) notify('info', `${noFolder.length === 1 ? 'One game was' : `${noFolder.length} games were`} added without a save folder. ${noFolder.join(' ')}`)
    if (failures.length > 0) notify('error', `${failures.length === 1 ? 'One game was' : `${failures.length} games were`} not added. ${failures.join(' ')}`)
    if (props.onImported) props.onImported(games)
    else props.onClose()
  }

  const footNote = !rows
    ? ''
    : unnamed.length > 0
      ? `${unnamed.length === 1 ? 'One ticked game needs' : `${unnamed.length} ticked games need`} a name`
      : `${selected.length} of ${available.length} selected${withSaves.length > 0 ? ` · ${withSaves.length} with saves backed up` : ''}`

  return (
    <Modal
      size="wide"
      title="Games found"
      subtitle={<span className="mono path">{props.folder}</span>}
      busy={busy}
      onClose={props.onClose}
      footer={
        <>
          <span className={`foot-note${unnamed.length > 0 ? ' is-error' : ''}`} role="status">
            {footNote}
          </span>
          <button className="btn" onClick={props.onClose} disabled={busy}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={addAll} disabled={busy || selected.length === 0 || unnamed.length > 0}>
            {busy && <Spinner />}
            {busy ? `Adding ${progress.done + 1} of ${progress.total}…` : selected.length > 1 ? `Add ${selected.length} games` : 'Add game'}
          </button>
        </>
      }
    >
      {error && <Notice tone="error" title="This folder could not be scanned">{error}</Notice>}
      {!rows && !error && (
        <div className="scan-loading" role="status">
          <Spinner size={18} />
          <span>Looking through each subfolder for a game…</span>
        </div>
      )}
      {rows && rows.length === 0 && (
        <div className="quiet-empty">
          <strong>No games found in this folder</strong>
          <p>Fireplace expects one game per subfolder. Pick the folder that contains those, or add a game by choosing its .exe.</p>
        </div>
      )}
      {busy && (
        <div className="scan-progress" role="status">
          <span>
            Adding <strong>{progress.name}</strong>
          </span>
          <progress value={progress.done} max={progress.total} />
        </div>
      )}
      {rows && rows.length > 0 && (
        <>
          {available.length > 1 && (
            <label className="scan-all">
              <input
                type="checkbox"
                checked={allSelected}
                ref={(el) => {
                  if (el) el.indeterminate = selected.length > 0 && !allSelected
                }}
                onChange={(e) => setRows((all) => (all ? all.map((r) => (r.alreadyInLibrary ? r : { ...r, selected: e.target.checked })) : all))}
                disabled={busy}
              />
              <span>Select all</span>
            </label>
          )}
          <ul className="scan-list scan-list-rich">
            {rows.map((row, i) => {
              const options = [row.exePath, ...row.alternatives.filter((a) => a !== row.exePath)]
              const missingName = !row.alreadyInLibrary && !row.name.trim()
              const flagged = missingName && row.selected
              const preview = row.steamApp ? previews[row.steamApp.appId] : undefined
              const renamed = row.folderName && row.folderName !== row.name.trim()
              return (
                <li key={`${row.folder}|${i}`} className={`scan-row scan-row-rich${row.alreadyInLibrary ? ' is-known' : ''}${flagged ? ' is-invalid' : ''}${row.selected && !row.alreadyInLibrary ? ' is-on' : ''}`}>
                  <input
                    type="checkbox"
                    checked={row.selected && !row.alreadyInLibrary}
                    disabled={row.alreadyInLibrary || busy}
                    onChange={(e) => update(i, { selected: e.target.checked })}
                    aria-label={`Add ${row.name.trim() || relativeExe(row.exePath, row.folder)}`}
                  />
                  <span className={`scan-thumb${preview?.thumbnail ? ' has-image' : ''}`} aria-hidden="true">
                    {preview?.thumbnail ? <img src={preview.thumbnail} alt="" draggable={false} /> : <Icon name="play" size={18} />}
                  </span>
                  <div className="scan-fields">
                    <div className="scan-name-line">
                      <input
                        type="text"
                        value={row.name}
                        onChange={(e) => update(i, { name: e.target.value, ...(missingName && e.target.value.trim() ? { selected: true } : {}) })}
                        disabled={row.alreadyInLibrary || busy}
                        maxLength={200}
                        aria-label="Name"
                        aria-invalid={flagged}
                        placeholder="Name this game to add it"
                      />
                      {row.alreadyInLibrary && (
                        <span className="tag">
                          <Icon name="check" size={12} /> In library
                        </span>
                      )}
                    </div>
                    {renamed && !row.alreadyInLibrary && (
                      <span className="scan-origin">
                        Folder <span className="mono">{row.folderName}</span>
                      </span>
                    )}
                    {options.length > 1 && !row.alreadyInLibrary ? (
                      <label className="scan-exe-pick">
                        <span>Starts</span>
                        <select value={row.exePath} onChange={(e) => switchExe(i, row, e.target.value)} className="mono" aria-label="Executable" disabled={busy}>
                          {options.map((o) => (
                            <option key={o} value={o}>
                              {relativeExe(o, row.folder)}
                            </option>
                          ))}
                        </select>
                      </label>
                    ) : (
                      <span className="scan-exe mono">{relativeExe(row.exePath, row.folder)}</span>
                    )}
                    {row.steamApp && !row.alreadyInLibrary && <SteamMatch app={row.steamApp} preview={preview} />}
                    {!row.alreadyInLibrary && <SaveChoice suggestions={row.suggestions} ticked={row.saveTicked} disabled={busy || !row.selected} onTick={(on) => update(i, { saveTicked: on })} />}
                    {missingName && <span className={flagged ? 'field-error' : 'field-hint'}>{flagged ? 'This game needs a name before it can be added.' : 'No name could be worked out for this one. Type a name to add it.'}</span>}
                  </div>
                </li>
              )
            })}
          </ul>
        </>
      )}
    </Modal>
  )
}

export function EditGameDialog(props: { game: Game; onClose: () => void }) {
  const { game } = props
  const notify = useToast()
  const picking = usePickerOpen()
  const [name, setName] = useState(game.name)
  const [exePath, setExePath] = useState(game.exePath)
  const [args, setArgs] = useState(game.args)
  const [cwd, setCwd] = useState(game.cwd)
  const [backupKey, setBackupKey] = useState(game.backupKey)
  const initialProfiles = (): LaunchProfileInput[] => game.launchProfiles.map((p) => ({ id: p.id, name: p.name, exePath: p.exePath, args: p.args, cwd: p.cwd }))
  const [profiles, setProfiles] = useState<LaunchProfileInput[]>(initialProfiles)
  const [pre, setPre] = useState({ exePath: game.preLaunch?.exePath ?? '', args: game.preLaunch?.args ?? '', cwd: game.preLaunch?.cwd ?? '', wait: game.preLaunch?.wait ?? true })
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  const pick = async (open: () => Promise<string | null>, apply: (value: string) => void) => {
    try {
      const picked = await withPicker(open)
      if (picked) apply(picked)
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  const save = async () => {
    if (busy || !name.trim()) return
    setBusy(true)
    setProblem(null)
    try {
      await api.updateGame(game.id, { name: name.trim(), exePath, args, cwd: cwd.trim(), backupKey: backupKey.trim() })
      const before = JSON.stringify({ p: initialProfiles(), pre: game.preLaunch ?? null })
      const preNow = pre.exePath.trim() ? { ...pre, exePath: pre.exePath.trim(), cwd: pre.cwd.trim() } : null
      const profilesNow = profiles.map((p) => ({ ...p, name: p.name.trim(), exePath: p.exePath.trim(), cwd: p.cwd.trim() }))
      if (JSON.stringify({ p: profilesNow, pre: preNow }) !== before) await api.setLaunchOptions(game.id, profilesNow, preNow)
      props.onClose()
    } catch (e) {
      setProblem(errorText(e))
      setBusy(false)
    }
  }

  const keyChanged = backupKey.trim() !== game.backupKey

  return (
    <Modal
      title="Edit game"
      subtitle={game.name}
      busy={busy}
      onClose={props.onClose}
      footer={
        <>
          <button className="btn" onClick={props.onClose} disabled={busy}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={save} disabled={busy || !name.trim()}>
            {busy && <Spinner />}
            {busy ? 'Saving…' : 'Save changes'}
          </button>
        </>
      }
    >
      <div className="form" onKeyDown={onEnter(save)}>
        {problem && <Notice tone="error" title="These changes could not be saved">{problem}</Notice>}
        <Field label="Name">
          <input type="text" data-autofocus value={name} onChange={(e) => setName(e.target.value)} maxLength={200} disabled={busy} />
        </Field>
        <Field label="Executable" group>
          <div className="input-row">
            <input type="text" aria-label="Executable" value={exePath} readOnly className="mono" />
            <button className="btn" type="button" disabled={busy || picking} onClick={() => pick(api.pickExe, setExePath)}>
              Browse…
            </button>
          </div>
        </Field>
        <Field label="Launch arguments" hint="Passed to the game exactly as typed.">
          <input type="text" value={args} onChange={(e) => setArgs(e.target.value)} className="mono" maxLength={2000} spellCheck={false} disabled={busy} />
        </Field>
        <Field label="Working directory" hint="Leave empty to use the executable's folder." group>
          <div className="input-row">
            <input type="text" aria-label="Working directory" value={cwd} onChange={(e) => setCwd(e.target.value)} className="mono" placeholder="Executable's folder" spellCheck={false} disabled={busy} />
            <button className="btn" type="button" disabled={busy || picking} onClick={() => pick(() => api.pickFolder('Choose the working directory'), setCwd)}>
              Browse…
            </button>
          </div>
        </Field>
        <Field
          label="Backup folder name"
          hint="The folder used for this game at the backup destination."
          warning={keyChanged ? 'Saving this starts a new, empty backup history. Existing backups stay under the old name.' : null}
        >
          <input type="text" value={backupKey} onChange={(e) => setBackupKey(e.target.value)} maxLength={80} disabled={busy} />
        </Field>
        <details className="more" open={profiles.length > 0 || Boolean(game.preLaunch)}>
          <summary>
            <Icon name="chevron" size={14} /> Launch profiles and a program to run first
          </summary>
          <div className="form launch-opts">
            <div className="field" role="group" aria-label="Launch profiles">
              <span className="field-head">
                <span className="field-label">Launch profiles</span>
              </span>
              <span className="field-hint">Other ways to start this game (another executable, other arguments). Pick one from the arrow beside Play.</span>
              {profiles.map((p, i) => {
                const set = (patch: Partial<LaunchProfileInput>) => setProfiles((all) => all.map((x, j) => (j === i ? { ...x, ...patch } : x)))
                return (
                  <div key={p.id || `new-${i}`} className="profile-card">
                    <div className="input-row">
                      <input type="text" aria-label="Profile name" placeholder="Name, e.g. DirectX 11" value={p.name} onChange={(e) => set({ name: e.target.value })} maxLength={60} disabled={busy} />
                      <button className="icon-btn" type="button" aria-label={`Remove the profile ${p.name || i + 1}`} title="Remove this profile" disabled={busy} onClick={() => setProfiles((all) => all.filter((_, j) => j !== i))}>
                        <Icon name="trash" />
                      </button>
                    </div>
                    <div className="input-row">
                      <input type="text" aria-label="Profile executable" className="mono" value={p.exePath} onChange={(e) => set({ exePath: e.target.value })} spellCheck={false} disabled={busy} />
                      <button className="btn" type="button" disabled={busy || picking} onClick={() => pick(api.pickExe, (v) => set({ exePath: v }))}>
                        Browse…
                      </button>
                    </div>
                    <div className="input-row">
                      <input type="text" aria-label="Profile arguments" className="mono" placeholder="Arguments" value={p.args} onChange={(e) => set({ args: e.target.value })} maxLength={2000} spellCheck={false} disabled={busy} />
                      <input type="text" aria-label="Profile working directory" className="mono" placeholder="Working directory: the executable's folder" value={p.cwd} onChange={(e) => set({ cwd: e.target.value })} spellCheck={false} disabled={busy} />
                    </div>
                  </div>
                )
              })}
              {profiles.length < 8 && (
                <button className="btn btn-quiet profile-add" type="button" disabled={busy} onClick={() => setProfiles((all) => [...all, { id: '', name: '', exePath, args: '', cwd: '' }])}>
                  <Icon name="plus" /> Add a profile
                </button>
              )}
            </div>
            <Field label="Before launch" hint="Runs every time before the game starts, e.g. a mod loader or a controller mapper. Leave empty for none." group>
              <div className="input-row">
                <input type="text" aria-label="Program to run before launch" className="mono" placeholder="No program" value={pre.exePath} onChange={(e) => setPre({ ...pre, exePath: e.target.value })} spellCheck={false} disabled={busy} />
                <button className="btn" type="button" disabled={busy || picking} onClick={() => pick(api.pickExe, (v) => setPre((x) => ({ ...x, exePath: v })))}>
                  Browse…
                </button>
              </div>
              {pre.exePath.trim() && (
                <>
                  <input type="text" aria-label="Its arguments" className="mono" placeholder="Arguments" value={pre.args} onChange={(e) => setPre({ ...pre, args: e.target.value })} maxLength={2000} spellCheck={false} disabled={busy} />
                  <label className="check">
                    <input type="checkbox" checked={pre.wait} onChange={(e) => setPre({ ...pre, wait: e.target.checked })} disabled={busy} />
                    <span>
                      <strong>Wait for it to close first</strong>
                      <small>The game starts once it exits, or after two minutes at most.</small>
                    </span>
                  </label>
                </>
              )}
            </Field>
          </div>
        </details>
      </div>
    </Modal>
  )
}

/**
 * Everything about how a game looks. Steam artwork is matched silently when a game is added; this
 * is where a wrong or missing match is fixed. Each change here is saved the moment it is made,
 * so the dialog has a single Done.
 */
export function ArtworkDialog(props: { game: Game; /** Whether Steam may be searched without being asked (the Settings choice). */ autoSearch: boolean; onClose: () => void }) {
  const { game } = props
  const notify = useToast()
  const picking = usePickerOpen()
  const artwork = artworkOf(game)
  const [query, setQuery] = useState(game.name)
  const [results, setResults] = useState<ArtworkMatch[] | null>(null)
  const [searching, setSearching] = useState(false)
  const [searchError, setSearchError] = useState<string | null>(null)
  const [working, setWorking] = useState<null | 'pick' | 'clear' | 'unmatch' | number>(null)
  const request = useRef(0)

  const search = async (text: string) => {
    const q = text.trim()
    if (!q) return
    const mine = ++request.current
    setSearching(true)
    setSearchError(null)
    try {
      const found = await artworkApi.searchArtwork(q)
      if (request.current === mine) setResults(found)
    } catch (e) {
      if (request.current === mine) {
        setResults(null)
        setSearchError(errorText(e))
      }
    } finally {
      if (request.current === mine) setSearching(false)
    }
  }

  // Searching sends the title to Steam. It only happens unasked when automatic artwork is switched
  // on in Settings and nothing is matched yet; otherwise it waits for the Search button.
  useEffect(() => {
    if (!artwork && props.autoSearch) void search(game.name)
    return () => void request.current++
  }, []) // eslint-disable-line react-hooks/exhaustive-deps

  const run = async (kind: 'pick' | 'clear' | 'unmatch' | number, work: () => Promise<unknown>) => {
    if (working !== null) return
    setWorking(kind)
    try {
      await work()
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setWorking(null)
    }
  }

  const locked = working !== null

  return (
    <Modal
      title="Artwork"
      subtitle={game.name}
      size="wide"
      busy={locked}
      onClose={props.onClose}
      footer={
        <>
          <span className="foot-note">Changes here are saved straight away.</span>
          <button className="btn btn-primary" onClick={props.onClose} disabled={locked}>
            Done
          </button>
        </>
      }
    >
      <div className="artwork">
        <div className="artwork-now">
          <Cover game={game} />
          <p className="artwork-source">
            {game.coverFile ? 'Your own image' : artwork?.cover ? 'From Steam' : 'Generated by Fireplace'}
            {artwork && <small>{game.coverFile ? `Banner and logo from Steam: ${artwork.name}` : artwork.name}</small>}
            {artwork && game.steamApp?.appId === artwork.appId && <small className="matched-from">Matched from {game.steamApp.source.split('\\').pop()}</small>}
          </p>
          <div className="artwork-own">
            <button className="btn btn-block" disabled={locked || picking} onClick={() => run('pick', () => withPicker(() => api.pickCover(game.id)))}>
              {working === 'pick' ? <Spinner /> : <Icon name="image" />}
              {working === 'pick' ? 'Waiting for your choice…' : 'Use your own image…'}
            </button>
            {game.coverFile && (
              <button className="btn btn-quiet btn-block" disabled={locked} onClick={() => run('clear', () => api.clearCover(game.id))}>
                {working === 'clear' && <Spinner />}
                {working === 'clear' ? 'Removing…' : 'Remove your image'}
              </button>
            )}
            {artwork && (
              <button className="btn btn-quiet btn-block" disabled={locked} onClick={() => run('unmatch', () => artworkApi.clearArtwork(game.id))}>
                {working === 'unmatch' && <Spinner />}
                {working === 'unmatch' ? 'Removing…' : 'Remove Steam artwork'}
              </button>
            )}
          </div>
        </div>

        <div className="artwork-find">
          <Field label="Find artwork on Steam" group hint="Searching sends this text to Steam. Nothing else about you or your PC is sent.">
            <div className="input-row">
              <input
                type="text"
                aria-label="Find artwork on Steam"
                data-autofocus
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    void search(query)
                  }
                }}
                maxLength={200}
                spellCheck={false}
                disabled={locked}
              />
              <button className="btn" onClick={() => void search(query)} disabled={locked || searching || !query.trim()}>
                {searching ? <Spinner /> : <Icon name="search" />}
                Search
              </button>
            </div>
          </Field>

          {searchError && <Notice tone="error" title="Steam could not be searched">{searchError}</Notice>}

          {searching && !results && (
            <ul className="match-grid" aria-busy="true" aria-label="Searching">
              {[0, 1, 2, 3].map((i) => (
                <li key={i} className="skeleton match-skeleton" />
              ))}
            </ul>
          )}

          {results && results.length === 0 && (
            <div className="quiet-empty">
              <strong>Steam has nothing called “{query.trim()}”</strong>
              <p>Try the title as the store spells it, or a shorter part of it. Games that were never sold on Steam keep their generated cover unless you choose your own image.</p>
            </div>
          )}

          {results && results.length > 0 && (
            <ul className={`match-grid${searching ? ' is-stale' : ''}`}>
              {results.map((m) => {
                const current = artwork?.appId === m.appId
                return (
                  <li key={m.appId}>
                    <button className={`match${current ? ' is-current' : ''}`} disabled={locked || current} aria-pressed={current} onClick={() => run(m.appId, () => artworkApi.applyArtwork(game.id, m.appId))}>
                      <span className="match-thumb">
                        {m.thumbnail ? <img src={m.thumbnail} alt="" draggable={false} /> : <Icon name="image" size={22} />}
                        {working === m.appId && (
                          <span className="match-busy">
                            <Spinner size={18} />
                          </span>
                        )}
                      </span>
                      <span className="match-name">{m.name}</span>
                      <span className="match-sub">{current ? 'In use' : working === m.appId ? 'Fetching artwork…' : `Steam app ${m.appId}`}</span>
                    </button>
                  </li>
                )
              })}
            </ul>
          )}

          {!results && !searching && !searchError && !artwork && (
            <div className="quiet-empty">
              <strong>Nothing has been looked up yet</strong>
              <p>Automatic artwork is off in Settings, so Fireplace only asks Steam when you press Search.</p>
            </div>
          )}

          {!results && !searching && !searchError && artwork && (
            <div className="quiet-empty">
              <strong>Matched to “{artwork.name}”</strong>
              <p>If that is the wrong game, search for the right one and pick it.</p>
            </div>
          )}
        </div>
      </div>
    </Modal>
  )
}

/**
 * Shown after games are added, when save folders were detected for at least one of them: the
 * folders as tickboxes. Nothing is applied until the user confirms, and unticking everything is a
 * valid answer. It is handed the games themselves (not ids to look up), because a game that was
 * added a moment ago may not have reached the app state yet.
 */
export function ProtectSavesDialog(props: { items: { game: Game; suggestions: SaveSuggestion[] }[]; /** How many games were added in all. */ added: number; onClose: () => void }) {
  // Games still waiting for an answer. Each one leaves the list as soon as its folders are saved.
  const [pending, setPending] = useState(props.items)
  const [ticked, setTicked] = useState<Record<string, boolean>>(() => {
    // The best match for each game starts ticked; the user still has to confirm.
    const picks: Record<string, boolean> = {}
    for (const item of props.items) if (item.suggestions[0]) picks[`${item.game.id}|${item.suggestions[0].path}`] = true
    return picks
  })
  const [busy, setBusy] = useState(false)
  const [saved, setSaved] = useState(0)
  const [problems, setProblems] = useState<Record<string, string>>({})

  const chosen = (item: (typeof pending)[number]) => item.suggestions.filter((s) => ticked[`${item.game.id}|${s.path}`]).map((s) => s.path)
  const total = pending.reduce((n, item) => n + (chosen(item).length > 0 ? 1 : 0), 0)
  const without = props.added - props.items.length

  const apply = async () => {
    if (busy) return
    setBusy(true)
    const failed: Record<string, string> = {}
    let done = 0
    for (const item of pending) {
      const folders = chosen(item)
      if (folders.length === 0) continue
      try {
        await api.updateGame(item.game.id, { saveFolders: folders })
        done++
        // Saved: it leaves the list now, so a later failure cannot make it look unsaved.
        setPending((list) => list.filter((x) => x.game.id !== item.game.id))
      } catch (e) {
        failed[item.game.id] = errorText(e)
      }
    }
    setBusy(false)
    setSaved((n) => n + done)
    if (Object.keys(failed).length > 0) setProblems(failed)
    else props.onClose()
  }

  const failedCount = Object.keys(problems).length

  return (
    <Modal
      title="Protect your saves"
      subtitle={props.added === 1 ? props.items[0]?.game.name : `${props.added} games added`}
      size="medium"
      busy={busy}
      onClose={props.onClose}
      footer={
        <>
          <span className="foot-note">Only ticked folders are backed up. You can change them on each game’s page.</span>
          <button className="btn" onClick={props.onClose} disabled={busy}>
            {saved > 0 ? 'Close' : 'Not now'}
          </button>
          <button className="btn btn-primary" onClick={apply} disabled={busy || total === 0}>
            {busy && <Spinner />}
            {busy ? 'Saving…' : failedCount > 0 ? 'Try again' : total > 1 ? `Back up these ${total} games` : 'Back up these saves'}
          </button>
        </>
      }
    >
      {failedCount > 0 ? (
        <Notice tone="error" title={`${failedCount === 1 ? 'One game' : `${failedCount} games`} could not be set up`}>
          {saved > 0 ? `${saved} ${saved === 1 ? 'game was' : 'games were'} saved and ${saved === 1 ? 'is' : 'are'} no longer listed. ` : ''}The reason is shown under each game below.
        </Notice>
      ) : (
        <p>Fireplace found these folders by matching their names. Tick the ones that hold saves and they are backed up every time the game closes.</p>
      )}
      <ul className="protect-list">
        {pending.map((item) => (
          <li key={item.game.id} className="protect-game">
            <strong className="protect-name">{item.game.name}</strong>
            {item.suggestions.map((s) => {
              const key = `${item.game.id}|${s.path}`
              return (
                <label key={key} className="protect-row">
                  <input type="checkbox" checked={Boolean(ticked[key])} disabled={busy} onChange={(e) => setTicked((t) => ({ ...t, [key]: e.target.checked }))} />
                  <span className="tag">{s.origin}</span>
                  <span className="mono path">{s.path}</span>
                </label>
              )
            })}
            {problems[item.game.id] && (
              <span className="field-error" role="alert">
                {problems[item.game.id]}
              </span>
            )}
          </li>
        ))}
      </ul>
      {without > 0 && (
        <p className="muted small">
          Nothing was found for {without === 1 ? 'one other game' : `${without} other games`}. Add a save folder from the game’s page once it has been played.
        </p>
      )}
    </Modal>
  )
}
