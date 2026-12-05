import { useState, type ReactNode } from 'react'
import { api } from '../api'
import type { AppState, Game, ScanCandidate } from '../types'
import { useGameActions } from './GameActions'
import { Icon, useGuard, withPicker } from './ui'

/**
 * What the last look through the watched folders found: new games to review (the scan checklist, preloaded),
 * and games whose executable is gone (find it, or remove the game). One calm line each; each can be dismissed,
 * and a dismissed finding is not brought up again for the same paths.
 */
export function LibraryFindings({ state, onReview }: { state: AppState; onReview: (folder: string, candidates: ScanCandidate[]) => void }) {
  const check = state.libraryCheck
  const missing = (check?.missing ?? []).map((id) => state.games.find((g) => g.id === id)).filter((g): g is Game => Boolean(g))
  if (!check || (check.newGames.length === 0 && missing.length === 0)) return null
  return (
    <div className="app-notices library-findings">
      {check.newGames.map((n) => (
        <Finding key={n.folder} icon="plus" dismiss={() => api.dismissLibraryFinding('new', n.folder)}>
          <p>
            {n.candidates.length} new {n.candidates.length === 1 ? 'game' : 'games'} in <span className="mono">{n.folder}</span>
          </p>
          <button className="btn btn-small" onClick={() => onReview(n.folder, n.candidates)}>
            Review
          </button>
        </Finding>
      ))}
      {missing.length > 0 && <MissingExes games={missing} />}
    </div>
  )
}

function Finding({ icon, dismiss, children, sub = false }: { icon: 'plus' | 'alert'; dismiss: () => Promise<void>; children: ReactNode; sub?: boolean }) {
  const guard = useGuard()
  return (
    <div className={`notice notice-quiet finding${sub ? ' finding-sub' : ''}`} role="status">
      <Icon name={icon} size={16} />
      <div className="finding-body">{children}</div>
      <button className="icon-btn" aria-label="Dismiss" title="Don't show this again" onClick={() => void guard(dismiss)}>
        <Icon name="x" />
      </button>
    </div>
  )
}

function MissingExes({ games }: { games: Game[] }) {
  const [open, setOpen] = useState(false)
  if (games.length === 1) return <MissingExe game={games[0]!} summary />
  return (
    <>
      <Finding icon="alert" dismiss={async () => void (await Promise.all(games.map((g) => api.dismissLibraryFinding('missing', g.id))))}>
        <p>{games.length} games’ executables are missing</p>
        <button className="btn btn-small" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? 'Hide' : 'Review'}
        </button>
      </Finding>
      {open && games.map((g) => <MissingExe key={g.id} game={g} sub />)}
    </>
  )
}

/** One game whose executable is gone: point Fireplace at where it is now, or take the game out of the library. */
function MissingExe({ game, summary = false, sub = false }: { game: Game; summary?: boolean; sub?: boolean }) {
  const guard = useGuard()
  const actions = useGameActions()
  const find = () =>
    void guard(async () => {
      const exe = await withPicker(() => api.pickExe())
      if (exe) await api.updateGame(game.id, { exePath: exe })
    })
  return (
    <Finding icon="alert" sub={sub} dismiss={() => api.dismissLibraryFinding('missing', game.id)}>
      <p title={game.exePath}>
        {summary ? '1 game’s executable is missing: ' : ''}
        <strong>{game.name}</strong>
      </p>
      <span className="row">
        <button className="btn btn-small" onClick={find}>
          Find it
        </button>
        <button className="btn btn-small btn-quiet" onClick={() => actions.remove(game)}>
          Remove
        </button>
      </span>
    </Finding>
  )
}
