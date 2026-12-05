import { describe, expect, it } from 'vitest'
import type { BackupContents } from '../types'
import { available, buildTree, changeText, filesUnder, KIND, newBytes } from './SavesTab'

describe('what changed between backups', () => {
  it('says what was added, changed and removed, and nothing when there is nothing to compare', () => {
    expect(changeText({ id: 'a', files: { added: 2, changed: 1, removed: 0 } })).toBe('+2 files · 1 changed')
    expect(changeText({ id: 'a', files: { added: 1, changed: 0, removed: 3 } })).toBe('+1 file · 3 removed')
    expect(changeText({ id: 'a', files: { added: 0, changed: 0, removed: 0 } })).toBe('Same files')
    expect(changeText({ id: 'a', files: null })).toBeNull()
    expect(changeText(undefined)).toBeNull()
  })

  it('names every kind of backup, including ones taken during play', () => {
    expect(KIND.session.label).toBe('During play')
    expect(Object.keys(KIND).sort()).toEqual(['auto', 'manual', 'preUpdate', 'safety', 'session'])
  })
})

describe('browsing a backup', () => {
  const contents: BackupContents = {
    sources: [
      { index: 0, stored: String.raw`%APPDATA%\Studio\Game`, local: String.raw`C:\Users\Ann\AppData\Roaming\Studio\Game` },
      { index: 1, stored: String.raw`%GAMEDIR%\saves`, local: null }
    ],
    files: [
      { source: 0, path: 'slot10.sav', size: 3, modifiedMs: null },
      { source: 0, path: 'profile/settings.ini', size: 5, modifiedMs: null },
      { source: 0, path: 'slot2.sav', size: 4, modifiedMs: null },
      { source: 0, path: 'profile/deep/keys.ini', size: 1, modifiedMs: null },
      { source: 1, path: 'x.dat', size: 9, modifiedMs: null }
    ]
  }

  it('builds one tree per folder, folders first, names in natural order', () => {
    const [first, second] = buildTree(contents)
    expect(first?.name).toBe(String.raw`%APPDATA%\Studio\Game`)
    expect(first?.children.map((c) => c.name)).toEqual(['profile', 'slot2.sav', 'slot10.sav'])
    expect(second?.name).toBe(String.raw`%GAMEDIR%\saves`)
    const profile = first?.children[0]
    expect(profile && filesUnder(profile).map((f) => f.path)).toEqual(['profile/deep/keys.ini', 'profile/settings.ini'])
    expect(first && filesUnder(first)).toHaveLength(4)
  })
})

describe('sizes and missing files', () => {
  it('says what is new only when some of it is shared', () => {
    expect(newBytes({ format: 'snapshot', addedBytes: 0, sizeBytes: 4096 })).toBeNull()
    expect(newBytes({ format: 'snapshot', addedBytes: 4096, sizeBytes: 4096 })).toBeNull()
    expect(newBytes({ format: 'snapshot', addedBytes: 1024, sizeBytes: 4096 })).toBe('+1.0 KB new')
    expect(newBytes({ format: 'zip', addedBytes: 1024, sizeBytes: 4096 })).toBeNull()
  })
  it('never offers a missing file for restoring', () => {
    const [root] = buildTree({ sources: [{ index: 0, stored: 'S', local: 'C:\S' }], files: [{ source: 0, path: 'a', size: 1, modifiedMs: null }, { source: 0, path: 'b', size: 1, modifiedMs: null, missing: true }] })
    expect(filesUnder(root!).length).toBe(2)
    expect(available(root!).map((n) => n.path)).toEqual(['a'])
  })
})
