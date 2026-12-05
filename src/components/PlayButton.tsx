import type { Game } from '../types'
import { useGameActions } from './GameActions'
import { Ember, Icon, Spinner } from './ui'

interface Props {
  game: Game
  running: boolean
  launching: boolean
  /** A backup or restore holds the game: it cannot be started until that finishes. */
  held: boolean
  /** How long the running game has been going ("12 min"), when it is running. */
  session: string | null
}

/**
 * The game page's Play control, first in the action bar. While the game runs it says so, and
 * Stop sits beside it. Launch profiles (a split button with a profile menu) replace the inside
 * of this component; the action bar only places it.
 */
export function PlayButton({ game, running, launching, held, session }: Props) {
  const actions = useGameActions()
  return (
    <div className="play-control">
      <button className={`btn-play${running ? ' is-running' : ''}`} onClick={() => actions.play(game.id)} disabled={running || launching || held} title={held && !running ? 'Wait for the backup or restore to finish' : undefined}>
        {running ? <Ember /> : launching ? <Spinner size={16} /> : <Icon name="play" size={22} />}
        {running ? (session && session !== 'just started' ? `Running · ${session}` : 'Running') : launching ? 'Starting…' : 'Play'}
      </button>
      {running && (
        <button className="btn btn-large" onClick={() => actions.stop(game)}>
          Stop
        </button>
      )}
    </div>
  )
}
