import { cn } from '@/lib/utils'

interface MeterProps {
  value: number
  max: number
  label: string
  /** Fractions of `max` at which the fill turns to warning and to critical. */
  thresholds?: { warning: number; critical: number }
  className?: string
}

/** One ratio against its limit. The track is a lighter step of the fill's own colour, so the state reads across the whole bar. */
export function Meter({ value, max, label, thresholds = { warning: 0.5, critical: 0.85 }, className }: MeterProps) {
  const fraction = max > 0 ? Math.min(1, Math.max(0, value / max)) : 0
  const color =
    fraction >= thresholds.critical
      ? 'var(--status-critical)'
      : fraction >= thresholds.warning
        ? 'var(--status-warning)'
        : 'var(--series-1)'

  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={max}
      aria-valuenow={value}
      className={cn('h-1.5 w-full overflow-hidden rounded-full', className)}
      style={{ backgroundColor: `color-mix(in oklch, ${color} 22%, transparent)` }}
    >
      <div
        className="h-full rounded-full transition-[width] duration-500"
        style={{ width: `${fraction * 100}%`, backgroundColor: color, minWidth: value > 0 ? 3 : 0 }}
      />
    </div>
  )
}
