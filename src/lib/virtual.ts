import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'

// Windowing for long lists: only the rows near the viewport are in the DOM. Rows have a fixed
// height (grids are windowed by row). The list can sit anywhere inside its scroll container.

export interface VirtualRange {
  /** First and one-past-last row to render. */
  start: number
  end: number
  /** Pixels above the first rendered row; the list element keeps the full height. */
  offset: number
  total: number
}

export function useVirtualRows(options: {
  /** The element that scrolls. */
  scroller: RefObject<HTMLElement | null>
  /** The element whose children are the rows; its top is where row 0 starts. */
  list: RefObject<HTMLElement | null>
  count: number
  rowHeight: number
  overscan?: number
  /**
   * Where the scroller should be when this list first appears (coming back to a long list).
   * It is applied before the first measurement, so the right rows are rendered from the start.
   */
  initialScroll?: number
  /** False until the row height is real (a grid does not know it before its width is measured). */
  ready?: boolean
}): VirtualRange {
  const { scroller, list, count, rowHeight, overscan = 3, initialScroll = 0, ready = true } = options
  const restored = useRef(initialScroll <= 0)
  const [range, setRange] = useState({ start: 0, end: Math.min(count, 12) })
  const frame = useRef(0)

  const measure = () => {
    const s = scroller.current
    const l = list.current
    if (!s || !l || rowHeight <= 0) return
    const top = l.getBoundingClientRect().top - s.getBoundingClientRect().top
    const first = Math.floor(-top / rowHeight) - overscan
    const last = Math.ceil((-top + s.clientHeight) / rowHeight) + overscan
    const start = Math.max(0, Math.min(count, first))
    const end = Math.max(start, Math.min(count, last))
    setRange((r) => (r.start === start && r.end === end ? r : { start, end }))
  }
  const measureRef = useRef(measure)
  measureRef.current = measure

  useLayoutEffect(() => {
    const s = scroller.current
    // Applied once, as soon as the layout is real, and never again: if the list has become shorter
    // meanwhile the scroller simply clamps, and later changes to row height or count (the cover-size
    // slider, a resize) must not pull the view back towards the old position.
    if (s && !restored.current && ready) {
      s.scrollTop = initialScroll
      restored.current = true
    }
    measureRef.current()
  }, [count, rowHeight, scroller, initialScroll, ready])

  useEffect(() => {
    const s = scroller.current
    if (!s) return
    const schedule = () => {
      // Scroll and resize events only arrive after the first layout pass, so by now the saved
      // position has either been applied or the user has moved on; either way it is spent.
      restored.current = true
      if (frame.current) return
      frame.current = requestAnimationFrame(() => {
        frame.current = 0
        measureRef.current()
      })
    }
    s.addEventListener('scroll', schedule, { passive: true })
    const observer = new ResizeObserver(schedule)
    observer.observe(s)
    if (list.current?.parentElement) observer.observe(list.current.parentElement)
    return () => {
      s.removeEventListener('scroll', schedule)
      observer.disconnect()
      if (frame.current) cancelAnimationFrame(frame.current)
      frame.current = 0
    }
  }, [scroller, list])

  const start = Math.min(range.start, count)
  const end = Math.min(Math.max(range.end, start), count)
  return { start, end, offset: start * rowHeight, total: count * rowHeight }
}

/** The content-box width of an element, kept current. */
export function useWidth(ref: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const read = () => setWidth(el.clientWidth)
    read()
    const observer = new ResizeObserver(read)
    observer.observe(el)
    return () => observer.disconnect()
  }, [ref])
  return width
}

/** Milliseconds since the epoch, refreshed on an interval; for "running for 18 min" style text. */
export function useNow(intervalMs: number, active: boolean): number {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!active) return
    setNow(Date.now())
    const t = window.setInterval(() => setNow(Date.now()), intervalMs)
    return () => window.clearInterval(t)
  }, [intervalMs, active])
  return now
}
