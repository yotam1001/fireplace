import { useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { api } from '../api'
import { Icon } from '../components/ui'
import { achievementIconUrl } from '../lib/media'
import { rarityLabel } from '../lib/achievements'
import type { AchievementPopup } from '../types'

// The window shown over the game. It takes the pop-ups waiting for it, shows them one at a time
// in the corner, plays each one's chime as it arrives, and says when it has nothing left (Rust then
// closes it). It can never be clicked or focused: Rust makes it ignore the mouse.

/** How long each kind stays on screen. */
const SHOW_MS: Record<AchievementPopup['kind'], number> = { unlock: 5200, progress: 3600, complete: 7000 }
/** The leaving animation (matches overlay.css). */
const LEAVE_MS = 360

/** In a plain browser (development), example pop-ups stand in for the backend. */
const DEMO = !('__TAURI_INTERNALS__' in window)

function demoPopups(): AchievementPopup[] {
  const base = { gameId: '', gameName: 'Glimmerwood', appId: null, total: 24, sound: null }
  const a = (name: string, description: string, unlocked: boolean, globalPercent: number, progress: { current: number; max: number } | null) => ({
    id: name, name, description, hidden: false, unlocked, unlockedAt: null, globalPercent, progress
  })
  return [
    { ...base, id: 1, kind: 'unlock', unlocked: 17, achievement: a('Kindling', 'Light the first fire in the old hall.', true, 4.2, null) },
    { ...base, id: 2, kind: 'progress', unlocked: 17, achievement: a('Long Night', 'Play for 10 hours.', false, 31, { current: 5, max: 10 }) },
    { ...base, id: 3, kind: 'complete', unlocked: 24, achievement: null }
  ]
}

function IconTile({ popup }: { popup: AchievementPopup }) {
  const [failed, setFailed] = useState(false)
  const a = popup.achievement
  if (popup.kind === 'complete' || !a) {
    return (
      <span className="pop-medal" aria-hidden="true">
        <span className="pop-medal-rays" />
        <span className="pop-medal-face">
          <Icon name="trophy" size={30} />
        </span>
      </span>
    )
  }
  const src = popup.gameId && !failed ? achievementIconUrl(popup.gameId, a.id, a.unlocked, popup.appId) : null
  return <span className="pop-icon" aria-hidden="true">{src ? <img src={src} alt="" onError={() => setFailed(true)} draggable={false} /> : <Icon name="trophy" size={28} />}</span>
}

function Card({ popup, leaving }: { popup: AchievementPopup; leaving: boolean }) {
  const a = popup.achievement
  const counted = popup.total > 0
  const rare = popup.kind === 'unlock' && a?.globalPercent != null && a.globalPercent < 10
  const kicker = popup.kind === 'complete' ? '100% complete' : popup.kind === 'progress' ? 'Achievement progress' : rare ? 'Rare achievement unlocked' : 'Achievement unlocked'
  const title = popup.kind === 'complete' ? `Every achievement in ${popup.gameName}` : a?.name ?? ''
  const progress = popup.kind === 'progress' && a?.progress ? a.progress : null
  const share = progress ? progress.current / progress.max : counted ? popup.unlocked / popup.total : 0
  let detail: string
  if (popup.kind === 'complete') detail = counted ? `All ${popup.total} earned · Badge added to your library` : 'Badge added to your library'
  else if (progress) detail = `${progress.current.toLocaleString()} / ${progress.max.toLocaleString()} · ${a?.description ?? ''}`
  else detail = a?.description || (rare ? rarityLabel(a?.globalPercent ?? null) ?? '' : '')
  return (
    <div className={`pop pop-${popup.kind}${rare ? ' is-rare' : ''}${leaving ? ' is-leaving' : ''}`} role="status">
      <span className="pop-shine" aria-hidden="true" />
      <IconTile popup={popup} />
      <div className="pop-text">
        <span className="pop-kicker">{kicker}</span>
        <strong className="pop-title">{title}</strong>
        {detail && <span className="pop-detail">{detail}</span>}
        {(progress || counted) && (
          <span className="pop-foot">
            <span className="pop-bar">
              <span style={{ width: `${Math.max(2, Math.min(100, share * 100))}%` }} />
            </span>
            <span className="pop-count">{progress ? `${Math.round(share * 100)}%` : `${popup.unlocked} / ${popup.total}`}</span>
          </span>
        )}
        {!progress && !counted && popup.gameName && <span className="pop-game">{popup.gameName}</span>}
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
    let alive = true
    const timers: number[] = []
    const later = (fn: () => void, ms: number) => timers.push(window.setTimeout(fn, ms))

    const next = () => {
      if (!alive) return
      const popup = queue.current.shift()
      if (!popup) {
        busy.current = false
        setCurrent(null)
        if (!DEMO) void api.popupsDone().catch(() => {})
        return
      }
      busy.current = true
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

  return <div className="stage">{current && <Card key={current.id} popup={current} leaving={leaving} />}</div>
}
