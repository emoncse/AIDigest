// Number, duration and time formatting shared by every view.

const integer = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 })
const oneDecimal = new Intl.NumberFormat('en-US', { minimumFractionDigits: 1, maximumFractionDigits: 1 })
const compact = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 })

/** `1,284`. */
export function formatInteger(value: number): string {
  return integer.format(value)
}

/** Full under 10,000, compact above: `9,812`, `12.9K`, `4.2M`. */
export function formatCount(value: number): string {
  return Math.abs(value) < 10_000 ? integer.format(value) : compact.format(value)
}

/** Always compact; for axis ticks on an axis that reaches 10K. */
export function formatCompact(value: number): string {
  return compact.format(value)
}

/** A rate such as requests per second: `0`, `0.4`, `12.5`, `1,204`. */
export function formatRate(value: number): string {
  if (value === 0) return '0'
  if (value < 100) return oneDecimal.format(value)
  return integer.format(value)
}

/** A 0..1 ratio as a percentage: `0%`, `0.4%`, `12%`, `<0.1%`. */
export function formatPercent(ratio: number): string {
  if (!Number.isFinite(ratio) || ratio <= 0) return '0%'
  const percent = ratio * 100
  if (percent < 0.1) return '<0.1%'
  if (percent < 10) return `${oneDecimal.format(percent)}%`
  return `${integer.format(percent)}%`
}

export function ratio(part: number, whole: number): number {
  return whole > 0 ? part / whole : 0
}

/** `part` of `whole` as a percentage, or a dash when there is no whole to be a share of. */
export function formatShare(part: number, whole: number): string {
  return whole > 0 ? formatPercent(part / whole) : '—'
}

// The thresholds below sit where the *printed* number changes unit, not where
// the raw one does: 999.6 ms rounds to 1000, which should read "1.00 s".

/** Milliseconds as a duration a person can read: `84 ms`, `1.24 s`, `12.5 s`, `2 min 5 s`. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return '—'
  if (ms < 1) return '<1 ms'
  if (ms < 999.5) return `${Math.round(ms)} ms`
  if (ms < 9995) return `${(ms / 1000).toFixed(2)} s`
  if (ms < 59_950) return `${(ms / 1000).toFixed(1)} s`
  return minutesAndSeconds(ms)
}

/** A configured interval, written exactly rather than to a fixed precision: `500 ms`, `8 s`, `1.5 s`, `2 min`. */
export function formatInterval(ms: number): string {
  if (!Number.isFinite(ms)) return '—'
  if (ms < 999.5) return `${Math.round(ms)} ms`
  if (ms < 59_995) return `${Number((ms / 1000).toFixed(2))} s`
  return minutesAndSeconds(ms)
}

function minutesAndSeconds(ms: number): string {
  const total = Math.round(ms / 1000)
  const minutes = Math.floor(total / 60)
  const seconds = total % 60
  return seconds === 0 ? `${minutes} min` : `${minutes} min ${seconds} s`
}

/** The gateway's own overhead, measured in microseconds: `180 µs`, `1.40 ms`, `12.5 ms`. */
export function formatMicros(us: number | null | undefined): string {
  if (us === null || us === undefined || !Number.isFinite(us)) return '—'
  if (us < 999.5) return `${Math.round(us)} µs`
  return `${(us / 1000).toFixed(us < 9995 ? 2 : 1)} ms`
}

/** A size in binary units: `512 B`, `1.5 KB`, `256 KB`, `2.0 MB`. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  const units = ['KB', 'MB', 'GB']
  let value = bytes / 1024
  let unit = 0
  while (value >= 1023.5 && unit < units.length - 1) {
    value /= 1024
    unit++
  }
  return `${value >= 99.95 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`
}

const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', hour12: false })
const clockSeconds = new Intl.DateTimeFormat(undefined, {
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hour12: false,
})
const dayMonth = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' })
const full = new Intl.DateTimeFormat(undefined, {
  year: 'numeric',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hour12: false,
})

export function formatClock(iso: string, seconds = false): string {
  const date = new Date(iso)
  return Number.isNaN(date.getTime()) ? '—' : (seconds ? clockSeconds : clock).format(date)
}

export function formatDay(iso: string): string {
  const date = new Date(iso)
  return Number.isNaN(date.getTime()) ? '—' : dayMonth.format(date)
}

/** `Dec 8, 2026, 11:42:07`. */
export function formatDateTime(iso: string): string {
  const date = new Date(iso)
  return Number.isNaN(date.getTime()) ? '—' : full.format(date)
}

/** Today's entries show the time, older ones the day as well. */
export function formatTimestamp(iso: string, now: Date = new Date()): string {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return '—'
  const sameDay =
    date.getFullYear() === now.getFullYear() && date.getMonth() === now.getMonth() && date.getDate() === now.getDate()
  return sameDay ? clockSeconds.format(date) : `${dayMonth.format(date)}, ${clockSeconds.format(date)}`
}

/** `just now`, `42 s ago`, `5 min ago`, `3 h ago`, `2 d ago`, then the date. */
export function formatRelative(iso: string, now: number = Date.now()): string {
  const then = new Date(iso).getTime()
  if (Number.isNaN(then)) return '—'
  const seconds = Math.round((now - then) / 1000)
  if (seconds < 5) return 'just now'
  if (seconds < 60) return `${seconds} s ago`
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)} h ago`
  if (seconds < 30 * 86_400) return `${Math.floor(seconds / 86_400)} d ago`
  return dayMonth.format(new Date(then))
}

/** How long something has been running: `42 s`, `5 min`, `3 h 12 min`, `4 d 2 h`. */
export function formatUptime(sinceIso: string, now: number = Date.now()): string {
  const seconds = Math.max(0, Math.floor((now - new Date(sinceIso).getTime()) / 1000))
  if (Number.isNaN(seconds)) return '—'
  if (seconds < 60) return `${seconds} s`
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min`
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)} h ${Math.floor((seconds % 3600) / 60)} min`
  return `${Math.floor(seconds / 86_400)} d ${Math.floor((seconds % 86_400) / 3600)} h`
}

/** A rough token count for prose (about four characters per token); labelled as an estimate wherever shown. */
export function estimateTokens(text: string): number {
  return Math.ceil(text.length / 4)
}

export function plural(count: number, one: string, many = `${one}s`): string {
  return `${formatInteger(count)} ${count === 1 ? one : many}`
}
