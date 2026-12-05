import type { Game } from '../types'
import { useGameActions } from './GameActions'
import { Ember, Icon, Menu, Spinner, type MenuItem } from './ui'

/**
 * Play, split when the game has launch profiles: the big part starts the game as set up, the arrow beside it
 * picks a profile. Without profiles it is the plain Play button.
 */
export function PlayButton(props: { game: Game; running: boolean; launching: boolean; working: boolean; session: string | null }) {
  const { game, running, launching, working, session } = props
  const actions = useGameActions()
  const profiles = game.launchProfiles ?? []
  const split = profiles.length > 0 && !running
  const blocked = running || launching || working
  const items: MenuItem[] = [
    { key: '###', label: 'Start with', onSelect: () => undefined },
    { key: 'default', label: 'Default', hint: game.args ? game.args : undefined, onSelect: () => actions.play(game.id) },
    ...profiles.map((p) => ({ key: p.id, label: p.name, hint: p.args || undefined, onSelect: () => actions.play(game.id, p.id) }))
  ]
  const main = (
    <button className={`btn-play${running ? ' is-running' : ''}${split ? ' is-split' : ''}`} onClick={() => actions.play(game.id)} disabled={blocked} title={working && !running ? 'Wait for the backup or restore to finish' : undefined}>
      {running ? <Ember /> : launching ? <Spinner size={16} /> : <Icon name="play" size={22} />}
      {running ? (session ? `Running · ${session}` : 'Running') : launching ? 'Starting…' : 'Play'}
    </button>
  )
  if (!split) return main
  return (
    <div className="play-split">
      {main}
      <Menu className="btn-play play-caret" label={<Icon name="chevron" size={18} />} ariaLabel="Choose how to start the game" title="Launch profiles" place="below-start" items={items} disabled={blocked} />
    </div>
  )
}
