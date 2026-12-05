// @vitest-environment happy-dom
import { act, createElement, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { TabIndicator } from './ui'

// happy-dom does no layout: each tab reports the box written on it.
const box = (el: HTMLElement, k: string) => Number(el.dataset[k] ?? 0)
const saved = new Map<string, PropertyDescriptor | undefined>()
beforeAll(() => {
  ;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
  for (const [prop, key] of [
    ['offsetLeft', 'x'],
    ['offsetTop', 'y'],
    ['offsetWidth', 'w'],
    ['offsetHeight', 'h']
  ] as const) {
    saved.set(prop, Object.getOwnPropertyDescriptor(HTMLElement.prototype, prop))
    Object.defineProperty(HTMLElement.prototype, prop, { configurable: true, get: function (this: HTMLElement) { return box(this, key) } })
  }
})
afterAll(() => {
  for (const [prop, d] of saved) if (d) Object.defineProperty(HTMLElement.prototype, prop, d)
})

let select: (key: string) => void = () => undefined

// A tab list the way the app writes one: the list's own ref is attached after its children's
// layout effects run, which is what used to leave the mark unplaced on the first paint.
function Tabs({ line }: { line?: boolean }) {
  const [tab, setTab] = useState('a')
  select = setTab
  const tabs: [string, number, number][] = [
    ['a', 0, 80],
    ['b', 80, 120]
  ]
  return createElement(
    'div',
    { role: 'tablist' },
    ...tabs.map(([key, x, w]) => createElement('button', { key, role: 'tab', 'aria-selected': tab === key, 'data-x': x, 'data-y': 4, 'data-w': w, 'data-h': 30 })),
    createElement(TabIndicator, { selected: tab, line, inset: line ? 10 : 0 })
  )
}

function mount(line?: boolean) {
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  act(() => root.render(createElement(Tabs, { line })))
  return { mark: () => host.querySelector<HTMLElement>('.tab-indicator'), unmount: () => act(() => root.unmount()) }
}

describe('TabIndicator', () => {
  it('is placed under the selected tab on mount, without sliding in', () => {
    const t = mount()
    const mark = t.mark()
    expect(mark).not.toBeNull()
    expect(mark?.style.visibility).not.toBe('hidden')
    expect(mark?.style.transform).toBe('translate(0px, 4px)')
    expect(mark?.style.width).toBe('80px')
    expect(mark?.style.height).toBe('30px')
    expect(mark?.style.transition).toBe('none')
    t.unmount()
  })

  it('slides to a newly selected tab', () => {
    const t = mount()
    act(() => select('b'))
    expect(t.mark()?.style.transform).toBe('translate(80px, 4px)')
    expect(t.mark()?.style.width).toBe('120px')
    expect(t.mark()?.style.transition).toBe('')
    t.unmount()
  })

  it('as a line, follows only the left end and width, trimmed at both ends', () => {
    const t = mount(true)
    expect(t.mark()?.style.transform).toBe('translateX(10px)')
    expect(t.mark()?.style.width).toBe('60px')
    expect(t.mark()?.classList.contains('is-line')).toBe(true)
    t.unmount()
  })
})
