import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { formatBytes, formatDateTime, formatRelative } from '../format'
import type { SaveHealth } from '../lib/library'
import { progressFraction, progressText, useProgress } from '../lib/progress'
import type { AppState, BackupChange, BackupContents, BackupKind, BackupList, BackupSummary, ContentFile, ExportFormat, FolderStats, Game } from '../types'
import { PathText } from './SuggestionBits'
import { Chip, Field, Icon, Menu, Modal, Spinner, Working, useToast, withPicker, type IconName, type MenuItem } from './ui'

/** How each kind of backup is named and marked in the timeline. */
export const KIND: Record<BackupKind, { label: string; icon: IconName }> = {
  manual: { label: 'Manual', icon: 'upload' },
  auto: { label: 'After playing', icon: 'history' },
  safety: { label: 'Before a restore', icon: 'shield' },
  preUpdate: { label: 'Before an update', icon: 'refresh' },
  session: { label: 'During play', icon: 'clock' }
}

/** "Just now" and "Yesterday" read lower-case mid-sentence; dates and "3 days ago" stay as they are. */
const inSentence = (relative: string) => (relative === 'Just now' || relative === 'Yesterday' ? relative.toLowerCase() : relative)

/** A path as Windows writes it: one kind of slash, the backslash. */
export const windowsPath = (path: string) => path.replace(/\//g, '\\')

/** A file's own size: small ones in bytes. */
const fileSize = (bytes: number) => (bytes < 1024 ? `${bytes} B` : formatBytes(bytes))

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** "+2 files · 1 changed · 1 removed", or null when the backup has nothing to compare with. */
export function changeText(change: BackupChange | undefined): string | null {
  const f = change?.files
  if (!f) return null
  const parts = [f.added > 0 ? `+${plural(f.added, 'file')}` : '', f.changed > 0 ? `${f.changed} changed` : '', f.removed > 0 ? `${f.removed} removed` : ''].filter(Boolean)
  return parts.length > 0 ? parts.join(' · ') : 'Same files'
}

/** What changed per backup, loaded once per list (lists of files are kept on this PC after the first time). */
export function useBackupChanges(gameId: string, list: BackupSummary[] | null): Record<string, BackupChange> {
  const [changes, setChanges] = useState<Record<string, BackupChange>>({})
  const key = list ? list.map((b) => b.id).join('|') : ''
  useEffect(() => {
    if (!key) return
    let alive = true
    api
      .backupChanges(gameId)
      .then((all) => alive && setChanges(Object.fromEntries(all.map((c) => [c.id, c]))))
      .catch(() => undefined)
    return () => {
      alive = false
    }
  }, [gameId, key])
  return changes
}

/** Sizes of the save folders, reloaded when the folders or their backups change. */
export function useFolderStats(game: Game, reloadKey: string): FolderStats[] | null {
  const [stats, setStats] = useState<FolderStats[] | null>(null)
  const folders = game.saveFolders.join('|')
  useEffect(() => {
    if (!folders) {
      setStats([])
      return
    }
    let alive = true
    api
      .saveFolderStats(game.id)
      .then((s) => alive && setStats(s))
      .catch(() => alive && setStats(null))
    return () => {
      alive = false
    }
  }, [game.id, folders, reloadKey])
  return stats
}

// ---- the Saves tab: header, timeline, folders ------------------------------------------------

/** What an incomplete backup is, and what can still be done with it. */
export const INCOMPLETE_WHY =
  'Some of its files are missing everywhere, so it stays on this PC and is never uploaded, and it cannot be restored whole. Use Browse files to restore the files it still has, or export them.'

/** "+450 KB new": what a backup stored that no other backup shares. Nothing when nothing new, or when all of it is new (the size says it). */
export function newBytes(b: Pick<BackupSummary, 'format' | 'addedBytes' | 'sizeBytes'>): string | null {
  return b.format === 'snapshot' && b.addedBytes > 0 && b.addedBytes < b.sizeBytes ? `+${formatBytes(b.addedBytes)} new` : null
}

interface TimelineProps {
  game: Game
  state: AppState
  backups: BackupList
  /** Restore, delete and the row menu are locked (work running, or an upload in flight). */
  locked: boolean
  lockedWhy?: string
  running: boolean
  destinationName: string
  onRestore: (b: BackupSummary) => void
  onDelete: (b: BackupSummary) => void
  onChanged: () => void
}

/** "12 backups · 48 MB stored · 310 MB saved by storing unchanged files once". What is kept is said once, under the list. */
export function BackupTotals({ backups, destinationName }: { backups: BackupList; destinationName: string }) {
  const stored = backups.backups.filter((b) => !b.pending)
  const full = stored.reduce((sum, b) => sum + b.sizeBytes, 0)
  const storage = backups.storageBytes
  const saving = storage != null ? full - storage : 0
  if (backups.backups.length === 0) return null
  return (
    <div className="bk-totals">
      <p>
        <strong>{plural(backups.backups.length, 'backup')}</strong>
        {storage != null && storage > 0 && (
          <>
            {' · '}
            {formatBytes(storage)} in {destinationName}
          </>
        )}
        {saving > 1024 * 1024 && (
          <span className="muted" title="Files that did not change between backups are stored once and shared.">
            {' · '}
            {formatBytes(saving)} saved by sharing unchanged files
          </span>
        )}
      </p>
    </div>
  )
}

export function BackupTimeline({ game, state, backups, locked, lockedWhy, running, destinationName, onRestore, onDelete, onChanged }: TimelineProps) {
  const notify = useToast()
  const list = backups.backups
  // "Latest", and Restore in plain sight, go to the newest backup that restores whole.
  const latest = list.findIndex((b) => !b.incomplete)
  const changes = useBackupChanges(game.id, list)
  const [browse, setBrowse] = useState<BackupSummary | null>(null)
  const [exporting, setExporting] = useState<BackupSummary | null>(null)
  const [labelling, setLabelling] = useState<BackupSummary | null>(null)

  // One pin change at a time per backup: a second click before the list reloads would undo the first.
  const [pinning, setPinning] = useState<string | null>(null)
  const togglePin = async (b: BackupSummary) => {
    if (pinning) return
    setPinning(b.id)
    try {
      await api.setBackupNote(game.id, b.id, !b.pinned, b.label ?? '')
      onChanged()
    } catch (e) {
      notify('error', errorText(e))
    } finally {
      setPinning(null)
    }
  }

  return (
    <>
      <ol className="timeline">
        {list.map((b, i) => {
          const change = changes[b.id]
          const what = changeText(change)
          const pc = change?.machine?.name || b.machine?.name
          const fromElsewhere = Boolean(change?.machine || b.machine)
          const restoreWhy = running ? 'Close the game first' : locked ? (lockedWhy ?? 'Wait for the current work to finish') : undefined
          const items: MenuItem[] = [
            {
              key: 'browse',
              label: 'Browse files…',
              icon: 'eye',
              disabled: b.format === 'zip',
              hint: b.format === 'zip' ? 'Older backups can only be restored or exported whole' : undefined,
              onSelect: () => setBrowse(b)
            },
            { key: 'export', label: 'Export…', icon: 'download', onSelect: () => setExporting(b) },
            { key: '---0', label: '', onSelect: () => undefined },
            // An incomplete backup is never pruned anyway: pinning it would change nothing.
            ...(b.incomplete ? [] : [{ key: 'pin', label: b.pinned ? 'Unpin' : 'Pin', icon: 'pin' as const, disabled: pinning !== null, hint: pinning ? 'Saving…' : undefined, onSelect: () => void togglePin(b) }]),
            { key: 'label', label: b.label ? 'Rename label…' : 'Add a label…', icon: 'pencil', onSelect: () => setLabelling(b) },
            { key: '---1', label: '', onSelect: () => undefined },
            { key: 'delete', label: 'Delete backup…', icon: 'trash', danger: true, disabled: locked, hint: locked ? 'Wait for the current work to finish' : undefined, onSelect: () => onDelete(b) }
          ]
          return (
            <li key={b.id} className={`bk${i === latest ? ' is-latest' : ''}${b.pending ? ' is-pending' : ''}${b.pinned ? ' is-pinned' : ''}`}>
              <span className="bk-node" aria-hidden="true" />
              <div className="bk-main">
                <div className="bk-when">
                  <time dateTime={b.createdAt}>{formatDateTime(b.createdAt)}</time>
                  {/* The label and the tags wrap as one group, so no tag is left alone on a line. */}
                  {(b.label || i === latest || b.pinned || b.pending || fromElsewhere) && (
                    <span className="bk-tags">
                      {b.label && (
                        <span className="bk-label" title={b.label}>
                          {b.label}
                        </span>
                      )}
                      {i === latest && <span className="tag tag-latest">Latest</span>}
                      {b.pinned && (
                        <span className="tag tag-pin" title="Pinned: never removed to make room for newer backups">
                          <Icon name="pin" size={12} /> Pinned
                        </span>
                      )}
                      {b.incomplete && (
                        <span className="tag tag-warn" title={INCOMPLETE_WHY}>
                          Incomplete
                        </span>
                      )}
                      {b.pending && !b.incomplete && (
                        <span className="tag tag-warn" title={`Saved on this PC; uploads to ${destinationName} automatically`}>
                          Waiting to upload
                        </span>
                      )}
                      {fromElsewhere && (
                        <span className="tag bk-pc" title={pc ? `Backed up on ${pc}` : 'Backed up on another PC'}>
                          <Icon name="monitor" size={12} />
                          <span>{pc ? `on ${pc}` : 'on another PC'}</span>
                        </span>
                      )}
                    </span>
                  )}
                </div>
                <div className="bk-sub">
                  <span className="bk-kind">
                    <Icon name={KIND[b.kind].icon} size={13} />
                    {KIND[b.kind].label}
                  </span>
                  <span>{plural(b.fileCount, 'file')}</span>
                  {what && <span title="Compared with the backup before it">{what}</span>}
                  <span title="The size of this backup: everything restoring it brings back">{formatBytes(b.sizeBytes)}</span>
                  {newBytes(b) && (
                    <span className="muted" title="Stored new by this backup. Files that did not change are shared with the other backups and stored only once.">
                      {newBytes(b)}
                    </span>
                  )}
                </div>
              </div>
              <div className="bk-actions">
                {/* Restore is in plain sight where it is the likely choice (the newest, the pinned ones);
                    on the other rows it shows on hover or focus. An incomplete backup cannot be restored
                    whole: its files that are left are restored from Browse files. */}
                {b.incomplete ? (
                  <button className="btn btn-small bk-restore" onClick={() => setBrowse(b)} title="Restore the files it still has" aria-label={`Browse the files left in the incomplete backup from ${formatDateTime(b.createdAt)}`}>
                    Browse files
                  </button>
                ) : (
                  <button className={`btn btn-small bk-restore${i === latest || b.pinned ? '' : ' is-quiet'}`} onClick={() => onRestore(b)} disabled={restoreWhy !== undefined} title={restoreWhy} aria-label={`Restore the backup from ${formatDateTime(b.createdAt)}`}>
                    Restore
                  </button>
                )}
                <Menu className="icon-btn row-more" ariaLabel={`More for the backup from ${formatDateTime(b.createdAt)}`} title="Browse, export, pin, delete" place="below-end" label={<Icon name="more" />} items={items} />
              </div>
            </li>
          )
        })}
      </ol>
      {browse && <BrowseDialog game={game} backup={browse} locked={locked || running} lockedWhy={running ? 'Close the game first' : lockedWhy} onClose={() => setBrowse(null)} onRestored={onChanged} />}
      {exporting && <ExportDialog game={game} backup={exporting} usesDrive={state.settings.destination === 'gdrive'} onClose={() => setExporting(null)} />}
      {labelling && (
        <LabelDialog
          backup={labelling}
          onClose={() => setLabelling(null)}
          onSave={async (label) => {
            await api.setBackupNote(game.id, labelling.id, Boolean(labelling.pinned), label)
            setLabelling(null)
            onChanged()
          }}
        />
      )}
    </>
  )
}

/** The save folders as cards: where (shortened), how many files, how big, when last written. */
export function FolderCards({ game, stats, disabled, onOpen, onRemove }: { game: Game; stats: FolderStats[] | null; disabled: boolean; onOpen: (index: number) => void; onRemove: (index: number) => void }) {
  return (
    <ul className="folder-cards">
      {game.saveFolders.map((folder, i) => {
        const s = stats?.find((x) => x.path === folder)
        return (
          <li key={folder} className="folder-card">
            <button className="folder-card-open" onClick={() => onOpen(i)} title={`${folder}\nOpen in Explorer`}>
              <Icon name="folder" size={18} />
              <span className="folder-card-text">
                <PathText path={s?.displayPath ?? folder} full={`${folder}\nOpen in Explorer`} />
                <span className="folder-card-meta">
                  {!s ? '…' : !s.exists ? 'Not created yet' : s.files === 0 ? 'Empty' : `${plural(s.files, 'file')} · ${formatBytes(s.bytes)}${s.lastModified ? ` · changed ${inSentence(formatRelative(s.lastModified))}` : ''}`}
                </span>
              </span>
            </button>
            <button className="icon-btn icon-btn-small row-reveal" aria-label={`Stop backing up ${folder}`} title="Stop backing up this folder (its files are not deleted)" onClick={() => onRemove(i)} disabled={disabled}>
              <Icon name="x" size={14} />
            </button>
          </li>
        )
      })}
    </ul>
  )
}

// ---- the Overview card -----------------------------------------------------------------------

/** The Overview's first card: where the saves stand, the folders, the last three backups, and what needs doing. */
export function SaveProtectionCard(props: {
  game: Game
  health: SaveHealth
  backups: BackupList | null
  stats: FolderStats[] | null
  stage: string | null
  fraction: number | null
  action: ReactNode
  onOpenSaves: () => void
}) {
  const { game, health, backups, stats } = props
  const list = backups?.backups ?? []
  const recent = list.slice(0, 3)
  const hasFolders = game.saveFolders.length > 0
  // A success line (the last upload went through) would read as if the newest backup were safe.
  const whole = list.find((b) => !b.incomplete)
  const line =
    list[0]?.incomplete && health.kind === 'ok'
      ? `The newest backup is incomplete: some of its files are missing everywhere. ${whole ? `The newest whole backup is from ${inSentence(formatRelative(whole.createdAt))}.` : 'No whole backup is left.'}`
      : health.detail
  return (
    <section className="panel card-panel saves-card" aria-labelledby="saves-card-head">
      <header className="panel-head">
        <div className="panel-titles">
          <h2 id="saves-card-head">Save protection</h2>
        </div>
        <Chip tone={health.tone}>{health.label}</Chip>
      </header>
      {props.stage ? <Working label={props.stage} fraction={props.fraction} /> : <p className="saves-card-line">{line}</p>}
      {hasFolders && (
        <div className="protect-grid">
          <div>
            <h3 className="mini-head">{game.saveFolders.length === 1 ? 'Save folder' : 'Save folders'}</h3>
            <ul className="protect-folders">
              {game.saveFolders.map((f) => {
                const s = stats?.find((x) => x.path === f)
                return (
                  <li key={f}>
                    <PathText path={s?.displayPath ?? f} full={f} />
                    {s && s.exists && s.files > 0 && <span className="muted"> · {formatBytes(s.bytes)}</span>}
                  </li>
                )
              })}
            </ul>
          </div>
          <div>
            <h3 className="mini-head">Recent backups</h3>
            {!backups ? (
              <p className="muted">…</p>
            ) : recent.length === 0 ? (
              <p className="muted">None yet.</p>
            ) : (
              <ol className="mini-timeline">
                {recent.map((b) => (
                  <li key={b.id} className={b.id === recent.find((r) => !r.incomplete)?.id ? 'is-latest' : undefined}>
                    <span className="mini-dot" aria-hidden="true" />
                    <span className="mini-when" title={formatDateTime(b.createdAt)}>
                      {formatRelative(b.createdAt)}
                    </span>
                    <span className="mini-kind">
                      <Icon name={KIND[b.kind].icon} size={12} />
                      {b.label || KIND[b.kind].label}
                    </span>
                    {b.pinned && <Icon name="pin" size={12} />}
                    {b.incomplete ? (
                      <span className="tag tag-warn" title={INCOMPLETE_WHY}>
                        Incomplete
                      </span>
                    ) : (
                      b.pending && <span className="tag tag-warn">Waiting</span>
                    )}
                  </li>
                ))}
              </ol>
            )}
          </div>
        </div>
      )}
      <div className="row">
        {props.action}
        {list.length > 0 && (
          <button className="link" onClick={props.onOpenSaves}>
            {list.length > 1 ? 'See all backups' : 'See the backup'}
          </button>
        )}
      </div>
    </section>
  )
}

// ---- dialogs ---------------------------------------------------------------------------------

function LabelDialog({ backup, onClose, onSave }: { backup: BackupSummary; onClose: () => void; onSave: (label: string) => Promise<void> }) {
  const [label, setLabel] = useState(backup.label ?? '')
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  const save = async () => {
    if (busy) return
    setBusy(true)
    setProblem(null)
    try {
      await onSave(label.trim())
    } catch (e) {
      setProblem(errorText(e))
      setBusy(false)
    }
  }
  return (
    <Modal
      title={backup.label ? 'Rename label' : 'Add a label'}
      subtitle={formatDateTime(backup.createdAt)}
      size="small"
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={save} disabled={busy}>
            {busy && <Spinner />}
            {busy ? 'Saving…' : 'Save'}
          </button>
        </>
      }
    >
      <Field label="Label" hint="A few words to find it again, like “Before the final boss”. Leave empty for none." error={problem}>
        <input type="text" data-autofocus value={label} maxLength={40} onChange={(e) => setLabel(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && void save()} disabled={busy} />
      </Field>
    </Modal>
  )
}

interface TreeNode {
  key: string
  name: string
  source: number
  /** Path in the backup (folders: their prefix). */
  path: string
  file?: ContentFile
  children: TreeNode[]
}

export function buildTree(contents: BackupContents): TreeNode[] {
  return contents.sources.map((src) => {
    const root: TreeNode = { key: `${src.index}:`, name: src.stored, source: src.index, path: '', children: [] }
    const folders = new Map<string, TreeNode>([['', root]])
    for (const f of contents.files.filter((x) => x.source === src.index)) {
      const parts = f.path.split('/')
      let parent = root
      for (let d = 0; d < parts.length - 1; d++) {
        const prefix = parts.slice(0, d + 1).join('/')
        let node = folders.get(prefix)
        if (!node) {
          node = { key: `${src.index}:${prefix}/`, name: parts[d] as string, source: src.index, path: prefix, children: [] }
          folders.set(prefix, node)
          parent.children.push(node)
        }
        parent = node
      }
      parent.children.push({ key: `${src.index}:${f.path}`, name: parts[parts.length - 1] as string, source: src.index, path: f.path, file: f, children: [] })
    }
    const sort = (n: TreeNode) => {
      n.children.sort((a, b) => Number(Boolean(a.file)) - Number(Boolean(b.file)) || a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true }))
      n.children.forEach(sort)
    }
    sort(root)
    return root
  })
}

