import { describe, expect, it } from 'vitest'
import { leaveGhost, railLook, railSteps } from './motion'

// Just enough of the DOM for leaveGhost: a tree of elements with attributes, classes and scroll.
class El {
  attrs = new Map<string, string>()
  classes = new Set<string>()
  children: El[] = []
  parentNode: El | null = null
  style: Record<string, string> = {}
  scrollTop = 0
  scrollLeft = 0
  constructor(
    public name: string,
    public root = false
  ) {}
  get isConnected(): boolean {
    return this.root || (this.parentNode?.isConnected ?? false)
  }
  get nextSibling(): El | null {
    const siblings = this.parentNode?.children ?? []
    return siblings[siblings.indexOf(this) + 1] ?? null
  }
  get classList() {
    return { add: (c: string) => void this.classes.add(c), contains: (c: string) => this.classes.has(c) }
  }
  setAttribute(k: string, v: string) {
    this.attrs.set(k, v)
  }
  removeAttribute(k: string) {
    this.attrs.delete(k)
  }
  append(...kids: El[]) {
    for (const k of kids) {
      k.parentNode = this
      this.children.push(k)
    }
    return this
  }
  insertBefore(node: El, ref: El | null) {
    node.parentNode = this
    const at = ref ? this.children.indexOf(ref) : -1
    if (at < 0) this.children.push(node)
    else this.children.splice(at, 0, node)
  }
  remove() {
    if (!this.parentNode) return
    this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1)
    this.parentNode = null
  }
  all(): El[] {
    return this.children.flatMap((c) => [c, ...c.all()])
  }
  querySelectorAll(sel: string): El[] {
    if (sel === '*') return this.all()
    return this.all().filter((e) => e.attrs.has('id') || e.attrs.has('role') || e.attrs.has('name'))
  }
  cloneNode(): El {
    const copy = new El(this.name)
    copy.attrs = new Map(this.attrs)
    copy.classes = new Set(this.classes)
    copy.append(...this.children.map((c) => c.cloneNode()))
    return copy
  }
}

function setup() {
  const body = new El('body', true)
  const before = new El('before')
  const node = new El('dialog')
  node.setAttribute('role', 'dialog')
  node.setAttribute('id', 'd1')
  const list = new El('list')
  list.setAttribute('id', 'list')
  list.scrollTop = 120
  const radio = new El('radio')
  radio.setAttribute('name', 'corner')
  list.append(radio)
  node.append(new El('head'), list)
  const after = new El('after')
  body.append(before, node, after)
  const queued: (() => void)[] = []
  const timers: { run: () => void; ms: number }[] = []
  const options = { reduced: false, settle: (run: () => void) => void queued.push(run), later: (run: () => void, ms: number) => void timers.push({ run, ms }) }
  return { body, node, after, queued, timers, options }
}

const ghost = (node: El) => node as unknown as HTMLElement

describe('leaveGhost', () => {
  it('leaves an inert, nameless copy where the element was, scrolled as it was, and removes it later', () => {
    const t = setup()
    leaveGhost(ghost(t.node), 140, t.options)
    t.node.remove() // what React does right after the ref is let go
    t.queued.forEach((run) => run())
    const copy = t.body.children[1] as El
    expect(t.body.children.map((c) => c.name)).toEqual(['before', 'dialog', 'after'])
    expect(copy).not.toBe(t.node)
    expect(copy.attrs.has('role')).toBe(false)
    expect(copy.attrs.has('id')).toBe(false)
    expect(copy.all().some((e) => e.attrs.has('id'))).toBe(false)
    expect(copy.all().some((e) => e.attrs.has('name'))).toBe(false) // a cloned radio would join the live group
    expect(copy.attrs.get('aria-hidden')).toBe('true')
    expect(copy.attrs.has('inert')).toBe(true)
    expect(copy.classes.has('is-leaving')).toBe(true)
    expect(copy.style.pointerEvents).toBe('none')
    expect(copy.children[1]?.scrollTop).toBe(120)
    expect(t.timers).toHaveLength(1)
    expect(t.timers[0]?.ms).toBeGreaterThanOrEqual(140) // a fallback: the copy normally goes when its animation ends
    t.timers[0]?.run()
    expect(t.body.children.map((c) => c.name)).toEqual(['before', 'after'])
  })

  it('leaves nothing when the element stays in the page (a ref re-attached, as StrictMode does)', () => {
    const t = setup()
    leaveGhost(ghost(t.node), 140, t.options)
    t.queued.forEach((run) => run())
    expect(t.body.children).toHaveLength(3)
    expect(t.timers).toHaveLength(0)
  })

  it('leaves nothing under reduced motion, or when the whole region went with it', () => {
    const t = setup()
    leaveGhost(ghost(t.node), 140, { ...t.options, reduced: true })
    expect(t.queued).toHaveLength(0)

    const u = setup()
    leaveGhost(ghost(u.node), 140, u.options)
    u.body.root = false // the parent itself left the page
    u.node.remove()
    u.queued.forEach((run) => run())
    expect(u.body.children).toHaveLength(2)
  })

  it('does nothing for an element that is not in a parent', () => {
    const lone = new El('lone')
    const queued: (() => void)[] = []
    leaveGhost(ghost(lone), 100, { reduced: false, settle: (run) => void queued.push(run) })
    expect(queued).toHaveLength(0)
  })
})

describe('the sidebar folding', () => {
  it('fades the words before narrowing, and widens before the words come back', () => {
    expect(railSteps(true, false)).toEqual([
      { phase: 'fade-out', ms: 80 },
      { phase: 'shrink', ms: 200 }
    ])
    expect(railSteps(false, false)).toEqual([
      { phase: 'grow', ms: 200 },
      { phase: 'fade-in', ms: 120 }
    ])
  })

  it('jumps straight to the end under reduced motion', () => {
    expect(railSteps(true, true)).toEqual([])
    expect(railSteps(false, true)).toEqual([])
  })

  it('keeps the page laid out for the rail while the panel moves, so the grid reflows once', () => {
    // Folding: the page takes its new width at the start, the panel narrows over it.
    expect(railLook('fade-out', false)).toEqual({ layout: 'full', panel: 'wide', slot: 'narrow', quiet: true })
    expect(railLook('shrink', false)).toEqual({ layout: 'full', panel: 'narrow', slot: 'narrow', quiet: true })
    expect(railLook(null, true)).toEqual({ layout: 'rail', panel: 'narrow', slot: 'narrow', quiet: false })
    // Unfolding: the panel widens over the page; the page gives way once it is wide.
    expect(railLook('grow', true)).toEqual({ layout: 'full', panel: 'wide', slot: 'narrow', quiet: true })
    expect(railLook('fade-in', true)).toEqual({ layout: 'full', panel: 'wide', slot: 'wide', quiet: false })
    expect(railLook(null, false)).toEqual({ layout: 'full', panel: 'wide', slot: 'wide', quiet: false })
  })
})
