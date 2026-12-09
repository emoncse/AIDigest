import { cn } from '@/lib/utils'

export interface Segment {
  id: string
  label: string
  value: number
  color: string
}

interface SegmentedBarProps {
  segments: readonly Segment[]
  /** What the whole is, for the accessible name: "Traffic by provider". */
  label: string
  /** The segment to emphasise (the others dim); pairs the bar with a list beside it. */
  activeId?: string | null
  onActiveChange?: (id: string | null) => void
  formatShare?: (ratio: number) => string
  className?: string
}

/**
 * One whole split into parts: a thin bar with no text on it, meant to sit
 * above or beside a list that already names each part and gives its figures.
 * Parts are separated by a gap in the surface colour, never by a stroke.
 */
export function SegmentedBar({ segments, label, activeId, onActiveChange, formatShare, className }: SegmentedBarProps) {
  const visible = segments.filter((segment) => segment.value > 0)
  const total = visible.reduce((sum, segment) => sum + segment.value, 0)
  const share = (value: number) => (total > 0 ? value / total : 0)
  const describe = formatShare ?? ((ratio: number) => `${Math.round(ratio * 100)}%`)

  const summary =
    visible.length === 0
      ? `${label}: no data`
      : `${label}: ${visible.map((segment) => `${segment.label} ${describe(share(segment.value))}`).join(', ')}`

  return (
    <div
      role="img"
      aria-label={summary}
      className={cn('flex h-2 w-full gap-0.5 overflow-hidden rounded-full', visible.length === 0 && 'bg-muted', className)}
      onPointerLeave={() => onActiveChange?.(null)}
    >
      {visible.map((segment) => (
        <div
          key={segment.id}
          title={`${segment.label}: ${describe(share(segment.value))}`}
          className={cn(
            'h-full min-w-0.5 transition-opacity duration-150',
            activeId && activeId !== segment.id && 'opacity-35',
          )}
          style={{ flexGrow: segment.value, flexBasis: 0, backgroundColor: segment.color }}
          onPointerEnter={() => onActiveChange?.(segment.id)}
        />
      ))}
    </div>
  )
}