export const filesUnder = (n: TreeNode): TreeNode[] => (n.file ? [n] : n.children.flatMap(filesUnder))

/** The files under a node that can be restored: not missing. */
export const available = (n: TreeNode): TreeNode[] => filesUnder(n).filter((f) => !f.file?.missing)

/** The files of one backup as a tree; pick files or folders and restore just those, safely. */
export function BrowseDialog({ game, backup, locked, lockedWhy, onClose, onRestored }: { game: Game; backup: BackupSummary; locked: boolean; lockedWhy?: string; onClose: () => void; onRestored: () => void }) {
  const notify = useToast()
  const progress = useProgress(game.id)
  const [contents, setContents] = useState<BackupContents | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [chosen, setChosen] = useState<Set<string>>(new Set())
  const [open, setOpen] = useState<Set<string>>(new Set())
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    let alive = true
    api
      .backupContents(game.id, backup.id)
      .then((c) => {
        if (!alive) return
        setContents(c)
        // Small backups open fully; larger ones show their top level.
        const tree = buildTree(c)
        const keys = new Set<string>(tree.map((t) => t.key))
        if (c.files.length <= 40) tree.forEach(function walk(n: TreeNode) {
          if (!n.file) keys.add(n.key)
          n.children.forEach(walk)
        })
        setOpen(keys)
      })
      .catch((e) => alive && setProblem(errorText(e)))
    return () => {
      alive = false
    }
  }, [game.id, backup.id])

  const tree = useMemo(() => (contents ? buildTree(contents) : []), [contents])
  const restorable = (n: TreeNode) => contents?.sources.find((s) => s.index === n.source)?.local != null
  const picked = useMemo(() => tree.flatMap(filesUnder).filter((n) => chosen.has(n.key)), [tree, chosen])
  const missing = contents?.files.filter((f) => f.missing).length ?? 0
  const pickedBytes = picked.reduce((sum, n) => sum + (n.file?.size ?? 0), 0)

  const toggle = (n: TreeNode, on: boolean) =>
    setChosen((prev) => {
      const next = new Set(prev)
      for (const f of available(n)) {
        if (on) next.add(f.key)
        else next.delete(f.key)
      }
      return next
    })

  const restore = async () => {
    setBusy(true)
    try {
      const out = await api.restoreFiles(game.id, backup.id, picked.map((n) => ({ source: n.source, path: n.path })), true)
      notify('ok', `Restored ${plural(out.filesWritten, 'file')} from ${formatDateTime(backup.createdAt)}. ${out.safetyMessage}`)
      onRestored()
      onClose()
    } catch (e) {
      notify('error', errorText(e))
      setBusy(false)
      setConfirming(false)
    }
  }

  const row = (n: TreeNode, depth: number): ReactNode => {
    const files = filesUnder(n)
    const left = available(n)
    const all = left.length > 0 && left.every((f) => chosen.has(f.key))
    const some = !all && left.some((f) => chosen.has(f.key))
    const gone = Boolean(n.file?.missing)
    const canPick = restorable(n) && !busy && left.length > 0
    const isOpen = open.has(n.key)
    return (
      <li key={n.key} className={`tree-row${n.file ? ' is-file' : ' is-folder'}${gone ? ' is-missing' : ''}`}>
        <div className="tree-line" style={{ paddingLeft: depth * 18 }}>
          {n.file ? (
            <span className="tree-twist" aria-hidden="true" />
          ) : (
            <button
              className="tree-twist"
              aria-expanded={isOpen}
              aria-label={isOpen ? `Collapse ${n.name}` : `Expand ${n.name}`}
              onClick={() =>
                setOpen((prev) => {
                  const next = new Set(prev)
                  if (isOpen) next.delete(n.key)
                  else next.add(n.key)
                  return next
                })
              }
            >
              <Icon name="chevron" size={13} />
            </button>
          )}
          <label className="tree-pick" title={gone ? 'Missing: this file’s content is gone everywhere, so it cannot be restored' : undefined}>
            <input type="checkbox" checked={all} ref={(el) => {
                if (el) el.indeterminate = some
              }} disabled={!canPick} onChange={(e) => toggle(n, e.target.checked)} />
            <Icon name={n.file ? 'copy' : 'folder'} size={14} />
            <span className={depth === 0 ? 'mono path' : 'tree-name'}>{n.name}</span>
          </label>
          <span className="tree-meta">
            {n.file
              ? gone
                ? 'Missing'
                : `${fileSize(n.file.size)}${n.file.modifiedMs ? ` · ${formatDateTime(new Date(n.file.modifiedMs).toISOString())}` : ''}`
              : `${plural(files.length, 'file')}${files.length > left.length ? ` · ${files.length - left.length} missing` : ''}`}
          </span>
        </div>
        {!n.file && isOpen && <ul>{n.children.map((c) => row(c, depth + 1))}</ul>}
      </li>
    )
  }

  const unmatched = contents?.sources.filter((s) => s.local == null) ?? []

  return (
    <Modal
      title={confirming ? 'Restore these files?' : 'Files in this backup'}
      subtitle={`${formatDateTime(backup.createdAt)} · ${KIND[backup.kind].label}${backup.label ? ` · ${backup.label}` : ''}`}
      size="wide"
      busy={busy}
      onClose={onClose}
      footer={
        confirming ? (
          <>
            <button className="btn" onClick={() => setConfirming(false)} disabled={busy}>
              Back
            </button>
            <button className="btn btn-danger" onClick={restore} disabled={busy}>
              {busy && <Spinner />}
              {busy ? 'Restoring…' : `Restore ${plural(picked.length, 'file')}`}
            </button>
          </>
        ) : (
          <>
            <span className="foot-note">{picked.length > 0 ? `${plural(picked.length, 'file')} chosen · ${formatBytes(pickedBytes)}` : 'Tick the files or folders to bring back.'}</span>
            <button className="btn" onClick={onClose}>
              Close
            </button>
            <button className="btn btn-primary" onClick={() => setConfirming(true)} disabled={picked.length === 0 || locked} title={locked ? lockedWhy : undefined}>
              Restore chosen…
            </button>
          </>
        )
      }
    >
      {problem ? (
        <p className="muted">{problem}</p>
      ) : !contents ? (
        <Working label="Reading the backup’s list of files…" />
      ) : confirming ? (
        <div className="browse-confirm">
          <p>
            The {plural(picked.length, 'chosen file')} ({formatBytes(pickedBytes)}) are put back as they were on <strong>{formatDateTime(backup.createdAt)}</strong>. Every other file in the save folders stays as it is now.
          </p>
          <ul className="path-list path-list-plain browse-picked">
            {picked.slice(0, 8).map((n) => (
              <li key={n.key}>
                <Icon name="copy" />
                <span className="mono path">{n.path}</span>
              </li>
            ))}
            {picked.length > 8 && <li className="muted">and {picked.length - 8} more</li>}
          </ul>
          <div className="safety">
            <Icon name="shield" size={18} />
            <p>Your current saves are backed up first, as a “Before a restore” backup. Then all the chosen files are restored together, or none are.</p>
          </div>
          {busy && progress && progress.op === 'restore' && <Working label={progressText(progress, '')} fraction={progressFraction(progress)} />}
        </div>
      ) : (
        <>
          {missing > 0 && (
            <p className="muted small browse-note">
              This backup is incomplete: {plural(missing, 'file')} in it {missing === 1 ? 'is' : 'are'} missing everywhere and cannot be restored. The other files can be.
            </p>
          )}
          {unmatched.length > 0 && (
            <p className="muted small browse-note">
              {plural(unmatched.length, 'folder')} in this backup {unmatched.length === 1 ? 'is' : 'are'} not one of this game’s save folders, so {unmatched.length === 1 ? 'it' : 'they'} can be looked at but not restored here.
            </p>
          )}
          <ul className="tree" aria-label="Files in the backup">
            {tree.map((t) => row(t, 0))}
          </ul>
        </>
      )}
    </Modal>
  )
}

