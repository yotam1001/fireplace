import { useId, type CSSProperties } from 'react'

// The updater's fireplace: a hearth whose fire burns up with the update. It smoulders while
// Fireplace checks, climbs with the download, blazes once the update is ready and roars while it
// installs. Only transforms and opacity move, so the compositor runs it alone; it rests under
// reduced motion and while the window is away.

export type HearthPhase = 'checking' | 'downloading' | 'ready' | 'installing'

/** Three tongues of fire: x offset, height and width scale, and a stagger for the flicker. */
const TONGUES = [
  { x: -22, h: 0.72, w: 0.85, d: '-0.35s' },
  { x: 20, h: 0.8, w: 0.9, d: '-0.7s' },
  { x: 0, h: 1, w: 1.05, d: '0s' }
]
const SPARKS = [
  { x: -18, d: '0s', t: '2.1s' },
  { x: 6, d: '-0.6s', t: '1.8s' },
  { x: 22, d: '-1.2s', t: '2.4s' },
  { x: -6, d: '-1.7s', t: '1.6s' },
  { x: 14, d: '-0.3s', t: '2.6s' },
  { x: -26, d: '-2s', t: '2.2s' },
  { x: 0, d: '-0.9s', t: '1.9s' },
  { x: 28, d: '-1.5s', t: '2s' }
]
/** A flame: wide at the base, licking up to a point. Drawn with its base at 0,0. */
const FLAME = 'M0 0C-17 0-24-13-20-28C-16-42-4-48-1-74C5-56 19-46 20-29C21-13 14 0 0 0Z'

/** The gradients the fire is painted with, under ids of this hearth's own (`u`). */
function Paints({ u }: { u: string }) {
  return (
    <defs>
      <radialGradient id={`${u}glow`} cx="50%" cy="85%" r="60%">
        <stop offset="0" stopColor="#ffb347" stopOpacity="0.9" />
        <stop offset="0.45" stopColor="#f26a2e" stopOpacity="0.45" />
        <stop offset="1" stopColor="#f26a2e" stopOpacity="0" />
      </radialGradient>
      <linearGradient id={`${u}stone`} x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stopColor="#4a433f" />
        <stop offset="1" stopColor="#2b2725" />
      </linearGradient>
      <linearGradient id={`${u}log`} x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stopColor="#6b4428" />
        <stop offset="1" stopColor="#2e1a0e" />
      </linearGradient>
      <linearGradient id={`${u}outer`} x1="0" y1="1" x2="0" y2="0">
        <stop offset="0" stopColor="#c2381a" />
        <stop offset="1" stopColor="#f26a2e" stopOpacity="0.85" />
      </linearGradient>
      <linearGradient id={`${u}mid`} x1="0" y1="1" x2="0" y2="0">
        <stop offset="0" stopColor="#f26a2e" />
        <stop offset="1" stopColor="#f5a64a" />
      </linearGradient>
      <linearGradient id={`${u}core`} x1="0" y1="1" x2="0" y2="0">
        <stop offset="0" stopColor="#fff1c9" />
        <stop offset="1" stopColor="#ffd98a" />
      </linearGradient>
      <clipPath id={`${u}box`}>
        <path d="M58 166V84a62 50 0 0 1 124 0v82z" />
      </clipPath>
    </defs>
  )
}

/** The fire itself: its glow, the flames (their size is the heat), the sparks and the logs. */
function Fire({ u }: { u: string }) {
  return (
    <>
      <ellipse className="hearth-glow" cx="120" cy="150" rx="80" ry="70" fill={`url(#${u}glow)`} />
      <g className="hearth-fire" transform="translate(120 158)">
        <g className="hearth-flames">
          {TONGUES.map((t, i) => (
            <g key={i} transform={`translate(${t.x} 0) scale(${t.w} ${t.h})`}>
              {/* The flicker moves this inner group, so it never fights the shapes' own transforms. */}
              <g className="hearth-tongue" style={{ animationDelay: t.d }}>
                <path d={FLAME} fill={`url(#${u}outer)`} />
                <path d={FLAME} fill={`url(#${u}mid)`} transform="scale(0.72)" />
                <path className="hearth-core" d={FLAME} fill={`url(#${u}core)`} transform="scale(0.42)" />
              </g>
            </g>
          ))}
        </g>
        <g className="hearth-sparks">
          {SPARKS.map((s, i) => (
            <circle key={i} className="hearth-spark" cx={s.x} cy="-20" r="1.6" fill="#ffd98a" style={{ animationDelay: s.d, animationDuration: s.t }} />
          ))}
        </g>
      </g>
      {/* logs, in front of the fire's base, their edges lit */}
      <g transform="translate(120 160)">
        <rect x="-46" y="-9" width="92" height="12" rx="6" fill={`url(#${u}log)`} transform="rotate(-7)" />
        <rect x="-44" y="-7" width="88" height="12" rx="6" fill={`url(#${u}log)`} transform="rotate(8)" />
        <rect className="hearth-embers" x="-40" y="-6" width="80" height="3" rx="1.5" fill="#ff7a2e" transform="rotate(8)" />
        <circle cx="-44" cy="0" r="5" fill="#8a5a36" />
        <circle cx="44" cy="0" r="5" fill="#8a5a36" />
      </g>
    </>
  )
}

/**
 * `heat` 0..1 is how big the fire is: at 0 only embers glow on the logs, at 1 it is a full blaze. The
 * download's progress is shown as exactly that. `compact` draws only the fire (no fireplace around
 * it), for small places like the title bar, where the masonry would be a smudge.
 */
export function Hearth({ phase, heat, size = 180, compact = false, className = '' }: { phase: HearthPhase; heat: number; size?: number; compact?: boolean; className?: string }) {
  const h = Math.max(0, Math.min(1, heat))
  const u = `hearth${useId().replace(/:/g, '')}-`
  const style = { '--heat': h, width: size } as CSSProperties
  if (compact) {
    return (
      <span className={`hearth hearth-compact hearth-${phase} ${className}`} style={style} aria-hidden="true">
        <svg viewBox="66 72 108 100" width="100%">
          <Paints u={u} />
          <Fire u={u} />
        </svg>
      </span>
    )
  }
  return (
    <span className={`hearth hearth-${phase} ${className}`} style={style} aria-hidden="true">
      <svg viewBox="0 0 240 180" width="100%">
        <Paints u={u} />

        {/* the chimney breast, pillars and mantel */}
        <rect x="30" y="34" width="180" height="140" rx="4" fill={`url(#${u}stone)`} />
        <g className="hearth-bricks" stroke="#000" strokeOpacity="0.22" strokeWidth="1">
          <path d="M30 60h180M30 86h28M182 86h28M30 112h28M182 112h28M30 138h28M182 138h28" />
          <path d="M70 34v26M120 34v26M170 34v26M44 60v26M196 60v26M44 112v26M196 112v26" />
        </g>
        <rect x="18" y="22" width="204" height="14" rx="3" fill="#5c524c" />
        <rect x="18" y="22" width="204" height="3" rx="1.5" fill="#fff" opacity="0.12" />
        <rect x="22" y="166" width="196" height="10" rx="2" fill="#3a3431" />

        {/* the firebox */}
        <path d="M58 166V84a62 50 0 0 1 124 0v82z" fill="#0c0a09" />
        <g clipPath={`url(#${u}box)`}>
          <Fire u={u} />
        </g>
      </svg>
    </span>
  )
}
