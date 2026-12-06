import { describe, expect, it } from 'vitest'
import { DEFAULTS, parsePrefs } from './prefs'

describe('parsePrefs', () => {
  it('gives the defaults (Hearth, ember, comfortable, rounded) when nothing is saved', () => {
    expect(parsePrefs(null)).toEqual(DEFAULTS)
    expect(parsePrefs('not json')).toEqual(DEFAULTS)
  })

  it('keeps a saved look', () => {
    const prefs = parsePrefs(JSON.stringify({ theme: 'paper', accent: 'lake', density: 'compact', corners: 'sharp' }))
    expect(prefs).toMatchObject({ theme: 'paper', accent: 'lake', density: 'compact', corners: 'sharp' })
  })

  it('replaces an unknown or malformed look with the default, keeping the rest', () => {
    const prefs = parsePrefs(JSON.stringify({ theme: 'neon', accent: 42, density: null, corners: 'SHARP', layout: 'list' }))
    expect(prefs).toMatchObject({ theme: 'hearth', accent: 'ember', density: 'comfortable', corners: 'rounded', layout: 'list' })
  })

  it('reads prefs saved before themes existed', () => {
    expect(parsePrefs(JSON.stringify({ layout: 'grid', coverSize: 200 }))).toMatchObject({ coverSize: 200, theme: 'hearth' })
  })
})
