import { relativeInSentence } from '../format'
import type { AppState, FlushReport, Game } from '../types'

export type SortKey = 'recent' | 'name' | 'playtime' | 'added' | 'achievements'
export type FilterKey = 'all' | 'favorites' | 'unplayed' | 'attention' | 'perfect'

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
  unplayed: 'Not played',
  attention: 'Needs attention',
  perfect: '100%'
}

/**
 * Whether anything about achievements is shown. Turned off in Settings, every trace goes (badges, the
 * 100% filter, the sort, the list column), even though games may still carry what was read before.
 */
export function achievementsOn(state: Pick<AppState, 'settings'>): boolean {
  return state.settings.achievements !== false
}

/** The filter and sort the library applies: with achievements off, a saved 100% filter or Achievements sort falls back to the defaults. */
export function appliedView<V extends { filter: FilterKey; sort: SortKey }>(view: V, on: boolean): V {
  if (on || (view.filter !== 'perfect' && view.sort !== 'achievements')) return view
  return { ...view, filter: view.filter === 'perfect' ? 'all' : view.filter, sort: view.sort === 'achievements' ? 'recent' : view.sort }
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

/**
 * The "Continue" row above the library: what is running, then what was played last. Games never
 * played are left out (the row is for picking up where you left off).
 */
export function continueGames(games: readonly Game[], running: readonly string[], max = 6): Game[] {
  const live = games.filter((g) => running.includes(g.id))
  const rest = sortGames(
    games.filter((g) => g.lastPlayedAt && !running.includes(g.id)),
    'recent'
  )
  return [...live, ...rest].slice(0, max)
}

/**
 * Whether the "Continue" row is shown: whenever there is something to pick up, unless searching or
 * filtering. When the grid is in recently-played order the row leads it (see `gridFollowsContinue`);
 * if every game would fit in the row there is nothing for the grid to follow with, so the row is left out.
 */
export function showContinueRow(view: { filter: FilterKey; sort: SortKey; reverse: boolean; layout: 'grid' | 'list' }, query: string, count: number, total: number): boolean {
  if (count === 0 || query.trim() !== '' || view.filter !== 'all') return false
  return !(gridFollowsContinue(view) && total <= count)
}

/**
 * In the default order (recently played, as a grid) the Continue row is the head of that order, so the
 * grid carries on from where the row ends instead of repeating its games. Other orders, and the list
 * (a sortable table), show every game.
 */
export function gridFollowsContinue(view: { sort: SortKey; reverse: boolean; layout: 'grid' | 'list' }): boolean {
  return view.layout === 'grid' && view.sort === 'recent' && !view.reverse
}

/** The grid's games once the Continue row has shown `continued`. */
export function gamesAfterContinue(shown: readonly Game[], continued: readonly Game[]): Game[] {
  const above = new Set(continued.map((g) => g.id))
  return shown.filter((g) => !above.has(g.id))
}

// Release and packaging noise that a folder or file name brings along. Only what can be told
// apart from a real title: a bracketed tag, a version number, a scene group after a dash.
const TAGS = /\s*[[(][^\])]*(?:repack|fitgirl|dodi|elamigos|gog|steam(?:rip)?|multi\d*|build|update|edition|v\d)[^\])]*[\])]/gi
const VERSION = /\s+(?:v|ver\.?\s?|build\s?)\d+(?:[._]\d+)*[a-z]?\b/gi
const SCENE = /[-.\s](?:CODEX|PLAZA|SKIDROW|RUNE|EMPRESS|TENOKE|DOGE|FLT|RELOADED|HOODLUM|TiNYiSO|DARKSiDERS|GOG|P2P)$/i

/**
 * A game's name for tight places (the sidebar): release tags, version numbers and scene-group
 * suffixes dropped, underscores and dots between words turned into spaces. The full name is
 * still the game's name everywhere else; if cleaning would leave nothing, the name is kept.
 */
