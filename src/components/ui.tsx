import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type DependencyList, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { errorText } from '../api'
import { EXIT_MS, useExitRef } from '../lib/motion'
import type { Tone } from '../lib/library'

// ---- icons ---------------------------------------------------------------------------

const ICONS = {
  play: 'M8 5.2v13.6a.6.6 0 0 0 .9.5l11-6.8a.6.6 0 0 0 0-1L8.900 4.700a.6.6 0 0 0-.9.5z',
  plus: 'M12 5v14M5 12h14',
  search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.9-3.9',
  gear: 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM19.4 13.5a7.6 7.6 0 0 0 0-3l2-1.5-2-3.4-2.3.9a7.6 7.6 0 0 0-2.6-1.5L14 2.5h-4l-.5 2.5a7.6 7.6 0 0 0-2.6 1.5l-2.3-.9-2 3.4 2 1.5a7.6 7.6 0 0 0 0 3l-2 1.5 2 3.4 2.3-.9a7.6 7.6 0 0 0 2.6 1.5l.5 2.5h4l.5-2.5a7.6 7.6 0 0 0 2.6-1.5l2.3.9 2-3.4z',
  folder: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  cloud: 'M7 18a4.5 4.500 0 0 1-.6-8.960A6 6 0 0 1 18 10.5a3.750 3.750 0 0 1-.5 7.5z',
  cloudOff: 'M7 18a4.5 4.500 0 0 1-.6-8.960 6 6 0 0 1 1.700-2.700M11 5.100a6 6 0 0 1 7 5.400 3.750 3.750 0 0 1 2.300 6.200M17.500 18H7M4 4l16 16',
  shield: 'M12 3.5l7 2.500v5.500c0 4.200-2.800 7.600-7 9-4.200-1.400-7-4.800-7-9V6zM9 12l2.200 2.200L15.200 10',
  check: 'M5 12.5l4.5 4.5L19 7.5',
  alert: 'M12 4l9 16H3zM12 10v4.5M12 17.2v.3',
  trash: 'M5 7h14M10 7V4.5h4V7M7 7l1 12.5h8L17 7',
  pencil: 'M4 20l1-4.5L16.5 4l3.500 3.500L8.500 19zM14.500 6l3.500 3.500',
  back: 'M14.5 5.5L8 12l6.5 6.5',
  chevron: 'M6.5 9.5L12 15l5.5-5.500',
  refresh: 'M19 6v5h-5M5 18v-5h5M18.200 11A6.500 6.500 0 0 0 6.600 8.200M5.800 13a6.500 6.500 0 0 0 11.600 2.800',
  grid: 'M4.5 4.500h6v6h-6zM13.500 4.500h6v6h-6zM4.500 13.500h6v6h-6zM13.500 13.500h6v6h-6z',
  list: 'M4.500 6.500h1M9 6.500h10.500M4.500 12h1M9 12h10.500M4.500 17.500h1M9 17.500h10.500',
  clock: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 8v4.500l3 1.800',
  history: 'M4.500 12a7.500 7.500 0 1 0 2.400-5.500M4 4.500v3.500h3.500M12 8.500v4l2.500 1.500',
  upload: 'M12 16V5M7.500 9.500L12 5l4.500 4.500M5 19h14',
  image: 'M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM4 16l4.500-4.500 4 4 2.500-2.500L20 18M15 9.500a1.250 1.250 0 1 0 0-2.500 1.250 1.250 0 0 0 0 2.500z',
  more: 'M6 12h.01M12 12h.01M18 12h.01',
  sort: 'M7 5v14M3.500 15.500L7 19l3.500-3.500M13 7h8M13 12h6M13 17h4',
  panel: 'M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zM9.500 4v16',
  // A star's weight sits in its upper arms: drawn a little low in its box so it looks centred.
  star: 'M12 4.900l2.350 4.900 5.350.700-3.900 3.750.950 5.350L12 17l-4.750 2.600.950-5.350-3.900-3.750 5.350-.700z',
  stop: 'M7 7h10v10H7z',
  trophy: 'M8 4.500h8v4.500a4 4 0 0 1-8 0zM8 6H5.500v1.500A2.500 2.500 0 0 0 8 10M16 6h2.500v1.500A2.500 2.500 0 0 1 16 10M12 13v3.500M9 19.500h6M10 16.500h4v3h-4z',
  eye: 'M2.500 12s3.500-6.500 9.500-6.500S21.500 12 21.500 12s-3.500 6.500-9.500 6.500S2.500 12 2.500 12zM12 9.500a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5z',
  lock: 'M7.500 11V8.500a4.500 4.500 0 0 1 9 0V11M6 11h12v8.500H6z',
  x: 'M6 6l12 12M18 6L6 18',
  external: 'M13.500 5.500H18.500V10.500M18.500 5.500L11 13M16 13.500V18H6V8h4.500',
  copy: 'M9 9h10v10H9zM6 15H5V5h10v1',
  info: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 11v5M12 8v.01',
  pin: 'M9.500 4h5l-.800 5.200 3.300 3.100V14H7v-1.700l3.300-3.100zM12 14v6',
  download: 'M12 5v11M7.500 11.500L12 16l4.500-4.500M5 19h14',
  monitor: 'M4 5.500h16v10.500H4zM9 19.500h6M12 16v3.500',
  user: 'M12 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM4.500 20c.800-3.600 3.800-6 7.500-6s6.700 2.400 7.500 6',
  flame: 'M12 3c1 3.500 5 5.500 5 10a5 5 0 0 1-10 0c0-2.200 1-3.700 2.200-4.800.300 1.800 1.300 2.800 2.300 3.300C11 9 11.500 6 12 3z',
  heart: 'M12 19.500s-7-4.300-7-9.500a4 4 0 0 1 7-2.600A4 4 0 0 1 19 10c0 5.200-7 9.500-7 9.500z',
  palette: 'M12 3.500a8.500 8.500 0 1 0 0 17c1.200 0 1.800-.900 1.400-1.900-.500-1.100.300-2.100 1.400-2.100h2.200a3.500 3.500 0 0 0 3.500-3.500c0-5-3.900-9.500-8.500-9.500zM7.500 12.500h.01M9 8.500h.01M13.500 7h.01M17 10h.01'
} as const

