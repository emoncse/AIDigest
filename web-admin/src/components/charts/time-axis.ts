import { formatClock, formatDay } from '@/lib/format'

/** Axis label for a bucket: the clock for windows within a day or so, the date for longer ones. */
export function bucketTick(iso: string, bucketSeconds: number): string {
  return bucketSeconds >= 3600 ? formatDay(iso) : formatClock(iso)
}

/** Tooltip title for a bucket: the span it covers, `Dec 8, 10:00 – 12:00`. */
export function bucketRange(iso: string, bucketSeconds: number): string {
  const start = new Date(iso)
  if (Number.isNaN(start.getTime())) return '—'
  const end = new Date(start.getTime() + bucketSeconds * 1000).toISOString()
  const span = `${formatClock(iso)} – ${formatClock(end)}`
  return bucketSeconds >= 900 ? `${formatDay(iso)}, ${span}` : span
}

/** Shared presentation for both axes: recessive, hairline, text in the secondary ink. */
export const AXIS_TICK = { fill: 'var(--muted-foreground)', fontSize: 11 } as const

const NICE_STEPS = [1, 2, 2.5, 5, 10] as const

/** The smallest of 1, 2, 2.5, 5 or 10 times a power of ten that is at least `raw`. */
function niceStep(raw: number): number {
  const power = 10 ** Math.floor(Math.log10(raw))
  const fraction = raw / power
  return (NICE_STEPS.find((step) => step >= fraction - 1e-9) ?? 10) * power
}

export interface DurationAxis {
  /** The top of the axis, in milliseconds: at or above the largest value. */
  top: number
  /** Evenly spaced from zero to `top`. */
  ticks: number[]
  format: (ms: number) => string
}

/** How many steps the axis may have, in order of preference when two fit equally well. */
const INTERVALS = [4, 5, 3] as const

/**
 * A y-axis for durations up to `maxMs`: round steps, all written in one unit
 * (`0`, `200 ms`, `400 ms`, or `0`, `0.5 s`, `1 s`), so the ticks read as a scale
 * rather than as five unrelated measurements. Of the round scales that cover
 * the data, it takes the one that leaves the least empty plot above it.
 */
export function durationAxis(maxMs: number): DurationAxis {
  const max = Number.isFinite(maxMs) && maxMs > 0 ? maxMs : 1000
  const [unit, name] = max >= 60_000 ? [60_000, 'min'] : max >= 1000 ? [1000, 's'] : [1, 'ms']
  let intervals: number = INTERVALS[0]
  let step = Number.POSITIVE_INFINITY
  for (const count of INTERVALS) {
    // Latencies are whole milliseconds; a step below one would only repeat labels.
    const candidate = Math.max(niceStep(max / unit / count), unit === 1 ? 1 : 0) * unit
    if (candidate * count < step * intervals) {
      intervals = count
      step = candidate
    }
  }
  return {
    top: step * intervals,
    ticks: Array.from({ length: intervals + 1 }, (_, index) => index * step),
    // A no-break space: an axis label must never wrap onto a second line.
    format: (ms) => (ms === 0 ? '0' : `${Number((ms / unit).toFixed(2))}\u00a0${name}`),
  }
}
