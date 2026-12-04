import { api } from '../api'
import type { Game, Settings } from '../types'

// One place for the Steam artwork calls, so the components read the same way whether they are
// asking about a game's own cover or its matched artwork.

export type { ArtKind, Artwork, ArtworkMatch } from '../types'

export const artworkApi = {
  searchArtwork: api.searchArtwork,
  applyArtwork: api.applyArtwork,
  clearArtwork: api.clearArtwork,
  getArt: api.getArt,
  matchAll: api.matchAllArtwork
}

export function artworkOf(game: Game) {
  return game.artwork ?? null
}

export function autoArtworkOf(settings: Settings): boolean | undefined {
  return settings.autoArtwork
}

export function setAutoArtwork(on: boolean): Promise<Settings> {
  return api.updateSettings({ autoArtwork: on })
}