export type IconName = keyof typeof ICONS

/** Icons whose drawing sits off the middle of their 24-unit box, moved so they look centred
 *  (measured: the flame drew 1.5 units high, the back chevron 0.75 left...). The play triangle
 *  is left alone: it is already drawn with its centroid in the middle, which is what looks centred. */
const NUDGE: Partial<Record<IconName, string>> = {
  flame: 'translate(0 1.5)',
  heart: 'translate(0 -0.6)',
  cloud: 'translate(0 0.45)',
  monitor: 'translate(0 -0.5)',
  back: 'translate(0.75 0)',
  lock: 'translate(0 0.25)'
}

export function Icon({ name, size = 16, fill = false }: { name: IconName; size?: number; fill?: boolean }) {
  const filled = name === 'play' || name === 'stop' || fill
  return (
    <svg
      className="icon"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill={filled ? 'currentColor' : 'none'}
      stroke={filled ? 'none' : 'currentColor'}
      strokeWidth={name === 'more' ? 2.6 : 1.7}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d={ICONS[name]} transform={NUDGE[name]} />
    </svg>
  )
}

export function Spinner({ size = 14 }: { size?: number }) {
  return <span className="spinner" style={{ width: size, height: size }} aria-hidden="true" />
}

/** The small living light used wherever a game is running. */
export function Ember() {
  return <span className="ember" aria-hidden="true" />
}

const TONE_ICON: Partial<Record<Tone, IconName>> = { warn: 'alert', error: 'alert' }

export function Chip({ tone = 'quiet', children, title, icon }: { tone?: Tone; children: ReactNode; title?: string; icon?: IconName | false }) {
  const glyph = icon === false ? undefined : (icon ?? TONE_ICON[tone])
  return (
    <span className={`chip chip-${tone}`} title={title}>
      {/* A healthy state is a quiet dot and words, not a badge; only what needs attention gets a pill and a glyph. */}
      {tone === 'info' && icon !== false ? <Spinner size={11} /> : tone === 'ok' ? <span className="chip-dot" aria-hidden="true" /> : glyph ? <Icon name={glyph} size={13} /> : null}
      <span className="chip-text">{children}</span>
    </span>
  )
}

/**
 * Work in flight. With a `fraction` it is a real progress bar; without one (the backend has not
 * reported a size yet) the bar only shows that something is happening.
 */
export function Working({ label, fraction = null }: { label: string; fraction?: number | null }) {
  return (
    <div className="working" role="status">
      <div className="working-text">
        <Spinner /> <span>{label}</span>
        {fraction !== null && <span className="working-pct">{Math.round(fraction * 100)}%</span>}
      </div>
      {fraction !== null ? (
        <progress value={fraction} max={1} aria-label={label} />
      ) : (
        <div className="working-bar" aria-hidden="true">
          <span />
        </div>
      )}
    </div>
  )
}

