// Development only. Paints stand-ins for store artwork (cover, wide banner, logo wordmark) on a
// canvas, because the mock backend has no network and the interface needs "real" images to be
// designed against. Nothing here is reachable from a production build.

import { hashName, seededRandom } from '../lib/art'

type Scene = 'peaks' | 'city' | 'forest' | 'space' | 'sea' | 'desert'
interface Theme {
  scene: Scene
  sky: [string, string, string]
  glow: string
  ink: string
  logoFont: string
  logoFill: [string, string]
  upper: boolean
  spacing: number
}

const SCENES: Scene[] = ['peaks', 'city', 'forest', 'space', 'sea', 'desert']
const SKIES: [string, string, string, string, string][] = [
  ['#0b1026', '#3b2a6b', '#f08a5d', '#ffd9a0', '#05060f'],
  ['#04141c', '#0e4d5c', '#7ad3c0', '#f4f1c9', '#020a0e'],
  ['#1a0710', '#7a1f3d', '#ff6b4a', '#ffd27d', '#0c0307'],
  ['#07090f', '#1d2b53', '#7e9bff', '#e6ecff', '#030409'],
  ['#120c05', '#6b3d12', '#f2a541', '#fff0c2', '#080502'],
  ['#0a0f0a', '#23482c', '#b6d86a', '#f6ffd0', '#040704'],
  ['#140a1f', '#56207a', '#e05fd0', '#ffd3f5', '#08040d'],
  ['#0d0d0f', '#3c3f47', '#c9ced8', '#ffffff', '#050506']
]
const FONTS = ['900 100px "Arial Black", Impact, sans-serif', '700 100px Georgia, "Times New Roman", serif', '400 100px Impact, "Arial Narrow", sans-serif', 'italic 700 100px Georgia, serif', '300 100px "Segoe UI", sans-serif', '700 100px "Trebuchet MS", sans-serif']

function themeFor(name: string): Theme {
  const seed = hashName(`art:${name}`)
  const sky = SKIES[seed % SKIES.length] as [string, string, string, string, string]
  return {
    scene: SCENES[(seed >>> 5) % SCENES.length] as Scene,
    sky: [sky[0], sky[1], sky[2]],
    glow: sky[3],
    ink: sky[4],
    logoFont: FONTS[(seed >>> 9) % FONTS.length] as string,
    logoFill: [sky[3], sky[2]],
    upper: (seed >>> 13) % 3 !== 0,
    spacing: [0, 2, 8, 18][(seed >>> 16) % 4] as number
  }
}

function canvas(w: number, h: number): [HTMLCanvasElement, CanvasRenderingContext2D] {
  const c = document.createElement('canvas')
  c.width = w
  c.height = h
  return [c, c.getContext('2d') as CanvasRenderingContext2D]
}