export function cleanName(name: string): string {
  let out = name.replace(TAGS, ' ').replace(SCENE, '').replace(VERSION, ' ')
  // "Hollow_Knight" or "Hollow.Knight": separators standing in for spaces, but only when the name has no spaces at all.
  if (!/\s/.test(out.trim()) && /[._]/.test(out)) out = out.replace(/[._]+/g, ' ')
  out = out.replace(/\s{2,}/g, ' ').replace(/[\s\-–:]+$/, '').trim()
  return out || name
}

/** Case-insensitive match on every whitespace-separated term. */
export function matchesQuery(game: Game, query: string): boolean {
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (terms.length === 0) return true
  const name = game.name.toLowerCase()
  return terms.every((t) => name.includes(t))
}

/**
 * The title bar's dropdown: up to `limit` matching games, names that start with the query first,
 * then names with a word that starts with it, then the rest. `games` comes in sorted by name, and
 * each tier keeps that order.
 */
export function searchGames(games: readonly Game[], query: string, limit = 8): Game[] {
  const first = query.trim().toLowerCase().split(/\s+/)[0] ?? ''
  if (!first) return []
  const tier = (g: Game) => {
    const name = g.name.toLowerCase()
    if (name.startsWith(first)) return 0
    return name.split(/[^\p{L}\p{N}]+/u).some((word) => word.startsWith(first)) ? 1 : 2
  }
  return games
    .filter((g) => matchesQuery(g, query))
    .map((g) => ({ g, t: tier(g) }))
    .sort((a, b) => a.t - b.t)
    .slice(0, limit)
    .map(({ g }) => g)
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
      detail: `${drive ? (state.drive.needsReconnect ? 'Google Drive needs to be reconnected' : 'Google Drive is not connected') : 'No backup folder is set'}; backups wait on this PC until then.`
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

/**
 * The one definition of "needs attention", shared by the Saves badge in the sidebar and the
 * library's "Needs attention" filter: a save problem the user can act on, or a game whose saves
 * are not set up yet (nothing of it is backed up). Saves being worked on, empty save folders and
 * healthy backups are not counted.
 */
function needsAttention(kind: SaveHealthKind): boolean {
  return kind === 'none' || kind === 'nodest' || kind === 'never' || kind === 'failed' || kind === 'queued'
}

/** How many games need attention (see `needsAttention`): the number on the Saves badge and the filter. */
export function attentionCount(games: readonly Game[], state: Pick<AppState, 'busy'> & DestState): number {
  return games.filter((g) => needsAttention(saveHealth(g, state).kind)).length
}

/**
 * The dot a game's row in the sidebar carries, if any. Only a real problem with this game's saves:
 * not "not set up" (that is a to-do, not an alarm), and not a cause the whole library shares (no
 * backup destination, Google Drive disconnected), which the sidebar already says once at its foot.
 */
export function rowAlert(health: SaveHealth, destinationReady: boolean): 'warn' | 'error' | null {
  if (health.kind === 'nodest') return null
  if (health.kind === 'queued' && !destinationReady) return null
  if (health.kind === 'failed' || health.kind === 'never' || health.kind === 'queued') return health.tone === 'error' ? 'error' : 'warn'
  return null
}

/**
 * The Saves page's lede. The parts add up to the library, and the two that are not backed up
 * add up to the Saves badge (see `needsAttention`).
 */
export function savesSummary(c: { protected: number; attention: number; unset: number }): string {
  const total = c.protected + c.attention + c.unset
  if (total === 0) return 'Add a game and its saves can be backed up from here.'
  if (c.unset === total) return 'No game has a save folder yet. Pick one for each game below to start backing it up.'
  const parts = [
    [c.protected, 'is backed up', 'are backed up'],
    [c.attention, 'needs attention', 'need attention'],
    [c.unset, 'isn’t set up yet', 'aren’t set up yet']
  ] as const
  const shown = parts.filter(([n]) => n > 0)
  const only = shown.length === 1 ? shown[0] : undefined
  if (only) return total === 1 ? `The game ${only[1]}.` : `All ${total} games ${only[2]}.`
  const said = shown.map(([n, one, many]) => `${n} ${n === 1 ? one : many}`)
  return `Of ${total} games, ${said.slice(0, -1).join(', ')} and ${said[said.length - 1]}.`
}

export function filterGames(games: readonly Game[], filter: FilterKey, state: AppState): Game[] {
  switch (filter) {
    case 'all':
      return [...games]
    case 'favorites':
      return games.filter((g) => g.favorite)
    case 'unplayed':
      return games.filter((g) => !g.lastPlayedAt && g.playtimeSeconds === 0)
    case 'attention':
      return games.filter((g) => needsAttention(saveHealth(g, state).kind))
    case 'perfect':
      return games.filter((g) => Boolean(g.achievements?.completedAt))
  }
}

/** The games the library shows, in the order it shows them. Search uses this to pick its first result. */
export function visibleGames(games: readonly Game[], state: AppState, view: { filter: FilterKey; sort: SortKey; reverse: boolean }, query: string): Game[] {
  const { filter, sort, reverse } = appliedView(view, achievementsOn(state))
  return sortGames(filterGames(games, filter, state), sort, reverse).filter((g) => matchesQuery(g, query))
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

/** What a "Retry" of the upload queue did, in one toast. Shared by Settings and the title bar's activity popover. */
export function describeFlush(report: FlushReport, destinationReady: boolean, gameName: (key: string) => string = (k) => k): { kind: 'ok' | 'error' | 'info'; text: string } {
  const failed = report.failures?.length ?? 0
  if (failed > 0) {
    const what = report.failures.map((f) => `${gameName(f.gameKey)}: ${f.message}`).join(' ')
    return { kind: 'error', text: `${failed} ${failed === 1 ? 'game' : 'games'} could not be uploaded. ${what}` }
  }
  if (report.error && report.uploaded === 0) return { kind: destinationReady ? 'error' : 'info', text: report.error }
  if (report.uploaded > 0) return { kind: 'ok', text: `Uploaded ${report.uploaded} waiting backup${report.uploaded === 1 ? '' : 's'}.${report.remaining > 0 ? ` ${report.remaining} still waiting.` : ''}` }
  if (report.skippedBusy > 0) return { kind: 'info', text: 'A backup or restore is running; the waiting backups go up when it finishes.' }
  return { kind: 'info', text: report.remaining > 0 ? `${report.remaining} still waiting to upload.` : 'Nothing was waiting to upload.' }
}

interface ActivitySummary {
  /** Games being backed up, restored or uploaded right now. */
  active: Game[]
  /** Games with backups waiting on this PC (not being uploaded this moment). */
  waiting: Game[]
  /** Games whose last backup failed. */
  failed: Game[]
  /** Backups waiting on this PC, in all. */
  pending: number
}

/** Everything the title bar's activity indicator shows, from state the app already has. */
export function activitySummary(state: Pick<AppState, 'games' | 'busy' | 'uploading' | 'pendingUploads'>): ActivitySummary {
  const working = new Set([...state.busy, ...(state.uploading ?? [])])
  const active = state.games.filter((g) => working.has(g.id))
  const waiting = state.games.filter((g) => !working.has(g.id) && ((g.pendingUploads ?? 0) > 0 || g.lastBackup?.state === 'queued'))
  // A game without save folders is "not set up", whatever its last attempt said (as in saveHealth).
  const failed = state.games.filter((g) => !working.has(g.id) && g.saveFolders.length > 0 && g.lastBackup?.state === 'error')
  return { active, waiting, failed, pending: state.pendingUploads }
}

/**
 * Roving focus for a windowed list: which item holds the list's one Tab stop. The last item that
 * had focus, if it is rendered; otherwise the first rendered one, so Tab never skips the list.
 */
export function tabStop(last: number, start: number, end: number): number {
  return last >= start && last < end ? last : start
}
