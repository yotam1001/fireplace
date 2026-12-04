import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { artworkApi, artworkOf, type ArtworkMatch } from '../lib/artwork'
import { relativeExe } from '../lib/library'
import type { Game, SaveSuggestion, ScanCandidate } from '../types'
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

export function AddGameDialog(props: { exePath: string; onClose: () => void; onAdded: (game: Game) => void }) {
  const notify = useToast()
  const picking = usePickerOpen()
  const [name, setName] = useState('')
  const [args, setArgs] = useState('')
  const [cwd, setCwd] = useState('')
  const [wantCover, setWantCover] = useState(false)
  const [stage, setStage] = useState<null | 'adding' | 'cover'>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const busy = stage !== null

  useEffect(() => {
    let alive = true
    api
      .defaultNameForExe(props.exePath)
      .then((n) => alive && setName((current) => current || n))
      .catch(() => undefined)
    return () => {
      alive = false
    }
  }, [props.exePath])

  const submit = async () => {
    if (busy || !name.trim()) return
    setStage('adding')
    setProblem(null)
    let game: Game
    try {
      game = await api.addGame({ name: name.trim(), exePath: props.exePath, args, cwd: cwd.trim() || undefined })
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
        <Field label="Name">
          <input type="text" data-autofocus value={name} onChange={(e) => setName(e.target.value)} maxLength={200} disabled={busy} />
        </Field>
        <Field label="Executable">
          <input type="text" value={props.exePath} readOnly className="mono" tabIndex={-1} />
        </Field>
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
}

export function ScanDialog(props: { folder: string; onClose: () => void; /** Called instead of onClose after an import, with the games that were added. */ onImported?: (added: Game[]) => void }) {
  const notify = useToast()
  const [rows, setRows] = useState<Row[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [progress, setProgress] = useState<{ done: number; total: number; name: string } | null>(null)
  const busy = progress !== null

  useEffect(() => {
    let alive = true
    api
      .scanFolder(props.folder)
      // A row the scanner could not name starts unticked, and is flagged for a name if ticked.
      .then((found) => alive && setRows(found.map((c) => ({ ...c, selected: !c.alreadyInLibrary && c.name.trim() !== '' }))))
      .catch((e) => alive && setError(errorText(e)))
    return () => {
      alive = false
    }
  }, [props.folder])

  const update = (index: number, patch: Partial<Row>) => setRows((all) => (all ? all.map((r, i) => (i === index ? { ...r, ...patch } : r)) : all))
  const available = (rows ?? []).filter((r) => !r.alreadyInLibrary)
  const selected = available.filter((r) => r.selected)
  const unnamed = selected.filter((r) => !r.name.trim())
  const allSelected = available.length > 0 && selected.length === available.length

  const addAll = async () => {
    if (busy || selected.length === 0 || unnamed.length > 0) return
    let added = 0
    const games: Game[] = []
    const failures: string[] = []
    for (const [i, row] of selected.entries()) {
      setProgress({ done: i, total: selected.length, name: row.name.trim() })
      try {
        games.push(await api.addGame({ name: row.name.trim(), exePath: row.exePath }))
        added++
      } catch (e) {
        failures.push(`${row.name.trim()}: ${errorText(e)}`)
      }
    }
    if (added > 0) notify('ok', `Added ${added} ${added === 1 ? 'game' : 'games'} to your library.`)
    if (failures.length > 0) notify('error', `${failures.length === 1 ? 'One game was' : `${failures.length} games were`} not added. ${failures.join(' ')}`)
    if (props.onImported) props.onImported(games)
    else props.onClose()
  }

  const footNote = !rows
    ? ''
    : unnamed.length > 0
      ? `${unnamed.length === 1 ? 'One ticked game needs' : `${unnamed.length} ticked games need`} a name`
      : `${selected.length} of ${available.length} selected`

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
          <ul className="scan-list">
            {rows.map((row, i) => {
              const options = [row.exePath, ...row.alternatives.filter((a) => a !== row.exePath)]
              const missingName = !row.alreadyInLibrary && !row.name.trim()
              const flagged = missingName && row.selected
              return (
                <li key={`${row.folder}|${i}`} className={`scan-row${row.alreadyInLibrary ? ' is-known' : ''}${flagged ? ' is-invalid' : ''}`}>
                  <input
                    type="checkbox"
                    checked={row.selected && !row.alreadyInLibrary}
                    disabled={row.alreadyInLibrary || busy}
                    onChange={(e) => update(i, { selected: e.target.checked })}
                    aria-label={`Add ${row.name.trim() || relativeExe(row.exePath, row.folder)}`}
                  />
                  <div className="scan-fields">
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
                    {options.length > 1 && !row.alreadyInLibrary ? (
                      <select value={row.exePath} onChange={(e) => update(i, { exePath: e.target.value })} className="mono" aria-label="Executable" disabled={busy}>
                        {options.map((o) => (
                          <option key={o} value={o}>
                            {relativeExe(o, row.folder)}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <span className="scan-exe mono">{relativeExe(row.exePath, row.folder)}</span>
                    )}
                    {missingName && <span className={flagged ? 'field-error' : 'field-hint'}>{flagged ? 'This game needs a name before it can be added.' : 'No name could be worked out for this one. Type a name to add it.'}</span>}
                  </div>
                  {row.alreadyInLibrary && (
                    <span className="tag">
                      <Icon name="check" size={12} /> In library
                    </span>
                  )}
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
