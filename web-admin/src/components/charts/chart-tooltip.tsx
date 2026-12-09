/** The hover readout shared by every chart: a title, then one row per series, value strongest. */
export function TooltipFrame({ title, children }: { title: React.ReactNode; children: React.ReactNode }) {
  return (
    <div className="pointer-events-none min-w-44 rounded-lg border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-lg">
      <p className="mb-1.5 text-muted-foreground">{title}</p>
      <div className="grid gap-1">{children}</div>
    </div>
  )
}

export function TooltipRow({
  color,
  shape = 'line',
  label,
  value,
}: {
  /** Omit for a derived figure that has no mark of its own (a rate, a total). */
  color?: string
  /** The shape of the series' mark in the plot: a line, or the box of a bar. */
  shape?: 'line' | 'box'
  label: string
  value: React.ReactNode
}) {
  return (
    <div className="flex items-center gap-2">
      {/* A fixed slot, so labels line up whether a row has a line, a box or no mark. */}
      <span aria-hidden="true" className="flex w-2.5 shrink-0 justify-center">
        <span
          className={shape === 'line' ? 'h-0.5 w-2.5 rounded-full' : 'size-2 rounded-[2px]'}
          style={{ backgroundColor: color ?? 'transparent' }}
        />
      </span>
      <span className="text-muted-foreground">{label}</span>
      <span className="ml-auto pl-4 font-semibold text-foreground tabular-nums">{value}</span>
    </div>
  )
}