// ---- native pickers ------------------------------------------------------------------

let pickerOpen = false
const pickerListeners = new Set<() => void>()
const subscribePicker = (l: () => void) => {
  pickerListeners.add(l)
  return () => void pickerListeners.delete(l)
}

/** Runs `open` unless a native file or folder dialog is already showing; returns undefined if it is. */
export async function withPicker<T>(open: () => Promise<T>): Promise<T | undefined> {
  if (pickerOpen) return undefined
  pickerOpen = true
  pickerListeners.forEach((l) => l())
  try {
    return await open()
  } finally {
    pickerOpen = false
    pickerListeners.forEach((l) => l())
  }
}

/** True while a native dialog is open, so the buttons that open one can show as unavailable. */
export function usePickerOpen(): boolean {
  return useSyncExternalStore(subscribePicker, () => pickerOpen)
}

// ---- toasts --------------------------------------------------------------------------

type ToastKind = 'ok' | 'error' | 'info'
interface Toast {
  id: number
  kind: ToastKind
  text: string
}

const ToastContext = createContext<(kind: ToastKind, text: string) => void>(() => undefined)

export function useToast() {
  return useContext(ToastContext)
}

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([])
  const nextId = useRef(1)
  const dismiss = useCallback((id: number) => setToasts((t) => t.filter((x) => x.id !== id)), [])
  const notify = useCallback(
    (kind: ToastKind, text: string) => {
      const id = nextId.current++
      // The same message twice in a row replaces itself instead of stacking.
      setToasts((t) => [...t.filter((x) => x.text !== text).slice(-2), { id, kind, text }])
      window.setTimeout(() => dismiss(id), kind === 'error' ? 10000 : 4500)
    },
    [dismiss]
  )
  return (
    <ToastContext.Provider value={notify}>
      {children}
      {/* Outside the app root, so toasts stay readable and dismissible while a dialog holds the rest inert.
          The container is a live region that is always there, so a screen reader hears every toast as it
          arrives (a region created together with its text is often missed); errors interrupt. */}
      {createPortal(
      <div className="toasts" aria-live="polite" aria-relevant="additions text">
        {toasts.map((t) => (
          <ToastItem key={t.id} toast={t} onDismiss={dismiss} />
        ))}
      </div>,
        document.body
      )}
    </ToastContext.Provider>
  )
}

/** One toast. However it goes (timed out or dismissed), a picture of it fades and sinks for a moment. */
function ToastItem({ toast: t, onDismiss }: { toast: Toast; onDismiss: (id: number) => void }) {
  const exit = useExitRef<HTMLDivElement>(160)
  return (
    <div ref={exit} className={`toast toast-${t.kind}`} role={t.kind === 'error' ? 'alert' : undefined}>
      <span className="toast-mark" aria-hidden="true">
        <Icon name={t.kind === 'error' ? 'alert' : t.kind === 'ok' ? 'check' : 'cloud'} size={14} />
      </span>
      <span className="toast-text">{t.text}</span>
      <button className="icon-btn icon-btn-small" aria-label="Dismiss" onClick={() => onDismiss(t.id)}>
        <Icon name="x" size={13} />
      </button>
    </div>
  )
}

// ---- modal ---------------------------------------------------------------------------

const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])'

function focusables(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((el) => el.offsetParent !== null || el === document.activeElement)
}

// The element that last held focus outside any dialog. A dialog often opens after its trigger has
// been disabled (a native picker is showing) and focus has already dropped to <body>, so the
// opener is remembered as focus moves, not looked up when the dialog mounts.
let lastFocused: HTMLElement | null = null
if (typeof document !== 'undefined') {
  document.addEventListener(
    'focusin',
    (e) => {
      const t = e.target as HTMLElement | null
      // Dialogs, right-click menus and toasts are passing places, never where focus should return to.
      if (t && t !== document.body && !t.closest('.modal, .menu-floating, .toasts, .caption')) lastFocused = t
    },
    true
  )
}

interface OpenModal {
  dialog: HTMLElement
  close: () => void
  isBusy: () => boolean
}
const modalStack: OpenModal[] = []

function syncInert(): void {
  // What is behind the dialogs is inert: not focusable, not clickable, hidden from assistive tech.
  // The title bar itself is left alone, so a frameless window can still be dragged, minimised and
  // closed during a long operation; only its search box, sidebar toggle and activity indicator are held.
  const held = modalStack.length > 0
  document.querySelectorAll('#root .sidebar, #root .main, #root .titlebar-search, #root .titlebar-rail, #root .bg-activity').forEach((el) => el.toggleAttribute('inert', held))
}

