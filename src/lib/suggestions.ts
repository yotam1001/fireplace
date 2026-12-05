import { useEffect, useState } from 'react'
import { api } from '../api'
import type { Confidence, Game, SaveSuggestion } from '../types'

/** What the confidence means to a player, in words. */
export function confidenceLabel(c: Confidence): string {
  return c === 'high' ? 'Sure match' : c === 'medium' ? 'Likely' : 'Possible'
}

/** Where a suggestion came from, in words: "GSE emulator folder", "Named like the game". */
export function sourceLabel(s: SaveSuggestion): string {
  switch (s.kind) {
    case 'emulator':
      return `${s.origin} emulator folder`
    case 'portable':
      return 'Emulator saves in the game folder'
    case 'gameFolder':
      return 'Next to the game'
    default:
      return 'Named like the game'
  }
}

/** Best first: by score, then by confidence. The backend already sorts; this keeps the UI honest if it ever does not. */
export function rankSuggestions(list: SaveSuggestion[]): SaveSuggestion[] {
  const weight: Record<Confidence, number> = { high: 2, medium: 1, low: 0 }
  return [...list].sort((a, b) => b.score - a.score || weight[b.confidence] - weight[a.confidence] || a.path.localeCompare(b.path))
}

/** Good enough to offer in "Use the N suggested folders": anything but a mere possibility. Still applied only on the user's click. */
export function isConfident(s: SaveSuggestion | undefined): s is SaveSuggestion {
  return Boolean(s) && s!.confidence !== 'low'
}

/**
 * A path split into pieces that may wrap only after a separator, so a long path breaks between folders and never
 * inside a folder's name. The leading `%TOKEN%` stays whole.
 */
export function pathPieces(path: string): string[] {
  const parts = path.split('\\')
  return parts.map((p, i) => (i < parts.length - 1 ? `${p}\\` : p)).filter((p) => p !== '')
}

// ---- fetching -------------------------------------------------------------------------

/** Suggestions already fetched, by game. A game's key changes when its name or executable does. */
const cache = new Map<string, SaveSuggestion[]>()
const keyOf = (g: Game) => `${g.id}|${g.exePath}|${g.name}`

/** Drop what is known about a game, e.g. after its folders were set. */
export function forgetSuggestions(id: string): void {
  for (const k of cache.keys()) if (k.startsWith(`${id}|`)) cache.delete(k)
}

/**
 * Save-folder suggestions for each of `games` (best first), fetched a few at a time and kept for the session.
 * `null` for a game still being looked at. Games with save folders already are skipped.
 */
export function useSuggestions(games: Game[]): Record<string, SaveSuggestion[] | null> {
  const wanted = games.filter((g) => g.saveFolders.length === 0)
  const signature = wanted.map(keyOf).join('\n')
  const [found, setFound] = useState<Record<string, SaveSuggestion[]>>(() => {
    const out: Record<string, SaveSuggestion[]> = {}
    for (const g of wanted) {
      const hit = cache.get(keyOf(g))
      if (hit) out[g.id] = hit
    }
    return out
  })

  useEffect(() => {
    let alive = true
    const queue = wanted.filter((g) => !cache.has(keyOf(g)))
    // Already known ones show at once.
    setFound((prev) => {
      const next = { ...prev }
      for (const g of wanted) {
        const hit = cache.get(keyOf(g))
        if (hit) next[g.id] = hit
      }
      return next
    })
    const worker = async () => {
      for (let g = queue.shift(); g && alive; g = queue.shift()) {
        let list: SaveSuggestion[] = []
        try {
          list = rankSuggestions(await api.suggestSaveFolders(g.id))
        } catch {
          // Nothing found for this one; the row offers "Set up" instead.
        }
        cache.set(keyOf(g), list)
        const id = g.id
        if (alive) setFound((prev) => ({ ...prev, [id]: list }))
      }
    }
    void Promise.all([worker(), worker(), worker()])
    return () => {
      alive = false
    }
  }, [signature]) // eslint-disable-line react-hooks/exhaustive-deps

  const out: Record<string, SaveSuggestion[] | null> = {}
  for (const g of wanted) out[g.id] = found[g.id] ?? null
  return out
}

/**
 * Apply each game's best suggestion, one game at a time. Only called from a button the user pressed.
 * Resolves with how many were set and the problems, by game name.
 */
export async function applySuggestions(picks: { game: Game; suggestion: SaveSuggestion }[], onStep?: (done: number) => void): Promise<{ applied: number; problems: string[] }> {
  let applied = 0
  const problems: string[] = []
  for (const [i, { game, suggestion }] of picks.entries()) {
    onStep?.(i)
    try {
      await api.updateGame(game.id, { saveFolders: [suggestion.path] })
      forgetSuggestions(game.id)
      applied++
    } catch (e) {
      problems.push(`${game.name}: ${typeof e === 'string' ? e : e instanceof Error ? e.message : 'could not be set'}`)
    }
  }
  return { applied, problems }
}

/** The button that applies every confident suggestion at once. */
export function applyAllLabel(count: number): string {
  return count === 1 ? 'Use the suggested folder' : `Use the ${count} suggested folders`
}
