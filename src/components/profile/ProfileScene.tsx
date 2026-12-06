import { memo } from 'react'
import { artFor, rgbTriplet } from '../../lib/art'
import { sceneGames, type Profile } from '../../lib/profile'
import type { Game } from '../../types'
import { Backdrop, Cover } from '../Cover'

// What stands behind the profile's header. By default it is made from the games played most: with
// three or more that have art, a tilted wall of their covers, the most played ones repeated most;
// with one or two, the top game's banner; with none, the theme's wash. The player may instead pick
// one game's banner, or the plain wash. Everything here is still: graded once, never animated.

export type Scene = { mode: 'wall'; games: Game[]; lead: Game } | { mode: 'single'; lead: Game } | { mode: 'wash'; lead: null }

const WALL_MAX = 8

export function sceneOf(profile: Profile, games: readonly Game[]): Scene {
  if (profile.background.kind === 'game') {
    const id = profile.background.gameId
    const game = games.find((g) => g.id === id)
    if (game) return { mode: 'single', lead: game }
  }
  if (profile.background.kind === 'wash') return { mode: 'wash', lead: null }
  const art = sceneGames(games, WALL_MAX)
  if (art.length >= 3) return { mode: 'wall', games: art, lead: art[0] as Game }
  if (art.length > 0) return { mode: 'single', lead: art[0] as Game }
  return { mode: 'wash', lead: null }
}

/** The colour a game's art lends, as "r g b" (as the game page works it out). */
export function tintOf(game: Game | null): string | null {
  if (!game) return null
  const art = game.artwork
  const hex = (art?.hero ? art.tint : undefined) ?? (game.coverFile ? game.coverTint : art?.cover ? art.tint : undefined)
  return rgbTriplet(hex ?? artFor(game.name).palette.hot)
}

const ROWS = 3
const PER_ROW = 9

/**
 * The wall's tiles, row by row: the order weights the most played (they come round most often),
 * and each row starts further along so no cover sits right under itself.
 */
function wallTiles(games: readonly Game[]): Game[][] {
  // Most played twice in the cycle, the rest once: a gentle emphasis, not a repeat of one picture.
  const cycle = games.length >= 5 ? [games[0], games[1], games[0], ...games.slice(2)] : [...games]
  return Array.from({ length: ROWS }, (_, r) => Array.from({ length: PER_ROW }, (_, i) => cycle[(i + r * 3) % cycle.length] as Game))
}

export const ProfileScene = memo(function ProfileScene({ scene }: { scene: Scene }) {
  if (scene.mode === 'wash') return <div className="pf-scene pf-scene-wash" aria-hidden="true" />
  if (scene.mode === 'single')
    return (
      <div className="pf-scene pf-scene-single" aria-hidden="true">
        <Backdrop game={scene.lead} />
        <span className="pf-scene-grade" />
      </div>
    )
  return (
    <div className="pf-scene pf-scene-wall" aria-hidden="true">
      <div className="pf-wall">
        {wallTiles(scene.games).map((row, r) => (
          <div className="pf-wall-row" key={r}>
            {row.map((g, i) => (
              <Cover key={`${g.id}-${i}`} game={g} plain />
            ))}
          </div>
        ))}
      </div>
      <span className="pf-scene-grade" />
    </div>
  )
})
