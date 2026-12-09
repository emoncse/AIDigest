import { ToneIcon, toneText, type Tone } from '@/components/status'
import { cn } from '@/lib/utils'

interface StatTileProps {
  label: string
  /** The figure. Proportional digits: a lone large number looks loose in tabular ones. */
  value: React.ReactNode
  unit?: string
  /** A second line of context: a comparison, a breakdown, what the number covers. */
  detail?: React.ReactNode
  /** A state worth flagging, shown as an icon with words; never colour alone. */
  status?: { tone: Tone; label: string }
  trend?: React.ReactNode
  size?: 'default' | 'sm'
  className?: string
}

export function StatTile({ label, value, unit, detail, status, trend, size = 'default', className }: StatTileProps) {
  return (
    <div
      className={cn(
        'flex min-w-0 flex-col rounded-xl bg-card ring-1 ring-foreground/10',
        size === 'sm' ? 'gap-1 px-3.5 py-3' : 'gap-1.5 p-4',
        className,
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <p className="truncate text-xs font-medium text-muted-foreground">{label}</p>
        {status && (
          <span className={cn('inline-flex shrink-0 items-center gap-1 text-xs font-medium', toneText(status.tone))}>
            <ToneIcon tone={status.tone} className="size-3" />
            {status.label}
          </span>
        )}
      </div>
      <div className="flex items-end justify-between gap-3">
        <p className={cn('truncate font-semibold tracking-tight', size === 'sm' ? 'text-xl' : 'text-2xl')}>
          {value}
          {unit && <span className="ml-1 text-sm font-medium text-muted-foreground">{unit}</span>}
        </p>
        {trend}
      </div>
      {detail && <p className="truncate text-xs text-muted-foreground">{detail}</p>}
    </div>
  )
}
