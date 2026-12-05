import { describe, expect, it, vi } from 'vitest'
import type { Achievement, AchievementList } from '../types'

const ach = (id: string, unlocked = false): Achievement => ({ id, name: id, description: '', hidden: false, unlocked, unlockedAt: unlocked ? '2026-01-01T00:00:00Z' : null, globalPercent: null, progress: null })
const list: AchievementList = { appId: 1, source: 'test', items: [ach('first'), ach('old', true)], error: null }

vi.mock('../api', () => ({ api: { refreshAchievements: async () => list }, errorText: String }))
const { FRESH_MS, isFreshUnlock, recordUnlock, refreshAchievements } = await import('./achievementStore')

describe('unlocks seen live', () => {
  it('marks an achievement that unlocks while its list is known, for a moment only', async () => {
    await refreshAchievements('g')
    recordUnlock({ gameId: 'g', achievement: ach('first') }, 1000)
    expect(isFreshUnlock('g', 'first', 1000 + FRESH_MS - 1)).toBe(true)
    expect(isFreshUnlock('g', 'first', 1000 + FRESH_MS)).toBe(false)
    // Once gone, it stays gone.
    expect(isFreshUnlock('g', 'first', 1001)).toBe(false)
  })

  it('marks it even when a newer list already had it, or the list is not loaded yet', async () => {
    // The game's state change can bring the list with the unlock in it before the event arrives.
    await refreshAchievements('g')
    recordUnlock({ gameId: 'g', achievement: ach('old') }, 5000)
    expect(isFreshUnlock('g', 'old', 5000)).toBe(true)
    recordUnlock({ gameId: 'other', achievement: ach('x') }, 5000)
    expect(isFreshUnlock('other', 'x', 5001)).toBe(true)
  })
})
