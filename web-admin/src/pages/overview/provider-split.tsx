import { useMemo, useState } from 'react'

import { ChartCard, type ChartTable } from '@/components/charts/chart-card'
import { SegmentedBar, type Segment } from '@/components/charts/segmented-bar'
import { useProviderColors } from '@/hooks/use-providers'
import { formatCount, formatDuration, formatInteger, formatPercent, ratio } from '@/lib/format'
import { OTHER_COLOR } from '@/lib/series'
import type { ProviderStat } from '@/lib/types'
import { cn } from '@/lib/utils'

interface Row extends ProviderStat {
  key: string
  label: string
  color: string
  share: number
}

const UNSERVED = 'unserved'

/**
 * How the window's requests split across providers: a thin bar for the
 * at-a-glance read, and beside it the list that names each part and gives its
 * figures, so nothing depends on telling two colours apart.
 */
export function ProviderSplit({ providers, stale }: { providers: readonly ProviderStat[]; stale: boolean }) {
  const { colorOf } = useProviderColors()
  const [active, setActive] = useState<string | null>(null)

  const rows = useMemo<Row[]>(() => {
    const total = providers.reduce((sum, provider) => sum + provider.requests, 0)
    return providers.map((provider) => ({
      ...provider,
      key: provider.provider_id ?? UNSERVED,
      label: provider.provider_name ?? 'Not served',
      color: provider.provider_id ? colorOf(provider.provider_id) : OTHER_COLOR,
      share: ratio(provider.requests, total),
    }))
  }, [providers, colorOf])

  const segments: Segment[] = rows.map((row) => ({ id: row.key, label: row.label, value: row.requests, color: row.color }))

  const table: ChartTable<Row> = {
    caption: 'Requests, errors, tokens and latency by provider',
    rows,
    rowKey: (row) => row.key,
    columns: [
      { key: 'provider', label: 'Provider', render: (row) => row.label },
      { key: 'requests', label: 'Requests', align: 'right', render: (row) => formatInteger(row.requests) },
      { key: 'share', label: 'Share', align: 'right', render: (row) => formatPercent(row.share) },
      { key: 'errors', label: 'Errors', align: 'right', render: (row) => formatInteger(row.errors) },
      { key: 'tokens', label: 'Tokens', align: 'right', render: (row) => formatInteger(row.tokens) },
      { key: 'avg', label: 'Avg latency', align: 'right', render: (row) => formatDuration(row.avg_latency_ms) },
      { key: 'p95', label: 'p95 latency', align: 'right', render: (row) => formatDuration(row.p95_latency_ms) },
    ],
  }

  return (
    <ChartCard
      title="Traffic by provider"
      description="Share of requests each provider served"
      table={rows.length > 0 ? table : undefined}
      stale={stale}
    >
      {rows.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted-foreground">No requests in this window.</p>
      ) : (
        <div className="flex flex-col gap-4">
          <SegmentedBar
            segments={segments}
            label="Traffic by provider"
            activeId={active}
            onActiveChange={setActive}
            formatShare={formatPercent}
          />
          <ul className="flex flex-col" onPointerLeave={() => setActive(null)}>
            {rows.map((row) => (
              <li
                key={row.key}
                onPointerEnter={() => setActive(row.key)}
                className={cn(
                  '-mx-2 grid grid-cols-[auto_1fr_auto] items-center gap-x-2.5 rounded-md px-2 py-1.5 transition-opacity duration-150',
                  active && active !== row.key && 'opacity-45',
                )}
              >
                <span aria-hidden="true" className="size-2 rounded-[2px]" style={{ backgroundColor: row.color }} />
                <span className="truncate text-sm font-medium">{row.label}</span>
                <span className="text-sm font-semibold tabular-nums">{formatPercent(row.share)}</span>
                <span />
                <span className="truncate text-xs text-muted-foreground">
                  {row.provider_id
                    ? `${formatCount(row.requests)} requests · avg ${formatDuration(row.avg_latency_ms)}`
                    : `${formatCount(row.requests)} requests refused or failed everywhere`}
                </span>
                <span className="text-right text-xs text-muted-foreground tabular-nums">
                  {row.errors > 0 ? `${formatPercent(ratio(row.errors, row.requests))} errors` : 'no errors'}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </ChartCard>
  )
}