function paintScene(ctx: CanvasRenderingContext2D, w: number, h: number, name: string, focusX: number): void {
  const t = themeFor(name)
  const r = seededRandom(hashName(`scene:${name}`))
  const u = Math.min(w, h)
  const horizon = h * (0.58 + r() * 0.1)

  const sky = ctx.createLinearGradient(0, 0, 0, h)
  sky.addColorStop(0, t.sky[0])
  sky.addColorStop(0.55, t.sky[1])
  sky.addColorStop(0.82, t.sky[2])
  sky.addColorStop(1, t.sky[1])
  ctx.fillStyle = sky
  ctx.fillRect(0, 0, w, h)

  // Painted clouds of colour.
  ctx.filter = `blur(${Math.round(u * 0.09)}px)`
  for (let i = 0; i < 16; i++) {
    ctx.globalAlpha = 0.14 + r() * 0.22
    ctx.fillStyle = [t.sky[1], t.sky[2], t.glow, t.sky[0]][Math.floor(r() * 4)] as string
    ctx.beginPath()
    ctx.ellipse(w * r(), h * r() * 0.8, u * (0.15 + r() * 0.4), u * (0.05 + r() * 0.16), r() * 0.6 - 0.3, 0, Math.PI * 2)
    ctx.fill()
  }
  ctx.globalAlpha = 1
  ctx.filter = 'none'

  // The light source.
  const lx = w * focusX
  const ly = horizon - u * (0.12 + r() * 0.2)
  const light = ctx.createRadialGradient(lx, ly, 0, lx, ly, u * 0.75)
  light.addColorStop(0, t.glow)
  light.addColorStop(0.12, `${t.sky[2]}cc`)
  light.addColorStop(1, `${t.sky[2]}00`)
  ctx.fillStyle = light
  ctx.fillRect(0, 0, w, h)
  if (t.scene !== 'forest') {
    ctx.fillStyle = t.glow
    ctx.beginPath()
    ctx.arc(lx, ly, u * (t.scene === 'desert' ? 0.2 : t.scene === 'space' ? 0.16 : 0.07), 0, Math.PI * 2)
    ctx.fill()
  }

  const silhouette = (depth: number) => {
    const g = ctx.createLinearGradient(0, horizon - u * 0.3, 0, h)
    g.addColorStop(0, mixHex(t.sky[1], t.ink, depth))
    g.addColorStop(1, t.ink)
    return g
  }

  if (t.scene === 'space') {
    for (let i = 0; i < 260; i++) {
      ctx.globalAlpha = r()
      ctx.fillStyle = '#fff'
      ctx.fillRect(w * r(), h * r(), 1 + r() * 1.6, 1 + r() * 1.6)
    }
    ctx.globalAlpha = 1
    const px = lx
    const pr = u * 0.34
    const planet = ctx.createRadialGradient(px - pr * 0.4, ly - pr * 0.4, pr * 0.1, px, ly, pr)
    planet.addColorStop(0, t.glow)
    planet.addColorStop(0.5, t.sky[2])
    planet.addColorStop(1, t.ink)
    ctx.fillStyle = planet
    ctx.beginPath()
    ctx.arc(px, ly + pr * 0.4, pr, 0, Math.PI * 2)
    ctx.fill()
    ctx.strokeStyle = `${t.glow}aa`
    ctx.lineWidth = u * 0.012
    ctx.beginPath()
    ctx.ellipse(px, ly + pr * 0.4, pr * 1.7, pr * 0.32, -0.35, 0, Math.PI * 2)
    ctx.stroke()
  }

  if (t.scene === 'peaks' || t.scene === 'desert' || t.scene === 'sea') {
    for (let layer = 0; layer < 4; layer++) {
      const base = horizon + (h - horizon) * (layer / 4) * 0.8
      const amp = (t.scene === 'peaks' ? u * 0.3 : u * 0.07) * (1 - layer * 0.18)
      ctx.fillStyle = silhouette(0.25 + layer * 0.22)
      ctx.beginPath()
      ctx.moveTo(0, h)
      const steps = t.scene === 'peaks' ? 14 + layer * 6 : 60
      const phase = r() * 6
      for (let i = 0; i <= steps; i++) {
        const x = (w * i) / steps
        const y = t.scene === 'peaks' ? base - amp * (0.25 + r() * 0.75) * (i % 2 ? 1 : 0.45) : base - amp * (0.5 + 0.5 * Math.sin((i / steps) * (4 + layer * 3) + phase))
        ctx.lineTo(x, y)
      }
      ctx.lineTo(w, h)
      ctx.fill()
    }
    if (t.scene === 'sea') {
      // A lighthouse and its beam.
      const tx = w * (focusX > 0.5 ? focusX - 0.22 : focusX + 0.22)
      ctx.fillStyle = t.ink
      ctx.fillRect(tx - u * 0.02, horizon - u * 0.34, u * 0.04, u * 0.4)
      ctx.fillStyle = `${t.glow}55`
      ctx.beginPath()
      ctx.moveTo(tx, horizon - u * 0.33)
      ctx.lineTo(tx + w, horizon - u * 0.55)
      ctx.lineTo(tx + w, horizon - u * 0.2)
      ctx.fill()
    }
  }

  if (t.scene === 'city') {
    for (let layer = 0; layer < 3; layer++) {
      let x = -10
      while (x < w) {
        const bw = u * (0.05 + r() * 0.09)
        const bh = u * (0.18 + r() * 0.5) * (1 - layer * 0.22)
        const top = horizon + layer * u * 0.07 - bh
        ctx.fillStyle = mixHex(t.sky[1], t.ink, 0.45 + layer * 0.25)
        ctx.fillRect(x, top, bw, h - top)
        ctx.fillStyle = `${t.glow}${layer === 2 ? 'cc' : '66'}`
        for (let wy = top + 8; wy < horizon + u * 0.2; wy += u * 0.035) for (let wx = x + 4; wx < x + bw - 5; wx += u * 0.022) if (r() > 0.7) ctx.fillRect(wx, wy, u * 0.009, u * 0.014)
        x += bw + r() * 4
      }
    }
  }

  if (t.scene === 'forest') {
    ctx.fillStyle = `${t.glow}22`
    for (let i = 0; i < 7; i++) {
      const x = w * r()
      ctx.beginPath()
      ctx.moveTo(lx - 20, 0)
      ctx.lineTo(lx + 20, 0)
      ctx.lineTo(x + u * 0.2, h)
      ctx.lineTo(x - u * 0.1, h)
      ctx.fill()
    }
    for (let layer = 0; layer < 3; layer++) {
      const count = Math.round((w / u) * (5 + layer * 2))
      for (let i = 0; i < count; i++) {
        const x = w * r()
        const tw = u * (0.02 + r() * 0.05) * (1 + layer * 0.7)
        ctx.fillStyle = mixHex(t.sky[1], t.ink, 0.35 + layer * 0.3)
        ctx.fillRect(x, 0, tw, h)
      }
    }
    ctx.fillStyle = t.ink
    ctx.fillRect(0, h * 0.9, w, h * 0.1)
  }

  // Drifting sparks, fog and a vignette pull it together.
  for (let i = 0; i < 70; i++) {
    ctx.globalAlpha = r() * 0.8
    ctx.fillStyle = t.glow
    ctx.beginPath()
    ctx.arc(w * r(), h * r(), u * 0.003 * (0.4 + r()), 0, Math.PI * 2)
    ctx.fill()
  }
  ctx.globalAlpha = 1
  const vignette = ctx.createRadialGradient(w / 2, h * 0.45, u * 0.3, w / 2, h * 0.5, Math.max(w, h) * 0.75)
  vignette.addColorStop(0, '#00000000')
  vignette.addColorStop(1, '#00000078')
  ctx.fillStyle = vignette
  ctx.fillRect(0, 0, w, h)

  const image = ctx.getImageData(0, 0, w, h)
  let s = hashName(name) || 1
  for (let i = 0; i < image.data.length; i += 4) {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0
    const n = ((s >>> 24) - 128) * 0.09
    image.data[i] = (image.data[i] as number) + n
    image.data[i + 1] = (image.data[i + 1] as number) + n
    image.data[i + 2] = (image.data[i + 2] as number) + n
  }
  ctx.putImageData(image, 0, 0)
}

