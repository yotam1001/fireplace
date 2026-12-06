// Development only: a stand-in for the Rust backend so the interface runs in a plain browser
// (`npm run dev:web`). main.tsx imports this file only when `import.meta.env.DEV` is true and Tauri
// is absent, so it never reaches a production bundle.
//
// Query parameters:
//   drive=connected | off | reconnect | nosecret   Google Drive state (default: connected)
//   dest=local                                      back up to a folder instead of Drive
//   games=0                                         start with an empty library (first run)
//   games=600                                       a generated library of that many games (performance work)
//   achievements=off                                start with achievements turned off in Settings
//   badge=gone                                      games with every achievement keep the 100% badge, but their unlock files are gone
//   notice=1                                        start with a one-time notice showing
//   spotted=1                                       a game with no save folder whose saves were spotted after play
//   watch=1                                         a watched folder with new games, and a game whose .exe is gone
//   pending=<n>                                     backups waiting to upload (default: 2)
//   chrome=native                                   pretend Windows still draws its own title bar
//   running=none                                    start with no game running
//   update=available | ready | downloading | error | none   (available: found, waiting for the player to download)
//        an update downloaded and ready (shows the notice), one being
//                                                   downloaded, a failed check, or up to date (default)
//   version=<x.y.z>                                 the version the mock reports as running (default 0.1.1)
//   view=game:<part of name> | saves | settings | welcome,  modal=add|scan|edit|remove|cover|restore,
//   q=<search>, scroll=<element id>                 (read by App.tsx) open the app in a given place

import { emit } from '@tauri-apps/api/event'
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { hashName, seededRandom } from '../lib/art'
import { setMediaResolver } from '../lib/media'
import type { AchievementList, AppState, Artwork, ArtworkMatch, BackupOutcome, LibraryCheck, Notice, Progress, QueueReason, BackupSummary, DriveStatus, FlushReport, Game, GameInput, GamePatch, LaunchCommand, LaunchProfileInput, RestoreOutcome, SaveSuggestion, ScanCandidate, Settings, UpdateStatus } from '../types'
import { mockAchievements, mockSessions } from './mockExtras'
import { standInAchievementIcon, standInCover, standInGameIcon, standInHero, standInIcon, standInLogo, standInThumb } from './standins'

type MockGame = Game
type MockSettings = Settings

const params = new URLSearchParams(window.location.search)
const wait = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms))
const ago = (hours: number) => new Date(Date.now() - hours * 3_600_000).toISOString()
const slug = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 60)

const artworkFor = (name: string, logo = true): Artwork => ({ source: 'steam', appId: 100000 + (hashName(name) % 899999), name, cover: true, hero: true, logo, icon: true, rev: '1' })

interface Seed {
  name: string
  hours: number
  played: number | null
  added: number
  folders?: number
  backup?: ['ok' | 'error' | 'queued' | 'skipped', number, string]
  art?: boolean | 'nologo'
  icon?: boolean
  own?: boolean
  args?: string
  fav?: boolean
}

const SEEDS: Seed[] = [
  { name: 'Lanternwake', hours: 41.3, played: 0.1, added: 900, folders: 1, backup: ['ok', 26, 'Backed up 14 files.'], art: true },
  { name: 'Saltmarsh Cartographer', fav: true, hours: 212, played: 22, added: 2400, folders: 2, backup: ['ok', 22, 'Backed up 61 files.'], art: true },
  { name: 'The Long Quiet Road', hours: 9.5, played: 70, added: 300, folders: 1, backup: ['error', 70, 'Google Drive refused the upload: the storage quota for this account is full.'], art: true },
  { name: 'Vesper Circuit', hours: 640, played: 118, added: 9000, folders: 1, backup: ['queued', 118, 'Google Drive could not be reached.'], art: true, args: '-novid -windowed' },
  { name: 'Thornwood Almanac', hours: 0, played: null, added: 30, art: true },
  { name: 'Kiln & Compass', fav: true, hours: 3.2, played: 200, added: 700, folders: 1, backup: ['ok', 200, 'Backed up 3 files.'], icon: true },
  { name: 'Starless Harbor: Tidewatch', hours: 88, played: 340, added: 4000, folders: 1, backup: ['ok', 340, 'Backed up 22 files.'], art: true },
  { name: 'Understory', hours: 0.44, played: 500, added: 520, folders: 1 },
  { name: 'Ninefold Gate', fav: true, hours: 1204, played: 760, added: 20000, folders: 3, backup: ['ok', 760, 'Backed up 208 files.'], art: 'nologo' },
  { name: 'Paper Moons Over Calder Station: The Complete Anthology Edition', hours: 17, played: 900, added: 1500, folders: 1, backup: ['ok', 900, 'Backed up 9 files.'], icon: true },
  { name: 'Brinehollow', hours: 15, played: 1300, added: 2000, folders: 1, backup: ['skipped', 1300, 'No save files found in the save folders yet.'], art: true },
  { name: 'Glasswright', hours: 6, played: 1600, added: 1700, folders: 1, backup: ['ok', 1600, 'Backed up 5 files.'], own: true },
  { name: 'Antikytheria_Supercalifragilistic_DirectorsCut_Remastered_v2.1.4-final', hours: 0, played: null, added: 60, icon: true },
  { name: 'Cinder Rally ’87', hours: 54, played: 2100, added: 5000, folders: 1, backup: ['ok', 2100, 'Backed up 31 files.'], art: true },
  { name: 'Mossgate', hours: 0, played: null, added: 3 },
  { name: 'Owl Hours', hours: 2.1, played: 46, added: 100, folders: 1, backup: ['ok', 46, 'Backed up 2 files.'], art: true }
]

