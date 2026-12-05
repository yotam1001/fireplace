import { describe, expect, it } from 'vitest'
import { artFor, hashName, mix, titleScale } from './art'
import { achievementsOn, activitySummary, appliedView, attentionCount, rowAlert, savesSummary, tabStop, cleanName, continueGames, describeFlush, destinationUsable, filterGames, gamesAfterContinue, gridFollowsContinue, showContinueRow, matchesQuery, relativeExe, saveHealth, searchGames, shareUnchanged, sortGames, visibleGames } from './library'
import { formatSession } from '../format'
import { groupAchievements, headline, headlineText, isRare, rarityLabel, unlockedLine } from './achievements'
import { dailyTotals, formatDuration, playedSessions, summarizeActivity, timeAxis } from './sessions'
import type { Achievement } from '../types'
import type { AppState, Game } from '../types'

const game = (over: Partial<Game>): Game => ({
  id: 'a', name: 'Alpha', exePath: 'D:\\Games\\Alpha\\Alpha.exe', args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: 'alpha',
  addedAt: '2026-01-01T00:00:00Z', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, favorite: false, pendingUploads: 0, artworkChecked: true, achievements: null, steamApp: null, launchProfiles: [], preLaunch: null, ...over
})
const state = (over: Partial<AppState> = {}): AppState => ({
  games: [], running: [], uploading: [], runningSince: {}, queueBytes: 0, queueWarning: null, notices: [], busy: [], pendingUploads: 0, destinationReady: true, seq: 0,
  settings: { destination: 'gdrive', localFolder: '', retention: 10, autoBackupOnExit: true, gdriveClientId: '', gdriveRootFolder: 'GameSaves', gdriveAccountEmail: '', autoArtwork: true, achievements: true, autoUpdateCheck: true, sessionBackups: false, sessionBackupMinutes: 30 },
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
    expect(filterGames(s.games, 'all', s).map((g) => g.id)).toEqual(['p', 'f'])
    expect(filterGames(s.games, 'unplayed', s).map((g) => g.id)).toEqual(['f'])
    expect(matchesQuery(played, 'road ni')).toBe(true)
    expect(matchesQuery(fresh, 'night')).toBe(false)
  })

  it('the 100% filter holds only games with the badge, not every game whose files are all earned', () => {
    const perfect = game({ id: 'p', achievements: { total: 3, unlocked: 3, updatedAt: '2026-03-01T00:00:00Z', completedAt: '2026-02-01T00:00:00Z' } })
    // All earned per the local file, but Steam's full list was never known: no badge.
    const unknown = game({ id: 'u', achievements: { total: 2, unlocked: 2, updatedAt: '2026-03-01T00:00:00Z' } })
    const partway = game({ id: 'w', achievements: { total: 9, unlocked: 4, updatedAt: '2026-03-01T00:00:00Z' } })
    const s = state({ games: [perfect, unknown, partway] })
    expect(filterGames(s.games, 'perfect', s).map((g) => g.id)).toEqual(['p'])
  })
})

describe('needs attention (one definition)', () => {
  const unset = game({ id: 'u' })
  const never = game({ id: 'n', saveFolders: ['C:\\s'] })
  const failed = game({ id: 'x', saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'error', message: 'Disk full', queueReason: null } })
  const queued = game({ id: 'q', saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'queued', message: '', queueReason: 'notSetUp' } })
  const ok = game({ id: 'o', saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'ok', message: 'Backed up.', queueReason: null } })
  const empty = game({ id: 'e', saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'skipped', message: 'No save files yet', queueReason: null } })
  const games = [unset, never, failed, queued, ok, empty]

  it('the Saves badge and the library filter agree, and count games not set up', () => {
    const s = state({ games })
    expect(attentionCount(games, s)).toBe(4)
    expect(filterGames(games, 'attention', s).map((g) => g.id)).toEqual(['u', 'n', 'x', 'q'])
    expect(attentionCount(games, s)).toBe(filterGames(games, 'attention', s).length)
    const off = state({ games, destinationReady: false })
    expect(attentionCount(games, off)).toBe(filterGames(games, 'attention', off).length)
  })

  it('sidebar dots and cover badges only mark real problems with that game', () => {
    const s = state()
    const dot = (g: Game, st: AppState) => rowAlert(saveHealth(g, st), destinationUsable(st))
    expect(dot(unset, s)).toBeNull()
    expect(dot(ok, s)).toBeNull()
    expect(dot(empty, s)).toBeNull()
    expect(dot(never, s)).toBe('warn')
    expect(dot(failed, s)).toBe('error')
    expect(dot(queued, s)).toBe('warn')
    // A cause the whole library shares is said once at the sidebar's foot, not on every row.
    const off = state({ destinationReady: false })
    expect(dot(never, off)).toBeNull()
    expect(dot(queued, off)).toBeNull()
    const expired = state({ drive: { ...s.drive, needsReconnect: true } })
    expect(dot(never, expired)).toBeNull()
  })
})