function mixHex(a: string, b: string, t: number): string {
  const pa = parseInt(a.slice(1), 16)
  const pb = parseInt(b.slice(1), 16)
  const ch = (shift: number) => Math.round(((pa >> shift) & 255) + (((pb >> shift) & 255) - ((pa >> shift) & 255)) * t)
  return `rgb(${ch(16)}, ${ch(8)}, ${ch(0)})`
}

/** Splits a title into a main line (or two) and an optional subtitle after a colon. */
function logoLines(name: string): { main: string[]; sub: string | null } {
  const [head, ...rest] = name.split(/:\s*/)
  const words = (head ?? name).split(/\s+/)
  let main = [words.join(' ')]
  if (words.length >= 3 || (head ?? '').length > 14) {
    const mid = Math.ceil(words.length / 2)
    main = [words.slice(0, mid).join(' '), words.slice(mid).join(' ')].filter(Boolean)
  }
  return { main, sub: rest.length ? rest.join(': ') : null }
}

/** Draws the wordmark and returns the box it used, so a logo image can be cropped tight like a real one. */
function drawLogo(ctx: CanvasRenderingContext2D, name: string, cx: number, top: number, maxW: number, maxH: number, align: CanvasTextAlign): { width: number; bottom: number } {
  const t = themeFor(name)
  const { main, sub } = logoLines(name)
  const lines = main.map((l) => (t.upper ? l.toUpperCase() : l))
  ctx.textAlign = align
  ctx.textBaseline = 'alphabetic'
  const spaced = ctx as CanvasRenderingContext2D & { letterSpacing: string }
  const font = (px: number) => t.logoFont.replace('100px', `${Math.round(px)}px`)
  // Letter spacing scales with the type, and the fit is measured with it applied.
  const widthAt = (px: number) => {
    spaced.letterSpacing = `${Math.round((t.spacing / 100) * px)}px`
    ctx.font = font(px)
    return Math.max(...lines.map((l) => ctx.measureText(l).width)) + px * 0.25
  }
  let size = (maxH * (sub ? 0.78 : 1)) / (lines.length * 1.02)
  for (let pass = 0; pass < 3; pass++) {
    const w = widthAt(size)
    if (w > maxW) size *= maxW / w
  }
  const used = widthAt(size)
  const fill = ctx.createLinearGradient(0, top, 0, top + size * lines.length)
  fill.addColorStop(0, '#ffffff')
  fill.addColorStop(0.45, t.logoFill[0])
  fill.addColorStop(1, t.logoFill[1])
  ctx.shadowColor = 'rgba(0,0,0,.65)'
  ctx.shadowBlur = size * 0.18
  ctx.shadowOffsetY = size * 0.05
  ctx.fillStyle = fill
  lines.forEach((l, i) => ctx.fillText(l, cx, top + size * (0.86 + i * 0.98)))
  if (sub) {
    spaced.letterSpacing = `${Math.round(Math.max(3, size * 0.1))}px`
    ctx.font = `600 ${Math.round(Math.max(12, size * 0.26))}px "Segoe UI", sans-serif`
    ctx.fillStyle = '#ffffffdd'
    ctx.fillText(sub.toUpperCase(), cx, top + size * (lines.length * 0.98 + 0.42), maxW)
  }
  ctx.shadowColor = 'transparent'
  return { width: used, bottom: top + size * (lines.length * 0.98 + (sub ? 0.62 : 0.22)) }
}

