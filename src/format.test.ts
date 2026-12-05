import { describe, expect, it } from 'vitest'
import { fileNameOf, formatBytes, formatPlaytime, formatRelative, hueFor, initials } from './format'

describe('formatPlaytime', () => {
  it('covers the ranges', () => {
    expect(formatPlaytime(0)).toBe('Not played yet')
    expect(formatPlaytime(30)).toBe('Under a minute')
    expect(formatPlaytime(60 * 45)).toBe('45 min')
    expect(formatPlaytime(60 * 115)).toBe('1 h 55 min')
    expect(formatPlaytime(3600 * 9 + 60 * 59)).toBe('9 h 59 min')
    expect(formatPlaytime(3600 * 10)).toBe('10 h')
    expect(formatPlaytime(3600 * 123)).toBe('123 h')
  })
})

describe('formatBytes', () => {
  it('scales units', () => {
    expect(formatBytes(0)).toBe('0 KB')
    expect(formatBytes(40)).toBe('< 0.1 KB')
    expect(formatBytes(400)).toBe('0.4 KB')
    expect(formatBytes(2048)).toBe('2.0 KB')
    expect(formatBytes(5 * 1024 * 1024)).toBe('5.0 MB')
    expect(formatBytes(300 * 1024 * 1024)).toBe('300 MB')
    expect(formatBytes(3 * 1024 ** 3)).toBe('3.0 GB')
  })
})

describe('formatRelative', () => {
  const now = new Date(2026, 5, 15, 12, 0, 0)
  const ago = (ms: number) => new Date(now.getTime() - ms).toISOString()
  it('reads naturally', () => {
    expect(formatRelative(null, now)).toBe('Never')
    expect(formatRelative('not a date', now)).toBe('Unknown')
    expect(formatRelative(ago(10_000), now)).toBe('Just now')
    expect(formatRelative(ago(12 * 60_000), now)).toBe('12 min ago')
    expect(formatRelative(ago(3 * 3_600_000), now)).toBe('3 h ago')
    expect(formatRelative(ago(20 * 3_600_000), now)).toBe('Yesterday')
    expect(formatRelative(ago(3 * 86_400_000), now)).toBe('3 days ago')
    expect(formatRelative(ago(40 * 86_400_000), now)).toMatch(/2026/)
  })
})

describe('placeholders', () => {
  it('derives initials and a stable hue', () => {
    expect(initials('Hollow Knight')).toBe('HK')
    expect(initials('celeste')).toBe('CE')
    expect(initials('  ')).toBe('?')
    expect(hueFor('Hades')).toBe(hueFor('Hades'))
    expect(hueFor('Hades')).toBeGreaterThanOrEqual(0)
    expect(hueFor('Hades')).toBeLessThan(360)
  })
  it('takes the last path segment', () => {
    expect(fileNameOf('C:\\Games\\Foo\\foo.exe')).toBe('foo.exe')
  })
})
