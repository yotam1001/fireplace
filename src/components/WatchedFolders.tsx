import { api } from '../api'
import type { AppState, LibraryCheck } from '../types'
import { Icon, Panel, Spinner, useAction, usePickerOpen, useToast, withPicker } from './ui'

function summary(check: LibraryCheck): string {
  const found = check.newGames.reduce((n, f) => n + f.candidates.length, 0)
  const parts = [found > 0 && `${found} new ${found === 1 ? 'game' : 'games'}`, check.missing.length > 0 && `${check.missing.length} missing ${check.missing.length === 1 ? 'executable' : 'executables'}`].filter(Boolean)
  return parts.length > 0 ? `Found ${parts.join(' and ')}. See the library.` : 'Nothing new, and every game’s executable is where it was.'
}

/** Settings › Library: folders Fireplace looks through at start (and on "Check games now") for games not in the library. */
export function WatchedFolders({ state }: { state: AppState }) {
  const notify = useToast()
  const picking = usePickerOpen()
  const folders = state.settings.watchedFolders ?? []
  const [add, adding] = useAction(async () => {
    const picked = await withPicker(() => api.pickFolder('Choose a folder that holds your games'))
    if (!picked) return
    await api.updateSettings({ watchedFolders: [...folders, picked] })
    await api.checkLibrary()
  })
  const [remove, removing] = useAction((folder: string) => api.updateSettings({ watchedFolders: folders.filter((f) => f !== folder) }))
  const [check, checking] = useAction(async () => notify('info', summary(await api.checkLibrary())))
  const busy = adding || removing || checking || picking || Boolean(state.libraryCheck?.checking)
  return (
    <Panel
      id="set-watch"
      title="Watched folders"
      sub={<p className="muted">Fireplace looks through these when it starts, and when you choose Check games now, for games that are not in your library yet. It also checks that every game’s executable is still there.</p>}
      aside={
        <button className="btn btn-small" onClick={() => void add()} disabled={busy}>
          Add folder
        </button>
      }
    >
      {folders.length === 0 ? (
        <p className="muted">None yet. You can also tick “Watch this folder” when you scan one.</p>
      ) : (
        <ul className="path-list">
          {folders.map((f) => (
            <li key={f}>
              <Icon name="folder" />
              <span className="path mono">{f}</span>
              <button className="icon-btn" onClick={() => void remove(f)} disabled={busy} aria-label={`Stop watching ${f}`} title="Stop watching">
                <Icon name="x" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="row">
        <button className="btn" onClick={() => void check()} disabled={busy}>
          {(checking || state.libraryCheck?.checking) && <Spinner />}
          Check games now
        </button>
      </div>
    </Panel>
  )
}
