import { convertFileSrc } from '@tauri-apps/api/core'
import type { ArtKind, Game } from '../types'

// Images come from the backend's `fireplace-art` protocol as plain bytes, not through IPC. A URL
// names one stored image of one game and carries a version, so the web view may keep what it got:
// a new image always comes with a new URL. (In the Windows web view the protocol is reached as
// http://fireplace-art.localhost/, which the CSP's img-src allows.)

const SCHEME = 'fireplace-art'

let base: string | null = null
function root(): string {
  if (base === null) {
    try {
      // Tauri knows how custom protocols are addressed on this platform.
      base = convertFileSrc('', SCHEME)
    } catch {
      base = `http://${SCHEME}.localhost/`
    }
  }
  return base
}

/** Development only: the mock backend answers image URLs with stand-in pictures (remembered per URL). */
let resolver: ((path: string) => string | null) | null = null
const resolved = new Map<string, string | null>()
export function setMediaResolver(fn: (path: string) => string | null): void {
  resolver = fn
  resolved.clear()
}

function url(path: string, version: string | number | null): string | null {
  if (resolver) {
    const key = `${path}?${version ?? ''}`
    if (!resolved.has(key)) resolved.set(key, resolver(path))
    return resolved.get(key) ?? null
  }
  return `${root()}${path}${version === null ? '' : `?r=${encodeURIComponent(String(version))}`}`
}

/** A stored Steam image of a game, or null if it has none of that kind. `small`: the smaller copy (covers and heroes). */
export function steamArtUrl(game: Game, kind: ArtKind, small = false): string | null {
  const art = game.artwork
  if (!art || !art[kind]) return null
  return url(`art/${game.id}/${kind}${small ? '-small' : ''}`, `${art.appId}-${art.rev}`)
}

/**
 * The full image and a `srcset` offering its smaller copy, so the web view picks by the size the
 * image is drawn at times the display's pixel ratio: sharp on HiDPI, no more bytes than needed.
 */
export function steamArtSet(game: Game, kind: 'cover' | 'hero'): { src: string; srcSet: string } | null {
  const full = steamArtUrl(game, kind)
  const small = steamArtUrl(game, kind, true)
  if (!full || !small) return null
  const [smallWidth, fullWidth] = kind === 'cover' ? [400, 600] : [1280, 1920]
  return { src: full, srcSet: `${small} ${smallWidth}w, ${full} ${fullWidth}w` }
}

/** The cover the user picked, if any. */
export function ownCoverUrl(game: Game): string | null {
  return game.coverFile ? url(`own/${game.id}/cover`, game.coverFile) : null
}

/** The icon in the game's executable. Answers 404 when there is none. */
export function exeIconUrl(game: Game): string {
  return url(`own/${game.id}/icon`, hashText(game.exePath)) as string
}

/** An achievement's icon: colour when unlocked, grey otherwise. Answers 404 when there is none. */
export function achievementIconUrl(gameId: string, achievementId: string, unlocked: boolean, appId?: number | null): string | null {
  return url(`ach/${gameId}/${unlocked ? 1 : 0}/${encodeURIComponent(achievementId)}`, appId ?? null)
}

/** The game an image URL belongs to (every path is `<kind>/<game id>/…`). */
export function gameIdOfUrl(src: string): string | null {
  const path = src.startsWith(root()) ? src.slice(root().length) : src
  return path.split('?')[0]?.split('/')[1] ?? null
}

function hashText(text: string): string {
  let h = 0x811c9dc5
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i)
    h = Math.imul(h, 0x01000193)
  }
  return (h >>> 0).toString(36)
}
