// The seed for a game's generated cover: everything here is a pure function of the game's name,
// so a game keeps the same cover on every launch and on every PC.

export interface Palette {
  /** The darkest tone; also the scrim behind the title. */
  deep: string
  shade: string
  mid: string
  /** The luminous colour; also used to tint the game page. */
  hot: string
  light: string
}

/** Pigments chosen to sit in a firelit room: deep grounds, one glowing colour, one pale highlight. */
export const PALETTES: readonly Palette[] = [
  { deep: '#1a0d09', shade: '#3d1a10', mid: '#8a3214', hot: '#ee6a2c', light: '#ffcf8a' }, // ember
  { deep: '#130e1d', shade: '#2b1f47', mid: '#5a3a7e', hot: '#d0708f', light: '#ffc9a3' }, // dusk
  { deep: '#0a1411', shade: '#143027', mid: '#24594a', hot: '#63b487', light: '#f2dc98' }, // pine
  { deep: '#08111d', shade: '#12294a', mid: '#1f4d7a', hot: '#56a6cc', light: '#f6d391' }, // deep sea
  { deep: '#17090c', shade: '#3a1019', mid: '#7a1e2c', hot: '#de4f61', light: '#f8c4ab' }, // oxblood
  { deep: '#151108', shade: '#33270d', mid: '#6b5218', hot: '#d2a93d', light: '#fbe9ae' }, // brass
  { deep: '#0c1114', shade: '#1d2b33', mid: '#3a5560', hot: '#93bcc8', light: '#f7eedd' }, // slate
  { deep: '#120b14', shade: '#2d1530', mid: '#57265a', hot: '#34a9a0', light: '#f5dcb6' }, // plum and teal
  { deep: '#10120a', shade: '#262d12', mid: '#4d5a22', hot: '#cc6a31', light: '#f3deae' }, // moss and rust
  { deep: '#0b0d21', shade: '#1a1d4d', mid: '#33388c', hot: '#f2755d', light: '#ffdda6' }, // indigo and coral
  { deep: '#141110', shade: '#2c2622', mid: '#5b4f45', hot: '#c2ab91', light: '#f8f1e6' }, // bone
  { deep: '#071414', shade: '#0c2f2e', mid: '#12595a', hot: '#e3a83c', light: '#f9ebc9' } // teal night
]

export const COMPOSITIONS = ['sun', 'ridges', 'arcs', 'bands', 'arch', 'orbit', 'stars', 'shards', 'blocks', 'dunes'] as const
export type Composition = (typeof COMPOSITIONS)[number]

/** FNV-1a over the lower-cased, trimmed name. */
export function hashName(name: string): number {
  let h = 0x811c9dc5
  const s = name.trim().toLowerCase()
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i)
    h = Math.imul(h, 0x01000193)
  }
  return h >>> 0
}

/** mulberry32: a small deterministic generator, good enough for layout decisions. */
export function seededRandom(seed: number): () => number {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

export interface ArtSeed {
  seed: number
  palette: Palette
  composition: Composition
}

export function artFor(name: string): ArtSeed {
  const seed = hashName(name)
  const palette = PALETTES[seed % PALETTES.length] as Palette
  const composition = COMPOSITIONS[(seed >>> 8) % COMPOSITIONS.length] as Composition
  return { seed, palette, composition }
}

function channels(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1), 16)
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255]
}

/** Linear mix of two #rrggbb colours; t = 0 gives `a`. */
export function mix(a: string, b: string, t: number): string {
  const ca = channels(a)
  const cb = channels(b)
  const k = Math.min(1, Math.max(0, t))
  const out = ca.map((v, i) => Math.round(v + ((cb[i] as number) - v) * k))
  return `#${out.map((v) => v.toString(16).padStart(2, '0')).join('')}`
}

/** "r g b" for use in `rgb(var(--tint) / α)`. */
export function rgbTriplet(hex: string): string {
  return channels(hex).join(' ')
}

/** How large the title is set on a generated cover, as a share of the cover's width. */
export function titleScale(name: string): 'xl' | 'l' | 'm' | 's' | 'xs' {
  const n = name.trim().length
  const longestWord = name.split(/\s+/).reduce((m, w) => Math.max(m, w.length), 0)
  if (n <= 9 && longestWord <= 7) return 'xl'
  if (n <= 18 && longestWord <= 9) return 'l'
  if (n <= 30 && longestWord <= 10) return 'm'
  if (n <= 48 && longestWord <= 13) return 's'
  return 'xs'
}
