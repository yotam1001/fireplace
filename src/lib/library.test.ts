import { describe, expect, it } from 'vitest'
import { artFor, hashName, mix, titleScale } from './art'
import { destinationUsable, filterGames, matchesQuery, relativeExe, saveHealth, shareUnchanged, sortGames, visibleGames } from './library'
import { formatSession } from '../format'
import type { AppState, Game } from '../types'

const game = (over: Partial<Game>): Game => ({
  id: 'a', name: 'Alpha', exePath: 'D:\\Games\\Alpha\\Alpha.exe', args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: 'alpha',
  addedAt: '2026-01-01T00:00:00Z', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, favorite: false, pendingUploads: 0, artworkChecked: true, ...over
})
const state = (over: Partial<AppState> = {}): AppState => ({
  games: [], running: [], uploading: [], runningSince: {}, queueBytes: 0, queueWarning: null, notices: [], busy: [], pendingUploads: 0, destinationReady: true,
  settings: { destination: 'gdrive', localFolder: '', retention: 10, autoBackupOnExit: true, gdriveClientId: '', gdriveRootFolder: 'GameSaves', gdriveAccountEmail: '', autoArtwork: true },
  drive: { hasClientId: true, hasClientSecret: true, connected: true, needsReconnect: false, problem: null, accountEmail: '', connecting: false },
  ...over
})

describe('relativeExe', () => {
  it('keeps the first letter whatever slash the folder ends with', () => {
    expect(relativeExe('D:\\Games\\Foo\\Foo.exe', 'D:\\Games\\Foo')).toBe('Foo.exe')
    expect(relativeExe('D:\\Games\\Foo\\Foo.exe', 'D:\\Games\\Foo\\')).toBe('Foo.exe')
    expect(relativeExe('D:\\Games\\Foo\\bin\\Foo.exe', 'D:\\Games\\Foo\\')).toBe('bin\\Foo.exe')
    expect(relativeExe('E:\\Other\\Bar.exe', 'D:\\Games\\Foo')).toBe('Bar.exe')
  })
})

describe('sortGames', () => {
  const a = game({ id: 'a', name: 'beta', lastPlayedAt: '2026-03-01T00:00:00Z', playtimeSeconds: 10 })
  const b = game({ id: 'b', name: 'Alpha', lastPlayedAt: null, addedAt: '2026-02-01T00:00:00Z', playtimeSeconds: 500 })
  const c = game({ id: 'c', name: 'Gamma 10', lastPlayedAt: '2026-04-01T00:00:00Z' })
  it('orders by each key', () => {
    expect(sortGames([a, b, c], 'name').map((g) => g.id)).toEqual(['b', 'a', 'c'])
    expect(sortGames([a, b, c], 'recent').map((g) => g.id)).toEqual(['c', 'a', 'b'])
    expect(sortGames([a, b, c], 'playtime').map((g) => g.id)).toEqual(['b', 'a', 'c'])
    expect(sortGames([a, b, c], 'added')[0]?.id).toBe('b')
  })
})

describe('saveHealth and filters', () => {
  it('describes each state', () => {
    expect(saveHealth(game({}), state()).kind).toBe('none')
    const withFolder = game({ saveFolders: ['C:\\s'] })
    expect(saveHealth(withFolder, state()).kind).toBe('never')
    expect(saveHealth(withFolder, state({ destinationReady: false })).kind).toBe('nodest')
    expect(saveHealth(withFolder, state({ busy: ['a'] })).kind).toBe('working')
    const queued = game({ saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'queued', message: '', queueReason: 'notSetUp' } })
    expect(saveHealth(queued, state({ destinationReady: false })).label).toBe('Saved on this PC')
    expect(saveHealth(queued, state()).label).toBe('Waiting to upload')
    const ok = game({ saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'ok', message: 'Backed up.', queueReason: null } })
    expect(saveHealth(ok, state()).kind).toBe('ok')
  })
  it('filters and searches', () => {
    const played = game({ id: 'p', name: 'Night Road', lastPlayedAt: '2026-03-01T00:00:00Z', playtimeSeconds: 60 })
    const fresh = game({ id: 'f', name: 'Road Trip' })
    const s = state({ games: [played, fresh], running: ['p'] })
    expect(filterGames(s.games, 'running', s).map((g) => g.id)).toEqual(['p'])
    expect(filterGames(s.games, 'unplayed', s).map((g) => g.id)).toEqual(['f'])
    expect(matchesQuery(played, 'road ni')).toBe(true)
    expect(matchesQuery(fresh, 'night')).toBe(false)
  })
})

describe('generated art', () => {
  it('is stable for a name and ignores case and outer spaces', () => {
    expect(hashName(' Alpha ')).toBe(hashName('alpha'))
    expect(artFor('Alpha')).toEqual(artFor('alpha'))
  })
  it('mixes colours and sizes titles', () => {
    expect(mix('#000000', '#ffffff', 0.5)).toBe('#808080')
    expect(titleScale('Owl Hours')).toBe('xl')
    expect(titleScale('Mossgate')).toBe('l')
    expect(titleScale('Antikytheria_Supercalifragilistic_DirectorsCut')).toBe('xs')
  })
})

describe('round two helpers', () => {
  it('treats an expired Drive sign-in as not ready', () => {
    const s = state()
    expect(destinationUsable(s)).toBe(true)
    expect(destinationUsable({ ...s, drive: { ...s.drive, needsReconnect: true } })).toBe(false)
  })
  it('search picks the first game the library would show', () => {
    const a = game({ id: 'a', name: 'Road Alpha', lastPlayedAt: '2026-01-01T00:00:00Z' })
    const b = game({ id: 'b', name: 'Road Beta', lastPlayedAt: '2026-05-01T00:00:00Z', favorite: true })
    const s = state({ games: [a, b] })
    expect(visibleGames(s.games, s, { filter: 'all', sort: 'recent', reverse: false }, 'road')[0]?.id).toBe('b')
    expect(visibleGames(s.games, s, { filter: 'all', sort: 'name', reverse: false }, 'road')[0]?.id).toBe('a')
    expect(visibleGames(s.games, s, { filter: 'favorites', sort: 'name', reverse: false }, '').map((g) => g.id)).toEqual(['b'])
  })
  it('keeps unchanged game objects across state events', () => {
    const before = state({ games: [game({ id: 'a' }), game({ id: 'b', name: 'B' })] })
    const after = state({ games: [game({ id: 'a' }), game({ id: 'b', name: 'B', favorite: true })] })
    const shared = shareUnchanged(before, after)
    expect(shared.games[0]).toBe(before.games[0])
    expect(shared.games[1]).not.toBe(before.games[1])
    expect(shareUnchanged(before, state({ games: [game({ id: 'a' }), game({ id: 'b', name: 'B' })] })).games).toBe(before.games)
  })
  it('formats a session', () => {
    const now = Date.parse('2026-01-01T12:00:00Z')
    expect(formatSession('2026-01-01T11:59:40Z', now)).toBe('just started')
    expect(formatSession('2026-01-01T11:42:00Z', now)).toBe('18 min')
    expect(formatSession('2026-01-01T10:55:00Z', now)).toBe('1 h 05 min')
    expect(formatSession(undefined, now)).toBeNull()
  })
})
