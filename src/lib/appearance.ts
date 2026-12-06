import { getPrefs, onPrefsChange, type Prefs } from './prefs'

type Look = Pick<Prefs, 'theme' | 'accent' | 'density' | 'corners'>

/** Puts the chosen look on <html> as data-theme, data-accent, data-density and data-corners
 *  (styles/themes.css). The defaults are left off, so the default look is plain tokens.css. */
export function applyAppearance(look: Look, root: HTMLElement = document.documentElement): void {
  const set = (name: string, value: string, fallback: string) => {
    if (value === fallback) root.removeAttribute(name)
    else root.setAttribute(name, value)
  }
  set('data-theme', look.theme, 'hearth')
  set('data-accent', look.accent, 'ember')
  set('data-density', look.density, 'comfortable')
  set('data-corners', look.corners, 'rounded')
}

const lookKey = (l: Look) => `${l.theme}/${l.accent}/${l.density}/${l.corners}`

/** Applies the saved look now (before the first render, so there is no flash) and keeps it in step.
 *  A change made later cross-fades (a view transition of the whole window) instead of snapping. */
export function installAppearance(): void {
  let shown = lookKey(getPrefs())
  applyAppearance(getPrefs())
  onPrefsChange(() => {
    const next = getPrefs()
    const key = lookKey(next)
    if (key === shown) return
    shown = key
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    if (reduced || typeof document.startViewTransition !== 'function') applyAppearance(next)
    else document.startViewTransition(() => applyAppearance(next))
  })
}
