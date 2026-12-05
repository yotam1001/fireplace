import { describe, expect, it } from 'vitest'
import { applyAllLabel, confidenceLabel, isConfident, pathPieces, rankSuggestions, sourceLabel } from './suggestions'
import type { SaveSuggestion } from '../types'

const s = (over: Partial<SaveSuggestion>): SaveSuggestion => ({
  path: 'C:\\x',
  displayPath: '%APPDATA%\\x',
  origin: 'GSE Saves',
  score: 50,
  kind: 'name',
  confidence: 'medium',
  ...over
})

describe('save suggestions', () => {
  it('says where a suggestion came from and how sure it is', () => {
    expect(sourceLabel(s({ kind: 'emulator' }))).toBe('GSE Saves emulator folder')
    expect(sourceLabel(s({ kind: 'portable' }))).toBe('Emulator saves in the game folder')
    expect(sourceLabel(s({ kind: 'gameFolder' }))).toBe('Next to the game')
    expect(sourceLabel(s({ kind: 'name' }))).toBe('Named like the game')
    expect(confidenceLabel('high')).toBe('Sure match')
    expect(confidenceLabel('low')).toBe('Possible')
  })

  it('ranks by score, then confidence', () => {
    const ranked = rankSuggestions([s({ path: 'a', score: 55, confidence: 'low' }), s({ path: 'b', score: 150, kind: 'emulator', confidence: 'high' }), s({ path: 'c', score: 55, confidence: 'medium' })])
    expect(ranked.map((x) => x.path)).toEqual(['b', 'c', 'a'])
  })

  it('offers only likely or sure matches for "use the N suggested folders"', () => {
    expect(isConfident(s({ confidence: 'high' }))).toBe(true)
    expect(isConfident(s({ confidence: 'medium' }))).toBe(true)
    expect(isConfident(s({ confidence: 'low' }))).toBe(false)
    expect(isConfident(undefined)).toBe(false)
    expect(applyAllLabel(1)).toBe('Use the suggested folder')
    expect(applyAllLabel(3)).toBe('Use the 3 suggested folders')
  })

  it('breaks paths only between folders', () => {
    expect(pathPieces('%APPDATA%\\GSE Saves\\367520')).toEqual(['%APPDATA%\\', 'GSE Saves\\', '367520'])
    expect(pathPieces('D:\\')).toEqual(['D:\\'])
    expect(pathPieces('Supercalifragilistic')).toEqual(['Supercalifragilistic'])
    expect(pathPieces('%APPDATA%\\GSE Saves\\367520').join('')).toBe('%APPDATA%\\GSE Saves\\367520')
  })
})
