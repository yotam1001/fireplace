import { relativeInSentence } from '../format'
import type { AppState, Game } from '../types'

export type SortKey = 'recent' | 'name' | 'playtime' | 'added' | 'achievements'
export type FilterKey = 'all' | 'favorites' | 'running' | 'unplayed' | 'attention'

export const SORT_LABEL: Record<SortKey, string> = {
  recent: 'Recently played',
  name: 'Name',
  playtime: 'Most played',
  added: 'Recently added',
  achievements: 'Achievements'
}

export const FILTER_LABEL: Record<FilterKey, string> = {
  all: 'All',
  favorites: 'Favourites',
  running: 'Running',
  unplayed: 'Not played',
  attention: 'Needs backup'
}

const byName = (a: Game, b: Game) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true })

export function sortGames(games: readonly Game[], key: SortKey, reverse = false): Game[] {
  const out = [...games]
  switch (key) {
    case 'name':
      out.sort(byName)
      break
    case 'playtime':
      out.sort((a, b) => b.playtimeSeconds - a.playtimeSeconds || byName(a, b))
      break
    case 'added':
      out.sort((a, b) => b.addedAt.localeCompare(a.addedAt) || byName(a, b))
      break
    case 'achievements': {
      // Most complete first; games with no achievement data go last.
      const share = (g: Game) => (g.achievements && g.achievements.total > 0 ? g.achievements.unlocked / g.achievements.total : -1)
      out.sort((a, b) => share(b) - share(a) || (b.achievements?.unlocked ?? 0) - (a.achievements?.unlocked ?? 0) || byName(a, b))
      break
    }
    case 'recent':
      // Never-played games go last, newest additions first among them.
      out.sort((a, b) => {
        if (a.lastPlayedAt && b.lastPlayedAt) return b.lastPlayedAt.localeCompare(a.lastPlayedAt)
        if (a.lastPlayedAt) return -1
        if (b.lastPlayedAt) return 1
        return b.addedAt.localeCompare(a.addedAt) || byName(a, b)
      })
      break
  }
  return reverse ? out.reverse() : out
}

/** Case-insensitive match on every whitespace-separated term. */
export function matchesQuery(game: Game, query: string): boolean {
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (terms.length === 0) return true
  const name = game.name.toLowerCase()
  return terms.every((t) => name.includes(t))
}

type DestState = Pick<AppState, 'destinationReady' | 'settings' | 'drive'>

/**
 * Whether a backup taken now would reach the destination. A Google Drive sign-in that has
 * expired counts as not ready, whatever the backend's flag says.
 */
export function destinationUsable(state: DestState): boolean {
  if (state.settings.destination === 'gdrive' && state.drive.needsReconnect) return false
  return state.destinationReady
}

export type SaveHealthKind = 'none' | 'working' | 'nodest' | 'never' | 'failed' | 'queued' | 'nosaves' | 'ok'
export type Tone = 'quiet' | 'ok' | 'warn' | 'error' | 'info'

export interface SaveHealth {
  kind: SaveHealthKind
  tone: Tone
  /** Two or three words for a chip. */
  label: string
  /** One sentence for a row or a tooltip. */
  detail: string
}

