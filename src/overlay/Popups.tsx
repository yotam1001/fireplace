import { useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { api } from '../api'
import { Icon } from '../components/ui'
import { achievementIconUrl } from '../lib/media'
import { isRare } from '../lib/achievements'
import type { AchievementPopup, PopupCorner } from '../types'

// The window shown over the game. It takes the pop-ups waiting for it, shows them one at a time
// in the chosen corner, plays each one's chime as it arrives, and says when it has nothing left
// (Rust then closes it). It can never be clicked or focused: Rust makes it ignore the mouse.

/** How long each kind stays on screen. */
const SHOW_MS: Record<AchievementPopup['kind'], number> = { unlock: 5000, progress: 4000, complete: 6000 }
/** The leaving animation (matches overlay.css). */
const LEAVE_MS = 260

/** In a plain browser (development), example pop-ups stand in for the backend: one of each kind, each in another corner. */
const DEMO = !('__TAURI_INTERNALS__' in window)
/** `?all`: every example at once and still, for screenshots. */
const DEMO_ALL = DEMO && new URLSearchParams(location.search).has('all')

function demoPopups(): AchievementPopup[] {
  const base = { gameId: '', gameName: 'Glimmerwood', appId: null, sound: null }
  const a = (name: string, globalPercent: number, progress: { current: number; max: number } | null) => ({
    id: name, name, description: '', hidden: false, unlocked: !progress, unlockedAt: null, globalPercent, progress
  })
  const corners: PopupCorner[] = ['bottomRight', 'bottomLeft', 'topRight', 'topLeft']
  const popups: Omit<AchievementPopup, 'corner'>[] = [
    { ...base, id: 1, kind: 'unlock', achievement: a('Kindling', 31, null) },
    { ...base, id: 2, kind: 'unlock', achievement: a('The Long Way Round Through the Old Mill', 4.2, null) },
    { ...base, id: 3, kind: 'progress', achievement: a('Long Night', 31, { current: 5, max: 10 }) },
    { ...base, id: 4, kind: 'complete', achievement: null }
  ]
  return popups.map((p, i) => ({ ...p, corner: corners[i] as PopupCorner }))
}

function IconTile({ popup }: { popup: AchievementPopup }) {
  const [failed, setFailed] = useState(false)
  const a = popup.achievement
  if (popup.kind === 'complete' || !a) {
    return (
      <span className="pop-medal" aria-hidden="true">
        <Icon name="trophy" size={26} />
      </span>
    )
  }
  const src = popup.gameId && !failed ? achievementIconUrl(popup.gameId, a.id, a.unlocked, popup.appId) : null
  return <span className="pop-icon" aria-hidden="true">{src ? <img src={src} alt="" onError={() => setFailed(true)} draggable={false} /> : <Icon name="trophy" size={24} />}</span>
}

function Card({ popup, leaving }: { popup: AchievementPopup; leaving: boolean }) {
  const a = popup.achievement
  const progress = popup.kind === 'progress' && a?.progress && a.progress.max > 0 ? a.progress : null
  const rare = popup.kind === 'unlock' && isRare(a?.globalPercent ?? null)
  const kicker = popup.kind === 'complete' ? 'Every achievement earned!' : progress ? 'Achievement Progress' : 'Achievement Unlocked!'
  const title = popup.kind === 'complete' ? popup.gameName : (a?.name ?? '')
  const top = popup.corner === 'topLeft' || popup.corner === 'topRight'
  return (
    <div className={`pop pop-${popup.kind} at-${popup.corner}${top ? ' from-top' : ''}${rare ? ' is-rare' : ''}${leaving ? ' is-leaving' : ''}${DEMO_ALL ? ' is-still' : ''}`} role="status">
      <IconTile popup={popup} />
      <div className="pop-text">
        <span className="pop-kicker">{kicker}</span>
        <strong className={`pop-title${progress ? ' is-one-line' : ''}`}>{title}</strong>
        {progress && (
          <span className="pop-foot">
            <span className="pop-bar" aria-hidden="true">
              <span style={{ width: `${Math.max(2, Math.min(100, (progress.current / progress.max) * 100))}%` }} />
            </span>
            <span className="pop-count">
              {progress.current.toLocaleString()} / {progress.max.toLocaleString()}
            </span>
          </span>
        )}
      </div>
    </div>
  )
}

export function Popups() {
  const queue = useRef<AchievementPopup[]>([])
  const busy = useRef(false)
  const [current, setCurrent] = useState<AchievementPopup | null>(null)
  const [leaving, setLeaving] = useState(false)

  useEffect(() => {
    if (DEMO_ALL) return
    let alive = true
    // The last pop-up shown: Rust closes the window only if nothing newer was handed to it since.
    let lastShown = 0
    const timers = new Set<number>()
    const later = (fn: () => void, ms: number) => {
      const timer = window.setTimeout(() => {
        timers.delete(timer)
        fn()
      }, ms)
      timers.add(timer)
    }

    const next = () => {
      if (!alive) return
      const popup = queue.current.shift()
      if (!popup) {
        busy.current = false
        setCurrent(null)
        if (DEMO) later(() => take(demoPopups()), 800)
        else void api.popupsDone(lastShown).catch(() => {})
        return
      }
      busy.current = true
      lastShown = Math.max(lastShown, popup.id)
      setLeaving(false)
      setCurrent(popup)
      if (popup.sound && !DEMO) void api.playChime(popup.sound).catch(() => {})
      later(() => setLeaving(true), SHOW_MS[popup.kind])
      later(next, SHOW_MS[popup.kind] + LEAVE_MS)
    }
    const take = (popups: AchievementPopup[]) => {
      queue.current.push(...popups)
      if (!busy.current) next()
    }

    if (DEMO) {
      take(demoPopups())
      return () => {
        alive = false
        timers.forEach(clearTimeout)
      }
    }
    const pull = () => void api.takePopups().then(take, () => {})
    // Listen first, then take: a pop-up queued while the page loaded is taken either way.
    const stop = listen('popups-waiting', pull)
    void stop.then(pull)
    return () => {
      alive = false
      timers.forEach(clearTimeout)
      void stop.then((f) => f())
    }
  }, [])

  if (DEMO_ALL) {
    return (
      <div className="stage">
        {demoPopups().map((p) => (
          <Card key={p.id} popup={p} leaving={false} />
        ))}
      </div>
    )
  }
  return <div className="stage">{current && <Card key={current.id} popup={current} leaving={leaving} />}</div>
}