function onDocumentKey(e: globalThis.KeyboardEvent): void {
  const top = modalStack[modalStack.length - 1]
  if (!top) return
  const root = top.dialog
  const inside = root.contains(document.activeElement)
  if (e.key === 'Escape') {
    // A menu or field inside the dialog may have used this Escape already.
    if (e.defaultPrevented) return
    e.preventDefault()
    if (!top.isBusy()) top.close()
    return
  }
  if (e.key !== 'Tab') return
  const items = focusables(root)
  if (items.length === 0) {
    e.preventDefault()
    root.focus()
    return
  }
  const first = items[0] as HTMLElement
  const last = items[items.length - 1] as HTMLElement
  const active = document.activeElement
  if (!inside) {
    // Focus fell out of the dialog (its focused button was disabled): bring it back.
    e.preventDefault()
    ;(e.shiftKey ? last : first).focus()
  } else if (e.shiftKey && (active === first || active === root)) {
    e.preventDefault()
    last.focus()
  } else if (!e.shiftKey && active === last) {
    e.preventDefault()
    first.focus()
  }
}

export function Modal(props: {
  title: string
  subtitle?: ReactNode
  onClose: () => void
  children: ReactNode
  footer?: ReactNode
  size?: 'small' | 'medium' | 'wide'
  /** While true the dialog cannot be dismissed: no Escape, no backdrop click, no close button. */
  busy?: boolean
}) {
  const { busy = false } = props
  const dialog = useRef<HTMLDivElement>(null)
  const titleId = useId()
  const live = useRef({ close: props.onClose, busy })
  live.current = { close: props.onClose, busy }
  // However the dialog is closed (its own buttons, Escape, the owner unmounting it), a picture of
  // it fades and sinks for a moment; the dialog itself, its focus and its key handling are gone at once.
  const exit = useExitRef<HTMLDivElement>(EXIT_MS.modal)

  // Focus the first control on open; give focus back to whatever opened the dialog on close.
  useEffect(() => {
    const active = document.activeElement as HTMLElement | null
    const opener = active && active !== document.body && !active.closest('.modal, .menu-floating, .toasts') ? active : lastFocused
    const root = dialog.current
    if (!root) return
    const entry: OpenModal = { dialog: root, close: () => live.current.close(), isBusy: () => live.current.busy }
    modalStack.push(entry)
    if (modalStack.length === 1) document.addEventListener('keydown', onDocumentKey)
    syncInert()
    const preferred = root.querySelector<HTMLElement>('[data-autofocus]:not([disabled])')
    const body = root.querySelector<HTMLElement>('.modal-body')
    const first = preferred ?? (body ? focusables(body)[0] : undefined) ?? focusables(root).find((el) => !el.classList.contains('modal-close')) ?? root
    first.focus()
    if (first instanceof HTMLInputElement && first.type === 'text' && !first.readOnly) first.select()
    return () => {
      modalStack.splice(modalStack.indexOf(entry), 1)
      if (modalStack.length === 0) document.removeEventListener('keydown', onDocumentKey)
      syncInert()
      const next = modalStack[modalStack.length - 1]
      if (next) next.dialog.focus()
      else if (opener && opener.isConnected && !(opener as HTMLButtonElement).disabled) opener.focus()
      else document.querySelector<HTMLElement>('.main')?.focus()
    }
  }, [])

  // After every render: if focus has dropped to <body> (the focused control was disabled or
  // removed), put it on the dialog so the keyboard still works.
  // The browser only drops focus from a newly disabled button on its next frame, so look then too.
  useEffect(() => {
    const reclaim = () => {
      const root = dialog.current
      const active = document.activeElement
      // A toast being dismissed is allowed to hold focus for a moment.
      if (root && modalStack[modalStack.length - 1]?.dialog === root && !root.contains(active) && !active?.closest('.toasts')) root.focus()
    }
    reclaim()
    const frame = requestAnimationFrame(() => requestAnimationFrame(reclaim))
    return () => cancelAnimationFrame(frame)
  })

  return createPortal(
    <div ref={exit} className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !busy && props.onClose()}>
      <div ref={dialog} className={`modal modal-${props.size ?? 'medium'}`} role="dialog" aria-modal="true" aria-labelledby={titleId} aria-busy={busy} tabIndex={-1}>
        <header className="modal-head">
          <div className="modal-titles">
            <h2 id={titleId}>{props.title}</h2>
            {props.subtitle && <p className="modal-sub">{props.subtitle}</p>}
          </div>
          <button className="icon-btn modal-close" aria-label="Close" onClick={props.onClose} disabled={busy}>
            <Icon name="x" />
          </button>
        </header>
        <div className="modal-body">{props.children}</div>
        {props.footer && <footer className="modal-foot">{props.footer}</footer>}
      </div>
    </div>,
    document.body
  )
}