/** The one place that decides how a game's save protection is described. */
export function saveHealth(game: Game, state: Pick<AppState, 'busy'> & DestState): SaveHealth {
  const drive = state.settings.destination === 'gdrive'
  const where = drive ? 'Google Drive' : 'the backup folder'
  if (game.saveFolders.length === 0) {
    return { kind: 'none', tone: 'quiet', label: 'Not set up', detail: 'No save folder chosen yet, so nothing is backed up.' }
  }
  if (state.busy.includes(game.id)) {
    return { kind: 'working', tone: 'info', label: 'Backing up', detail: 'A backup or restore is running.' }
  }
  const s = game.lastBackup
  const ready = destinationUsable(state)
  const waiting = s?.state === 'queued' || (game.pendingUploads ?? 0) > 0
  if (waiting) {
    const when = s ? relativeInSentence(s.at) : ''
    const reason = s?.queueReason
    const why =
      reason === 'storageFull'
        ? `${where} is full.`
        : reason === 'signInExpired' || (drive && state.drive.needsReconnect)
          ? 'Google Drive needs to be reconnected.'
          : reason === 'notSetUp' || !state.destinationReady
            ? `It uploads once ${drive ? 'Google Drive is connected' : 'a backup folder is chosen'}.`
            : `${where} could not be reached; Fireplace keeps trying.`
    return {
      kind: 'queued',
      tone: reason === 'storageFull' ? 'error' : 'warn',
      label: ready ? 'Waiting to upload' : 'Saved on this PC',
      detail: `Backed up on this PC${when ? ` ${when}` : ''}. ${why}`
    }
  }
  if (!ready) {
    return {
      kind: 'nodest',
      tone: 'warn',
      label: 'Not backed up',
      detail: drive ? (state.drive.needsReconnect ? 'Google Drive needs to be reconnected.' : 'Google Drive is not connected.') : 'No backup folder is set.'
    }
  }
  if (!s) return { kind: 'never', tone: 'warn', label: 'No backup yet', detail: 'Save folders are set, but no backup has been taken.' }
  const when = relativeInSentence(s.at)
  if (s.state === 'error') return { kind: 'failed', tone: 'error', label: 'Backup failed', detail: s.message || `The last backup failed ${when}.` }
  if (s.state === 'skipped' && s.message.startsWith('No save files')) {
    return { kind: 'nosaves', tone: 'quiet', label: 'No saves found yet', detail: 'The save folders are empty. Play first, then back up.' }
  }
  return { kind: 'ok', tone: 'ok', label: `Backed up ${when}`, detail: s.message || `Last checked ${when}.` }
}

export function needsAttention(kind: SaveHealthKind): boolean {
  return kind === 'none' || kind === 'nodest' || kind === 'never' || kind === 'failed' || kind === 'queued'
}

export function filterGames(games: readonly Game[], filter: FilterKey, state: AppState): Game[] {
  switch (filter) {
    case 'all':
      return [...games]
    case 'favorites':
      return games.filter((g) => g.favorite)
    case 'running':
      return games.filter((g) => state.running.includes(g.id))
    case 'unplayed':
      return games.filter((g) => !g.lastPlayedAt && g.playtimeSeconds === 0)
    case 'attention':
      return games.filter((g) => needsAttention(saveHealth(g, state).kind))
  }
}

/** The games the library shows, in the order it shows them. Search uses this to pick its first result. */
export function visibleGames(games: readonly Game[], state: AppState, view: { filter: FilterKey; sort: SortKey; reverse: boolean }, query: string): Game[] {
  return sortGames(filterGames(games, view.filter, state), view.sort, view.reverse).filter((g) => matchesQuery(g, query))
}

/**
 * Games with a queued backup being uploaded right now. Uploading does not hold the game (it can
 * still be played), but its backups should not be restored or deleted until it is done.
 */
export function uploadingIds(state: AppState): readonly string[] {
  return state.uploading ?? []
}

/** A scan row's executable shown relative to its game folder, whatever slash the folder ends with. */
export function relativeExe(exePath: string, folder: string): string {
  const base = folder.replace(/[\\/]+$/, '')
  if (base && exePath.toLowerCase().startsWith(base.toLowerCase())) {
    const rest = exePath.slice(base.length).replace(/^[\\/]+/, '')
    if (rest) return rest
  }
  const parts = exePath.split(/[\\/]/)
  return parts[parts.length - 1] || exePath
}

/**
 * Keeps the previous object for every game that did not change, so a state event about one game
 * does not make every cover in the library re-render.
 */
export function shareUnchanged(previous: AppState | null, next: AppState): AppState {
  if (!previous) return next
  const before = new Map(previous.games.map((g) => [g.id, g]))
  let same = previous.games.length === next.games.length
  const games = next.games.map((g, i) => {
    const old = before.get(g.id)
    if (old && JSON.stringify(old) === JSON.stringify(g)) {
      if (previous.games[i] !== old) same = false
      return old
    }
    same = false
    return g
  })
  return { ...next, games: same ? previous.games : games }
}
