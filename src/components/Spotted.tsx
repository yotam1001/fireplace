import { useState } from 'react'
import { api } from '../api'
import type { AppState, Game, SaveSuggestion } from '../types'
import { confidenceLabel } from '../lib/suggestions'
import { PathText } from './SuggestionBits'
import { Panel, Spinner, useAction, useToast } from './ui'

/**
 * Saves spotted after play: folders a game with no save folder created or wrote to while it ran. They are only
 * offered; "Use and back up now" sets the folder (checked like any folder the user picks) and takes the first backup.
 */
function useSpotted(game: Game) {
  const notify = useToast()
  const [picked, setPicked] = useState<string | null>(null)
  const [use, using] = useAction(async (s: SaveSuggestion) => {
    setPicked(s.path)
    const out = await api.useSpottedSave(game.id, s.path)
    notify(out.state === 'ok' ? 'ok' : 'info', `${game.name}: saves in ${s.displayPath} are backed up from now on. ${out.message}`)
  })
  const [dismiss, dismissing] = useAction(() => api.dismissSpotted(game.id))
  return { use, dismiss, busy: using || dismissing, working: using ? picked : null }
}

export function spottedFor(game: Game, state: AppState): SaveSuggestion[] {
  return game.saveFolders.length > 0 ? [] : (state.spottedSaves?.[game.id] ?? [])
}

/** The game page's offer, on the Overview (`card`) or in the Saves tab's folder panel. */
export function SpottedSaves({ game, state, card = false }: { game: Game; state: AppState; card?: boolean }) {
  const offered = spottedFor(game, state)
  const { use, dismiss, busy, working } = useSpotted(game)
  if (offered.length === 0) return null
  const list = (
    <>
      <ul className="path-list">
        {offered.map((s, i) => (
          <li key={s.path} className="suggest">
            <span className="suggest-top">
              <span className="sugg-source">
                <span className={`sugg-confidence is-${s.confidence}`}>{confidenceLabel(s.confidence)}</span>
                <span className="sugg-origin">Written while it ran · {s.origin}</span>
              </span>
              <button className={`btn btn-small${i === 0 ? ' btn-primary' : ''}`} onClick={() => void use(s)} disabled={busy} aria-label={`Use ${s.path} and back it up now`}>
                {working === s.path && <Spinner />}
                {working === s.path ? 'Backing up…' : 'Use and back up now'}
              </button>
            </span>
            <PathText path={s.displayPath} full={s.path} />
          </li>
        ))}
      </ul>
      <div className="row">
        <button className="btn btn-quiet btn-small" onClick={() => void dismiss()} disabled={busy}>
          Not these
        </button>
      </div>
    </>
  )
  if (!card) {
    return (
      <div className="suggestions">
        <h3>Spotted during your last session</h3>
        <p className="muted small">Created or changed while {game.name} ran.</p>
        {list}
      </div>
    )
  }
  return (
    <Panel id={`spotted-${game.id}`} title="Saves spotted from your last session" sub={<p className="muted">These folders were created or changed while {game.name} ran. Nothing is set up until you choose one.</p>}>
      {list}
    </Panel>
  )
}

/** The buttons on the "Spotted saves" notice: use the best folder, or turn them all down. */
export function SpottedNoticeActions({ game, state }: { game: Game; state: AppState }) {
  const best = spottedFor(game, state)[0]
  const { use, dismiss, busy } = useSpotted(game)
  if (!best) return null
  return (
    <>
      <button className="btn btn-small btn-primary" onClick={() => void use(best)} disabled={busy}>
        Use and back up now
      </button>
      <button className="btn btn-small" onClick={() => void dismiss()} disabled={busy}>
        Not these
      </button>
    </>
  )
}
