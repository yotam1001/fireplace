import { describe, expect, it } from 'vitest'
import type { Game } from '../types'
import { badgesEarned, cleanName, cleanProfile, experience, isUnlocked, levelOf, profileStats, recentlyPlayed, sceneGames } from './profile'

const game = (over: Partial<Game>): Game => ({ id: 'g', name: 'G', exePath: '', args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: '', addedAt: '', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, favorite: false, achievements: null, pendingUploads: 0, artworkChecked: true, steamApp: null, launchProfiles: [], preLaunch: null, ...over })

describe('profile', () => {
  it('keeps a name to one clean line', () => {
    expect(cleanName('  Ash\n  Walker\u0007 ')).toBe('Ash Walker')
    expect(Array.from(cleanName('x'.repeat(80)))).toHaveLength(32)
  })

  it('puts unknown or broken stored values back to their defaults', () => {
    const p = cleanProfile({ name: 'Yo', frame: 'bogus', theme: 'moss', avatar: { kind: 'game', gameId: '' }, background: { kind: 'game', gameId: 'abc' }, featuredBadge: 'nope' })
    expect(p).toMatchObject({ name: 'Yo', frame: 'hearth', theme: 'moss', avatar: { kind: 'monogram' }, background: { kind: 'game', gameId: 'abc' }, featuredBadge: null })
    expect(cleanProfile('junk').name).toBe('')
    // The header is made from the games played unless the plain wash was picked.
    expect(cleanProfile({}).background).toEqual({ kind: 'games' })
    expect(cleanProfile({ background: { kind: 'theme' } }).background).toEqual({ kind: 'games' })
    expect(cleanProfile({ background: { kind: 'wash' } }).background).toEqual({ kind: 'wash' })
  })

  it('builds the header from the most played games that have art', () => {
    const art = { source: 'steam', appId: 1, name: 'x', cover: true, hero: true, logo: false, icon: false, rev: '1' } as Game['artwork']
    const games = [
      game({ id: 'unplayed', artwork: art }),
      game({ id: 'little', playtimeSeconds: 60, lastPlayedAt: '2026-03-01T00:00:00Z', artwork: art }),
      game({ id: 'lots', playtimeSeconds: 9000, lastPlayedAt: '2026-01-01T00:00:00Z', artwork: art }),
      game({ id: 'no-art', playtimeSeconds: 99999, lastPlayedAt: '2026-02-01T00:00:00Z' }),
      game({ id: 'own-cover', playtimeSeconds: 500, coverFile: 'c.png' })
    ]
    expect(sceneGames(games, 5).map((g) => g.id)).toEqual(['lots', 'own-cover', 'little'])
    expect(sceneGames(games, 1).map((g) => g.id)).toEqual(['lots'])
    expect(recentlyPlayed(games, 2).map((g) => g.id)).toEqual(['little', 'no-art'])
  })

  it('keeps only a real picture as the photo avatar', () => {
    const png = 'data:image/png;base64,iVBORw0KGgo='
    expect(cleanProfile({ name: 'A', avatar: { kind: 'photo' }, photo: png })).toMatchObject({ avatar: { kind: 'photo' }, photo: png })
    expect(cleanProfile({ name: 'A', avatar: { kind: 'photo' }, photo: 'javascript:alert(1)' })).toMatchObject({ avatar: { kind: 'monogram' }, photo: null })
    expect(cleanProfile({ name: 'A', avatar: { kind: 'photo' }, photo: 'data:image/svg+xml;base64,PHN2Zz4=' }).photo).toBeNull()
    expect(cleanProfile({ name: 'A', avatar: { kind: 'monogram' }, photo: png }).photo).toBe(png)
  })

  it('levels up 100 XP at a time, then 200 from level 10', () => {
    expect(levelOf(0)).toEqual({ level: 0, into: 0, need: 100 })
    expect(levelOf(250)).toEqual({ level: 2, into: 50, need: 100 })
    expect(levelOf(1000)).toEqual({ level: 10, into: 0, need: 200 })
    expect(levelOf(1199).level).toBe(10)
  })

  it('works stats, badges and unlocks out of the library', () => {
    const games = [
      game({ id: 'a', playtimeSeconds: 60 * 3600, lastPlayedAt: '2026-01-01T00:00:00Z', achievements: { total: 10, unlocked: 10, updatedAt: '', completedAt: '2026-01-02T00:00:00Z' } }),
      game({ id: 'b', achievements: { total: 20, unlocked: 2, updatedAt: '' } })
    ]
    const s = profileStats(games)
    expect(s).toMatchObject({ games: 2, played: 1, achievements: 12, perfect: 1, longestSeconds: 60 * 3600 })
    const ids = badgesEarned(s).map((b) => b.id)
    expect(ids).toEqual(expect.arrayContaining(['first-light', 'hours-1', 'achiever-1', 'perfect-1', 'devoted']))
    expect(ids).not.toContain('hours-2')
    expect(isUnlocked({ badge: 'perfect-1' }, badgesEarned(s))).toBe(true)
    expect(isUnlocked({ badge: 'hours-2' }, badgesEarned(s))).toBe(false)
    expect(experience(s)).toBeGreaterThan(0)
  })
})