// ---- menu ----------------------------------------------------------------------------

export interface MenuItem {
  key: string
  label: string
  icon?: IconName
  hint?: string
  checked?: boolean
  danger?: boolean
  disabled?: boolean
  onSelect: () => void
}

/** A button that opens a small menu. Closes on outside press, Escape, Tab, or a choice. */
export function Menu(props: {
  label: ReactNode
  ariaLabel?: string
  title?: string
  items: MenuItem[]
  className?: string
  place?: 'below-start' | 'below-end' | 'above-start' | 'above-end'
  disabled?: boolean
  radio?: boolean
  /** Some items are choices: keep a check column on every item so the labels line up. */
  checks?: boolean
}) {
  const [open, setOpen] = useState(false)
  const wrap = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const listRef = useExitRef(EXIT_MS.menu, list)
  const want = props.place ?? 'below-start'
  // Where it really opens: flipped to the other side of the button when it would not fit in
  // the window where it was asked to, and made to scroll when it fits on neither side.
  const [fit, setFit] = useState<{ place: typeof want; maxHeight?: number }>({ place: want })

  useLayoutEffect(() => {
    if (!open) {
      setFit({ place: want })
      return
    }
    const el = list.current
    const button = trigger.current
    if (!el || !button) return
    const gap = 6 + 8
    const height = el.getBoundingClientRect().height
    const t = button.getBoundingClientRect()
    const room = { below: window.innerHeight - t.bottom - gap, above: t.top - gap }
    const [side, align] = want.split('-') as ['below' | 'above', 'start' | 'end']
    const other = side === 'below' ? 'above' : 'below'
    const chosen = height <= room[side] || room[side] >= room[other] ? side : other
    setFit({ place: `${chosen}-${align}`, maxHeight: height > room[chosen] ? Math.max(120, room[chosen]) : undefined })
  }, [open, want])

  useEffect(() => {
    if (!open) return
    const onDown = (e: PointerEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false)
    }
    document.addEventListener('pointerdown', onDown, true)
    const first = list.current?.querySelector<HTMLElement>('[aria-checked="true"]:not(:disabled)') ?? list.current?.querySelector<HTMLElement>('button:not(:disabled)')
    first?.focus()
    return () => document.removeEventListener('pointerdown', onDown, true)
  }, [open])

  const close = (refocus: boolean) => {
    setOpen(false)
    if (refocus) trigger.current?.focus()
  }

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!open) return
    if (e.key === 'Escape') {
      e.stopPropagation()
      e.preventDefault()
      close(true)
      return
    }
    if (e.key === 'Tab') {
      setOpen(false)
      return
    }
    const items = Array.from(list.current?.querySelectorAll<HTMLElement>('button:not(:disabled)') ?? [])
    if (items.length === 0) return
    const at = items.indexOf(document.activeElement as HTMLElement)
    let next = -1
    if (e.key === 'ArrowDown') next = (at + 1) % items.length
    else if (e.key === 'ArrowUp') next = (at - 1 + items.length) % items.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = items.length - 1
    if (next >= 0) {
      e.preventDefault()
      items[next]?.focus()
    }
  }

  return (
    <div className={`menu-wrap${open ? ' is-open' : ''}`} ref={wrap} onKeyDown={onKeyDown}>
      <button
        ref={trigger}
        type="button"
        className={props.className ?? 'btn'}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={props.ariaLabel}
        title={props.title}
        disabled={props.disabled}
        onClick={() => setOpen((o) => !o)}
      >
        {props.label}
      </button>
      {open && (
        <div ref={listRef} className={`menu menu-${fit.place}`} role="menu" style={fit.maxHeight ? { maxHeight: fit.maxHeight, overflowY: 'auto' } : undefined}>
          {props.items.map((item) => {
            // A key starting "---" is a rule; "###" is a group heading. Items with `checked` set are choices.
            if (item.key.startsWith('---')) return <div key={item.key} className="menu-rule" role="separator" />
            if (item.key.startsWith('###')) {
              return (
                <div key={item.key} className="menu-head" role="presentation">
                  {item.label}
                </div>
              )
            }
            const choice = props.radio || item.checked !== undefined
            return (
              <button
                key={item.key}
                type="button"
                role={choice ? 'menuitemradio' : 'menuitem'}
                aria-checked={choice ? Boolean(item.checked) : undefined}
                className={`menu-item${item.danger ? ' is-danger' : ''}`}
                disabled={item.disabled}
                title={item.disabled ? item.hint : undefined}
                onClick={() => {
                  close(true)
                  item.onSelect()
                }}
              >
                {(choice || props.checks) && <span className="menu-check">{item.checked && <Icon name="check" size={14} />}</span>}
                <span className="menu-label">{item.label}</span>
                {item.hint && !props.radio && <span className="menu-hint">{item.hint}</span>}
              </button>
            )
          })}
        </div>
      )}
    </div>
  )
}

