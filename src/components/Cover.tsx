import { memo, useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type RefObject } from 'react'
import { artFor, rgbTriplet, titleScale } from '../lib/art'
import { exeIconUrl, gameIdOfUrl, ownCoverUrl, steamArtSet, steamArtUrl } from '../lib/media'
import type { Game } from '../types'
import { GeneratedArt } from './GeneratedArt'

// ---- loading -------------------------------------------------------------------------
// Images are plain URLs on the backend's image protocol (see lib/media.ts); the web view fetches,
// caches and decodes them itself. All that is remembered here is how each URL went: one that
// loaded skips the quiet placeholder next time, one that failed is not asked for again and its
// fallback is shown instead.

type Outcome = 'ok' | 'broken'
const outcomes = new Map<string, Outcome>()
let version = 0
const listeners = new Set<() => void>()
const subscribe = (fn: () => void) => {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

function note(src: string, outcome: Outcome): void {
  if (outcomes.get(src) === outcome) return
  outcomes.set(src, outcome)
  // Only a failure changes what is chosen; a success is already on screen.
  if (outcome === 'broken') {
    version++
    listeners.forEach((fn) => fn())
  }
}

/** Re-renders when an image anywhere turns out to be broken. */
function useOutcomes(): void {
  useSyncExternalStore(subscribe, () => version)
}

const isBroken = (src: string | null): boolean => src !== null && outcomes.get(src) === 'broken'
const isLoaded = (src: string | null): boolean => src !== null && outcomes.get(src) === 'ok'

/** The <img> handlers that record how it went, plus whatever else should happen on load. */
function track(src: string, onLoad?: () => void) {
  return {
    onLoad: () => {
      note(src, 'ok')
      onLoad?.()
    },
    onError: () => note(src, 'broken')
  }
}

/**
 * For an image with a srcset: let the web view pick the copy by the size the image is drawn at
 * times the display's pixel ratio (`sizes="auto"`, which needs lazy loading; images on screen
 * still load at once). `fallback` is the drawn width assumed where "auto" is not understood.
 */
function responsive(srcSet: string | null, fallback: string) {
  return srcSet ? { srcSet, sizes: `auto, ${fallback}`, loading: 'lazy' as const } : {}
}

/** Forgets what is known about images of games that were removed. */
export function pruneCoverCache(games: readonly Game[]): void {
  const ids = new Set(games.map((g) => g.id))
  for (const src of outcomes.keys()) {
    const id = gameIdOfUrl(src)
    if (id && !ids.has(id)) outcomes.delete(src)
  }
}

/**
 * True when `src` had already loaded when the component first showed it. Such an image is drawn at
 * once, with no fade: it is in the cache, and a fade from nothing would make a cover (or a game
 * page's banner) blink, which is worst in the middle of the cover-to-page morph.
 */
function useInstant(src: string | null): boolean {
  const first = useRef(isLoaded(src) ? src : null)
  return src !== null && src === first.current
}

/** The class an image arrives with: developing in (late art), fading in, or none (already loaded). */
function arrival(late: boolean, instant: boolean): string {
  return late ? 'art-reveal' : instant ? '' : 'art-in'
}

/** Loads and decodes `src` (once), and remembers that it loaded. */
const warming = new Map<string, Promise<void>>()
function warm(src: string): Promise<void> {
  if (isLoaded(src) || isBroken(src)) return Promise.resolve()
  let p = warming.get(src)
  if (!p) {
    const img = new Image()
    img.src = src
    p = img.decode().then(
      () => note(src, 'ok'),
      () => undefined // A failure is left for the real <img> to find and report.
    )
    p.finally(() => warming.delete(src))
    warming.set(src, p)
  }
  return p
}

/**
 * Gets the art at the top of a game's page ready before the page is shown: its banner (or its cover
 * and the cover's wash) and its logo. The page then opens with them already there, so the
 * cover-to-page morph has the real picture at both ends and nothing fades in under it.
 */
export function warmGamePage(game: Game): Promise<void> {
  const own = ownCoverUrl(game)
  const steamCover = steamArtUrl(game, 'cover')
  const cover = own && !isBroken(own) ? own : steamCover && !isBroken(steamCover) ? steamCover : null
  const hero = game.artwork?.hero ? steamArtUrl(game, 'hero') : null
  const wash = own && cover === own ? own : steamArtUrl(game, 'cover', true)
  const logo = steamArtUrl(game, 'logo')
  const wanted = hero ? [hero, logo] : [cover, cover ? wash : null, logo]
  return Promise.all(wanted.filter((s): s is string => s !== null).map(warm)).then(() => undefined)
}

/** True when `key` is not what the component first showed: art that arrived after it mounted. */
function useLate(key: string | null): boolean {
  const first = useRef(key)
  return key !== null && key !== first.current
}

interface Poster {
  /** The cover image, full size, if there is one. */
  image: string | null
  /** Its srcset, offering the smaller copy, when it has one. */
  srcSet: string | null
  /** The smallest copy: enough for a blurred wash of its colours. */
  small: string | null
  /** The executable's icon, shown as a seal on generated art. */
  icon: string | null
  /** The image has not been seen to load yet: show the quiet placeholder under it. */
  pending: boolean
  /** The image arrived after the component mounted (a match landed): reveal it. */
  late: boolean
}

/** The cover for a game: the user's own image, else Steam's, else none (generated art, with the exe icon as a seal). */
function usePoster(game: Game): Poster {
  useOutcomes()
  const own = ownCoverUrl(game)
  const steam = steamArtSet(game, 'cover')
  const steamSrc = steam?.src ?? steamArtUrl(game, 'cover')
  let chosen: { src: string; srcSet: string | null; small: string } | null = null
  if (own && !isBroken(own)) chosen = { src: own, srcSet: null, small: own }
  else if (steamSrc && !isBroken(steamSrc)) chosen = { src: steamSrc, srcSet: steam?.srcSet ?? null, small: steamArtUrl(game, 'cover', true) ?? steamSrc }
  const late = useLate(chosen?.src ?? null)
  if (chosen) return { image: chosen.src, srcSet: chosen.srcSet, small: chosen.small, icon: null, pending: !isLoaded(chosen.src), late }
  const icon = exeIconUrl(game)
  return { image: null, srcSet: null, small: null, icon: isBroken(icon) ? null : icon, pending: false, late: false }
}

/** Steam's wide banner (with its srcset) or logo wordmark for a game, when it has one. */
function useSteamArt(game: Game, kind: 'hero' | 'logo'): { src: string | null; srcSet: string | null; late: boolean } {
  useOutcomes()
  const set = kind === 'hero' ? steamArtSet(game, 'hero') : null
  const src = set?.src ?? steamArtUrl(game, kind)
  const usable = src && !isBroken(src) ? src : null
  const late = useLate(usable)
  return { src: usable, srcSet: usable ? (set?.srcSet ?? null) : null, late }
}

/**
 * The colour that tints a game's page, as "r g b": worked out by the backend when the artwork was
 * stored (from the banner, else the cover) or the user's cover was picked; else the generated palette's.
 */
export function useTint(game: Game): string {
  const art = game.artwork
  const fromHero = art?.hero ? art.tint : undefined
  const fromCover = game.coverFile ? game.coverTint : art?.cover ? art.tint : undefined
  const hex = fromHero ?? fromCover
  return rgbTriplet(hex ?? artFor(game.name).palette.hot)
}

// ---- covers --------------------------------------------------------------------------

interface CoverProps {
  game: Game
  /** Leave the title off generated art (used where the name is already set beside the cover). */
  plain?: boolean
  className?: string
  style?: CSSProperties
  /**
   * Draw the picture in the very first frame: asked for at once and decoded before that frame is
   * painted. For a cover that the library-to-game-page morph captures (at either end); a lazy or
   * async picture can be blank in the captured frame even when it is cached, and blink mid-morph.
   */
  eager?: boolean
}

/**
 * A game's 2:3 cover. With real artwork it is that image. Without, it is generated art with the
 * title set on it and the game's icon as a small seal. When artwork arrives for a game that was
 * showing generated art, it develops into view over the generated piece.
 */
export const Cover = memo(function Cover({ game, plain = false, className = '', style, eager = false }: CoverProps) {
  const poster = usePoster(game)
  const { palette } = artFor(game.name)
  const vars = { ...style, '--cover-deep': palette.deep, '--cover-light': palette.light } as CSSProperties
  const real = poster.image !== null
  // Generated art is drawn when it is the cover, and kept underneath while late artwork develops.
  const generated = !real
  const under = real && poster.late
  const instant = useInstant(poster.image)
  return (
    <div className={`cover cover-poster ${real ? `cover-image${poster.pending && !under ? ' cover-pending' : ''}` : 'cover-generated'} ${className}`} style={vars}>
      {(generated || under) && <GeneratedArt name={game.name} />}
      {generated && (
        <>
          {!plain && <span className="cover-scrim" aria-hidden="true" />}
          {poster.icon && (
            <span className="cover-seal" aria-hidden="true">
              <img src={poster.icon} alt="" draggable={false} {...track(poster.icon)} />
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
      {real && (
        <img
          className={`cover-img ${arrival(poster.late, instant)}`}
          {...(eager ? (poster.srcSet ? { srcSet: poster.srcSet, sizes: '200px' } : {}) : responsive(poster.srcSet, '200px'))}
          src={poster.image as string}
          alt=""
          draggable={false}
          decoding={eager ? 'sync' : 'async'}
          {...track(poster.image as string)}
        />
      )}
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
  useOutcomes()
  const [ref, seen] = useSeen<HTMLSpanElement>()
  // An image that would not load is treated like one that was never there.
  const steamIcon = steamArtUrl(game, 'icon')
  const steamSrc = seen && steamIcon && !isBroken(steamIcon) ? steamIcon : null
  const exeIcon = seen && !steamSrc && !(steamIcon && !isBroken(steamIcon)) ? exeIconUrl(game) : null
  const exeSrc = exeIcon && !isBroken(exeIcon) ? exeIcon : null
  // Seen to load before, when the tile appeared: show it at once. Otherwise fade it in.
  const instant = useRef(isLoaded(steamIcon))
  const waitingForSteam = !seen && steamIcon !== null
  const { palette } = artFor(game.name)
  const style = { '--cover-deep': palette.deep, '--cover-mid': palette.mid, '--cover-hot': palette.hot, '--cover-light': palette.light } as CSSProperties
  return (
    <span ref={ref} className={`thumb${steamSrc ? ' has-steam' : ''} ${className}`} style={style} aria-hidden="true">
      {exeSrc ? (
        <img className="thumb-icon" src={exeSrc} alt="" draggable={false} {...track(exeSrc)} />
      ) : (
        // While Steam's icon is on its way the tile stays plain, so a letter does not flash first.
        !steamSrc && !waitingForSteam && <span className="thumb-letter">{monogram(game.name)}</span>
      )}
      {steamSrc && <img className={`thumb-steam${instant.current ? '' : ' art-in'}`} src={steamSrc} alt="" draggable={false} decoding="async" {...track(steamSrc)} />}
    </span>
  )
})

/** A landscape tile: Steam's banner when there is one, else a crop of the cover, else generated art. */
export const WideArt = memo(function WideArt({ game, className = '' }: { game: Game; className?: string }) {
  const hero = useSteamArt(game, 'hero')
  const expectsHero = Boolean(game.artwork?.hero)
  const poster = usePoster(game)
  const src = hero.src ?? (expectsHero ? null : poster.image)
  const srcSet = hero.src ? hero.srcSet : poster.srcSet
  const waiting = !src && expectsHero
  const late = hero.src ? hero.late : poster.late
  const pending = (src !== null && !isLoaded(src) && !late) || waiting
  const instant = useInstant(src)
  return (
    <div className={`cover cover-wide ${src ? `cover-image${pending ? ' cover-pending' : ''}` : waiting ? 'cover-pending' : 'cover-generated'} ${className}`}>
      {((!src && !waiting) || (src && late)) && <GeneratedArt name={game.name} wide />}
      {!src && !waiting && <span className="cover-grain" aria-hidden="true" />}
      {src && (
        <img
          className={`cover-img${hero.src ? '' : ' is-crop'} ${arrival(late, instant)}`}
          {...responsive(srcSet, '320px')}
          src={src}
          alt=""
          draggable={false}
          decoding="async"
          {...track(src)}
        />
      )}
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
  const mode = expectsHero ? 'hero' : poster.image ? 'blur' : 'generated'
  const late = mode === 'hero' ? hero.late : poster.late
  // The blurred wash needs no more than the smallest copy of the cover.
  const src = mode === 'hero' ? hero.src : mode === 'blur' ? poster.small : null
  const instant = useInstant(src)
  return (
    <div className={`backdrop backdrop-${mode}${soft ? ' backdrop-soft' : ''}`} aria-hidden="true" style={style}>
      {(mode === 'generated' || late) && <GeneratedArt name={game.name} wide />}
      {src && (
        <img
          className={`backdrop-img ${arrival(late, instant)}`}
          // The banner is always at the top of the page, full width: the full image, asked for at
          // once (not lazily), so it is there when the page is first drawn.
          fetchPriority={mode === 'hero' ? 'high' : undefined}
          // decoded before the first paint (it was warmed before the page opened), so the morph
          // never captures an empty banner
          decoding="sync"
          src={src}
          alt=""
          draggable={false}
          {...track(src)}
        />
      )}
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
  // A logo already loaded (the game page warms it before it opens) shows at once, with no fade.
  const [loaded, setLoaded] = useState<string | null>(() => (isLoaded(logo.src) ? logo.src : null))
  const instant = useInstant(logo.src)
  const shown = logo.src !== null && loaded === logo.src
  const body = (
    <>
      <span className="title-text">{game.name}</span>
      {logo.src && <img className={`title-logo${logo.late ? ' art-reveal' : instant ? ' is-instant' : ''}`} src={logo.src} alt="" draggable={false} {...track(logo.src, () => setLoaded(logo.src))} />}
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
