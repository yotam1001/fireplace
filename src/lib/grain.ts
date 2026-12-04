/**
 * Paints one small tile of film grain and hands it to CSS as `--grain`. Covers and backdrops lay it
 * over their art so flat vector shapes read as printed, not rendered. Generated at start-up so no
 * image asset is needed; a data: URL keeps it inside the app's content security policy.
 */
export function installGrain(): void {
  try {
    const size = 128
    const canvas = document.createElement('canvas')
    canvas.width = size
    canvas.height = size
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const image = ctx.createImageData(size, size)
    // A fixed seed: the grain is the same on every launch.
    let seed = 0x2f6e2b1
    for (let i = 0; i < image.data.length; i += 4) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
      const v = seed >>> 24
      image.data[i] = v
      image.data[i + 1] = v
      image.data[i + 2] = v
      image.data[i + 3] = 34
    }
    ctx.putImageData(image, 0, 0)
    document.documentElement.style.setProperty('--grain', `url(${canvas.toDataURL('image/png')})`)
  } catch {
    // Without grain the covers are simply a little flatter.
  }
}
