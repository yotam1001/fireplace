import { describe, expect, it } from 'vitest'
import type { Game } from '../types'
import { sidebarItems, type Item } from './Sidebar'

const game = (id: string, name: string, favorite = false): Game => ({
  id, name, favorite, exePath: `D:\Games\${name}\${name}.exe`, args: '', cwd: '', coverFile: '', saveFolders: [], backupKey: id,
  addedAt: '2026-01-01T00:00:00Z', lastPlayedAt: null, playtimeSeconds: 0, lastBackup: null, artwork: null, pendingUploads: 0, artworkChecked: true, achievements: null, steamApp: null, launchProfiles: [], preLaunch: null
})
// Sorted by name, as the app hands them over.
const games = [game('a', 'Ashen'), game('b', 'Brine', true), game('c', 'Cinder'), game('d', 'Dusk', true)]
const rows = (items: Item[]) => items.map((it) => (it.kind === 'head' ? `# ${it.label}${it.count === undefined ? '' : ` ${it.count}`}` : `${it.game.name}${it.running ? ' (running)' : ''}`))

describe('sidebarItems', () => {
  it('lists every game once under "All games", favourites first, with no favourites group', () => {
    expect(rows(sidebarItems(games, '', []))).toEqual(['# All games 4', 'Brine', 'Dusk', 'Ashen', 'Cinder'])
  })
  it('adds running games as a shortcut above, and marks them in "All games" too', () => {
    expect(rows(sidebarItems(games, '', ['c', 'b']))).toEqual(['# Running now', 'Brine (running)', 'Cinder (running)', '# All games 4', 'Brine (running)', 'Dusk', 'Ashen', 'Cinder (running)'])
  })
  it('gives every row a key of its own', () => {
    const keys = sidebarItems(games, '', ['b']).flatMap((it) => (it.kind === 'game' ? [it.key] : []))
    expect(new Set(keys).size).toBe(keys.length)
  })
  it('shows only matches while searching, favourites still first', () => {
    expect(rows(sidebarItems(games, 'n', ['a']))).toEqual(['# Matches 3', 'Brine', 'Ashen (running)', 'Cinder'])
    expect(sidebarItems(games, 'zzz', [])).toEqual([])
  })
})
