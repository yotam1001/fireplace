/**
 * Time played, the one way it is written across the app: "45 min", "1 h 05 min" below ten hours, then whole
 * hours ("12 h"), where minutes no longer matter.
 */
export function formatHours(seconds: number): string {
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${minutes} min`
  if (minutes < 600) return `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, '0')} min`
  return `${Math.round(minutes / 60)} h`
}

export function formatPlaytime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 60) return seconds > 0 ? 'Under a minute' : 'Not played yet'
  return formatHours(seconds)
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 KB'
  const units = ['KB', 'MB', 'GB']
  let value = bytes / 1024
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit++
  }
  // A few bytes would round to "0.0 KB", which reads as empty.
  if (value < 0.1) return '< 0.1 KB'
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`
}

/** "Just now", "12 min ago", "Yesterday", "3 days ago", then a date. */
export function formatRelative(iso: string | null, now: Date = new Date()): string {
  if (!iso) return 'Never'
  const then = new Date(iso)
  if (Number.isNaN(then.getTime())) return 'Unknown'
  const seconds = Math.round((now.getTime() - then.getTime()) / 1000)
  if (seconds < 60) return 'Just now'
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()
  const days = Math.ceil((startOfToday - then.getTime()) / 86_400_000)
  if (days <= 0) return `${Math.floor(seconds / 3600)} h ago`
  if (days === 1) return 'Yesterday'
  if (days < 7) return `${days} days ago`
  return then.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
}

export function formatDateTime(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
}

/** Up to two initials for the placeholder cover. */
export function initials(name: string): string {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean)
  if (words.length === 0) return '?'
  if (words.length === 1) return (words[0] as string).slice(0, 2).toUpperCase()
  return ((words[0] as string)[0] as string + ((words[1] as string)[0] as string)).toUpperCase()
}

/** A stable hue (0-359) for a name, so each placeholder cover keeps its colour. */
export function hueFor(name: string): number {
  let h = 0
  for (let i = 0; i < name.length; i++) h = (h * 31 + name.charCodeAt(i)) >>> 0
  return h % 360
}

export function fileNameOf(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] ?? path
}

/** `formatRelative` for the middle of a sentence: "yesterday", "3 days ago", "on Nov 25, 2026". */
export function relativeInSentence(iso: string | null, now: Date = new Date()): string {
  const text = formatRelative(iso, now)
  return /^\p{Lu}\p{Ll}+ \d/u.test(text) ? `on ${text}` : text.toLowerCase()
}

/** How long a running session has lasted: "just started", "18 min", "1 h 05 min". */
export function formatSession(sinceIso: string | undefined, now: number): string | null {
  if (!sinceIso) return null
  const start = new Date(sinceIso).getTime()
  if (Number.isNaN(start)) return null
  const minutes = Math.floor(Math.max(0, now - start) / 60_000)
  if (minutes < 1) return 'just started'
  return formatHours(minutes * 60)
}