/**
 * The same menu, opened at a point (a right-click). The caller owns whether it is open.
 */
export function FloatingMenu(props: { x: number; y: number; label: string; items: MenuItem[]; /** What the menu was opened on; focus goes back to it. */ anchor?: HTMLElement | null; onClose: () => void }) {
  const { onClose } = props
  const list = useRef<HTMLDivElement>(null)
  const listRef = useExitRef(EXIT_MS.menu, list)
  const [pos, setPos] = useState({ left: props.x, top: props.y })
  const opener = useRef<HTMLElement | null>(null)

  useLayoutEffect(() => {
    const el = list.current
    if (!el) return
    // Keep the whole menu inside the window.
    const r = el.getBoundingClientRect()
    setPos({ left: Math.max(8, Math.min(props.x, window.innerWidth - r.width - 8)), top: Math.max(8, Math.min(props.y, window.innerHeight - r.height - 8)) })
  }, [props.x, props.y])

  useEffect(() => {
    const anchor = props.anchor ?? null
    const anchored = anchor ? (anchor.matches('button, a[href], [tabindex]') ? anchor : anchor.querySelector<HTMLElement>('button:not([tabindex="-1"])')) : null
    opener.current = anchored ?? (document.activeElement as HTMLElement | null)
    list.current?.querySelector<HTMLElement>('button:not(:disabled)')?.focus()
    const onDown = (e: PointerEvent) => {
      if (list.current && !list.current.contains(e.target as Node)) onClose()
    }
    const dismiss = () => onClose()
    document.addEventListener('pointerdown', onDown, true)
    window.addEventListener('blur', dismiss)
    window.addEventListener('resize', dismiss)
    document.addEventListener('scroll', dismiss, true)
    return () => {
      document.removeEventListener('pointerdown', onDown, true)
      window.removeEventListener('blur', dismiss)
      window.removeEventListener('resize', dismiss)
      document.removeEventListener('scroll', dismiss, true)
    }
  }, [onClose])

  const close = (refocus: boolean) => {
    onClose()
    if (refocus && opener.current?.isConnected) opener.current.focus()
  }

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === 'Escape' || e.key === 'Tab') {
      e.preventDefault()
      e.stopPropagation()
      close(true)
      return
    }
    const items = Array.from(list.current?.querySelectorAll<HTMLElement>('button:not(:disabled)') ?? [])
    const at = items.indexOf(document.activeElement as HTMLElement)
    let next = -1
    if (e.key === 'ArrowDown') next = (at + 1) % items.length
    else if (e.key === 'ArrowUp') next = (at - 1 + items.length) % items.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = items.length - 1
    if (next >= 0) {
      e.preventDefault()
      items[next]?.focus()
    }
  }

  return createPortal(
    <div ref={listRef} className="menu menu-floating" role="menu" aria-label={props.label} style={pos} onKeyDown={onKeyDown} onContextMenu={(e) => e.preventDefault()}>
      {props.items.map((item) =>
        item.key.startsWith('---') ? (
          <div key={item.key} className="menu-rule" role="separator" />
        ) : (
          <button
            key={item.key}
            type="button"
            role="menuitem"
            className={`menu-item${item.danger ? ' is-danger' : ''}`}
            disabled={item.disabled}
            title={item.disabled ? item.hint : undefined}
            onClick={() => {
              // Focus goes back to the card or row first, so an action leaves it there and a dialog
              // opened by the action returns to it when it closes.
              close(true)
              item.onSelect()
            }}
          >
            <span className="menu-label">{item.label}</span>
            {item.hint && !item.disabled && <span className="menu-hint">{item.hint}</span>}
          </button>
        )
      )}
    </div>,
    document.body
  )
}

// ---- tabs ----------------------------------------------------------------------------

type TabBox = { x: number; y: number; w: number; h: number }