/** Export a backup as plain files: a new folder, or a .zip, inside a folder of the user's choosing. */
export function ExportDialog({ game, backup, usesDrive, onClose }: { game: Game; backup: BackupSummary; usesDrive: boolean; onClose: () => void }) {
  const notify = useToast()
  const progress = useProgress(game.id)
  const [dest, setDest] = useState('')
  const [format, setFormat] = useState<ExportFormat>('folder')
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  // An incomplete backup: how many of its files are missing (and will be left out). `undefined`
  // while asked, `null` when it could not be told.
  const [missing, setMissing] = useState<number | null | undefined>(undefined)
  useEffect(() => {
    if (!backup.incomplete) return
    let alive = true
    api
      .backupContents(game.id, backup.id)
      .then((c) => alive && setMissing(c.files.filter((f) => f.missing).length))
      .catch(() => alive && setMissing(null))
    return () => {
      alive = false
    }
  }, [game.id, backup.id, backup.incomplete])

  const browse = async () => {
    try {
      const picked = await withPicker(() => api.pickFolder('Export the backup into…'))
      if (picked) setDest(picked)
    } catch (e) {
      notify('error', errorText(e))
    }
  }

  const run = async () => {
    if (busy || !dest.trim()) return
    setBusy(true)
    setProblem(null)
    try {
      const out = await api.exportBackup(game.id, backup.id, dest.trim(), format)
      const skipped = out.skipped > 0 ? ` ${plural(out.skipped, 'missing file')} ${out.skipped === 1 ? 'was' : 'were'} skipped.` : ''
      notify('ok', `Exported ${plural(out.files, 'file')} (${formatBytes(out.bytes)}) to ${windowsPath(out.path)}.${skipped}`)
      onClose()
    } catch (e) {
      setProblem(errorText(e))
      setBusy(false)
    }
  }

  const label = progress && progress.op === 'export' ? progressText(progress, usesDrive ? 'Google Drive' : 'the backup folder') : 'Exporting…'

  return (
    <Modal
      title="Export this backup"
      subtitle={`${formatDateTime(backup.createdAt)} · ${plural(backup.fileCount, 'file')}`}
      size="small"
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={run} disabled={busy || !dest.trim()}>
            {busy && <Spinner />}
            {busy ? 'Exporting…' : 'Export'}
          </button>
        </>
      }
    >
      <div className="form">
        <p className="muted">The save files as they are, readable without Fireplace. Every file is checked on the way; the game’s own save folders are not touched.</p>
        {backup.incomplete && (
          <p className="export-missing" role="note">
            <Icon name="alert" size={14} />
            <span>
              {missing === undefined
                ? 'This backup is incomplete. Checking which of its files are missing…'
                : missing === null
                  ? 'This backup is incomplete: the files missing from it are skipped, and the rest are exported.'
                  : `This backup is incomplete: ${missing} of its ${plural(backup.fileCount, 'file')} ${missing === 1 ? 'is' : 'are'} missing everywhere and will be skipped.${backup.fileCount - missing === 1 ? ' The other one is exported.' : backup.fileCount - missing > 1 ? ` The other ${backup.fileCount - missing} are exported.` : ' Nothing else is left to export.'}`}
            </span>
          </p>
        )}
        <fieldset className="choice-row" disabled={busy}>
          <legend className="sr-only">Export as</legend>
          {(
            [
              ['folder', 'A folder', 'Plain files you can open or copy anywhere'],
              ['zip', 'A .zip file', 'One file, easy to send or keep']
            ] as const
          ).map(([value, title, note]) => (
            // Drawn like the backup destination choice in Settings; the real radio stays for the keyboard and screen readers.
            <label key={value} className={`choice${format === value ? ' is-on' : ''}`}>
              <input type="radio" className="choice-input" name="export-format" value={value} checked={format === value} onChange={() => setFormat(value)} />
              <span>
                <strong>{title}</strong>
                <small>{note}</small>
              </span>
              <span className="choice-mark" aria-hidden="true" />
            </label>
          ))}
        </fieldset>
        <Field label="Export into" hint="A new folder or file named after the game and the backup’s date is made inside it." error={problem} group>
          <div className="input-row">
            <input type="text" aria-label="Export into" className="mono" value={dest} onChange={(e) => setDest(e.target.value)} placeholder="Choose a folder" spellCheck={false} disabled={busy} />
            <button className="btn" type="button" onClick={browse} disabled={busy}>
              Browse…
            </button>
          </div>
        </Field>
        {busy && <Working label={label} fraction={progress && progress.op === 'export' ? progressFraction(progress) : null} />}
      </div>
    </Modal>
  )
}
