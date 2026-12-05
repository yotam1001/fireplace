import { describe, expect, it } from 'vitest'
import { artFor, hashName, mix, titleScale } from './art'
import { destinationUsable, filterGames, matchesQuery, relativeExe, saveHealth, shareUnchanged, sortGames, visibleGames } from './library'
import { formatSession } from '../format'
import { completion, filterAchievements, isMasked, latestUnlocks, rarityLabel, sortAchievements } from './achievements'
import { dailyTotals, formatDuration, summarizeActivity, timeAxis } from './sessions'
import type { Achievement } from '../types'
import type { AppState, Game } from '../types'

const game = (over: Partial<Game>): Game => ({
  id: 'a', name: 'Alpha', exePath: 'D:\\Games\\Alpha\\Alpha.exe', args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: 'alpha',
  addedAt: '2026-01-01T00:00:00Z', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, favorite: false, pendingUploads: 0, artworkChecked: true, achievements: null, steamApp: null, launchProfiles: [], preLaunch: null, ...over
})
const state = (over: Partial<AppState> = {}): AppState => ({
  games: [], running: [], uploading: [], runningSince: {}, queueBytes: 0, queueWarning: null, notices: [], busy: [], pendingUploads: 0, destinationReady: true, seq: 0,
  settings: { destination: 'gdrive', localFolder: '', retention: 10, autoBackupOnExit: true, gdriveClientId: '', gdriveRootFolder: 'GameSaves', gdriveAccountEmail: '', autoArtwork: true, achievements: true, autoUpdateCheck: true },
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

const ach = (over: Partial<Achievement>): Achievement => ({ id: 'a', name: 'A', description: '', hidden: false, unlocked: false, unlockedAt: null, globalPercent: null, progress: null, ...over })

describe('achievements', () => {
  const items = [
    ach({ id: 'old', name: 'Old', unlocked: true, unlockedAt: '2026-01-01T00:00:00Z', globalPercent: 60 }),
    ach({ id: 'new', name: 'New', unlocked: true, unlockedAt: '2026-03-01T00:00:00Z', globalPercent: 2.5 }),
    ach({ id: 'notime', name: 'No time', unlocked: true, globalPercent: 30 }),
    ach({ id: 'near', name: 'Near', progress: { current: 9, max: 10 }, globalPercent: 5 }),
    ach({ id: 'common', name: 'Common', globalPercent: 80 }),
    ach({ id: 'secret', name: 'Secret', hidden: true, globalPercent: 0.04 }),
    ach({ id: 'unknown', name: 'Unknown' })
  ]
  it('puts the latest unlocks first, then the locked ones closest to done, hidden last', () => {
    expect(sortAchievements(items, 'recent').map((a) => a.id)).toEqual(['new', 'old', 'notime', 'near', 'common', 'unknown', 'secret'])
  })
  it('sorts by rarity with unknown figures last, and by name', () => {
    expect(sortAchievements(items, 'rarest').map((a) => a.id)).toEqual(['secret', 'new', 'near', 'notime', 'old', 'common', 'unknown'])
    expect(sortAchievements(items, 'name')[0]?.id).toBe('common')
  })
  it('filters, picks the latest unlocks and masks hidden locked ones', () => {
    expect(filterAchievements(items, 'unlocked')).toHaveLength(3)
    expect(filterAchievements(items, 'locked')).toHaveLength(4)
    expect(latestUnlocks(items, 2).map((a) => a.id)).toEqual(['new', 'old'])
    expect(isMasked(items[5] as Achievement, false)).toBe(true)
    expect(isMasked(items[5] as Achievement, true)).toBe(false)
    expect(isMasked(ach({ hidden: true, unlocked: true }), false)).toBe(false)
  })
  it('describes rarity and completion', () => {
    expect(rarityLabel(3.44)).toBe('3.4% of players')
    expect(rarityLabel(41.6)).toBe('42% of players')
    expect(rarityLabel(0.04)).toBe('Under 0.1% of players')
    expect(rarityLabel(null)).toBeNull()
    expect(completion({ total: 32, unlocked: 12, updatedAt: '' })).toBeCloseTo(0.375)
    expect(completion(null)).toBeNull()
    expect(completion({ total: 0, unlocked: 0, updatedAt: '' })).toBeNull()
  })
  it('sorts the library by share complete, games without data last', () => {
    const half = game({ id: 'half', name: 'Half', achievements: { total: 10, unlocked: 5, updatedAt: '' } })
    const full = game({ id: 'full', name: 'Full', achievements: { total: 4, unlocked: 4, updatedAt: '' } })
    const none = game({ id: 'none', name: 'Aaa' })
    expect(sortGames([none, half, full], 'achievements').map((g) => g.id)).toEqual(['full', 'half', 'none'])
  })
})

describe('sessions', () => {
  // Local times, so the test does not depend on the machine's time zone.
  const at = (y: number, m: number, d: number, h: number, min = 0) => new Date(y, m - 1, d, h, min).toISOString()
  const now = new Date(2026, 2, 20, 18, 0)
  const sessions = [
    { startedAt: at(2026, 3, 20, 10), seconds: 3600 },
    { startedAt: at(2026, 3, 19, 23, 30), seconds: 3600 },
    { startedAt: at(2026, 3, 10, 9), seconds: 1800 },
    { startedAt: at(2026, 1, 5, 9), seconds: 7200 }
  ]
  it('totals each day and splits a session that runs past midnight', () => {
    const days = dailyTotals(sessions, 14, now)
    expect(days).toHaveLength(14)
    expect(days[13]?.seconds).toBe(3600 + 1800)
    expect(days[12]?.seconds).toBe(1800)
    expect(days[13]?.sessions).toBe(1)
    expect(days[12]?.sessions).toBe(1)
    expect(days[3]?.seconds).toBe(1800)
    expect(days.reduce((n, d) => n + d.seconds, 0)).toBe(3600 + 3600 + 1800)
  })
  it('summarises the week, the average and the longest session', () => {
    const s = summarizeActivity(sessions, now)
    expect(s.weekSeconds).toBe(7200)
    expect(s.previousWeekSeconds).toBe(1800)
    expect(s.recentCount).toBe(3)
    expect(s.averageSeconds).toBe(3000)
    expect(s.longestSeconds).toBe(7200)
    expect(s.activeDays).toBe(3)
    expect(summarizeActivity([], now).averageSeconds).toBe(0)
  })
  it('formats lengths and picks clean axis ticks', () => {
    expect(formatDuration(0)).toBe('none')
    expect(formatDuration(20)).toBe('under a minute')
    expect(formatDuration(45 * 60)).toBe('45 min')
    expect(formatDuration(125 * 60)).toBe('2 h 05 min')
    expect(timeAxis(2.4 * 3600)).toEqual({ top: 3 * 3600, ticks: [0, 3600, 7200, 10800], unit: 'h' })
    expect(timeAxis(7.5 * 3600).ticks).toEqual([0, 3 * 3600, 6 * 3600, 9 * 3600])
    expect(timeAxis(25 * 60)).toEqual({ top: 30 * 60, ticks: [0, 600, 1200, 1800], unit: 'min' })
  })
})
