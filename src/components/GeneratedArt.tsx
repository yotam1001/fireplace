import { memo, useId, type ReactNode } from 'react'
import { artFor, mix, seededRandom, type Composition, type Palette } from '../lib/art'

// Procedural cover art. Each game name picks a palette and one of ten compositions, then a seeded
// generator places the shapes. The same seed drives the portrait cover and the wide page backdrop.

interface Ctx {
  r: () => number
  p: Palette
  w: number
  h: number
  id: string
  wide: boolean
}

const between = (r: () => number, a: number, b: number) => a + (b - a) * r()
const pick = <T,>(r: () => number, items: readonly T[]): T => items[Math.floor(r() * items.length)] as T
const n1 = (v: number) => Math.round(v * 10) / 10

function sun({ r, p, w, h, id, wide }: Ctx): ReactNode {
  const unit = Math.min(w, h)
  const cx = w * between(r, wide ? 0.55 : 0.32, wide ? 0.8 : 0.68)
  const cy = h * between(r, 0.34, 0.44)
  const R = unit * between(r, 0.27, 0.35)
  const horizon = cy + R * between(r, 0.45, 0.8)
  const bars = Array.from({ length: 5 }, (_, i) => ({ y: cy + R * (0.12 + i * 0.18), t: R * (0.025 + i * 0.022) }))
  const glints = Array.from({ length: 7 }, (_, i) => ({ y: horizon + unit * 0.03 * Math.pow(i + 1, 1.45), half: R * (1.05 - i * 0.11) }))
  return (
    <>
      <defs>
        <linearGradient id={`${id}s`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={p.deep} />
          <stop offset="1" stopColor={mix(p.shade, p.mid, 0.75)} />
        </linearGradient>
        <linearGradient id={`${id}d`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={p.light} />
          <stop offset="1" stopColor={p.hot} />
        </linearGradient>
        <radialGradient id={`${id}g`}>
          <stop offset="0.3" stopColor={p.hot} stopOpacity="0.5" />
          <stop offset="1" stopColor={p.hot} stopOpacity="0" />
        </radialGradient>
      </defs>
      <rect width={w} height={horizon} fill={`url(#${id}s)`} />
      <circle cx={cx} cy={cy} r={R * 2.3} fill={`url(#${id}g)`} />
      <circle cx={cx} cy={cy} r={R} fill={`url(#${id}d)`} />
      {bars.map((b, i) => (
        <rect key={i} x={cx - R} y={n1(b.y)} width={R * 2} height={n1(b.t)} fill={mix(p.shade, p.mid, 0.6)} />
      ))}
      <rect y={horizon} width={w} height={h - horizon} fill={p.deep} />
      {glints.map((g, i) => (
        <rect key={i} x={n1(cx - g.half)} y={n1(g.y)} width={n1(g.half * 2)} height={Math.max(1.5, unit * 0.006)} rx="1" fill={p.hot} opacity={n1(0.75 - i * 0.09)} />
      ))}
    </>
  )
}

function ridges({ r, p, w, h, id, wide }: Ctx): ReactNode {
  const unit = Math.min(w, h)
  const layers = 5
  const steps = wide ? 26 : 12
  const paths = Array.from({ length: layers }, (_, i) => {
    const base = h * (0.44 + i * 0.105)
    const amp = h * 0.12 * (1 - i * 0.09)
    let y = base - amp * r()
    let d = `M0 ${h} L0 ${n1(y)}`
    for (let s = 1; s <= steps; s++) {
      y = Math.min(base + amp * 0.3, Math.max(base - amp, y + (r() - 0.5) * amp * 1.3))
      d += ` L${n1((w * s) / steps)} ${n1(y)}`
    }
    return { d: `${d} L${w} ${h} Z`, fill: mix(mix(p.mid, p.hot, 0.25), p.deep, i / (layers - 1)) }
  })
  const mx = w * between(r, 0.18, 0.82)
  const my = h * between(r, 0.14, 0.26)
  return (
    <>
      <defs>
        <linearGradient id={`${id}s`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={p.shade} />
          <stop offset="0.5" stopColor={mix(p.mid, p.hot, 0.55)} />
          <stop offset="0.62" stopColor={mix(p.hot, p.light, 0.5)} />
        </linearGradient>
      </defs>
      <rect width={w} height={h} fill={`url(#${id}s)`} />
      <circle cx={mx} cy={my} r={unit * 0.14} fill={p.light} opacity="0.16" />
      <circle cx={mx} cy={my} r={unit * 0.065} fill={p.light} />
      {paths.map((l, i) => (
        <path key={i} d={l.d} fill={l.fill} />
      ))}
    </>
  )
}

function arcs({ r, p, w, h }: Ctx): ReactNode {
  const cx = pick(r, [0, w, w * 0.5, w * 0.2, w * 0.8])
  const cy = h * between(r, 0.72, 0.98)
  const count = 8
  const step = (Math.hypot(Math.max(cx, w - cx), cy) * 1.02) / count
  const cycle = [p.light, p.hot, p.mid, p.hot, p.shade, p.mid]
  const offset = Math.floor(r() * cycle.length)
  return (
    <>
      <rect width={w} height={h} fill={p.deep} />
      {Array.from({ length: count }, (_, i) => {
        const k = count - i
        return <circle key={i} cx={cx} cy={cy} r={n1(step * k)} fill={mix(cycle[(k + offset) % cycle.length] as string, p.deep, (k / count) * 0.72)} />
      })}
      <circle cx={cx} cy={cy} r={n1(step * 0.42)} fill={p.deep} />
    </>
  )
}

function bands({ r, p, w, h }: Ctx): ReactNode {
  const angle = pick(r, [-38, -24, 24, 38, 56])
  const weighted = [p.deep, p.deep, p.shade, p.shade, p.shade, p.mid, p.mid, p.hot, p.hot, p.light]
  const span = Math.hypot(w, h)
  const stripes: { x: number; width: number; fill: string }[] = []
  let x = -span * 0.5
  let last = ''
  while (x < span * 1.5) {
    const width = span * between(r, 0.025, 0.13)
    let fill = pick(r, weighted)
    if (fill === last) fill = fill === p.mid ? p.shade : p.mid
    last = fill
    stripes.push({ x, width, fill })
    x += width
  }
  return (
    <>
      <rect width={w} height={h} fill={p.deep} />
      <g transform={`rotate(${angle} ${w / 2} ${h / 2})`}>
        {stripes.map((s, i) => (
          <rect key={i} x={n1(s.x - (span - w) / 2)} y={-span} width={n1(s.width + 0.6)} height={span * 3} fill={s.fill} />
        ))}
      </g>
    </>
  )
}

function archPath(cx: number, base: number, width: number, height: number): string {
  const rad = width / 2
  const top = base - height + rad
  return `M${n1(cx - rad)} ${n1(base)} V${n1(top)} A${n1(rad)} ${n1(rad)} 0 0 1 ${n1(cx + rad)} ${n1(top)} V${n1(base)} Z`
}

function arch({ r, p, w, h, id, wide }: Ctx): ReactNode {
  const cx = wide ? w * between(r, 0.58, 0.8) : w * 0.5
  const base = h * (wide ? 0.82 : 0.8)
  const width = wide ? h * 0.62 : w * between(r, 0.56, 0.68)
  const height = wide ? h * 0.7 : h * between(r, 0.56, 0.64)
  const rings = 5
  return (
    <>
      <defs>
        <radialGradient id={`${id}g`} cx={cx / w} cy={base / h} r="0.75">
          <stop offset="0" stopColor={p.hot} stopOpacity="0.5" />
          <stop offset="1" stopColor={p.hot} stopOpacity="0" />
        </radialGradient>
      </defs>
      <rect width={w} height={h} fill={p.deep} />
      <rect width={w} height={h} fill={`url(#${id}g)`} />
      {Array.from({ length: rings }, (_, i) => {
        const k = 1 - i * 0.17
        return <path key={i} d={archPath(cx, base, width * k, height * k)} fill={mix(mix(p.shade, p.mid, 0.4), i === rings - 1 ? p.light : p.hot, i / (rings - 1))} />
      })}
      <rect y={base} width={w} height={h - base} fill={p.deep} />
      <ellipse cx={cx} cy={base + (h - base) * 0.3} rx={width * 0.7} ry={(h - base) * 0.3} fill={p.hot} opacity="0.22" />
      <rect x={cx - width * 0.62} y={base - 1} width={width * 1.24} height={Math.max(2, h * 0.006)} fill={mix(p.mid, p.hot, 0.5)} />
    </>
  )
}

function orbit({ r, p, w, h, id, wide }: Ctx): ReactNode {
  const unit = Math.min(w, h)
  const cx = w * between(r, wide ? 0.55 : 0.36, wide ? 0.8 : 0.64)
  const cy = h * between(r, 0.3, 0.42)
  const pr = unit * between(r, 0.13, 0.19)
  const tilt = between(r, -32, 32)
  const rings = Array.from({ length: 4 }, (_, i) => ({ rx: pr * (1.7 + i * between(r, 0.5, 0.8)), squash: between(r, 0.22, 0.34) }))
  const stars = Array.from({ length: wide ? 90 : 46 }, () => ({ x: w * r(), y: h * r(), s: unit * between(r, 0.002, 0.006), o: between(r, 0.25, 0.9) }))
  const moons = rings.slice(1).map((ring) => {
    const a = between(r, 0, Math.PI * 2)
    return { x: cx + Math.cos(a) * ring.rx, y: cy + Math.sin(a) * ring.rx * ring.squash, s: pr * between(r, 0.08, 0.16) }
  })
  return (
    <>
      <defs>
        <radialGradient id={`${id}p`} cx="0.35" cy="0.3" r="0.8">
          <stop offset="0" stopColor={p.light} />
          <stop offset="0.5" stopColor={p.hot} />
          <stop offset="1" stopColor={p.mid} />
        </radialGradient>
        <linearGradient id={`${id}s`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor={p.shade} />
          <stop offset="1" stopColor={p.deep} />
        </linearGradient>
      </defs>
      <rect width={w} height={h} fill={`url(#${id}s)`} />
      {stars.map((s, i) => (
        <circle key={i} cx={n1(s.x)} cy={n1(s.y)} r={n1(s.s)} fill={p.light} opacity={n1(s.o)} />
      ))}
      <g transform={`rotate(${n1(tilt)} ${n1(cx)} ${n1(cy)})`}>
        {rings.map((ring, i) => (
          <ellipse key={i} cx={cx} cy={cy} rx={n1(ring.rx)} ry={n1(ring.rx * ring.squash)} fill="none" stroke={i % 2 ? p.hot : p.light} strokeWidth={unit * 0.005} opacity={0.75 - i * 0.12} />
        ))}
        {moons.map((m, i) => (
          <circle key={i} cx={n1(m.x)} cy={n1(m.y)} r={n1(m.s)} fill={p.light} />
        ))}
      </g>
      <circle cx={cx} cy={cy} r={pr * 1.9} fill={p.hot} opacity="0.12" />
      <circle cx={cx} cy={cy} r={pr} fill={`url(#${id}p)`} />
    </>
  )
}

function stars({ r, p, w, h, id, wide }: Ctx): ReactNode {
  const cell = wide ? h / 9 : w / 9
  const cols = Math.ceil(w / cell)
  const rows = Math.ceil(h / cell)
  const dots: ReactNode[] = []
  for (let y = 0; y <= rows; y++) for (let x = 0; x <= cols; x++) dots.push(<circle key={`${x}-${y}`} cx={n1(x * cell)} cy={n1(y * cell)} r={cell * 0.035} fill={p.hot} opacity="0.4" />)
  // A wandering figure across the grid.
  const maxX = cols - 1
  const maxY = Math.max(2, Math.floor(rows * (wide ? 0.85 : 0.55)))
  let gx = Math.floor(between(r, wide ? cols * 0.5 : 1, wide ? cols * 0.65 : 3))
  let gy = Math.floor(between(r, 1, 3))
  const nodes: { x: number; y: number; big: boolean }[] = [{ x: gx, y: gy, big: true }]
  for (let i = 0; i < 7; i++) {
    gx = Math.min(maxX, Math.max(1, gx + pick(r, [-2, -1, 1, 2, 2, 3])))
    gy = Math.min(maxY, Math.max(1, gy + pick(r, [-1, 0, 1, 1, 2])))
    if (!nodes.some((n) => n.x === gx && n.y === gy)) nodes.push({ x: gx, y: gy, big: r() > 0.6 })
  }
  const line = nodes.map((n, i) => `${i ? 'L' : 'M'}${n1(n.x * cell)} ${n1(n.y * cell)}`).join(' ')
  return (
    <>
      <defs>
        <radialGradient id={`${id}g`} cx="0.5" cy="0.25" r="0.9">
          <stop offset="0" stopColor={mix(p.shade, p.mid, 0.6)} />
          <stop offset="1" stopColor={p.deep} />
        </radialGradient>
      </defs>
      <rect width={w} height={h} fill={`url(#${id}g)`} />
      {dots}
      <path d={line} fill="none" stroke={p.hot} strokeWidth={cell * 0.045} strokeLinejoin="round" opacity="0.9" />
      {nodes.map((n, i) => (
        <g key={i}>
          <circle cx={n1(n.x * cell)} cy={n1(n.y * cell)} r={cell * (n.big ? 0.42 : 0.26)} fill={p.light} opacity="0.14" />
          <circle cx={n1(n.x * cell)} cy={n1(n.y * cell)} r={cell * (n.big ? 0.17 : 0.1)} fill={p.light} />
        </g>
      ))}
    </>
  )
}

function shards({ r, p, w, h }: Ctx): ReactNode {
  const ox = w * between(r, 0.2, 0.8)
  const oy = h * 1.04
  const reach = Math.hypot(w, h) * 1.3
  const count = 11
  const fills = [p.shade, p.mid, p.hot, p.shade, p.light, p.mid, p.deep, p.hot]
  const offset = Math.floor(r() * fills.length)
  const cuts = Array.from({ length: count + 1 }, (_, i) => Math.PI * (1.02 + (0.96 * i) / count) + (i > 0 && i < count ? (r() - 0.5) * 0.12 : 0))
  return (
    <>
      <rect width={w} height={h} fill={p.deep} />
      {Array.from({ length: count }, (_, i) => {
        const a = cuts[i] as number
        const b = cuts[i + 1] as number
        const d = `M${n1(ox)} ${n1(oy)} L${n1(ox + Math.cos(a) * reach)} ${n1(oy + Math.sin(a) * reach)} L${n1(ox + Math.cos(b) * reach)} ${n1(oy + Math.sin(b) * reach)} Z`
        return <path key={i} d={d} fill={mix(fills[(i + offset) % fills.length] as string, p.deep, between(r, 0.05, 0.4))} />
      })}
      <circle cx={ox} cy={oy} r={Math.min(w, h) * 0.2} fill={p.light} />
      <circle cx={ox} cy={oy} r={Math.min(w, h) * 0.34} fill={p.light} opacity="0.2" />
    </>
  )
}

function blocks({ r, p, w, h, wide }: Ctx): ReactNode {
  const cols = wide ? 10 : 3
  const cell = w / cols
  const rows = Math.ceil(h / cell)
  const grounds = [p.deep, p.shade, mix(p.shade, p.mid, 0.5)]
  const inks = [p.hot, p.light, p.mid, p.hot, mix(p.mid, p.hot, 0.5)]
  const cells: ReactNode[] = []
  for (let y = 0; y < rows; y++) {
    for (let x = 0; x < cols; x++) {
      const x0 = x * cell
      const y0 = y * cell
      const ink = pick(r, inks)
      const kind = Math.floor(r() * 6)
      cells.push(<rect key={`g${x}-${y}`} x={n1(x0)} y={n1(y0)} width={n1(cell + 0.5)} height={n1(cell + 0.5)} fill={pick(r, grounds)} />)
      if (kind <= 2) {
        // Quarter disc anchored in one corner.
        const corner = Math.floor(r() * 4)
        const ax = x0 + (corner % 2 ? cell : 0)
        const ay = y0 + (corner > 1 ? cell : 0)
        const sx = corner % 2 ? -1 : 1
        const sy = corner > 1 ? -1 : 1
        const sweep = sx * sy > 0 ? 1 : 0
        cells.push(<path key={`s${x}-${y}`} d={`M${n1(ax)} ${n1(ay)} L${n1(ax + sx * cell)} ${n1(ay)} A${n1(cell)} ${n1(cell)} 0 0 ${sweep} ${n1(ax)} ${n1(ay + sy * cell)} Z`} fill={ink} />)
      } else if (kind === 3) {
        cells.push(<circle key={`s${x}-${y}`} cx={n1(x0 + cell / 2)} cy={n1(y0 + cell / 2)} r={n1(cell * 0.36)} fill={ink} />)
      } else if (kind === 4) {
        cells.push(<circle key={`s${x}-${y}`} cx={n1(x0 + cell / 2)} cy={n1(y0 + cell / 2)} r={n1(cell * 0.12)} fill={ink} />)
      }
    }
  }
  return <>{cells}</>
}

function dunes({ r, p, w, h, id }: Ctx): ReactNode {
  const layers = 7
  const colours = [mix(p.hot, p.light, 0.35), p.hot, mix(p.hot, p.mid, 0.55), p.mid, mix(p.mid, p.shade, 0.6), p.shade, p.deep]
  const paths = Array.from({ length: layers }, (_, i) => {
    const base = h * (0.3 + i * 0.1)
    const amp = h * between(r, 0.02, 0.055)
    const waves = between(r, 0.7, 1.6)
    const phase = between(r, 0, Math.PI * 2)
    let d = `M0 ${h}`
    const steps = 32
    for (let s = 0; s <= steps; s++) {
      const t = s / steps
      d += ` L${n1(w * t)} ${n1(base + Math.sin(t * Math.PI * 2 * waves + phase) * amp)}`
    }
    return `${d} L${w} ${h} Z`
  })
  return (
    <>
      <defs>
        <linearGradient id={`${id}s`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={mix(p.shade, p.mid, 0.3)} />
          <stop offset="0.36" stopColor={p.light} />
        </linearGradient>
      </defs>
      <rect width={w} height={h} fill={`url(#${id}s)`} />
      <circle cx={w * between(r, 0.2, 0.8)} cy={h * 0.2} r={Math.min(w, h) * 0.07} fill={p.light} />
      {paths.map((d, i) => (
        <path key={i} d={d} fill={colours[i]} />
      ))}
    </>
  )
}

const RENDER: Record<Composition, (ctx: Ctx) => ReactNode> = { sun, ridges, arcs, bands, arch, orbit, stars, shards, blocks, dunes }

/** The generated artwork for a game name. `wide` gives the page-backdrop format of the same piece. */
export const GeneratedArt = memo(function GeneratedArt({ name, wide = false, className = '' }: { name: string; wide?: boolean; className?: string }) {
  const id = `a${useId().replace(/[^a-zA-Z0-9]/g, '')}`
  const { seed, palette, composition } = artFor(name)
  const w = wide ? 1200 : 300
  const h = wide ? 500 : 450
  return (
    <svg className={`art ${className}`} viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="xMidYMid slice" aria-hidden="true" focusable="false">
      {RENDER[composition]({ r: seededRandom(seed), p: palette, w, h, id, wide })}
    </svg>
  )
})