const painted = new Map<string, string>()
function once(key: string, paint: () => string): string {
  let v = painted.get(key)
  if (!v) {
    v = paint()
    painted.set(key, v)
  }
  return v
}

export function standInCover(name: string): string {
  return once(`cover:${name}`, () => {
    const [c, ctx] = canvas(400, 600)
    paintScene(ctx, 400, 600, name, 0.5)
    drawLogo(ctx, name, 200, 410, 340, 130, 'center')
    return c.toDataURL('image/jpeg', 0.86)
  })
}

export function standInHero(name: string): string {
  return once(`hero:${name}`, () => {
    const [c, ctx] = canvas(1600, 516)
    paintScene(ctx, 1600, 516, name, 0.68)
    return c.toDataURL('image/jpeg', 0.86)
  })
}

export function standInLogo(name: string): string {
  return once(`logo:${name}`, () => {
    const [c, ctx] = canvas(720, 300)
    const box = drawLogo(ctx, name, 16, 12, 688, 250, 'left')
    const [out, octx] = canvas(Math.min(720, Math.ceil(box.width + 32)), Math.min(300, Math.ceil(box.bottom + 10)))
    octx.drawImage(c, 0, 0)
    return out.toDataURL('image/png')
  })
}

export function standInThumb(name: string): string {
  return once(`thumb:${name}`, () => {
    const [c, ctx] = canvas(320, 150)
    paintScene(ctx, 320, 150, name, 0.72)
    drawLogo(ctx, name, 14, 44, 200, 64, 'left')
    return c.toDataURL('image/jpeg', 0.8)
  })
}

/** A plausible executable icon: a rounded tile with a monogram. */
export function standInIcon(name: string): string {
  return once(`icon:${name}`, () => {
    const t = themeFor(name)
    const [c, ctx] = canvas(96, 96)
    const g = ctx.createLinearGradient(0, 0, 96, 96)
    g.addColorStop(0, t.sky[2])
    g.addColorStop(1, t.sky[1])
    ctx.fillStyle = g
    ctx.beginPath()
    ctx.roundRect(6, 6, 84, 84, 20)
    ctx.fill()
    ctx.fillStyle = '#ffffffee'
    ctx.font = '800 52px "Segoe UI", sans-serif'
    ctx.textAlign = 'center'
    ctx.textBaseline = 'middle'
    ctx.fillText((name.match(/[A-Za-z0-9]/)?.[0] ?? '?').toUpperCase(), 48, 51)
    return c.toDataURL('image/png')
  })
}

