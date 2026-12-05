import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'

// Motion shared by the UI primitives. Everything here is cheap (opacity and transform), skipped
// under reduced motion, and never delays what the app does: a closing dialog is gone at once for
// focus, Escape and the keyboard; only a picture of it fades out.

/** How long things take to leave, in ms. The CSS animations of the same names match these. */
export const EXIT_MS = { modal: 140, menu: 100 } as const

export function reducedMotion(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface GhostOptions {
  reduced?: boolean
  /** Runs once the unmount has finished (a microtask: before the browser paints). */
  settle?: (run: () => void) => void
  later?: (run: () => void, ms: number) => unknown
}

/**
 * Leaves a lifeless copy of `node` where it was, plays its `is-leaving` animation (`ms` long) and
 * then removes it. Call it while `node` is still in the page, just before React removes it. The copy is
 * inert, hidden from assistive tech, lets the pointer through and carries no ids, roles or names, so it
 * is only a picture. If `node` is still in the page afterwards (React's development StrictMode
 * detaches and re-attaches refs once on mount), nothing is left behind.
 */
export function leaveGhost(node: HTMLElement, ms: number, options: GhostOptions = {}): void {
  const parent = node.parentNode
  if (!parent || (options.reduced ?? reducedMotion())) return
  const next = node.nextSibling
  // A clone starts scrolled to the top; remember where scrolled parts were.
  const scrolled: [number, number, number][] = []
  const all = [node, ...Array.from(node.querySelectorAll<HTMLElement>('*'))]
  all.forEach((el, i) => {
    if (el.scrollTop || el.scrollLeft) scrolled.push([i, el.scrollTop, el.scrollLeft])
  })
  const ghost = node.cloneNode(true) as HTMLElement
  const settle = options.settle ?? queueMicrotask
  settle(() => {
    if (node.isConnected || !parent.isConnected) return
    // No ids, roles or names: a cloned radio keeping its `name` would join (and uncheck) the live group.
    for (const el of [ghost, ...Array.from(ghost.querySelectorAll<HTMLElement>('[id], [role], [name]'))]) {
      el.removeAttribute('id')
      el.removeAttribute('role')
      el.removeAttribute('name')
    }
    ghost.setAttribute('aria-hidden', 'true')
    ghost.setAttribute('inert', '')
    ghost.classList.add('is-leaving')
    ghost.style.pointerEvents = 'none'
    parent.insertBefore(ghost, next && next.parentNode === parent ? next : null)
    if (scrolled.length > 0) {
      const copies = [ghost, ...Array.from(ghost.querySelectorAll<HTMLElement>('*'))]
      for (const [i, top, left] of scrolled) {
        const el = copies[i]
        if (el) {
          el.scrollTop = top
          el.scrollLeft = left
        }
      }
    }
    // Gone when its own animation ends (it starts a frame after it is put in), or soon after `ms`
    // if that never comes (a hidden window does not run animations).
    ghost.addEventListener?.('animationend', (e) => e.target === ghost && ghost.remove())
    ;(options.later ?? ((run, wait) => window.setTimeout(run, wait)))(() => ghost.remove(), ms + 120)
  })
}

/**
 * A ref for an element that should fade out when it is removed: pass it as the element's `ref`.
 * It also keeps `into.current` pointing at the element, so it can stand in for a plain ref.
 */
export function useExitRef<T extends HTMLElement>(ms: number, into?: RefObject<T | null>): (el: T | null) => (() => void) | undefined {
  const target = useRef(into)
  target.current = into
  // Stable, so React only calls it on mount and unmount (a new function would detach every render).
  return useCallback(
    (el: T | null) => {
      if (target.current) target.current.current = el
      if (!el) return undefined
      return () => {
        if (target.current) target.current.current = null
        leaveGhost(el, ms)
      }
    },
    [ms]
  )
}

// ---- away: the window hidden or not focused ------------------------------------------------------

/** Puts `is-away` on <html> while the window is hidden or not focused; endless animations rest then. */
export function installAwayPause(root: HTMLElement = document.documentElement): () => void {
  let focused = document.hasFocus()
  const sync = () => root.classList.toggle('is-away', document.hidden || !focused)
  const onBlur = () => {
    focused = false
    sync()
  }
  const onFocus = () => {
    focused = true
    sync()
  }
  document.addEventListener('visibilitychange', sync)
  window.addEventListener('blur', onBlur)
  window.addEventListener('focus', onFocus)
  sync()
  return () => {
    document.removeEventListener('visibilitychange', sync)
    window.removeEventListener('blur', onBlur)
    window.removeEventListener('focus', onFocus)
    root.classList.remove('is-away')
  }
}

// ---- the sidebar folding into a rail and back ----------------------------------------------------

/**
 * - `fade-out`: the words fade (the panel is still wide);
 * - `shrink`: the panel narrows to the rail, words hidden;
 * - `grow`: the panel widens over the page, words hidden;
 * - `fade-in`: the words come back.
 * Throughout, the panel keeps its wide layout; the rail's own layout is put on only at the end.
 */
export type RailPhase = 'fade-out' | 'shrink' | 'grow' | 'fade-in'

export function railSteps(collapse: boolean, reduced: boolean): { phase: RailPhase; ms: number }[] {
  if (reduced) return []
  return collapse
    ? [
        { phase: 'fade-out', ms: 80 },
        { phase: 'shrink', ms: 200 }
      ]
    : [
        { phase: 'grow', ms: 200 },
        { phase: 'fade-in', ms: 120 }
      ]
}

/** What the sidebar draws during a phase (`null` = at rest, showing `collapsed`). */
export function railLook(phase: RailPhase | null, collapsed: boolean): { layout: 'rail' | 'full'; panel: 'narrow' | 'wide'; slot: 'narrow' | 'wide'; quiet: boolean } {
  if (phase === null) return { layout: collapsed ? 'rail' : 'full', panel: collapsed ? 'narrow' : 'wide', slot: collapsed ? 'narrow' : 'wide', quiet: false }
  // The space the page gives the sidebar is the rail's for the whole move, so the library is laid
  // out once (when folding starts, or when unfolding has finished), never on every frame; the
  // panel covers the page while it is wider than that.
  return {
    layout: 'full',
    panel: phase === 'shrink' ? 'narrow' : 'wide',
    slot: phase === 'fade-in' ? 'wide' : 'narrow',
    quiet: phase !== 'fade-in'
  }
}

/** Steps the sidebar through `railSteps` when `collapsed` changes. */
export function useRailMotion(collapsed: boolean): { phase: RailPhase | null; shown: boolean } {
  const [look, setLook] = useState<{ phase: RailPhase | null; shown: boolean }>({ phase: null, shown: collapsed })
  const settled = useRef(collapsed)
  useEffect(() => {
    if (collapsed === settled.current) {
      // Turned back before the move finished: rest where it started.
      setLook((l) => (l.phase === null && l.shown === collapsed ? l : { phase: null, shown: collapsed }))
      return
    }
    const steps = railSteps(collapsed, reducedMotion())
    const timers: number[] = []
    const finish = () => {
      settled.current = collapsed
      setLook({ phase: null, shown: collapsed })
    }
    let at = 0
    steps.forEach((step, i) => {
      if (i === 0) setLook({ phase: step.phase, shown: settled.current })
      else timers.push(window.setTimeout(() => setLook({ phase: step.phase, shown: settled.current }), at))
      at += step.ms
    })
    if (steps.length === 0) finish()
    else timers.push(window.setTimeout(finish, at))
    return () => timers.forEach((t) => window.clearTimeout(t))
  }, [collapsed])
  return look
}
