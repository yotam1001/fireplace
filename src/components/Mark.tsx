import iconUrl from '../assets/app-icon.png'

/**
 * The app mark, in one place.
 *  - `Mark`: a flat inline drawing of the icon's two identity shapes, the arched fireplace opening and the
 *    flame shaped as a play triangle, for small sizes (title bar, inline). It has no tile, so it
 *    sits on any dark surface.
 *  - `AppIcon`: the real icon artwork (a downsized copy of assets/icon.png), for large placements.
 * To change the logo, replace src/assets/app-icon.png and the paths below.
 */
export function Mark({ size = 20 }: { size?: number }) {
  return (
    <svg className="mark" width={size} height={size} viewBox="0 0 32 32" aria-hidden="true" focusable="false">
      {/* fireplace opening */}
      <path d="M5 29V15a11 11 0 0 1 22 0v14z" fill="#3a1d0e" stroke="#57504b" strokeWidth="2.200" strokeLinejoin="round" />
      {/* flame tongues rising off the play triangle's top edge */}
      <path fill="#f26a2e" d="M11.500 16c-.5-2.400 1-3.600 1.100-5.800 1.500 1.200 2.300 2.400 2.500 3.900.6-.7.9-1.500.8-2.500 1.300 1.200 1.900 2.600 1.700 4.400z" />
      {/* play triangle */}
      <path fill="#f26a2e" d="M11.500 14.800c0-1 1.100-1.600 1.900-1.100l8.300 5.300c.8.5.8 1.600 0 2.100l-8.300 5.300c-.8.5-1.900-.1-1.900-1.100z" />
      {/* inner flame */}
      <path fill="#f5a64a" d="M15.300 16.800c1.300 1.300 2.200 2.400 2.200 3.700a2.200 2.200 0 0 1-4.400 0c0-.7.300-1.300.8-1.900.2.5.5.800.9 1-.1-1 .1-1.900.5-2.800z" />
    </svg>
  )
}

export function AppIcon({ size = 72 }: { size?: number }) {
  return <img className="app-icon" src={iconUrl} width={size} height={size} alt="" draggable={false} />
}
