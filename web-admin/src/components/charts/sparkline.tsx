import { cn } from '@/lib/utils'

interface SparklineProps {
  values: readonly number[]
  /** Read aloud instead of the picture. */
  label: string
  className?: string
}

/**
 * A word-sized trend line: the history in the de-emphasis colour, the current
 * value marked in the accent. It has no axis, so it shows shape, not amounts;
 * the tile's figure carries the number.
 */
export function Sparkline({ values, label, className }: SparklineProps) {
  const width = 100
  const height = 28
  const pad = 3
  const max = Math.max(1, ...values)
  const step = values.length > 1 ? width / (values.length - 1) : width
  const y = (value: number) => height - pad - (value / max) * (height - pad * 2)

  const points = values.map((value, index) => `${(index * step).toFixed(2)},${y(value).toFixed(2)}`)
  const line = points.length > 0 ? `M${points.join('L')}` : ''
  const last = values.at(-1) ?? 0

  return (
    <div className={cn('relative h-7 w-24 shrink-0', className)} role="img" aria-label={label}>
      <svg viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" className="size-full overflow-visible">
        {line && (
          <>
            <path d={`${line}L${width},${height}L0,${height}Z`} fill="var(--series-other)" fillOpacity="0.12" />
            <path
              d={line}
              fill="none"
              stroke="var(--series-other)"
              strokeWidth="1.5"
              strokeLinejoin="round"
              strokeLinecap="round"
              vectorEffect="non-scaling-stroke"
            />
          </>
        )}
      </svg>
      {values.length > 0 && (
        <span
          aria-hidden="true"
          className="absolute right-0 size-2 translate-x-1/2 -translate-y-1/2 rounded-full bg-series-1 ring-2 ring-card"
          style={{ top: `${(y(last) / height) * 100}%` }}
        />
      )}
    </div>
  )
}
