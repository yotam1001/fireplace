// Development only: invented achievements and play sessions for the mock backend.

import { hashName, seededRandom } from '../lib/art'
import type { Achievement, AchievementList, Session } from '../types'

interface Variant {
  count: number
  unlocked: number
  hidden?: number
  progress?: number
  source?: string | null
  /** Steam could not be reached: ids stand in for names, and there are no descriptions or rarity. */
  offline?: boolean
  /** Steam has the game but lists nothing. */
  none?: boolean
}

/** Which sample games have achievements, and in what state. Games not listed have no Steam data. */
export const ACHIEVEMENT_VARIANTS: Record<string, Variant> = {
  Lanternwake: { count: 32, unlocked: 12, hidden: 5, progress: 3, source: 'GSE Saves' },
  'Saltmarsh Cartographer': { count: 150, unlocked: 61, hidden: 12, progress: 6, source: 'GSE Saves' },
  'The Long Quiet Road': { count: 18, unlocked: 0, hidden: 2, source: 'Goldberg emulator' },
  'Vesper Circuit': { count: 24, unlocked: 24, hidden: 3, source: 'GSE Saves' },
  'Starless Harbor: Tidewatch': { count: 20, unlocked: 0, hidden: 2, source: null },
  'Ninefold Gate': { count: 28, unlocked: 9, source: 'GSE Saves', offline: true },
  'Owl Hours': { count: 9, unlocked: 4, progress: 1, source: 'GSE Saves' },
  'Cinder Rally ’87': { count: 40, unlocked: 9, hidden: 4, progress: 5, source: 'CODEX' },
  'Thornwood Almanac': { count: 0, unlocked: 0, none: true }
}

const VERBS = ['Light', 'Cross', 'Map', 'Outlast', 'Find', 'Mend', 'Chart', 'Wake', 'Carry', 'Follow', 'Unlock', 'Weather', 'Read', 'Tend', 'Reach', 'Salvage']
const THINGS = ['the Last Lantern', 'the Salt Flats', 'a Quiet Road', 'the Ninth Gate', 'the Night Shift', 'the Old Harbor', 'a Paper Moon', 'the Long Winter', 'the Undergrowth', 'the Glass Kiln', 'the Tide Tables', 'a Borrowed Map', 'the Signal Fire', 'the Low Valley', 'every Lighthouse', 'the First Frost']
const DESCRIPTIONS = [
  'Finish the chapter without resting at a fire.',
  'Discover every landmark in the region.',
  'Complete the story on any difficulty.',
  'Carry a single lantern from the first camp to the last.',
  'Find a path nobody marked on the map.',
  'Win ten rounds in a row.',
  'Collect every journal page.',
  'Return to the harbor after the storm.',
  'Reach the summit before dawn.',
  'Repair all of the broken signal towers.',
  'Spend an entire night in the marsh.',
  'Trade with every merchant at least once.'
]

export function mockAchievements(gameName: string, hasSteamMatch: boolean, appId: number | null): AchievementList {
  const v = ACHIEVEMENT_VARIANTS[gameName]
  if (!hasSteamMatch) return { appId: null, source: null, items: [], error: 'no Steam match' }
  if (!v || v.none) return { appId, source: null, items: [], error: 'Steam lists no achievements for this game.' }
  const r = seededRandom(hashName(`ach:${gameName}`))
  const used = new Set<string>()
  const items: Achievement[] = []
  for (let i = 0; i < v.count; i++) {
    let name = ''
    do name = `${VERBS[Math.floor(r() * VERBS.length)]} ${THINGS[Math.floor(r() * THINGS.length)]}${used.size >= VERBS.length * THINGS.length - 1 ? ` ${i}` : ''}`
    while (used.has(name))
    used.add(name)
    const unlocked = i < v.unlocked
    // Earlier in the list means earned longer ago; the last few unlocked are the recent ones.
    const daysAgo = unlocked ? Math.max(0, (v.unlocked - 1 - i) * (90 / Math.max(1, v.unlocked)) + r() * 2 - (i === v.unlocked - 1 ? 2 : 0)) : 0
    const hidden = i >= v.count - (v.hidden ?? 0) || (unlocked && i % 11 === 5)
    const withProgress = !unlocked && i >= v.unlocked && i < v.unlocked + (v.progress ?? 0)
    const max = [10, 25, 50, 100, 500, 1000][Math.floor(r() * 6)] as number
    const percent = Math.round((Math.pow(r(), 2.2) * 88 + 0.3) * 10) / 10
    const id = `ACH_${name.toUpperCase().replace(/[^A-Z0-9]+/g, '_')}`
    items.push({
      id,
      name: v.offline ? id : name,
      description: v.offline ? '' : hidden && !unlocked ? '' : (DESCRIPTIONS[Math.floor(r() * DESCRIPTIONS.length)] as string),
      hidden,
      unlocked,
      // One unlock in a dozen has no recorded time, as some unlock files leave it out.
      unlockedAt: unlocked && i % 12 !== 7 ? new Date(Date.now() - daysAgo * 86_400_000 - r() * 3_600_000).toISOString() : null,
      globalPercent: v.offline ? null : percent,
      progress: withProgress ? { current: Math.floor(max * (0.15 + r() * 0.8)), max } : null
    })
  }
  return {
    appId,
    source: v.source ?? null,
    items,
    error: v.offline ? 'Steam could not be reached, so achievement names, descriptions and rarity are not available yet. The ids below come from the unlock file.' : null
  }
}

/** Play sessions over the last couple of months, newest first, ending at the game's last-played time. */
export function mockSessions(gameName: string, lastPlayedAt: string | null, playtimeSeconds: number): Session[] {
  if (!lastPlayedAt || playtimeSeconds < 60) return []
  const r = seededRandom(hashName(`sessions:${gameName}`))
  const out: Session[] = []
  let at = Date.parse(lastPlayedAt)
  const horizon = Date.now() - 62 * 86_400_000
  const typical = Math.min(150, Math.max(20, playtimeSeconds / 3600)) * 60
  let budget = playtimeSeconds
  while (at > horizon && budget > 120 && out.length < 90) {
    const seconds = Math.round(Math.min(budget, typical * (0.3 + r() * 1.6)))
    out.push({ startedAt: new Date(at).toISOString(), seconds })
    budget -= seconds
    // Mostly a day or two apart, sometimes the same evening, now and then a week off.
    const gap = r() < 0.2 ? 0.12 + r() * 0.2 : r() < 0.85 ? 0.6 + r() * 2.2 : 5 + r() * 6
    at -= gap * 86_400_000
  }
  return out
}
