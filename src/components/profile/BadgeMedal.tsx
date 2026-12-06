import { useId, type CSSProperties } from 'react'
import type { Badge } from '../../lib/profile'

// A badge as a struck medal: a milled metal rim (bronze, silver or gold by tier), an enamel field in
// the family's colour, and the family's mark engraved on it. A badge not yet earned is the bare
// blank with a thin arc around it showing how far along it is.

const METAL: Record<Badge['tier'], [light: string, mid: string, dark: string]> = {
  1: ['#f3c9a0', '#b9773f', '#5e3415'],
  2: ['#f4f1ec', '#a9a49d', '#4d4a46'],
  3: ['#fff1c2', '#d9a740', '#6e4710']
}

const ENAMEL: Record<Badge['family'], [light: string, dark: string]> = {
  flame: ['#c8552a', '#4a160a'],
  shelf: ['#3f6f9e', '#13243a'],
  clock: ['#6b4fa3', '#1f1538'],
  trophy: ['#a87a22', '#3a2706'],
  crown: ['#9c2f3c', '#320b12'],
  heart: ['#a8436a', '#3a0f22'],
  vault: ['#3f7d57', '#0f2a1a']
}

/** The family's mark, drawn on a 24-unit grid with round strokes. */
const GLYPH: Record<Badge['family'], string> = {
  flame: 'M12 3.5c.6 2.6 3.9 4.3 3.9 8.4a3.9 3.9 0 0 1-7.8 0c0-1.9.9-3.1 1.9-3.9.1 1.5.8 2.4 1.9 2.6-.4-2.4-.6-4.6.1-7.1z',
  shelf: 'M5.5 5v13.5M9 5v13.5M12.5 6.5v12M15.2 6.2l3.3 12.3M4 19h16',
  clock: 'M12 4.5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15zM12 8v4.2l2.8 1.8',
  trophy: 'M8 4.5h8v4.8a4 4 0 0 1-8 0zM8 6.2H5.5a2.8 2.8 0 0 0 2.8 3.4M16 6.2h2.5a2.8 2.8 0 0 1-2.8 3.4M12 13.3v3.2M9 19.5h6M10 16.5h4',
  crown: 'M4.5 17.5 5.8 8l4.1 3.8L12 5.5l2.1 6.3L18.2 8l1.3 9.5zM5.5 20h13',
  heart: 'M12 19s-6.8-4.2-6.8-9.2A3.5 3.5 0 0 1 12 8a3.5 3.5 0 0 1 6.8 1.8C18.8 14.8 12 19 12 19z',
  vault: 'M5 5h14v14H5zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 9v1.4M12 13.6V15M9 12h1.4M13.6 12H15M5 8H3.8M5 16H3.8'
}

export function BadgeMedal({ badge, earned, size = 56, progress, className = '' }: { badge: Badge; earned: boolean; size?: number; /** 0-1, drawn as an arc on a badge not yet earned. */ progress?: number; className?: string }) {
  const id = `pfm${useId().replace(/[^a-zA-Z0-9]/g, '')}`
  const [ml, mm, md] = METAL[badge.tier]
  const [el, ed] = ENAMEL[badge.family]
  const arc = Math.max(0, Math.min(1, progress ?? 0))
  const circumference = 2 * Math.PI * 30
  return (
    <svg className={`pf-medal${earned ? '' : ' is-locked'} ${className}`} style={{ '--size': `${size}px` } as CSSProperties} viewBox="0 0 64 64" width={size} height={size} aria-hidden="true">
      {earned ? (
        <>
          <defs>
            <linearGradient id={`${id}m`} x1="0.2" y1="0" x2="0.8" y2="1">
              <stop offset="0" stopColor={ml} />
              <stop offset="0.45" stopColor={mm} />
              <stop offset="1" stopColor={md} />
            </linearGradient>
            <linearGradient id={`${id}b`} x1="0.8" y1="1" x2="0.2" y2="0">
              <stop offset="0" stopColor={ml} />
              <stop offset="0.5" stopColor={mm} />
              <stop offset="1" stopColor={md} />
            </linearGradient>
            <radialGradient id={`${id}e`} cx="0.38" cy="0.3" r="0.8">
              <stop offset="0" stopColor={el} />
              <stop offset="1" stopColor={ed} />
            </radialGradient>
          </defs>
          <circle cx="32" cy="32" r="31" fill={`url(#${id}m)`} />
          <circle cx="32" cy="32" r="29.4" fill="none" stroke={md} strokeOpacity="0.55" strokeWidth="1.4" strokeDasharray="0.9 1.5" />
          <circle cx="32" cy="32" r="26.2" fill={`url(#${id}b)`} />
          <circle cx="32" cy="32" r="24" fill={`url(#${id}e)`} />
          <circle cx="32" cy="32" r="21.6" fill="none" stroke="#fff" strokeOpacity="0.16" strokeWidth="0.8" />
          {badge.tier === 3 && <circle cx="32" cy="32" r="21.6" fill="none" stroke={ml} strokeOpacity="0.55" strokeWidth="0.8" strokeDasharray="0.6 2.2" />}
          {/* The mark, struck: a dark cut under a light face. */}
          <g transform="translate(18.4 18.6) scale(1.13)" fill="none" strokeLinecap="round" strokeLinejoin="round">
            <path d={GLYPH[badge.family]} stroke="#000" strokeOpacity="0.45" strokeWidth="2.6" transform="translate(0 0.6)" />
            <path d={GLYPH[badge.family]} stroke={ml} strokeWidth="1.7" />
          </g>
          <ellipse cx="27" cy="16" rx="14" ry="6" fill="#fff" opacity="0.1" />
        </>
      ) : (
        <>
          <circle className="pf-medal-blank" cx="32" cy="32" r="26" />
          <circle className="pf-medal-rim" cx="32" cy="32" r="30" fill="none" strokeWidth="1.5" />
          {arc > 0 && <circle className="pf-medal-arc" cx="32" cy="32" r="30" fill="none" strokeWidth="2" strokeLinecap="round" strokeDasharray={`${arc * circumference} ${circumference}`} transform="rotate(-90 32 32)" />}
          <g className="pf-medal-mark" transform="translate(18.4 18.6) scale(1.13)" fill="none" strokeLinecap="round" strokeLinejoin="round" strokeWidth="1.6">
            <path d={GLYPH[badge.family]} />
          </g>
        </>
      )}
    </svg>
  )
}