/** A large invented library, for checking that long lists stay smooth. */
function manySeeds(count: number): Seed[] {
  const first = ['Amber', 'Hollow', 'Quiet', 'Iron', 'Salt', 'Glass', 'Ember', 'Winter', 'Paper', 'Copper', 'Velvet', 'Thorn', 'Cinder', 'Marrow', 'Lantern', 'Static', 'Pale', 'Sunken', 'Rust', 'Indigo', 'Brass', 'Ashen', 'Feral', 'Gilded', 'Low']
  const second = ['Harbor', 'Circuit', 'Almanac', 'Orchard', 'Signal', 'Verge', 'Foundry', 'Tide', 'Archive', 'Hollow', 'Crown', 'Garden', 'Engine', 'Atlas', 'Reach', 'Vigil', 'Meridian', 'Parade', 'Courier', 'Monarch', 'Lattice', 'Passage', 'Kiln', 'Ledger']
  const tail = ['', '', '', ' II', ' Tactics', ': Afterlight', ' Online', ' Remastered', ': The Long Way Down', ' 3', ' Zero', ' Chronicles']
  const r = seededRandom(20261204)
  const seen = new Set(SEEDS.map((s) => s.name))
  const out: Seed[] = [...SEEDS]
  while (out.length < count) {
    const name = `${first[Math.floor(r() * first.length)]} ${second[Math.floor(r() * second.length)]}${tail[Math.floor(r() * tail.length)]}`
    if (seen.has(name)) continue
    seen.add(name)
    const played = r() > 0.25
    const kind = r()
    const days = Math.floor(r() * 700) + 1
    out.push({
      name,
      hours: played ? Math.round(r() * r() * 400 * 10) / 10 : 0,
      played: played ? days * 24 : null,
      added: (days + Math.floor(r() * 300)) * 24,
      folders: r() > 0.3 ? 1 : 0,
      backup: played && r() > 0.3 ? ['ok', days * 24, 'Backed up.'] : undefined,
      art: kind < 0.66,
      icon: kind >= 0.66 && kind < 0.85,
      fav: r() > 0.96
    })
  }
  return out.map((s) => (s.folders ? s : { ...s, backup: undefined }))
}

const icons = new Set<string>()
const ownImages = new Set<string>()

function seedGame(s: Seed, i: number): MockGame {
  const id = `g${i + 1}`
  const key = slug(s.name)
  const folder = s.name.replace(/[^A-Za-z0-9 ]/g, '').trim()
  if (s.icon) icons.add(id)
  if (s.own) ownImages.add(id)
  const saveFolders = Array.from({ length: s.folders ?? 0 }, (_, n) =>
    n === 0 ? `C:\\Users\\sam\\AppData\\LocalLow\\${folder.split(' ')[0]} Works\\${folder}\\Saves` : n === 1 ? `C:\\Users\\sam\\Documents\\My Games\\${folder}\\Profiles` : `D:\\Games\\${folder}\\userdata\\slot-data`
  )
  return {
    id,
    name: s.name,
    exePath: `D:\\Games\\${folder}\\${folder.replace(/ /g, '')}.exe`,
    args: s.args ?? '',
    cwd: '',
    coverFile: s.own ? `${id}.png` : '',
    saveFolders,
    backupKey: key,
    addedAt: ago(s.added),
    lastPlayedAt: s.played === null ? null : ago(s.played),
    playtimeSeconds: Math.round(s.hours * 3600),
    lastBackup: s.backup ? { state: s.backup[0], at: ago(s.backup[1]), message: s.backup[2], queueReason: s.backup[0] === 'queued' ? 'unreachable' : null } : null,
    artwork: s.art ? artworkFor(s.name, s.art !== 'nologo') : null,
    favorite: Boolean(s.fav),
    pendingUploads: s.backup?.[0] === 'queued' ? 1 : 0,
    artworkChecked: true,
    achievements: null,
    steamApp: i % 3 === 0 ? { appId: 1000 + i, source: 'steam_appid.txt' } : null,
    launchProfiles: i === 0 ? [{ id: 'p1', name: 'DirectX 11', exePath: `D:\\Games\\${folder}\\${folder.replace(/ /g, '')}.exe`, args: '-dx11', cwd: '' }] : [],
    preLaunch: null
  }
}

/** Save-folder suggestions shaped like the real ones: an emulator folder first when the game has an app id. */
function mockSuggestions(folder: string, appId: number | null): SaveSuggestion[] {
  const out: SaveSuggestion[] = []
  if (appId) {
    out.push({ path: `C:\\Users\\sam\\AppData\\Roaming\\GSE Saves\\${appId}`, displayPath: `%APPDATA%\\GSE Saves\\${appId}`, origin: 'GSE Saves', score: 150, kind: 'emulator', confidence: 'high' })
  }
  out.push(
    { path: `C:\\Users\\sam\\AppData\\LocalLow\\${folder}`, displayPath: `%LOCALLOW%\\${folder}`, origin: 'AppData\\LocalLow', score: 100, kind: 'name', confidence: 'medium' },
    { path: `C:\\Users\\sam\\Documents\\My Games\\${folder} Configs`, displayPath: `%DOCUMENTS%\\My Games\\${folder} Configs`, origin: 'Documents\\My Games', score: 55, kind: 'name', confidence: 'low' }
  )
  return out
}

function initialDrive(): DriveStatus {
  const mode = params.get('drive') ?? 'connected'
  const base: DriveStatus = { hasClientId: true, hasClientSecret: true, connected: true, needsReconnect: false, problem: null, accountEmail: 'sam.okafor@example.com', connecting: false }
  if (mode === 'off') return { ...base, hasClientId: false, hasClientSecret: false, connected: false, accountEmail: '' }
  if (mode === 'nosecret') return { ...base, hasClientSecret: false, connected: false, accountEmail: '' }
  if (mode === 'reconnect') return { ...base, needsReconnect: true, problem: 'Google ended the sign-in (testing-mode sign-ins expire after 7 days).' }
  return base
}