describe('Saves page lede', () => {
  it('adds up to the library, and its last two parts to the badge', () => {
    expect(savesSummary({ protected: 2, attention: 1, unset: 5 })).toBe('Of 8 games, 2 are backed up, 1 needs attention and 5 aren’t set up yet.')
    expect(savesSummary({ protected: 0, attention: 2, unset: 1 })).toBe('Of 3 games, 2 need attention and 1 isn’t set up yet.')
    expect(savesSummary({ protected: 3, attention: 0, unset: 0 })).toBe('All 3 games are backed up.')
    expect(savesSummary({ protected: 1, attention: 0, unset: 0 })).toBe('The game is backed up.')
    expect(savesSummary({ protected: 0, attention: 0, unset: 4 })).toMatch(/^No game has a save folder yet/)
    expect(savesSummary({ protected: 0, attention: 0, unset: 0 })).toMatch(/^Add a game/)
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
    // An 11-letter word with wide letters must step down so it never breaks mid-word.
    expect(titleScale('Glimmerwood')).toBe('s')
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
  it('orders as Steam does: unlocked newest first, then locked by global rate, hidden ones apart', () => {
    const groups = groupAchievements([...items, ach({ id: 'secret2', name: 'Secret 2', hidden: true, globalPercent: 12 }), ach({ id: 'found', name: 'Found', hidden: true, unlocked: true, unlockedAt: '2026-02-01T00:00:00Z' })])
    expect(groups.unlocked.map((a) => a.id)).toEqual(['new', 'found', 'old', 'notime'])
    // Most players first, whatever the progress; no figure goes last.
    expect(groups.locked.map((a) => a.id)).toEqual(['common', 'near', 'unknown'])
    expect(groups.hidden.map((a) => a.id)).toEqual(['secret2', 'secret'])
  })
  it('says how many are unlocked, rounding down, and keeps a kept badge from contradicting the count', () => {
    expect(headline({ unlocked: 3, total: 7 }, null)).toEqual({ unlocked: 3, total: 7, percent: 42, earnedBefore: false })
    expect(headlineText(headline({ unlocked: 199, total: 200 }, null))).toBe('You’ve unlocked 199/200 (99%)')
    expect(headline({ unlocked: 0, total: 0 }, null).percent).toBe(0)
    // The badge is kept but the unlock files are gone: Y/Y, earned before.
    const badge = { total: 15, unlocked: 0, updatedAt: '', completedAt: '2026-03-01T00:00:00Z' }
    expect(headline({ unlocked: 0, total: 15 }, badge)).toEqual({ unlocked: 15, total: 15, percent: 100, earnedBefore: true })
    // New achievements were added since (the backend then drops the badge): the real count.
    expect(headline({ unlocked: 15, total: 16 }, badge).earnedBefore).toBe(false)
    expect(headline({ unlocked: 15, total: 15 }, badge)).toEqual({ unlocked: 15, total: 15, percent: 100, earnedBefore: false })
  })
  it('describes rarity and when one was unlocked', () => {
    expect(rarityLabel(3.44)).toBe('3.4% of players')
    expect(rarityLabel(41.6)).toBe('42% of players')
    expect(rarityLabel(0.04)).toBe('Under 0.1% of players')
    expect(rarityLabel(null)).toBeNull()
    expect(isRare(9.9)).toBe(true)
    expect(isRare(10)).toBe(false)
    expect(unlockedLine(ach({ unlocked: true }))).toBe('Unlocked')
    expect(unlockedLine(ach({ unlocked: true, unlockedAt: '2026-03-01T21:41:00' }))).toMatch(/^Unlocked .*2026 @ .*41/)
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
  it('ignores launches that closed within a second, everywhere', () => {
    const blip = { startedAt: at(2026, 3, 20, 17, 55), seconds: 0 }
    const withBlip = [blip, ...sessions]
    expect(playedSessions(withBlip)).toEqual(sessions)
    expect(playedSessions([blip])).toEqual([])
    expect(dailyTotals(withBlip, 14, now)).toEqual(dailyTotals(sessions, 14, now))
    expect(summarizeActivity(withBlip, now)).toEqual(summarizeActivity(sessions, now))
  })
  it('formats lengths and picks clean axis ticks', () => {
    expect(formatDuration(0)).toBe('None')
    expect(formatDuration(20)).toBe('Under a minute')
    expect(formatDuration(45 * 60)).toBe('45 min')
    expect(formatDuration(125 * 60)).toBe('2 h 05 min')
    expect(timeAxis(2.4 * 3600)).toEqual({ top: 3 * 3600, ticks: [0, 3600, 7200, 10800], unit: 'h' })
    expect(timeAxis(7.5 * 3600).ticks).toEqual([0, 3 * 3600, 6 * 3600, 9 * 3600])
    expect(timeAxis(25 * 60)).toEqual({ top: 30 * 60, ticks: [0, 600, 1200, 1800], unit: 'min' })
  })
})

describe('library header', () => {
  const a = game({ id: 'a', name: 'A', lastPlayedAt: '2026-03-01T00:00:00Z' })
  const b = game({ id: 'b', name: 'B', lastPlayedAt: '2026-04-01T00:00:00Z' })
  const c = game({ id: 'c', name: 'C' })
  it('puts running games first, then recently played, and leaves out unplayed ones', () => {
    expect(continueGames([a, b, c], []).map((g) => g.id)).toEqual(['b', 'a'])
    expect(continueGames([a, b, c], ['a']).map((g) => g.id)).toEqual(['a', 'b'])
    expect(continueGames([a, b, c], ['c'], 2).map((g) => g.id)).toEqual(['c', 'b'])
  })
  it('shows the Continue row by default and hides it while searching or filtering', () => {
    const grid = { filter: 'all', sort: 'recent', reverse: false, layout: 'grid' } as const
    expect(showContinueRow(grid, '', 3, 20)).toBe(true)
    expect(showContinueRow({ ...grid, sort: 'name' }, '', 3, 20)).toBe(true)
    expect(showContinueRow({ ...grid, filter: 'favorites' }, '', 3, 20)).toBe(false)
    expect(showContinueRow(grid, 'ha', 3, 20)).toBe(false)
    expect(showContinueRow(grid, '', 0, 20)).toBe(false)
    // Every game fits in the row: the grid, already in that order, is enough.
    expect(showContinueRow(grid, '', 3, 3)).toBe(false)
    expect(showContinueRow({ ...grid, layout: 'list' }, '', 3, 3)).toBe(true)
  })
  it('lets the recently-played grid follow on from the Continue row instead of repeating it', () => {
    expect(gridFollowsContinue({ sort: 'recent', reverse: false, layout: 'grid' })).toBe(true)
    expect(gridFollowsContinue({ sort: 'recent', reverse: true, layout: 'grid' })).toBe(false)
    expect(gridFollowsContinue({ sort: 'name', reverse: false, layout: 'grid' })).toBe(false)
    expect(gridFollowsContinue({ sort: 'recent', reverse: false, layout: 'list' })).toBe(false)
    const a = game({ id: 'a' })
    const b = game({ id: 'b' })
    const c = game({ id: 'c' })
    expect(gamesAfterContinue([a, b, c], [b]).map((g) => g.id)).toEqual(['a', 'c'])
  })
  it('cleans release noise out of names without touching real titles', () => {
    expect(cleanName('Hollow Knight')).toBe('Hollow Knight')
    expect(cleanName("Baldur's Gate 3")).toBe("Baldur's Gate 3")
    expect(cleanName('Hades [FitGirl Repack]')).toBe('Hades')
    expect(cleanName('Dead Cells v1.20.3 (GOG)')).toBe('Dead Cells')
    expect(cleanName('Outer.Wilds-CODEX')).toBe('Outer Wilds')
    expect(cleanName('Stardew_Valley')).toBe('Stardew Valley')
    expect(cleanName('Half-Life 2: Episode One')).toBe('Half-Life 2: Episode One')
    expect(cleanName('S.T.A.L.K.E.R. 2')).toBe('S.T.A.L.K.E.R. 2')
    expect(cleanName('[Repack]')).toBe('[Repack]')
  })
})

describe('background activity', () => {
  const up = game({ id: 'u', name: 'Up' })
  const wait = game({ id: 'w', name: 'Wait', pendingUploads: 2 })
  const bad = game({ id: 'b', name: 'Bad', saveFolders: ['C:\\s'], lastBackup: { at: '2026-01-02T00:00:00Z', state: 'error', message: 'Disk full', queueReason: null } })
  it('sorts games into working, waiting and failed', () => {
    const a = activitySummary(state({ games: [up, wait, bad], uploading: ['u'], pendingUploads: 3 }))
    expect(a.active.map((g) => g.id)).toEqual(['u'])
    expect(a.waiting.map((g) => g.id)).toEqual(['w'])
    expect(a.failed.map((g) => g.id)).toEqual(['b'])
    expect(a.pending).toBe(3)
    // A game being uploaded is not also listed as waiting.
    expect(activitySummary(state({ games: [wait], uploading: ['w'] })).waiting).toEqual([])
  })
  it('describes a retry', () => {
    const base = { uploaded: 0, remaining: 0, error: null, needsReconnect: false, failures: [], uploadedKeys: [], skippedBusy: 0 }
    expect(describeFlush({ ...base, uploaded: 2, remaining: 1 }, true)).toEqual({ kind: 'ok', text: 'Uploaded 2 waiting backups. 1 still waiting.' })
    expect(describeFlush({ ...base, error: 'Not connected' }, false).kind).toBe('info')
    expect(describeFlush({ ...base, error: 'Offline' }, true).kind).toBe('error')
    expect(describeFlush({ ...base, failures: [{ gameId: 'w', gameKey: 'wait', message: 'Quota' }] }, true, () => 'Wait').text).toContain('Wait: Quota')
  })
})

describe('Drive client ID check', () => {
  it('accepts a real-looking ID and explains the usual mistakes', async () => {
    const { checkClientId } = await import('./drive')
    expect(checkClientId('')).toBeNull()
    expect(checkClientId('1234567890-abc123def.apps.googleusercontent.com')).toBeNull()
    expect(checkClientId(' 1234567890-abc123def.apps.googleusercontent.com ')).toBeNull()
    expect(checkClientId('GOCSPX-abcdef')).toContain('client secret')
    expect(checkClientId('1234 567890-abc.apps.googleusercontent.com')).toContain('no spaces')
    expect(checkClientId('my-project-123')).toContain('does not look like')
  })
})

describe('roving focus', () => {
  it('keeps the Tab stop on the last focused item while it is rendered', () => {
    expect(tabStop(5, 0, 12)).toBe(5)
    expect(tabStop(0, 0, 12)).toBe(0)
  })
  it('falls back to the first rendered item when it scrolled out of the window', () => {
    expect(tabStop(2, 24, 48)).toBe(24)
    expect(tabStop(60, 24, 48)).toBe(24)
    expect(tabStop(48, 24, 48)).toBe(24)
  })
})

describe('searchGames', () => {
  const lib = ['Ashen Vigil', 'Brass Lantern', 'Lanternwake', 'Saltmarsh Cartographer', 'The Lantern Keeper'].map((name, i) => game({ id: `g${i}`, name }))
  const names = (q: string, limit?: number) => searchGames(lib, q, limit).map((g) => g.name)

  it('puts names that start with the query first, then word starts, then any match', () => {
    expect(names('lantern')).toEqual(['Lanternwake', 'Brass Lantern', 'The Lantern Keeper'])
    expect(names('ar')).toEqual(['Saltmarsh Cartographer'])
    expect(names('a')).toEqual(['Ashen Vigil', 'Brass Lantern', 'Lanternwake', 'Saltmarsh Cartographer', 'The Lantern Keeper'])
  })
  it('needs every word, ignores case and spacing, and stops at the limit', () => {
    expect(names('  LANTERN   keep ')).toEqual(['The Lantern Keeper'])
    expect(names('lantern', 2)).toEqual(['Lanternwake', 'Brass Lantern'])
    expect(names('')).toEqual([])
    expect(names('   ')).toEqual([])
    expect(names('zzz')).toEqual([])
  })
})

describe('achievements turned off', () => {
  const perfect = game({ id: 'p', name: 'Perfect', lastPlayedAt: '2026-01-02T00:00:00Z', achievements: { unlocked: 3, total: 3, completedAt: '2026-01-02T00:00:00Z', updatedAt: '2026-01-02T00:00:00Z' } as Game['achievements'] })
  const other = game({ id: 'o', name: 'Other', lastPlayedAt: '2026-03-01T00:00:00Z' })
  const off = state({ games: [perfect, other], settings: { ...state().settings, achievements: false } })
  it('is read from the setting alone, whatever the games still carry', () => {
    expect(achievementsOn(state())).toBe(true)
    expect(achievementsOn(off)).toBe(false)
  })
  it('drops a saved 100% filter and Achievements sort back to the defaults', () => {
    expect(appliedView({ filter: 'perfect', sort: 'achievements', reverse: true }, false)).toEqual({ filter: 'all', sort: 'recent', reverse: true })
    expect(appliedView({ filter: 'favorites', sort: 'name' }, false)).toEqual({ filter: 'favorites', sort: 'name' })
    expect(appliedView({ filter: 'perfect', sort: 'achievements' }, true)).toEqual({ filter: 'perfect', sort: 'achievements' })
  })
  it('shows the whole library in its usual order, not just the 100% games', () => {
    expect(visibleGames(off.games, off, { filter: 'perfect', sort: 'achievements', reverse: false }, '').map((g) => g.id)).toEqual(['o', 'p'])
    const on = { ...off, settings: { ...off.settings, achievements: true } }
    expect(visibleGames(on.games, on, { filter: 'perfect', sort: 'achievements', reverse: false }, '').map((g) => g.id)).toEqual(['p'])
  })
})