/** Where the mark of the selected tab goes inside `list`: the `[aria-selected="true"]` tab's box, trimmed by `inset`. */
export function tabBox(list: HTMLElement, inset = 0): TabBox | null {
  const el = list.querySelector<HTMLElement>('[aria-selected="true"]')
  return el ? { x: el.offsetLeft + inset, y: el.offsetTop, w: el.offsetWidth - inset * 2, h: el.offsetHeight } : null
}

/**
 * The mark of the selected tab: put it inside the tab list. One element that slides to whichever
 * tab is `[aria-selected="true"]`, moved with a transform. As a `line` it is an underline (only
 * its left end and width follow the tab, trimmed by `inset` at both ends); otherwise it is a fill
 * behind the tab. It measures its own parent, so it is placed on the first paint (a ref on the
 * list would not be attached yet when this child's layout effect runs), and it stays hidden until then.
 */
export function TabIndicator({ selected, line = false, inset = 0 }: { selected: string; line?: boolean; inset?: number }) {
  const own = useRef<HTMLSpanElement>(null)
  const [box, setBox] = useState<TabBox | null>(null)
  // The first placement appears where it belongs; only later moves slide.
  const placed = useRef(false)
  const still = !placed.current
  useLayoutEffect(() => {
    const l = own.current?.parentElement
    if (!l) return
    const read = () => {
      const next = tabBox(l, inset)
      setBox((b) => (b && next && b.x === next.x && b.y === next.y && b.w === next.w && b.h === next.h ? b : next))
    }
    read()
    // Tabs change size with the window, a dot appearing, the narrow layout, the web font arriving.
    const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(read) : null
    observer?.observe(l)
    Array.from(l.children).forEach((c) => c === own.current || observer?.observe(c))
    let alive = true
    document.fonts?.ready.then(() => alive && read())
    return () => {
      alive = false
      observer?.disconnect()
    }
  }, [selected, inset])
  useEffect(() => {
    if (box) placed.current = true
  }, [box])
  const place = box ? (line ? { transform: `translateX(${box.x}px)`, width: box.w } : { transform: `translate(${box.x}px, ${box.y}px)`, width: box.w, height: box.h }) : { visibility: 'hidden' as const }
  return <span ref={own} className={`tab-indicator${line ? ' is-line' : ''}`} aria-hidden="true" style={still ? { ...place, transition: 'none' } : place} />
}

/** True once `key` has changed since mount: a panel shown by switching tabs rises in; the first does not. */
export function useSwitched(key: string): boolean {
  const first = useRef(key)
  const switched = useRef(false)
  if (key !== first.current) switched.current = true
  return switched.current
}

// ---- form pieces ---------------------------------------------------------------------

/** A labelled single control. For a row of controls under one label, pass `group`. */
export function Field(props: { label: string; hint?: ReactNode; error?: string | null; status?: ReactNode; group?: boolean; children: ReactNode }) {
  const labelId = useId()
  const footId = useId()
  const root = useRef<HTMLElement>(null)
  const markedInvalid = useRef(false)
  const hasFoot = Boolean(props.error || props.hint)
  // The control is whatever the caller passed in, so it is wired to the label, hint and error here:
  // named by the label alone (not the hint and error the <label> also wraps), described by the hint
  // or error, and marked invalid while there is an error.
  useLayoutEffect(() => {
    const control = root.current?.querySelector<HTMLElement>('input:not([type="hidden"]), select, textarea')
    if (!control) return
    if (!props.group && !control.hasAttribute('aria-label') && !control.hasAttribute('aria-labelledby')) control.setAttribute('aria-labelledby', labelId)
    if (hasFoot) control.setAttribute('aria-describedby', footId)
    else if (control.getAttribute('aria-describedby') === footId) control.removeAttribute('aria-describedby')
    if (props.error) {
      control.setAttribute('aria-invalid', 'true')
      markedInvalid.current = true
    } else if (markedInvalid.current) {
      control.setAttribute('aria-invalid', 'false')
      markedInvalid.current = false
    }
  })
  const head = (
    <span className="field-head">
      <span className="field-label" id={labelId}>
        {props.label}
      </span>
      {props.status && <span className="field-status">{props.status}</span>}
    </span>
  )
  const foot = props.error ? (
    <span className="field-error" id={footId} role="alert">
      {props.error}
    </span>
  ) : props.hint ? (
    <span className="field-hint" id={footId}>
      {props.hint}
    </span>
  ) : null
  if (props.group) {
    return (
      <div ref={root as RefObject<HTMLDivElement>} className="field" role="group" aria-labelledby={labelId}>
        {head}
        {props.children}
        {foot}
      </div>
    )
  }
  return (
    <label ref={root as RefObject<HTMLLabelElement>} className="field">
      {head}
      {props.children}
      {foot}
    </label>
  )
}