export function installMockBackend(): void {
  const wanted = Number(params.get('games') ?? NaN)
  const empty = wanted === 0
  const local = params.get('dest') === 'local'
  const drive = initialDrive()
  const games: MockGame[] = empty ? [] : (wanted > SEEDS.length ? manySeeds(wanted) : SEEDS).map(seedGame)
  const settings: MockSettings = {
    destination: local ? 'local' : 'gdrive',
    localFolder: local ? 'E:\\Backups\\Game saves' : '',
    retention: 10,
    autoBackupOnExit: true,
    gdriveClientId: drive.hasClientId ? '482913057716-k3v9s0q2m7.apps.googleusercontent.com' : '',
    gdriveRootFolder: 'GameSaves',
    gdriveAccountEmail: drive.accountEmail,
    autoArtwork: true,
    achievements: params.get('achievements') !== 'off',
    autoUpdateCheck: params.get('updates') !== 'off',
    sessionBackups: false,
    sessionBackupMinutes: 30,
    ...(params.get('watch') ? { watchedFolders: ['D:\\Games', 'E:\\More games'] } : {})
  }
  // running=none: start with no game running (so "Restart to update" can go ahead at once).
  const idle = empty || params.get('running') === 'none'
  let running: string[] = idle ? [] : ['g1']
  const runningSince: Record<string, string> = idle ? {} : { g1: ago(0.31) }
  let notices: Notice[] = params.get('notice') ? [{ id: 'n1', kind: 'sessionRecovered', gameId: 'g2', message: 'Fireplace closed while this game was running. The session was recorded as 1 h 12 min and its saves were backed up.' }] : []
  // Saves spotted after play, and what the last look through the watched folders found.
  const spottedSaves: Record<string, SaveSuggestion[]> = {}
  const spotFor = (g: MockGame): SaveSuggestion[] => {
    const studio = g.name.split(' ')[0] ?? 'Studio'
    return [
      { path: `C:\\Users\\sam\\AppData\\LocalLow\\${studio} Works\\${g.name}`, origin: 'AppData\\LocalLow', score: 90, kind: 'name', confidence: 'high', displayPath: `%LOCALLOW%\\${studio} Works\\${g.name}` },
      { path: `C:\\Users\\sam\\Documents\\My Games\\${g.name}\\Config`, origin: 'Documents\\My Games', score: 45, kind: 'name', confidence: 'low', displayPath: `%DOCUMENTS%\\My Games\\${g.name}\\Config` }
    ]
  }
  const spot = (g: MockGame) => {
    spottedSaves[g.id] = spotFor(g)
    notices = [...notices.filter((n) => !(n.kind === 'savesSpotted' && n.gameId === g.id)), { id: `spot-${g.id}`, kind: 'savesSpotted', gameId: g.id, message: `Spotted saves from your session of ${g.name}: ${spottedSaves[g.id]![0]!.displayPath}` }]
  }
  const forgetSpot = (id: string) => {
    delete spottedSaves[id]
    notices = notices.filter((n) => !(n.kind === 'savesSpotted' && n.gameId === id))
  }
  const watchCandidate = (folder: string, name: string, exe: string, appId?: number): ScanCandidate => ({
    name,
    folderName: name,
    folder: `${folder}\\${name}`,
    exePath: `${folder}\\${name}\\${exe}`,
    alternatives: [],
    alreadyInLibrary: false,
    steamApp: appId ? { appId, source: 'steam_appid.txt' } : null
  })
  let libraryCheck: LibraryCheck = { newGames: [], missing: [], checking: false }
  const lookThroughWatched = () => {
    const missing = games.filter((g) => g.name === 'Understory' || (params.get('watch') === '2' && g.name === 'Kiln & Compass')).map((g) => g.id)
    const newGames = (settings.watchedFolders ?? []).includes('D:\\Games')
      ? [{ folder: 'D:\\Games', candidates: [watchCandidate('D:\\Games', 'Hollow Lantern', 'HollowLantern.exe', 367520), watchCandidate('D:\\Games', 'Tinderbox Tactics', 'Tinderbox.exe')] }]
      : []
    libraryCheck = { newGames, missing, checking: false }
  }
  const visibleCheck = (): LibraryCheck | undefined => {
    const known = new Set(games.map((g) => g.exePath.toLowerCase()))
    const newGames = libraryCheck.newGames.map((n) => ({ ...n, candidates: n.candidates.filter((c) => !known.has(c.exePath.toLowerCase())) })).filter((n) => n.candidates.length > 0)
    const missing = libraryCheck.missing.filter((id) => games.some((g) => g.id === id))
    return newGames.length + missing.length > 0 || libraryCheck.checking ? { newGames, missing, checking: libraryCheck.checking } : undefined
  }
  let busy: string[] = []
  let uploading: string[] = []
  let pendingUploads = empty ? 0 : Number(params.get('pending') ?? 2)
  let connectCancel: (() => void) | null = null
  let nextId = games.length + 1
  const backups = new Map<string, BackupSummary[]>()

  // Achievements: generated once per game, then changed in place as "unlocks" happen.
  const achievementLists = new Map<string, AchievementList>()
  const badgeKept = new Set<string>()
  const achievementsOf = (g: MockGame): AchievementList => {
    let list = achievementLists.get(g.id)
    if (!list) {
      list = mockAchievements(g.artwork?.name ?? g.name, Boolean(g.artwork), g.artwork?.appId ?? null)
      if (params.get('badge') === 'gone' && list.items.length > 0 && list.items.every((a) => a.unlocked)) {
        badgeKept.add(g.id)
        list = { ...list, source: null, items: list.items.map((a) => ({ ...a, unlocked: false, unlockedAt: null })) }
      }
      achievementLists.set(g.id, list)
    }
    return list
  }
  const summarize = (g: MockGame) => {
    const list = settings.achievements ? achievementsOf(g) : null
    const unlocked = list ? list.items.filter((a) => a.unlocked).length : 0
    g.achievements = list && list.items.length > 0 ? { total: list.items.length, unlocked, updatedAt: new Date(Date.now() - 2 * 3_600_000).toISOString(), ...(unlocked === list.items.length || badgeKept.has(g.id) ? { completedAt: new Date(Date.now() - 9 * 86_400_000).toISOString() } : {}) } : null
  }
  // Earn the next locked achievement of a running game and announce it, as the real app does.
  const unlockNext = (g: MockGame) => {
    if (!settings.achievements || !running.includes(g.id)) return
    const list = achievementsOf(g)
    const next = list.source ? list.items.find((a) => !a.unlocked) : undefined
    if (!next) return
    next.unlocked = true
    next.unlockedAt = new Date().toISOString()
    next.progress = null
    summarize(g)
    if (g.achievements) g.achievements.updatedAt = next.unlockedAt
    void emit('achievement-unlocked', { gameId: g.id, achievement: structuredClone(next) })
    changed()
  }

  const destinationReady = () => (settings.destination === 'local' ? settings.localFolder !== '' : drive.connected && !drive.needsReconnect)
  // State changes go out as the real app sends them: numbered events, games and status apart.
  // (The mock sends every game each time; the interface's handling is the same.)
  let seq = 0
  const snapshot = (): AppState =>
    structuredClone({
      games, running, uploading, runningSince, queueBytes: pendingUploads * 1_480_000, queueWarning: null, notices, busy, settings, drive, pendingUploads, destinationReady: destinationReady(), seq,
      ...(Object.keys(spottedSaves).length > 0 ? { spottedSaves } : {}),
      ...(visibleCheck() ? { libraryCheck: visibleCheck() } : {})
    })
  const progress = (p: Progress) => void emit('progress', p)
  /** Reports byte progress for one stage over roughly `ms`. */
  const stage = async (gameId: string, op: Progress['op'], name: Progress['stage'], total: number, ms: number) => {
    const steps = 12
    for (let i = 0; i <= steps; i++) {
      progress({ gameId, op, stage: name, done: Math.round((total * i) / steps), total })
      await wait(ms / steps)
    }
  }
  const changed = () => {
    const { games: all, ...status } = snapshot()
    seq += 1
    void emit('games-changed', { seq, upserts: all, removed: [], order: all.map((g) => g.id) })
    seq += 1
    void emit('status-changed', { ...status, seq })
    // As in the app: whether "Restart to update" can go ahead follows what is running.
    if (update.download === 'ready') {
      updateChanged()
      installIfIdle()
    }
  }
  // Images: the real app serves them over its image protocol; here each URL gets a stand-in picture.
  setMediaResolver((path) => {
    const [area, id, a, b] = path.split('/')
    const g = games.find((x) => x.id === id)
    if (!g) return null
    if (area === 'own') {
      if (a === 'cover') return g.coverFile ? standInCover(`${g.name} `) : null
      return icons.has(g.id) ? standInIcon(g.name) : null
    }
    if (area === 'ach') {
      // One in nine has no icon, to exercise the fallback glyph.
      const achievement = decodeURIComponent(b ?? '')
      return hashName(achievement) % 9 === 0 ? null : standInAchievementIcon(achievement, a === '1')
    }
    if (!g.artwork) return null
    const kind = (a ?? '').replace(/-small$/, '')
    if (kind === 'cover') return g.artwork.cover ? standInCover(g.artwork.name) : null
    if (kind === 'hero') return g.artwork.hero ? standInHero(g.artwork.name) : null
    if (kind === 'icon') return g.artwork.icon ? standInGameIcon(g.artwork.name) : null
    return g.artwork.logo ? standInLogo(g.artwork.name) : null
  })

  const find = (id: string): MockGame => {
    const g = games.find((x) => x.id === id)
    if (!g) throw 'That game is no longer in the library.'
    return g
  }

  const historyFor = (g: MockGame): BackupSummary[] => {
    let list = backups.get(g.id)
    if (list) return list
    list = []
    if (g.lastBackup && g.lastBackup.state !== 'skipped') {
      const r = seededRandom(hashName(g.name))
      const count = 3 + Math.floor(r() * 6)
      const start = (Date.now() - new Date(g.lastBackup.at).getTime()) / 3_600_000
      for (let i = 0; i < count; i++) {
        const files = 2 + Math.floor(r() * 60)
        const size = files * (20_000 + Math.floor(r() * 900_000))
        const kind = i === 2 ? 'safety' : r() > 0.75 ? 'manual' : 'auto'
        list.push({
          id: `${g.id}-b${i}`,
          fileName: `${g.backupKey}_${i}.snapshot.json`,
          format: 'snapshot',
          // Older backups hold everything; newer ones only the slots that changed.
          addedBytes: i === count - 1 ? size : Math.round(size * (0.02 + r() * 0.1)),
          sizeBytes: size,
          totalBytes: Math.round(size * 1.8),
          createdAt: ago(start + i * (20 + r() * 90)),
          kind,
          hash: (hashName(`${g.name}${i}`) >>> 0).toString(16).padStart(8, '0'),
          fileCount: files,
          pending: i === 0 && g.lastBackup.state === 'queued'
        })
      }
      if (g.lastBackup.state === 'error') list.shift()
      list.sort((a, b) => b.createdAt.localeCompare(a.createdAt))
    }
    backups.set(g.id, list)
    return list
  }

  const takeBackup = async (g: MockGame, kind: BackupSummary['kind']): Promise<BackupOutcome> => {
    busy = [...busy, g.id]
    changed()
    const ready = destinationReady()
    await stage(g.id, 'backup', 'zipping', 2_900_000, 1100)
    // As in the real app: the game is released once its saves are zipped; the upload that follows
    // lists it under `uploading`, and the command only resolves when that is done too.
    busy = busy.filter((x) => x !== g.id)
    if (ready) {
      uploading = [...uploading, g.id]
      changed()
      await stage(g.id, 'backup', 'uploading', 1_480_000, 1800)
      uploading = uploading.filter((x) => x !== g.id)
    }
    const summary: BackupSummary = {
      id: `${g.id}-b${Date.now()}`,
      fileName: `${g.backupKey}_${Date.now()}.snapshot.json`,
      format: 'snapshot',
      addedBytes: 96_000,
      sizeBytes: 1_480_000,
      totalBytes: 2_900_000,
      createdAt: new Date().toISOString(),
      kind,
      hash: 'a91c04e2',
      fileCount: 14,
      pending: !ready
    }
    historyFor(g).unshift(summary)
    const where = settings.destination === 'gdrive' ? 'Google Drive' : 'the backup folder'
    const message = ready ? 'Backed up 14 files.' : `Saved on this PC. It uploads once ${settings.destination === 'gdrive' ? 'Google Drive is connected' : 'a backup folder is chosen'}.`
    const reason: QueueReason | null = ready ? null : drive.needsReconnect ? 'signInExpired' : 'notSetUp'
    if (!ready) {
      pendingUploads++
      g.pendingUploads++
    }
    g.lastBackup = { state: ready ? 'ok' : 'queued', at: summary.createdAt, message: ready ? message : `Waiting to reach ${where}.`, queueReason: reason }
    changed()
    return { state: ready ? 'ok' : 'queued', message, backup: summary, queueReason: reason, skippedLinks: [] }
  }

  const endSession = async (g: MockGame) => {
    if (!running.includes(g.id)) return
    const since = runningSince[g.id]
    running = running.filter((x) => x !== g.id)
    delete runningSince[g.id]
    g.playtimeSeconds += since ? Math.round((Date.now() - new Date(since).getTime()) / 1000) : 0
    if (g.saveFolders.length === 0) spot(g)
    changed()
    if (settings.autoBackupOnExit && g.saveFolders.length > 0) await takeBackup(g, 'auto')
  }
  if (params.get('spotted')) {
    const g = games.find((x) => x.saveFolders.length === 0)
    if (g) spot(g)
  }
  if (params.get('watch')) lookThroughWatched()

  for (const g of games.slice(0, 40)) summarize(g)
  // One matched game's small icon is backfilled a few seconds in, as it is for games matched before
  // icons existed: the tile shows its letter, then the icon fades in.
  const late = games.find((g) => g.name === 'Owl Hours')
  if (late?.artwork) {
    late.artwork.icon = false
    window.setTimeout(() => {
      if (!late.artwork) return
      late.artwork = { ...late.artwork, icon: true, rev: '2' }
      changed()
    }, Number(params.get('iconAfter') ?? 4000))
  }
  // The game that starts out running earns two in quick succession, to show the queue.
  const first = games[0]
  if (first && running.includes(first.id)) {
    window.setTimeout(() => unlockNext(first), Number(params.get('unlockAfter') ?? 5000))
    window.setTimeout(() => unlockNext(first), Number(params.get('unlockAfter') ?? 5000) + 900)
  }

  // Updates, as the Rust side reports them. "Ready" means downloaded and its signature checked.
  const NEXT = { version: '0.1.2', notes: 'Fireplace 0.1.2\n\n- Faster start with large libraries.\n- The update notice now waits until your game has closed.', date: ago(20) }
  const updateMode = params.get('update') ?? 'none'
  const update: UpdateStatus = {
    currentVersion: params.get('version') ?? '0.1.1',
    checking: false,
    lastChecked: ago(1.2),
    error: updateMode === 'error' ? 'Could not reach the update server. Fireplace will try again later.' : null,
    available: updateMode === 'ready' || updateMode === 'downloading' || updateMode === 'available' ? { ...NEXT } : null,
    download: updateMode === 'ready' ? 'ready' : updateMode === 'downloading' ? 'downloading' : 'none',
    downloaded: 0,
    total: 0,
    installWhenIdle: false,
    blockedBy: null,
    testEndpoint: false
  }
  const updateStatus = (): UpdateStatus => {
    const runningGame = games.find((g) => running.includes(g.id))
    const blockedBy = runningGame ? `${runningGame.name} is still running.` : busy.length + uploading.length > 0 ? 'A backup is still being made or uploaded.' : null
    return structuredClone({ ...update, blockedBy })
  }
  const updateChanged = () => void emit('update-changed', updateStatus())
  /** Simulates the background download of `NEXT`, with progress, ending ready to install. */
  const downloadUpdate = async () => {
    Object.assign(update, { available: { ...NEXT }, download: 'downloading', downloaded: 0, total: 9_400_000 })
    // About ten seconds, so the fire can be seen burning up.
    for (let i = 1; i <= 40; i++) {
      await wait(250)
      update.downloaded = Math.round((update.total * i) / 40)
      updateChanged()
    }
    update.download = 'ready'
    updateChanged()
  }
  if (updateMode === 'downloading') void downloadUpdate()
  // Installing "when idle": as soon as nothing is running, the mock "restarts" into the new version.
  const installIfIdle = () => {
    if (update.installWhenIdle && !updateStatus().blockedBy) restartIntoUpdate()
  }
  const restartIntoUpdate = () => {
    const next = new URLSearchParams(window.location.search)
    next.set('update', 'none')
    next.set('version', NEXT.version)
    // Long enough to watch the fire roar, as the real restart takes a few seconds.
    window.setTimeout(() => (window.location.search = next.toString()), 4000)
  }

  const catalogue = (): string[] => [...SEEDS.map((s) => s.name), 'Lanternwake II: Ashfall', 'Saltmarsh Cartographer: Low Tide', 'Vesper Circuit Turbo', 'Gate of Nine', 'Harbor Lights', 'Quiet Roads', 'Owl Hours: Night Shift']

  const handlers: Record<string, (a: Record<string, unknown>) => unknown> = {
    get_state: async () => {
      await wait(450)
      return snapshot()
    },
    pick_exe: async () => {
      await wait(500)
      return 'D:\\Games\\Hollow Lantern\\HollowLantern.exe'
    },
    pick_folder: async (a) => {
      await wait(500)
      const title = String(a.title ?? '')
      if (title.includes('save folder')) return 'C:\\Users\\sam\\Saved Games\\Picked Folder'
      if (title.includes('backups')) return 'E:\\Backups\\Game saves'
      return 'D:\\Games\\'
    },
    default_name_for_exe: async (a) => {
      await wait(120)
      const parts = String(a.exePath).split('\\')
      return parts[parts.length - 2] ?? 'New game'
    },
    add_game: async (a) => {
      const input = a.input as GameInput
      await wait(350)
      if (/^\\\\/.test(input.exePath)) throw 'Network (UNC) paths are not supported. Choose an executable on a local drive.'
      if (/\\windows\\/i.test(input.exePath)) throw 'That executable is inside the Windows folder, so it cannot be added as a game.'
      if (games.some((g) => g.exePath === input.exePath)) throw 'That executable is already in your library.'
      const g: MockGame = {
        id: `g${nextId++}`,
        name: input.name,
        exePath: input.exePath,
        args: input.args ?? '',
        cwd: input.cwd ?? '',
        coverFile: '',
        saveFolders: input.saveFolders ?? [],
        backupKey: slug(input.name),
        addedAt: new Date().toISOString(),
        lastPlayedAt: null,
        playtimeSeconds: 0,
        lastBackup: null,
        artwork: null,
        favorite: false,
        pendingUploads: 0,
        artworkChecked: false,
        achievements: null,
        steamApp: /hollow/i.test(input.exePath) ? { appId: 367520, source: 'steam_appid.txt' } : null,
        launchProfiles: [],
        preLaunch: null
      }
      games.push(g)
      icons.add(g.id)
      // As in the real app, the command resolves before the state event reaches the interface.
      window.setTimeout(changed, 150)
      // The silent background match lands a moment later.
      if (settings.autoArtwork && hashName(g.name) % 4 !== 0) {
        void wait(2600).then(() => {
          if (games.includes(g) && !g.artwork) {
            g.artwork = artworkFor(g.name)
            changed()
          }
        })
      }
      return structuredClone(g)
    },
    update_game: async (a) => {
      const g = find(String(a.id))
      const patch = a.patch as GamePatch
      await wait(300)
      if (patch.name !== undefined && !patch.name.trim()) throw 'A game needs a name.'
      const install = g.exePath.slice(0, g.exePath.lastIndexOf('\\'))
      for (const f of patch.saveFolders ?? []) {
        if (/^\\\\/.test(f)) throw 'Network (UNC) paths are not supported as save folders.'
        if (install.toLowerCase().startsWith(f.toLowerCase())) throw 'That folder contains the game itself. Choose the folder that holds only the saves.'
      }
      Object.assign(g, patch)
      changed()
      return structuredClone(g)
    },
    remove_game: async (a) => {
      const id = String(a.id)
      await wait(500)
      if (running.includes(id) || busy.includes(id)) throw 'Close the game and let its backup finish before removing it.'
      games.splice(games.indexOf(find(id)), 1)
      changed()
    },
    scan_folder: async (a): Promise<ScanCandidate[]> => {
      await wait(900)
      const folder = String(a.folder)
      const base = folder.replace(/\\+$/, '')
      const row = (name: string, dir: string, exe: string, alternatives: string[] = [], alreadyInLibrary = false, appId?: number, source = 'steam_appid.txt'): ScanCandidate => ({
        name,
        folderName: dir,
        steamApp: appId ? { appId, source } : null,
        // The backend echoes the folder in the form it was given, trailing slash and all.
        folder: `${base}\\${dir}${folder.endsWith('\\') ? '\\' : ''}`,
        exePath: `${base}\\${dir}\\${exe}`,
        alternatives: alternatives.map((x) => `${base}\\${dir}\\${x}`),
        alreadyInLibrary
      })
      return [
        row('Hollow Lantern', 'Hollow.Lantern.v1.5.78-GOG', 'HollowLantern.exe', [], false, 367520),
        row('Ash and Ivy', 'Ash_and_Ivy-[FitGirl Repack]', 'bin\\x64\\AshIvy-Win64-Shipping.exe', ['AshIvyLauncher.exe', 'bin\\x64\\AshIvy-Win64-Shipping.exe'], false, 1086940, 'steam_emu.ini'),
        row('Lanternwake', 'Lanternwake', 'Lanternwake.exe', [], true),
        row('', '~~~', 'game.exe'),
        row('Quarry of the Seven Sleepers and Other Stories From the Lower Valley', 'Quarry7', 'Quarry.exe', ['Quarry.exe', 'tools\\ModManager.exe']),
        row('Tinderbox Tactics', 'Tinderbox Tactics', 'Tinderbox.exe'),
        row('Saltmarsh Cartographer', 'Saltmarsh Cartographer', 'SaltmarshCartographer.exe', [], true)
      ]
    },
    suggest_save_folders: async (a) => {
      const g = find(String(a.id))
      await wait(300)
      if (g.saveFolders.length > 0) return []
      const folder = g.name.replace(/[^A-Za-z0-9 ]/g, '').trim().slice(0, 28)
      return mockSuggestions(folder, g.steamApp?.appId ?? g.artwork?.appId ?? null)
    },
    suggest_save_folders_for_exe: async (a) => {
      await wait(400)
      const exe = String(a.exePath)
      const parts = exe.split('\\')
      const name = String(a.name) || parts[parts.length - 2] || 'Game'
      if (/tinderbox/i.test(exe)) return []
      return mockSuggestions(name.replace(/[^A-Za-z0-9 ]/g, '').trim(), /hollow/i.test(exe) ? 367520 : /ash/i.test(exe) ? 1086940 : null).slice(0, 4)
    },
    steam_app_preview: async (a): Promise<ArtworkMatch | null> => {
      await wait(500)
      if (!settings.autoArtwork) return null
      const appId = Number(a.appId)
      const name = appId === 367520 ? 'Hollow Lantern' : appId === 1086940 ? 'Ash and Ivy' : `Steam app ${appId}`
      return { appId, name, thumbnail: standInCover(name) }
    },
    set_launch_options: async (a) => {
      const g = find(String(a.id))
      await wait(300)
      const profiles = (a.profiles as LaunchProfileInput[]) ?? []
      for (const p of profiles) {
        if (!p.name.trim()) throw 'Profile name is required.'
        if (!/^[A-Za-z]:\\.+\.exe$/i.test(p.exePath)) throw `Profile "${p.name}": Executable must be a .exe file.`
      }
      g.launchProfiles = profiles.map((p, i) => ({ ...p, name: p.name.trim(), id: p.id || `p${Date.now()}${i}` }))
      const pre = a.preLaunch as LaunchCommand | null
      g.preLaunch = pre && pre.exePath.trim() ? pre : null
      changed()
      return structuredClone(g)
    },
    pick_cover: async (a) => {
      const g = find(String(a.id))
      await wait(900)
      g.coverFile = `${g.id}-${Date.now()}.png`
      changed()
      return structuredClone(g)
    },
    clear_cover: async (a) => {
      const g = find(String(a.id))
      await wait(400)
      g.coverFile = ''
      changed()
      return structuredClone(g)
    },
    search_artwork: async (a): Promise<ArtworkMatch[]> => {
      await wait(800)
      const q = String(a.query).trim()
      if (/zzz|qqq/i.test(q)) return []
      const terms = q.toLowerCase().split(/\s+/)
      const hits = catalogue().filter((n) => terms.some((t) => t.length > 2 && n.toLowerCase().includes(t)))
      const names = [...new Set([...hits, q, `${q}: Definitive Edition`, `${q} II`, `${q} Demo`])].slice(0, 8)
      return names.map((name) => ({ appId: artworkFor(name).appId, name, thumbnail: name.endsWith('Demo') ? null : standInThumb(name) }))
    },
    apply_artwork: async (a) => {
      const g = find(String(a.gameId))
      await wait(1100)
      const appId = Number(a.appId)
      const name = [...catalogue(), g.name, `${g.name}: Definitive Edition`, `${g.name} II`].find((n) => artworkFor(n).appId === appId) ?? g.name
      g.artwork = { ...artworkFor(name), rev: String(Date.now()) }
      achievementLists.delete(g.id)
      summarize(g)
      changed()
      return structuredClone(g)
    },
    clear_artwork: async (a) => {
      const g = find(String(a.gameId))
      await wait(400)
      g.artwork = null
      changed()
      return structuredClone(g)
    },
    match_all_artwork: async () => {
      if (!settings.autoArtwork) return 0
      const missing = games.filter((g) => !g.artwork && hashName(g.name) % 4 !== 0)
      missing.forEach((g, i) =>
        void wait(1500 + i * 900).then(() => {
          if (games.includes(g) && !g.artwork) {
            g.artwork = artworkFor(g.name)
            changed()
          }
        })
      )
      return missing.length
    },
    launch_game: async (a) => {
      const g = find(String(a.id))
      if (busy.includes(g.id)) throw 'A backup is running for this game. Start it when that finishes.'
      await wait(700)
      running = [...running, g.id]
      runningSince[g.id] = new Date().toISOString()
      g.lastPlayedAt = runningSince[g.id] as string
      changed()
      window.setTimeout(() => unlockNext(g), 4000)
      // The "session" ends by itself after a while (or when stopped), then the exit backup runs.
      void wait(45000).then(() => endSession(g))
    },
    stop_game: async (a) => {
      const g = find(String(a.gameId))
      await wait(700)
      if (!running.includes(g.id)) throw 'That game is not running.'
      void endSession(g)
    },
    set_favorite: async (a) => {
      const g = find(String(a.gameId))
      await wait(120)
      g.favorite = Boolean(a.favorite)
      changed()
      return structuredClone(g)
    },
    list_sessions: async (a) => {
      const g = find(String(a.gameId))
      await wait(250)
      return mockSessions(g.name, running.includes(g.id) ? new Date(Date.now() - 26 * 3_600_000).toISOString() : g.lastPlayedAt, g.playtimeSeconds)
    },
    get_achievements: async (a) => {
      const g = find(String(a.gameId))
      await wait(450)
      if (!settings.achievements) return { appId: g.artwork?.appId ?? null, source: null, items: [], error: 'Achievements are turned off.' }
      return structuredClone(achievementsOf(g))
    },
    take_popups: async () => [],
    popups_done: async () => undefined,
    play_chime: async () => undefined,
    preview_popups: async () => undefined,
    refresh_achievements: async (a) => {
      const g = find(String(a.gameId))
      await wait(1100)
      if (!settings.achievements) return { appId: g.artwork?.appId ?? null, source: null, items: [], error: 'Achievements are turned off.' }
      summarize(g)
      if (g.achievements) g.achievements.updatedAt = new Date().toISOString()
      changed()
      return structuredClone(achievementsOf(g))
    },
    dismiss_notice: async (a) => {
      notices = notices.filter((n) => n.id !== a.id)
      changed()
    },
    open_game_folder: async () => undefined,
    open_save_folder: async () => undefined,
    backup_now: async (a) => {
      const g = find(String(a.id))
      if (busy.includes(g.id)) throw 'A backup is already running for this game.'
      return takeBackup(g, 'manual')
    },
    list_backups: async (a) => {
      const g = find(String(a.id))
      await wait(650)
      const history = historyFor(g)
      const storageBytes = history.filter((b) => !b.pending).reduce((sum, b) => sum + b.addedBytes, 0)
      return { backups: structuredClone(history), error: null, storageBytes }
    },
    restore_backup: async (a): Promise<RestoreOutcome> => {
      const g = find(String(a.id))
      busy = [...busy, g.id]
      changed()
      await stage(g.id, 'restore', 'zipping', 2_000_000, 900)
      await stage(g.id, 'restore', 'downloading', 1_480_000, 1300)
      await stage(g.id, 'restore', 'verifying', 1_480_000, 700)
      busy = busy.filter((x) => x !== g.id)
      const target = historyFor(g).find((b) => b.id === a.backupId)
      const safety: BackupSummary = { id: `${g.id}-s${Date.now()}`, fileName: 'safety.snapshot.json', format: 'snapshot', addedBytes: 40_000, sizeBytes: 1_200_000, totalBytes: 2_000_000, createdAt: new Date().toISOString(), kind: 'safety', hash: '00c0ffee', fileCount: 14, pending: false }
      historyFor(g).unshift(safety)
      g.lastBackup = { state: 'ok', at: safety.createdAt, message: 'Backed up 14 files.', queueReason: null }
      changed()
      return { filesWritten: target?.fileCount ?? 0, restoredFolders: g.saveFolders, skippedSources: [], safetyBackup: safety, safetyMessage: 'Your previous saves were backed up first.', safetyState: 'ok', safetyQueueReason: null }
    },
    delete_backup: async (a) => {
      const g = find(String(a.id))
      await wait(900)
      backups.set(g.id, historyFor(g).filter((b) => b.id !== a.backupId))
    },
    retry_uploads: async (): Promise<FlushReport> => {
      if (!destinationReady()) {
        await wait(400)
        return { uploaded: 0, remaining: pendingUploads, error: 'No backup destination is set up yet.', needsReconnect: drive.needsReconnect, failures: [], uploadedKeys: [], skippedBusy: 0 }
      }
      // Uploading does not hold the game: it is listed in `uploading`, not `busy`.
      for (const g of games.filter((x) => x.pendingUploads > 0)) {
        uploading = [...uploading, g.id]
        changed()
        await stage(g.id, 'upload', 'uploading', 1_480_000, 2600)
        uploading = uploading.filter((x) => x !== g.id)
      }
      await wait(300)
      const uploaded = pendingUploads
      pendingUploads = 0
      const keys: string[] = []
      for (const g of games) {
        if (g.lastBackup?.state === 'queued' || g.pendingUploads > 0) {
          g.pendingUploads = 0
          if (g.lastBackup) g.lastBackup = { state: 'ok', at: g.lastBackup.at, message: 'Backed up.', queueReason: null }
          historyFor(g).forEach((b) => (b.pending = false))
          keys.push(g.backupKey)
        }
      }
      changed()
      return { uploaded, remaining: 0, error: null, needsReconnect: false, failures: [], uploadedKeys: keys, skippedBusy: 0 }
    },
    update_settings: async (a) => {
      const patch = a.patch as Partial<MockSettings>
      await wait(350)
      if (patch.gdriveClientId !== undefined && patch.gdriveClientId !== '' && !patch.gdriveClientId.endsWith('.apps.googleusercontent.com')) {
        throw 'That does not look like an OAuth client ID. It should end in .apps.googleusercontent.com.'
      }
      if (patch.retention !== undefined && (patch.retention < 1 || patch.retention > 200)) throw 'Keep between 1 and 200 backups.'
      if (patch.localFolder !== undefined && /saves/i.test(patch.localFolder) && games.some((g) => g.saveFolders.some((f) => patch.localFolder?.startsWith(f)))) {
        throw 'The backup folder cannot be inside a game’s save folder.'
      }
      if (patch.gdriveClientId !== undefined && patch.gdriveClientId !== settings.gdriveClientId) {
        drive.hasClientSecret = false
        drive.hasClientId = patch.gdriveClientId !== ''
      }
      Object.assign(settings, patch)
      if (patch.achievements !== undefined) for (const g of games.slice(0, 40)) summarize(g)
      changed()
      return structuredClone(settings)
    },
    set_drive_secret: async (a) => {
      await wait(400)
      drive.hasClientSecret = String(a.secret) !== ''
      changed()
      return structuredClone(drive)
    },
    connect_drive: async () => {
      if (!drive.hasClientSecret) throw 'Enter the client secret before connecting.'
      drive.connecting = true
      changed()
      const cancelled = await new Promise<boolean>((resolve) => {
        const t = window.setTimeout(() => resolve(false), 6000)
        connectCancel = () => {
          window.clearTimeout(t)
          resolve(true)
        }
      })
      connectCancel = null
      drive.connecting = false
      if (cancelled) {
        changed()
        throw 'Sign-in was cancelled.'
      }
      Object.assign(drive, { connected: true, needsReconnect: false, problem: null, accountEmail: 'sam.okafor@example.com' })
      settings.gdriveAccountEmail = drive.accountEmail
      changed()
      return structuredClone(drive)
    },
    cancel_connect_drive: async () => connectCancel?.(),
    get_update_status: async () => updateStatus(),
    check_for_updates: async () => {
      update.checking = true
      updateChanged()
      await wait(1200)
      update.checking = false
      update.lastChecked = new Date().toISOString()
      // Asking by hand finds 0.1.2 (unless it is already the running version), as the first check after a release would.
      if (update.currentVersion !== NEXT.version && update.download === 'none') {
        // Found, as the app does: nothing is downloaded until the player asks.
        update.error = null
        update.available = { ...NEXT }
        updateChanged()
      } else {
        update.error = null
        updateChanged()
      }
      return updateStatus()
    },
    download_update: async () => {
      if (!update.available) throw 'There is no update to download. Check for updates first.'
      if (update.download === 'none') await downloadUpdate()
      return updateStatus()
    },
    install_update: async (a) => {
      await wait(250)
      if (update.download !== 'ready') throw 'The update has not finished downloading yet.'
      const blocked = updateStatus().blockedBy
      if (blocked && !a.whenIdle) throw `${blocked} Fireplace can update once it has finished.`
      if (blocked) {
        update.installWhenIdle = true
        updateChanged()
        return updateStatus()
      }
      restartIntoUpdate()
      // Like the real app, which closes mid-call: the answer never comes; the page reloads instead.
      return new Promise<UpdateStatus>(() => undefined)
    },
    cancel_update_when_idle: async () => {
      update.installWhenIdle = false
      updateChanged()
      return updateStatus()
    },
    disconnect_drive: async () => {
      await wait(1800)
      Object.assign(drive, { connected: false, needsReconnect: false, problem: null, accountEmail: '' })
      changed()
      return structuredClone(drive)
    },
    get_diagnostics: async () => ({
      version: '0.2.0-dev',
      dataDir: '%USERPROFILE%\\AppData\\Roaming\\dev.fireplace.launcher',
      logPath: '%USERPROFILE%\\AppData\\Roaming\\dev.fireplace.launcher\\logs\\fireplace.log',
      report: 'Fireplace: 0.2.0-dev (mock backend)\n\n--- recent log ---\n(empty)\n'
    }),
    log_client_error: async () => null,
    open_help_link: async () => null,
    refresh_backups: async (a) => handlers.list_backups!(a),
    set_backup_note: async (a) => {
      const g = find(String(a.id))
      const b = historyFor(g).find((x) => x.id === a.backupId)
      if (!b) throw 'Backup not found.'
      b.pinned = Boolean(a.pinned)
      b.label = String(a.label ?? '').trim()
      return structuredClone(b)
    },
    backup_contents: async (a) => {
      const g = find(String(a.id))
      await wait(300)
      return {
        sources: g.saveFolders.map((f, index) => ({ index, stored: f, local: f })),
        files: [
          { source: 0, path: 'slot1.sav', size: 482_113, modifiedMs: Date.now() - 3_600_000 },
          { source: 0, path: 'slot2.sav', size: 470_002, modifiedMs: Date.now() - 86_400_000 },
          { source: 0, path: 'profile/settings.ini', size: 1_204, modifiedMs: Date.now() - 86_400_000 * 4 }
        ]
      }
    },
    restore_files: async (a): Promise<RestoreOutcome> => {
      const g = find(String(a.id))
      await wait(900)
      const picks = (a.picks as unknown[]) ?? []
      return { filesWritten: picks.length, restoredFolders: g.saveFolders, skippedSources: [], safetyBackup: null, safetyMessage: 'Your previous saves were backed up first.', safetyState: 'ok', safetyQueueReason: null }
    },
    export_backup: async (a) => {
      await wait(800)
      return { path: `${String(a.dest)}\\Alpha 2026-12-04 2130${a.format === 'zip' ? '.zip' : ''}`, files: 14, bytes: 2_000_000, skipped: 0 }
    },
    backup_changes: async (a) => {
      const g = find(String(a.id))
      const list = historyFor(g)
      return list.map((b, i) => ({ id: b.id, files: i === list.length - 1 ? null : { added: i % 3, changed: 1 + (i % 2), removed: 0 } }))
    },
    save_folder_stats: async (a) => {
      const g = find(String(a.id))
      return g.saveFolders.map((path) => ({ path, displayPath: path, exists: true, files: 14, bytes: 2_000_000, lastModified: ago(0.5) }))
    },
    find_restorable_games: async () => {
      await wait(500)
      return []
    },
    adopt_game: async () => {
      throw 'Not available in the mock backend.'
    },
    check_newer_save: async () => null,
    use_spotted_save: async (a) => {
      const g = find(String(a.id))
      const pick = spottedSaves[g.id]?.find((s) => s.path === a.path)
      if (!pick) throw 'That folder is no longer offered. Choose the save folder on the game’s Saves tab.'
      await wait(400)
      g.saveFolders = [...g.saveFolders, pick.path]
      forgetSpot(g.id)
      changed()
      return takeBackup(g, 'manual')
    },
    dismiss_spotted: async (a) => {
      forgetSpot(String(a.id))
      changed()
    },
    create_shortcut: async (a) => {
      const g = find(String(a.id))
      await wait(250)
      return a.place === 'desktop' ? `C:\\Users\\sam\\Desktop\\${g.name}.lnk` : `C:\\Users\\sam\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\${g.name}.lnk`
    },
    check_library: async () => {
      libraryCheck = { ...libraryCheck, checking: true }
      changed()
      await wait(1200)
      lookThroughWatched()
      changed()
      return visibleCheck() ?? { newGames: [], missing: [], checking: false }
    },
    dismiss_library_finding: async (a) => {
      await wait(150)
      if (a.kind === 'new') libraryCheck = { ...libraryCheck, newGames: libraryCheck.newGames.filter((n) => n.folder !== a.target) }
      else libraryCheck = { ...libraryCheck, missing: libraryCheck.missing.filter((id) => id !== a.target) }
      changed()
    }
  }

  const windowCommands: Record<string, () => unknown> = {
    'plugin:window|is_decorated': () => params.get('chrome') === 'native',
    'plugin:window|is_maximized': () => false
  }

  const calls: Record<string, number> = {}
  ;(window as unknown as { __mockCalls: Record<string, number> }).__mockCalls = calls
  mockWindows('main')
  mockIPC(
    (cmd, payload) => {
      if (cmd.startsWith('plugin:window|')) return windowCommands[cmd]?.() ?? null
      // How often each command was called, for checking what the interface asks for.
      calls[cmd] = (calls[cmd] ?? 0) + 1
      const handler = handlers[cmd]
      if (!handler) throw `The mock backend has no "${cmd}" command.`
      return handler((payload ?? {}) as Record<string, unknown>)
    },
    { shouldMockEvents: true }
  )
}
