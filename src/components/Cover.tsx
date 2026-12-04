import { memo, useEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { api } from '../api'
import { artFor, rgbTriplet, titleScale } from '../lib/art'
import { artworkApi, type ArtKind } from '../lib/artwork'
import type { CoverArt, Game } from '../types'
import { GeneratedArt } from './GeneratedArt'

// ---- loading -------------------------------------------------------------------------
// One bounded cache for every image the backend hands over. A value that has already arrived is
// read synchronously, so a cover that was on screen a moment ago does not flash on the way back.
// Only mounted components ask for art, and the long lists are windowed, so a large library loads
// art for what is on screen and little more.

interface Entry<T> {
  promise: Promise<T | null>
  value?: T | null
  size: number
}
const cache = new Map<string, Entry<unknown>>()
const MAX_ENTRIES = 700
const MAX_CHARS = 180_000_000
let cachedChars = 0

function sizeOf(value: unknown): number {
  if (typeof value === 'string') return value.length
  if (value && typeof value === 'object' && 'dataUrl' in value) return String((value as CoverArt).dataUrl).length
  return 16
}

function evict(): void {
  for (const [key, entry] of cache) {
    if (cache.size <= MAX_ENTRIES && cachedChars <= MAX_CHARS) break
    if (entry.value === undefined) continue
    cache.delete(key)
    cachedChars -= entry.size
  }
}

function load<T>(key: string, fetcher: () => Promise<T | null>): Entry<T> {
  const hit = cache.get(key) as Entry<T> | undefined
  if (hit) {
    // Most recently used goes to the back of the queue.
    cache.delete(key)
    cache.set(key, hit as Entry<unknown>)
    return hit
  }
  const entry: Entry<T> = { promise: Promise.resolve(null), size: 0 }
  entry.promise = fetcher().then(
    (value) => {
      entry.value = value
      if (cache.get(key) === entry) {
        entry.size = sizeOf(value)
        cachedChars += entry.size
        evict()
      }
      return value
    },
    (reason) => {
      if (import.meta.env.DEV) console.warn(`Artwork did not load (${key}):`, reason)
      // A failed load is not remembered: the next mount tries again.
      if (cache.get(key) === entry) cache.delete(key)
      return null
    }
  )
  cache.set(key, entry as Entry<unknown>)
  return entry
}

/** For diagnostics: how much art is being held. */
export function coverCacheStats(): { entries: number; megabytes: number } {
  return { entries: cache.size, megabytes: Math.round(cachedChars / 1_000_000) }
}

/**
 * `value`: undefined while loading, null when there is nothing.
 * `late`: this art did not exist when the component mounted (a match landed afterwards), so it
 * should be revealed rather than simply shown.
 */
export function useLoaded<T>(key: string | null, fetcher: () => Promise<T | null>): { value: T | null | undefined; late: boolean } {
  const read = (): T | null | undefined => (key ? (cache.get(key) as Entry<T> | undefined)?.value : null)
  const [state, setState] = useState<{ key: string | null; value: T | null | undefined }>(() => ({ key, value: read() }))
  const firstKey = useRef(key)
  const fetchRef = useRef(fetcher)
  fetchRef.current = fetcher
  useEffect(() => {
    if (!key) return
    let alive = true
    const entry = load<T>(key, () => fetchRef.current())
    if (entry.value !== undefined) {
      setState((s) => (s.key === key && s.value === entry.value ? s : { key, value: entry.value }))
      return
    }
    void entry.promise.then((value) => alive && setState({ key, value }))
    return () => {
      alive = false
    }
  }, [key])
  const value = state.key === key ? state.value : read()
  return { value, late: key !== null && key !== firstKey.current }
}

const ownKey = (game: Game) => `${game.id}|own|${game.coverFile}|${game.exePath}`
const steamKey = (game: Game, kind: ArtKind) => {
  const art = game.artwork
  return art && art[kind] ? `${game.id}|steam|${kind}|${art.appId}|${art.rev}` : null
}

/** Drops cached art for games that were removed or whose artwork changed. */
export function pruneCoverCache(games: readonly Game[]): void {
  const live = new Set<string>()
  for (const g of games) {
    live.add(ownKey(g))
    for (const kind of ['cover', 'hero', 'logo', 'icon'] as const) {
      const k = steamKey(g, kind)
      if (k) live.add(k)
    }
  }
  const ids = new Set(games.map((g) => g.id))
  for (const [key, entry] of cache) {
    // Achievement icons belong to a game, not to a version of its artwork: they go when the game goes.
    if (key.includes('|ach|') && ids.has(key.slice(0, key.indexOf('|')))) continue
    if (!live.has(key) && !live.has(key.replace(/\|tint$/, ''))) {
      cache.delete(key)
      if (entry.value !== undefined) cachedChars -= entry.size
    }
  }
}

export interface Poster {
  /** The image to show as the cover, if it has loaded. */
  image: string | null
  /** The executable's icon, shown as a seal on generated art. */
  icon: string | null
  /** A real image exists for this game but has not arrived yet. */
  pending: boolean
  late: boolean
}

/**
 * The cover for a game: the user's own image, else Steam's, else none (generated art).
 * The backend's `getCover` (which extracts the exe icon) is only called when it is needed:
 * for a user image, or for the icon on a generated cover.
 */
export function usePoster(game: Game): Poster {
  const steamCover = !game.coverFile ? steamKey(game, 'cover') : null
  const steam = useLoaded<string>(steamCover, () => artworkApi.getArt(game.id, 'cover'))
  // Steam cover expected and not known to be missing: do not ask for the exe icon.
  const needOwn = Boolean(game.coverFile) || !steamCover || steam.value === null
  const own = useLoaded<CoverArt>(needOwn ? ownKey(game) : null, () => api.getCover(game.id))
  if (own.value?.kind === 'image') return { image: own.value.dataUrl, icon: null, pending: false, late: own.late }
  if (steam.value) return { image: steam.value, icon: null, pending: false, late: steam.late }
  const icon = own.value?.kind === 'icon' ? own.value.dataUrl : null
  const pending = (Boolean(game.coverFile) && own.value === undefined) || (steamCover !== null && steam.value === undefined)
  return { image: null, icon, pending, late: false }
}

/** Steam's wide banner or logo wordmark for a game, when it has one. */
export function useSteamArt(game: Game, kind: 'hero' | 'logo'): { src: string | null; late: boolean } {
  const got = useLoaded<string>(steamKey(game, kind), () => artworkApi.getArt(game.id, kind))
  return { src: got.value ?? null, late: got.late }
}

/** One luminous colour pulled from an image, as "r g b". */
function extractTint(dataUrl: string): Promise<string | null> {
  return new Promise((resolve) => {
    const img = new Image()
    img.onerror = () => resolve(null)
    img.onload = () => {
      try {
        const size = 24
        const canvas = document.createElement('canvas')
        canvas.width = size
        canvas.height = size
        const ctx = canvas.getContext('2d', { willReadFrequently: true })
        if (!ctx) return resolve(null)
        ctx.drawImage(img, 0, 0, size, size)
        const { data } = ctx.getImageData(0, 0, size, size)
        let r = 0
        let g = 0
        let b = 0
        let total = 0
        for (let i = 0; i < data.length; i += 4) {
          const pr = data[i] as number
          const pg = data[i + 1] as number
          const pb = data[i + 2] as number
          const max = Math.max(pr, pg, pb)
          const min = Math.min(pr, pg, pb)
          // Colourful, reasonably bright pixels decide the tint; greys and near-blacks barely count.
          const weight = ((max - min) / 255) ** 2 * (max / 255) + 0.002
          r += pr * weight
          g += pg * weight
          b += pb * weight
          total += weight
        }
        r /= total
        g /= total
        b /= total
        // Lift it so it reads as light on a dark page.
        const peak = Math.max(r, g, b, 1)
        const lift = Math.max(1, 215 / peak)
        resolve([r, g, b].map((v) => Math.round(Math.min(255, v * lift))).join(' '))
      } catch {
        resolve(null)
      }
    }
    img.src = dataUrl
  })
}

/** The colour that tints a game's page: taken from its artwork, or from its generated palette. */
export function useTint(game: Game): string {
  const poster = usePoster(game)
  const hero = useSteamArt(game, 'hero')
  const source = hero.src ?? poster.image
  const base = hero.src ? steamKey(game, 'hero') : game.coverFile ? ownKey(game) : (steamKey(game, 'cover') ?? ownKey(game))
  const tint = useLoaded<string>(source ? `${base}|tint` : null, () => extractTint(source as string))
  return tint.value ?? rgbTriplet(artFor(game.name).palette.hot)
}

// ---- covers --------------------------------------------------------------------------

interface CoverProps {
  game: Game
  /** Leave the title off generated art (used where the name is already set beside the cover). */
  plain?: boolean
  className?: string
  style?: CSSProperties
}

/**
 * A game's 2:3 cover. With real artwork it is that image. Without, it is generated art with the
 * title set on it and the game's icon as a small seal. When artwork arrives for a game that was
 * showing generated art, it develops into view over the generated piece.
 */
export const Cover = memo(function Cover({ game, plain = false, className = '', style }: CoverProps) {
  const poster = usePoster(game)
  const { palette } = artFor(game.name)
  const vars = { ...style, '--cover-deep': palette.deep, '--cover-light': palette.light } as CSSProperties
  const real = poster.image !== null
  // Generated art is drawn when it is the cover, and kept underneath while late artwork develops.
  const generated = !real && !poster.pending
  const under = real && poster.late
  return (
    <div className={`cover cover-poster ${real ? 'cover-image' : poster.pending ? 'cover-pending' : 'cover-generated'} ${className}`} style={vars}>
      {(generated || under) && <GeneratedArt name={game.name} />}
      {generated && (
        <>
          {!plain && <span className="cover-scrim" aria-hidden="true" />}
          {poster.icon && (
            <span className="cover-seal" aria-hidden="true">
              <img src={poster.icon} alt="" draggable={false} />
            </span>
          )}
          {!plain && (
            <span className={`cover-title cover-title-${titleScale(game.name)}`} aria-hidden="true">
              {game.name}
            </span>
          )}
          <span className="cover-grain" aria-hidden="true" />
        </>
      )}
      {real && <img className={`cover-img ${poster.late ? 'art-reveal' : 'art-in'}`} src={poster.image as string} alt="" draggable={false} decoding="async" />}
    </div>
  )
})

function monogram(name: string): string {
  const m = name.match(/[\p{L}\p{N}]/u)
  return m ? m[0].toUpperCase() : '?'
}

/** True once the element has come near the viewport; used to ask for art only for what is visible. */
export function useSeen<T extends Element>(): [RefObject<T | null>, boolean] {
  const ref = useRef<T>(null)
  const [seen, setSeen] = useState(false)
  useEffect(() => {
    const el = ref.current
    if (!el || seen) return
    if (typeof IntersectionObserver === 'undefined') {
      setSeen(true)
      return
    }
    const observer = new IntersectionObserver(
      (hits) => {
        if (hits.some((h) => h.isIntersecting)) {
          setSeen(true)
          observer.disconnect()
        }
      },
      { rootMargin: '240px' }
    )
    observer.observe(el)
    return () => observer.disconnect()
  }, [seen])
  return [ref, seen]
}

/**
 * The small square beside a game's name. In order: Steam's own small icon for the game, when it
 * is matched; else the executable's icon on a tile in the game's generated colours; else a
 * monogram on that tile. A user-chosen cover does not change it. Art is only asked for once the
 * tile is near the viewport, and the executable's icon is not asked for at all when Steam has one.
 */
export const Thumb = memo(function Thumb({ game, className = '' }: { game: Game; className?: string }) {
  const [ref, seen] = useSeen<HTMLSpanElement>()
  const steamIcon = steamKey(game, 'icon')
  const steam = useLoaded<string>(seen ? steamIcon : null, () => artworkApi.getArt(game.id, 'icon'))
  // An image that will not decode is treated like one that was never there.
  const [broken, setBroken] = useState<string[]>([])
  const steamSrc = steamIcon && steam.value && !broken.includes(steam.value) ? steam.value : null
  // Known to have no usable Steam icon: none is listed, or it was asked for and came back empty or
  // would not decode. A tile that has not been asked yet (off screen) is not "missing".
  const steamMissing = steamIcon === null || (seen && (steam.value === null || (steam.value !== undefined && steamSrc === null)))
  const own = useLoaded<CoverArt>(seen && steamMissing ? ownKey(game) : null, () => api.getCover(game.id))
  const exeSrc = !steamSrc && own.value?.kind === 'icon' && !broken.includes(own.value.dataUrl) ? own.value.dataUrl : null
  // Already in the cache when the tile appeared: show it at once. Arrived afterwards: fade it in.
  const instant = useRef(steamSrc !== null)
  const waitingForSteam = steamIcon !== null && !steamMissing && !steamSrc
  const { palette } = artFor(game.name)
  const style = { '--cover-deep': palette.deep, '--cover-mid': palette.mid, '--cover-hot': palette.hot, '--cover-light': palette.light } as CSSProperties
  const fail = (src: string) => setBroken((b) => (b.includes(src) ? b : [...b, src]))
  return (
    <span ref={ref} className={`thumb${steamSrc ? ' has-steam' : ''} ${className}`} style={style} aria-hidden="true">
      {exeSrc ? (
        <img className="thumb-icon" src={exeSrc} alt="" draggable={false} onError={() => fail(exeSrc)} />
      ) : (
        // While Steam's icon is on its way the tile stays plain, so a letter does not flash first.
        !steamSrc && !waitingForSteam && <span className="thumb-letter">{monogram(game.name)}</span>
      )}
      {steamSrc && <img className={`thumb-steam${instant.current ? '' : ' art-in'}`} src={steamSrc} alt="" draggable={false} decoding="async" onError={() => fail(steamSrc)} />}
    </span>
  )
})

/** A landscape tile: Steam's banner when there is one, else a crop of the cover, else generated art. */
export const WideArt = memo(function WideArt({ game, className = '' }: { game: Game; className?: string }) {
  const hero = useSteamArt(game, 'hero')
  const expectsHero = Boolean(game.artwork?.hero)
  const poster = usePoster(game)
  const src = hero.src ?? (expectsHero ? null : poster.image)
  const waiting = !src && (expectsHero || poster.pending)
  const late = hero.src ? hero.late : poster.late
  return (
    <div className={`cover cover-wide ${src ? 'cover-image' : waiting ? 'cover-pending' : 'cover-generated'} ${className}`}>
      {((!src && !waiting) || (src && late)) && <GeneratedArt name={game.name} wide />}
      {!src && !waiting && <span className="cover-grain" aria-hidden="true" />}
      {src && <img className={`cover-img${hero.src ? '' : ' is-crop'} ${late ? 'art-reveal' : 'art-in'}`} src={src} alt="" draggable={false} decoding="async" />}
    </div>
  )
})

/**
 * The full-bleed art behind a game page or the library feature: Steam's banner sharp, else the
 * cover blurred into a wash of its colours, else the wide form of the generated art. Which of
 * the three it is, is known from the game record before any image has loaded.
 */
export function Backdrop({ game, soft = false, style }: { game: Game; soft?: boolean; style?: CSSProperties }) {
  const expectsHero = Boolean(game.artwork?.hero)
  const hero = useSteamArt(game, 'hero')
  const poster = usePoster(game)
  const mode = expectsHero ? 'hero' : poster.image || poster.pending ? 'blur' : 'generated'
  const late = mode === 'hero' ? hero.late : poster.late
  const src = mode === 'hero' ? hero.src : mode === 'blur' ? poster.image : null
  return (
    <div className={`backdrop backdrop-${mode}${soft ? ' backdrop-soft' : ''}`} aria-hidden="true" style={style}>
      {(mode === 'generated' || late) && <GeneratedArt name={game.name} wide />}
      {src && <img className={`backdrop-img ${late ? 'art-reveal' : 'art-in'}`} src={src} alt="" draggable={false} />}
      {mode !== 'hero' && <span className="cover-grain" />}
      <span className="backdrop-grade" />
    </div>
  )
}

/**
 * The game's name as its heading. The name is always there as text; Steam's logo wordmark takes
 * its place once the image has actually loaded, so the heading is never empty.
 */
/** The game's name, or its logo once that has loaded. With `onOpen`, the title is also the link to the game's page. */
export function GameTitle({ game, id, className = '', onOpen }: { game: Game; id?: string; className?: string; onOpen?: () => void }) {
  const logo = useSteamArt(game, 'logo')
  const [loaded, setLoaded] = useState<string | null>(null)
  const shown = logo.src !== null && loaded === logo.src
  const body = (
    <>
      <span className="title-text">{game.name}</span>
      {logo.src && <img className={`title-logo${logo.late ? ' art-reveal' : ''}`} src={logo.src} alt="" draggable={false} onLoad={() => setLoaded(logo.src)} />}
    </>
  )
  return (
    <h1 id={id} className={`${className}${shown ? ' has-logo' : ''}`}>
      {onOpen ? (
        <button className="title-link" onClick={onOpen} title="Open the game’s page">
          {body}
        </button>
      ) : (
        body
      )}
    </h1>
  )
}