/** Notices sit inline, next to what they are about. */
export function Notice(props: { tone: 'warn' | 'error' | 'info'; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className={`notice notice-${props.tone}`} role={props.tone === 'error' ? 'alert' : undefined}>
      <Icon name={props.tone === 'info' ? 'cloud' : 'alert'} size={18} />
      <div className="notice-body">
        <strong>{props.title}</strong>
        {props.children && <p>{props.children}</p>}
      </div>
      {props.action && <div className="notice-action">{props.action}</div>}
    </div>
  )
}

/** `section.panel` with its heading: `id` names the h2 for aria-labelledby; `sub` sits under the title, `aside` at the head's end. */
export function Panel(props: { id: string; title: ReactNode; sub?: ReactNode; aside?: ReactNode; className?: string; sectionId?: string; busy?: boolean; children?: ReactNode }) {
  return (
    <section className={props.className ? `panel ${props.className}` : 'panel'} id={props.sectionId} aria-labelledby={props.id} aria-busy={props.busy}>
      <header className="panel-head">
        <div className="panel-titles">
          <h2 id={props.id}>{props.title}</h2>
          {props.sub}
        </div>
        {props.aside}
      </header>
      {props.children}
    </section>
  )
}

/** A setting that is on or off, saved as it is flipped. `dimmed` greys the row when another setting makes it moot. */
export function SwitchRow(props: { title: string; note: ReactNode; checked: boolean; onChange: (on: boolean) => void; disabled?: boolean; dimmed?: boolean }) {
  return (
    <label className={`switch-row${props.dimmed ? ' is-disabled' : ''}`}>
      <span>
        <strong>{props.title}</strong>
        <small>{props.note}</small>
      </span>
      <input type="checkbox" role="switch" className="switch" checked={props.checked} onChange={(e) => props.onChange(e.target.checked)} disabled={props.disabled} />
    </label>
  )
}

/** A dialog's Cancel and main button. `children` (a note) come first; the main button shows a spinner while `busy`. */
export function DialogFooter(props: {
  label: ReactNode
  onConfirm: () => void
  onCancel: () => void
  busy: boolean
  disabled?: boolean
  danger?: boolean
  cancelLabel?: string
  autofocusCancel?: boolean
  children?: ReactNode
}) {
  return (
    <>
      {props.children}
      <button className="btn" onClick={props.onCancel} disabled={props.busy} data-autofocus={props.autofocusCancel || undefined}>
        {props.cancelLabel ?? 'Cancel'}
      </button>
      <button className={`btn ${props.danger ? 'btn-danger' : 'btn-primary'}`} onClick={props.onConfirm} disabled={props.busy || props.disabled}>
        {props.busy && <Spinner />}
        {props.label}
      </button>
    </>
  )
}

// ---- actions and loads -----------------------------------------------------------------

/** Runs work whose failure is only worth a toast. */
export function useGuard(): (work: () => Promise<unknown>) => Promise<void> {
  const notify = useToast()
  return useCallback(
    async (work: () => Promise<unknown>) => {
      try {
        await work()
      } catch (e) {
        notify('error', errorText(e))
      }
    },
    [notify]
  )
}

/** An action with a busy flag: ignored while it runs; a failure is a toast unless `onError` shows it in place. */
export function useAction<A extends unknown[]>(work: (...args: A) => Promise<unknown>, onError?: (e: unknown) => void): [run: (...args: A) => Promise<void>, busy: boolean] {
  const notify = useToast()
  const [busy, setBusy] = useState(false)
  const run = async (...args: A) => {
    if (busy) return
    setBusy(true)
    try {
      await work(...args)
    } catch (e) {
      if (onError) onError(e)
      else notify('error', errorText(e))
    } finally {
      setBusy(false)
    }
  }
  return [run, busy]
}

/** Loads when `deps` change (`load` may return undefined to skip); an answer lands only while it is still the latest. */
export function useLoad<T>(load: () => Promise<T> | undefined, deps: DependencyList, then: (value: T) => void, fail: (e: unknown) => void = () => undefined): void {
  useEffect(() => {
    const work = load()
    if (!work) return
    let alive = true
    work.then((value) => alive && then(value)).catch((e: unknown) => alive && fail(e))
    return () => {
      alive = false
    }
  }, deps) // eslint-disable-line react-hooks/exhaustive-deps
}
