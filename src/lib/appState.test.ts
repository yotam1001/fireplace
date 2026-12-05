import { describe, expect, it, vi } from 'vitest'
import type { AppState, Game } from '../types'
import { applyChange, StateSync, type Change } from './appState'

vi.mock('../api', () => ({ api: {}, errorText: String }))

const game = (id: string, over: Partial<Game> = {}): Game => ({
  id, name: id, exePath: `D:\\Games\\${id}\\${id}.exe`, args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: id,
  addedAt: '2026-01-01T00:00:00Z', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, favorite: false, pendingUploads: 0, artworkChecked: true, achievements: null, steamApp: null, launchProfiles: [], preLaunch: null, ...over
})
const state = (games: Game[], seq: number, over: Partial<AppState> = {}): AppState => ({
  games, running: [], uploading: [], runningSince: {}, queueBytes: 0, queueWarning: null, notices: [], busy: [], pendingUploads: 0, destinationReady: true, seq,
  settings: { destination: 'gdrive', localFolder: '', retention: 10, autoBackupOnExit: true, gdriveClientId: '', gdriveRootFolder: 'GameSaves', gdriveAccountEmail: '', autoArtwork: true, achievements: true, autoUpdateCheck: true, sessionBackups: false, sessionBackupMinutes: 30 },
  drive: { hasClientId: true, hasClientSecret: true, connected: true, needsReconnect: false, problem: null, accountEmail: '', connecting: false },
  ...over
})
const games = (seq: number, upserts: Game[], removed: string[] = [], order?: string[]): Change => ({ kind: 'games', change: { seq, upserts, removed, order } })
const status = (seq: number, busy: string[]): Change => {
  const { games: _games, ...rest } = state([], seq, { busy })
  return { kind: 'status', change: rest }
}

describe('applyChange', () => {
  it('replaces only the games that changed and keeps the rest as they were', () => {
    const a = game('a')
    const b = game('b')
    const next = applyChange(state([a, b], 4), games(5, [game('b', { favorite: true })]))
    expect(next?.seq).toBe(5)
    expect(next?.games[0]).toBe(a)
    expect(next?.games[1]?.favorite).toBe(true)
  })

  it('removes, adds and reorders by the order sent', () => {
    const [a, b] = [game('a'), game('b')]
    const next = applyChange(state([a, b], 1), games(2, [game('c')], ['a'], ['c', 'b']))
    expect(next?.games.map((g) => g.id)).toEqual(['c', 'b'])
    expect(next?.games[1]).toBe(b)
  })

  it('refuses a change it cannot place', () => {
    expect(applyChange(state([game('a')], 1), games(2, [game('new')]))).toBeNull()
    expect(applyChange(state([game('a')], 1), games(2, [], [], ['a', 'ghost']))).toBeNull()
  })

  it('takes the status whole and leaves the games alone', () => {
    const a = game('a')
    const before = state([a], 3)
    const next = applyChange(before, status(4, ['a']))
    expect(next?.busy).toEqual(['a'])
    expect(next?.seq).toBe(4)
    expect(next?.games).toBe(before.games)
  })
})

describe('StateSync', () => {
  const rig = (fetches: AppState[]) => {
    const published: AppState[] = []
    const fetch = vi.fn(async () => fetches.shift() as AppState)
    const sync = new StateSync(fetch, (s) => published.push(s), (e) => {
      throw e
    })
    return { sync, published, fetch, last: () => published[published.length - 1] as AppState }
  }
  const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

  it('applies events in order after the first fetch and skips ones the fetch already had', async () => {
    const r = rig([state([game('a')], 5)])
    // Arrives before the fetch answers: held, then judged by seq.
    r.sync.receive(games(5, [game('a', { name: 'old' })]))
    r.sync.receive(games(6, [game('a', { name: 'new' })]))
    r.sync.start()
    await settle()
    expect(r.last().games[0]?.name).toBe('new')
    expect(r.last().seq).toBe(6)
    r.sync.receive(status(7, ['a']))
    expect(r.last().busy).toEqual(['a'])
    expect(r.fetch).toHaveBeenCalledTimes(1)
  })

  it('fetches the whole state again on a gap', async () => {
    const r = rig([state([game('a')], 1), state([game('a'), game('b')], 9)])
    r.sync.start()
    await settle()
    r.sync.receive(games(3, [game('a', { favorite: true })]))
    await settle()
    expect(r.fetch).toHaveBeenCalledTimes(2)
    expect(r.last().seq).toBe(9)
    expect(r.last().games.map((g) => g.id)).toEqual(['a', 'b'])
    // Events from before the refetch are ignored; the next one applies.
    r.sync.receive(games(9, [game('a', { name: 'stale' })]))
    r.sync.receive(games(10, [game('b', { name: 'fresh' })]))
    expect(r.last().games.map((g) => g.name)).toEqual(['a', 'fresh'])
  })

  it('fetches again when a change cannot be placed', async () => {
    const r = rig([state([game('a')], 1), state([game('a'), game('z')], 2)])
    r.sync.start()
    await settle()
    r.sync.receive(games(2, [game('z')]))
    await settle()
    expect(r.fetch).toHaveBeenCalledTimes(2)
    expect(r.last().games.map((g) => g.id)).toEqual(['a', 'z'])
  })
})