/** An achievement badge: a coloured tile with a simple emblem; grey when locked. */
export function standInAchievementIcon(seedText: string, unlocked: boolean): string {
  return once(`ach:${seedText}:${unlocked}`, () => {
    const seed = hashName(seedText)
    const r = seededRandom(seed)
    const [c, ctx] = canvas(64, 64)
    const hue = seed % 360
    if (!unlocked) ctx.filter = 'grayscale(1) brightness(0.62) contrast(0.9)'
    const g = ctx.createLinearGradient(0, 0, 64, 64)
    g.addColorStop(0, `hsl(${hue} 62% 46%)`)
    g.addColorStop(1, `hsl(${(hue + 40) % 360} 58% 22%)`)
    ctx.fillStyle = g
    ctx.fillRect(0, 0, 64, 64)
    ctx.fillStyle = `hsl(${(hue + 20) % 360} 80% 82%)`
    ctx.strokeStyle = ctx.fillStyle
    ctx.lineWidth = 4
    ctx.lineJoin = 'round'
    const kind = Math.floor(r() * 5)
    ctx.beginPath()
    if (kind === 0) {
      for (let i = 0; i < 10; i++) {
        const a = -Math.PI / 2 + (i * Math.PI) / 5
        const rad = i % 2 ? 9 : 20
        ctx.lineTo(32 + Math.cos(a) * rad, 33 + Math.sin(a) * rad)
      }
      ctx.closePath()
      ctx.fill()
    } else if (kind === 1) {
      ctx.moveTo(32, 12)
      ctx.lineTo(50, 32)
      ctx.lineTo(32, 52)
      ctx.lineTo(14, 32)
      ctx.closePath()
      ctx.fill()
    } else if (kind === 2) {
      ctx.arc(32, 32, 17, 0, Math.PI * 2)
      ctx.stroke()
      ctx.beginPath()
      ctx.arc(32, 32, 6, 0, Math.PI * 2)
      ctx.fill()
    } else if (kind === 3) {
      ctx.moveTo(16, 50)
      ctx.lineTo(16, 30)
      ctx.arc(32, 30, 16, Math.PI, 0)
      ctx.lineTo(48, 50)
      ctx.stroke()
    } else {
      ctx.moveTo(32, 13)
      ctx.lineTo(51, 48)
      ctx.lineTo(13, 48)
      ctx.closePath()
      ctx.fill()
    }
    return c.toDataURL('image/png')
  })
}

/**
 * A game's small store icon: opaque, square, on its own dark ground, saved as a small JPEG like
 * the real ones (which are roughly 32 to 64 pixels across).
 */
export function standInGameIcon(name: string): string {
  return once(`gameicon:${name}`, () => {
    const t = themeFor(name)
    const r = seededRandom(hashName(`gameicon:${name}`))
    const [c, ctx] = canvas(64, 64)
    ctx.fillStyle = t.ink
    ctx.fillRect(0, 0, 64, 64)
    const glow = ctx.createRadialGradient(32, 36, 2, 32, 34, 40)
    glow.addColorStop(0, `${t.sky[2]}`)
    glow.addColorStop(0.55, `${t.sky[1]}`)
    glow.addColorStop(1, t.ink)
    ctx.fillStyle = glow
    ctx.fillRect(0, 0, 64, 64)
    // An emblem only, no lettering: these must not be mistaken for the monogram tile they replace.
    ctx.fillStyle = t.glow
    ctx.strokeStyle = t.glow
    ctx.lineWidth = 4
    ctx.lineJoin = 'round'
    ctx.shadowColor = 'rgba(0,0,0,.6)'
    ctx.shadowBlur = 6
    const kind = Math.floor(r() * 4)
    ctx.beginPath()
    if (kind === 0) {
      ctx.arc(32, 30, 15, 0, Math.PI * 2)
      ctx.fill()
      ctx.fillRect(8, 48, 48, 4)
    } else if (kind === 1) {
      ctx.moveTo(8, 52)
      ctx.lineTo(24, 22)
      ctx.lineTo(34, 38)
      ctx.lineTo(44, 14)
      ctx.lineTo(56, 52)
      ctx.closePath()
      ctx.fill()
    } else if (kind === 2) {
      ctx.arc(32, 32, 18, Math.PI * 0.15, Math.PI * 1.85)
      ctx.stroke()
      ctx.beginPath()
      ctx.arc(32, 32, 6, 0, Math.PI * 2)
      ctx.fill()
    } else {
      ctx.moveTo(18, 52)
      ctx.lineTo(18, 30)
      ctx.arc(32, 30, 14, Math.PI, 0)
      ctx.lineTo(46, 52)
      ctx.stroke()
      ctx.fillRect(29, 34, 6, 18)
    }
    return c.toDataURL('image/jpeg', 0.88)
  })
}
