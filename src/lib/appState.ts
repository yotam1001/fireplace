import { useEffect, useState } from 'react'
import { api, errorText } from '../api'
import type { AppState, GamesChanged, StatusChanged } from '../types'
import { recordUnlock } from './achievementStore'
import { shareUnchanged } from './library'
import { recordProgress } from './progress'

// The app's state as the interface holds it. The backend sends the whole state once (`get_state`)
// and after that only what changed: `games-changed` (games that changed, whole; ids removed; the
// order when it changed) and `status-changed` (everything that is not a game). Each event carries a
// `seq` one higher than the last. Events are applied in that order; one that is missing (a gap), or
// one that cannot be applied, means the whole state is asked for again.

export type Change = { kind: 'games'; change: GamesChanged } | { kind: 'status'; change: StatusChanged }

/**
 * One change applied to a state. Games that did not change keep their object, so only what changed
 * re-renders. `null` when the change does not fit the state (it names a game the state lacks and
 * gives no order to place it by): the caller should fetch the whole state.
 */
export function applyChange(state: AppState, c: Change): AppState | null {
  if (c.kind === 'status') return { ...c.change, games: state.games }
  const { upserts, removed, order, seq } = c.change
  const gone = new Set(removed)
  const changed = new Map(upserts.map((g) => [g.id, g]))
  if (order) {
    const byId = new Map(state.games.map((g) => [g.id, g]))
    const games = order.map((id) => changed.get(id) ?? byId.get(id))
    if (games.some((g) => g === undefined)) return null
    return { ...state, games: games as AppState['games'], seq }
  }
  const known = new Set(state.games.map((g) => g.id))
  if (upserts.some((g) => !known.has(g.id))) return null
  const games = state.games.filter((g) => !gone.has(g.id)).map((g) => changed.get(g.id) ?? g)
  return { ...state, games, seq }
}

/** Keeps a state up to date from the events, in order, fetching it whole at the start and on a gap. */
export class StateSync {
  private state: AppState | null = null
  private waiting: Change[] = []
  private fetching = false

  constructor(
    private readonly fetchState: () => Promise<AppState>,
    private readonly publish: (state: AppState) => void,
    private readonly fail: (error: unknown) => void
  ) {}

  start(): void {
    void this.resync()
  }

  receive(c: Change): void {
    if (!this.state || this.fetching) {
      this.waiting.push(c)
      return
    }
    this.apply(c)
  }

  private apply(c: Change): void {
    const state = this.state
    if (!state) return
    // Already part of the state (sent before the state was fetched).
    if (c.change.seq <= state.seq) return
    if (c.change.seq !== state.seq + 1) {
      void this.resync()
      return
    }
    const next = applyChange(state, c)
    if (!next) {
      void this.resync()
      return
    }
    this.state = next
    this.publish(next)
  }

  private async resync(): Promise<void> {
    if (this.fetching) return
    this.fetching = true
    try {
      const fresh = await this.fetchState()
      this.state = shareUnchanged(this.state, fresh)
      this.fetching = false
      this.publish(this.state)
      // What arrived meanwhile, in order; anything the fresh state already includes is skipped.
      const queued = this.waiting.sort((a, b) => a.change.seq - b.change.seq)
      this.waiting = []
      for (const c of queued) {
        if (this.fetching) {
          this.waiting.push(c)
          continue
        }
        this.apply(c)
      }
    } catch (e) {
      this.fetching = false
      this.fail(e)
    }
  }
}

/** The app's state, kept current. Also starts the progress and achievement-unlock listeners. */
export function useAppState(): { state: AppState | null; error: string | null } {
  const [state, setState] = useState<AppState | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let alive = true
    const unlisten: (() => void)[] = []
    const keep = (fn: () => void) => {
      if (alive) unlisten.push(fn)
      else fn()
    }
    const sync = new StateSync(
      api.getState,
      (next) => alive && setState(next),
      (e) => alive && setError(errorText(e))
    )
    // Listening starts before the state is fetched, so nothing between the two is missed.
    const listening = Promise.all([
      api.onGamesChanged((change) => sync.receive({ kind: 'games', change })).then(keep),
      api.onStatusChanged((change) => sync.receive({ kind: 'status', change })).then(keep)
    ])
    listening.then(() => alive && sync.start()).catch((e) => alive && setError(errorText(e)))
    // Progress is a convenience: if the event is unavailable the bars simply stay indeterminate.
    api.onProgress(recordProgress).then(keep).catch(() => undefined)
    // An achievement earned while a game runs: announced as a toast and shown on the open page.
    api.onAchievementUnlocked(recordUnlock).then(keep).catch(() => undefined)
    return () => {
      alive = false
      unlisten.forEach((fn) => fn())
    }
  }, [])
  return { state, error }
}
