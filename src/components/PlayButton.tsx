import type { Game } from '../types'
import { useGameActions } from './GameActions'
import { Ember, Icon, Menu, Spinner, type MenuItem } from './ui'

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
 * The game page's Play control, first in the action bar. Split when the game has launch profiles:
 * the big part starts the game as set up, the arrow joined to it picks a profile. Without profiles
 * it is the plain Play button. While the game runs it says so, and Stop sits beside it.
 */
export function PlayButton({ game, running, launching, held, session }: Props) {
  const actions = useGameActions()
  const profiles = game.launchProfiles ?? []
  const split = profiles.length > 0 && !running
  const blocked = running || launching || held
  const items: MenuItem[] = [
    { key: '###', label: 'Start with', onSelect: () => undefined },
    { key: 'default', label: 'Default', hint: game.args ? game.args : undefined, onSelect: () => actions.play(game.id) },
    ...profiles.map((p) => ({ key: p.id, label: p.name, hint: p.args || undefined, onSelect: () => actions.play(game.id, p.id) }))
  ]
  const main = (
    <button className={`btn-play${running ? ' is-running' : ''}${split ? ' is-split' : ''}`} onClick={() => actions.play(game.id)} disabled={blocked} title={held && !running ? 'Wait for the backup or restore to finish' : undefined}>
      {running ? <Ember /> : launching ? <Spinner size={16} /> : <Icon name="play" size={22} />}
      {running ? (session && session !== 'just started' ? `Running · ${session}` : 'Running') : launching ? 'Starting…' : 'Play'}
    </button>
  )
  return (
    <div className="play-control">
      {split ? (
        <div className="play-split">
          {main}
          <Menu className="btn-play play-caret" label={<Icon name="chevron" size={18} />} ariaLabel="Choose how to start the game" title="Launch profiles" place="below-start" items={items} disabled={blocked} />
        </div>
      ) : (
        main
      )}
      {running && (
        <button className="btn btn-large" onClick={() => actions.stop(game)}>
          Stop
        </button>
      )}
    </div>
  )
}
