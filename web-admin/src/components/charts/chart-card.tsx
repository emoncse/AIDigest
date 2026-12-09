import { ChartColumn, Table2 } from 'lucide-react'
import { useId, useState } from 'react'

import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'

export interface TableColumn<Row> {
  key: string
  label: string
  align?: 'left' | 'right'
  render: (row: Row) => React.ReactNode
}

export interface ChartTable<Row> {
  /** What the table is, for assistive technology. */
  caption: string
  columns: TableColumn<Row>[]
  rows: readonly Row[]
  rowKey: (row: Row) => string
}

interface ChartCardProps<Row> {
  title: string
  description?: React.ReactNode
  /** Identifies the series when there are two or more; a single series is named by the title. */
  legend?: React.ReactNode
  /** The same data as a table: the chart's accessible twin, one click away. */
  table?: ChartTable<Row>
  /** A refetch is in flight: the previous render stays, dimmed, instead of flashing a skeleton. */
  stale?: boolean
  className?: string
  children: React.ReactNode
}

export function ChartCard<Row>({ title, description, legend, table, stale, className, children }: ChartCardProps<Row>) {
  const [view, setView] = useState<'chart' | 'table'>('chart')
  const headingId = useId()
  const showTable = view === 'table' && table

  return (
    <section
      aria-labelledby={headingId}
      className={cn('flex min-w-0 flex-col rounded-xl bg-card text-card-foreground ring-1 ring-foreground/10', className)}
    >
      <header className="flex flex-wrap items-start gap-x-4 gap-y-2 px-4 pt-4">
        <div className="min-w-0 flex-1">
          <h3 id={headingId} className="text-sm font-medium">
            {title}
          </h3>
          {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
        </div>
        {legend && <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs">{legend}</div>}
        {table && (
          <Button
            variant="ghost"
            size="icon-sm"
            className="-mt-1 -mr-1.5 text-muted-foreground"
            aria-pressed={view === 'table'}
            aria-label={view === 'table' ? `Show ${title} as a chart` : `Show ${title} as a table`}
            title={view === 'table' ? 'Show chart' : 'Show as table'}
            onClick={() => setView(view === 'table' ? 'chart' : 'table')}
          >
            {view === 'table' ? <ChartColumn /> : <Table2 />}
          </Button>
        )}
      </header>
      {/* A column, so a chart can take whatever height its neighbour in the row gives the card. */}
      <div
        className={cn('flex min-w-0 flex-1 flex-col px-4 pt-3 pb-4 transition-opacity duration-200', stale && 'opacity-60')}
        aria-busy={stale || undefined}
      >
        {showTable ? <DataTable table={table} /> : children}
      </div>
    </section>
  )
}

function DataTable<Row>({ table }: { table: ChartTable<Row> }) {
  return (
    // 18rem at least; more when the row's other card makes this one taller. It scrolls inside either way.
    <div className="min-h-72 flex-1 basis-0 overflow-auto rounded-lg border" tabIndex={0}>
      <table className="w-full text-xs">
        <caption className="sr-only">{table.caption}</caption>
        <thead className="sticky top-0 bg-card">
          <tr className="border-b">
            {table.columns.map((column) => (
              <th
                key={column.key}
                scope="col"
                className={cn(
                  'px-3 py-2 font-medium whitespace-nowrap text-muted-foreground',
                  column.align === 'right' ? 'text-right' : 'text-left',
                )}
              >
                {column.label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {table.rows.map((row) => (
            <tr key={table.rowKey(row)} className="border-b last:border-0">
              {table.columns.map((column) => (
                <td
                  key={column.key}
                  className={cn(
                    'px-3 py-1.5 whitespace-nowrap tabular-nums',
                    column.align === 'right' ? 'text-right' : 'text-left',
                  )}
                >
                  {column.render(row)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

/** A legend entry: the mark's shape in the series colour, the name in text ink. */
export function LegendKey({
  color,
  shape = 'line',
  children,
}: {
  color: string
  shape?: 'line' | 'box'
  children: React.ReactNode
}) {
  return (
    <span className="inline-flex items-center gap-1.5 text-muted-foreground">
      <span
        aria-hidden="true"
        className={shape === 'line' ? 'h-0.5 w-3 rounded-full' : 'size-2 rounded-[2px]'}
        style={{ backgroundColor: color }}
      />
      {children}
    </span>
  )
}
