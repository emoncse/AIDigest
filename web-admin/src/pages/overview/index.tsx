import { keepPreviousData, useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback, useEffect, useRef } from 'react'
import { useSearchParams } from 'react-router'

import { ChartCard, LegendKey, type ChartTable } from '@/components/charts/chart-card'
import { LatencyChart, P50_COLOR, P95_COLOR } from '@/components/charts/latency-chart'
import { StatTile } from '@/components/charts/stat-tile'
import { bucketRange } from '@/components/charts/time-axis'
import { TrafficChart } from '@/components/charts/traffic-chart'
import { PageBody, PageHeader } from '@/components/page'
import { ErrorState, LoadingState } from '@/components/query-state'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { useLive, useRequestEvents } from '@/hooks/use-live'
import { api } from '@/lib/api'
import {
  formatCount,
  formatDateTime,
  formatDuration,
  formatInteger,
  formatMicros,
  formatPercent,
  formatShare,
  plural,
  ratio,
} from '@/lib/format'
import { keys } from '@/lib/query'
import type { Bucket, Overview, StatsWindow } from '@/lib/types'

import { ChannelsTable } from './channels-table'
import { GatewayCard } from './gateway-card'
import { LiveStrip } from './live-strip'
import { ProviderSplit } from './provider-split'
import { RecentErrors } from './recent-errors'

const WINDOWS: { value: StatsWindow; label: string; long: string; refreshMs: number }[] = [
  { value: '1h', label: '1h', long: 'Last hour', refreshMs: 15_000 },
  { value: '6h', label: '6h', long: 'Last 6 hours', refreshMs: 30_000 },
  { value: '24h', label: '24h', long: 'Last 24 hours', refreshMs: 60_000 },
  { value: '7d', label: '7d', long: 'Last 7 days', refreshMs: 120_000 },
]
const DEFAULT_WINDOW: StatsWindow = '24h'

/** Finished requests arrive continuously; refresh the history at most this often because of them. */
const EVENT_REFRESH_MS = 5000

function bucketLabel(seconds: number): string {
  if (seconds < 3600) return `${seconds / 60}-minute`
  return `${seconds / 3600}-hour`
}

export default function OverviewPage() {
  const [params, setParams] = useSearchParams()
  const requested = params.get('window')
  const selected = WINDOWS.find((option) => option.value === requested) ?? WINDOWS.find((option) => option.value === DEFAULT_WINDOW)!
  const live = useLive()
  const client = useQueryClient()

  const overview = useQuery({
    queryKey: keys.overview(selected.value),
    queryFn: ({ signal }) => api.overview(selected.value, signal),
    placeholderData: keepPreviousData,
    refetchInterval: selected.refreshMs,
  })

  // New traffic should show up without waiting for the next poll, but a busy
  // gateway must not turn that into a query per request.
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const refreshSoon = useCallback(() => {
    timer.current ??= setTimeout(() => {
      timer.current = null
      void client.invalidateQueries({ queryKey: keys.overviewAll })
    }, EVENT_REFRESH_MS)
  }, [client])
  useRequestEvents(refreshSoon)
  useEffect(() => () => void (timer.current && clearTimeout(timer.current)), [])

  const data = overview.data
  const metrics = live.metrics ?? data?.live ?? null
  const stale = overview.isPlaceholderData

  const windowPicker = (
    <ToggleGroup
      type="single"
      variant="outline"
      size="sm"
      spacing={0}
      value={selected.value}
      onValueChange={(value) => {
        if (!value) return
        setParams(value === DEFAULT_WINDOW ? {} : { window: value }, { replace: true })
      }}
      aria-label="Time range"
    >
      {WINDOWS.map((option) => (
        <ToggleGroupItem key={option.value} value={option.value} aria-label={option.long} className="px-2.5 tabular-nums">
          {option.label}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  )

  return (
    <>
      <PageHeader title="Overview" description="Live traffic, routing and health across every channel" />
      <PageBody className="gap-7">
        <LiveStrip metrics={metrics} status={live.status} />

        <section aria-label="History" className="flex flex-col gap-3">
          <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-2">
            <div className="min-w-0">
              <h2 className="text-sm font-semibold tracking-tight">{selected.long}</h2>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {data
                  ? `${formatDateTime(data.since)} to ${formatDateTime(data.until)}, in ${bucketLabel(data.bucket_seconds)} steps`
                  : 'Everything below covers this range'}
              </p>
            </div>
            {windowPicker}
          </div>

          {overview.isPending ? (
            <LoadingState label="Loading statistics…" className="min-h-64" />
          ) : overview.isError && !data ? (
            <ErrorState error={overview.error} onRetry={() => void overview.refetch()} title="Could not load statistics" />
          ) : data ? (
            <History data={data} stale={stale} />
          ) : null}
        </section>

        <div className="grid gap-3 xl:grid-cols-3">
          {/* min-w-0: a grid item is otherwise as wide as the table's widest row, and on a phone that widens the whole page. */}
          <div className="min-w-0 xl:col-span-2">
            {data ? <ChannelsTable channels={data.channels} stale={stale} /> : null}
          </div>
          <GatewayCard metrics={metrics} />
        </div>
      </PageBody>
    </>
  )
}

function History({ data, stale }: { data: Overview; stale: boolean }) {
  const { totals, series, bucket_seconds: bucketSeconds } = data
  const tokens = totals.prompt_tokens + totals.completion_tokens

  const trafficTable: ChartTable<Bucket> = {
    caption: 'Requests, errors and tokens per time step',
    rows: series,
    rowKey: (bucket) => bucket.bucket,
    columns: [
      { key: 'time', label: 'Time', render: (bucket) => bucketRange(bucket.bucket, bucketSeconds) },
      { key: 'requests', label: 'Requests', align: 'right', render: (bucket) => formatInteger(bucket.requests) },
      { key: 'errors', label: 'Errors', align: 'right', render: (bucket) => formatInteger(bucket.errors) },
      {
        key: 'rate',
        label: 'Error rate',
        align: 'right',
        render: (bucket) => formatShare(bucket.errors, bucket.requests),
      },
      { key: 'tokens', label: 'Tokens', align: 'right', render: (bucket) => formatInteger(bucket.tokens) },
    ],
  }
  const latencyTable: ChartTable<Bucket> = {
    caption: 'Latency percentiles per time step',
    rows: series,
    rowKey: (bucket) => bucket.bucket,
    columns: [
      { key: 'time', label: 'Time', render: (bucket) => bucketRange(bucket.bucket, bucketSeconds) },
      { key: 'p50', label: 'p50', align: 'right', render: (bucket) => formatDuration(bucket.p50_latency_ms) },
      { key: 'p95', label: 'p95', align: 'right', render: (bucket) => formatDuration(bucket.p95_latency_ms) },
      { key: 'ttft', label: 'First token, p50', align: 'right', render: (bucket) => formatDuration(bucket.p50_ttft_ms) },
      { key: 'requests', label: 'Requests', align: 'right', render: (bucket) => formatInteger(bucket.requests) },
    ],
  }

  return (
    <>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-3 2xl:grid-cols-6">
        <StatTile
          size="sm"
          label="Requests"
          value={formatCount(totals.requests)}
          detail={`${formatPercent(ratio(totals.streams, totals.requests))} streamed`}
        />
        <StatTile
          size="sm"
          label="Errors"
          value={formatCount(totals.errors)}
          detail={`${formatPercent(ratio(totals.errors, totals.requests))} of requests · ${plural(totals.cancelled, 'cancelled', 'cancelled')}`}
        />
        <StatTile
          size="sm"
          label="Failovers"
          value={formatCount(totals.failovers)}
          detail={`${formatPercent(ratio(totals.failovers, totals.requests))} needed a fallback`}
        />
        <StatTile
          size="sm"
          label="Tokens"
          value={formatCount(tokens)}
          detail={`${formatCount(totals.prompt_tokens)} in · ${formatCount(totals.completion_tokens)} out`}
        />
        <StatTile
          size="sm"
          label="Latency, p50"
          value={formatDuration(totals.p50_latency_ms)}
          detail={`p95 ${formatDuration(totals.p95_latency_ms)} · first token ${formatDuration(totals.p50_ttft_ms)}`}
        />
        <StatTile
          size="sm"
          label="Gateway overhead"
          value={formatMicros(totals.avg_overhead_us)}
          detail="Average added before the provider call"
        />
      </div>

      <div className="grid gap-3 xl:grid-cols-3">
        <ChartCard
          className="xl:col-span-2"
          title="Traffic"
          description="Requests received and how many of them failed"
          table={trafficTable}
          stale={stale}
        >
          <TrafficChart series={series} bucketSeconds={bucketSeconds} />
        </ChartCard>
        <ProviderSplit providers={data.providers} stale={stale} />
      </div>

      <div className="grid gap-3 xl:grid-cols-3">
        <ChartCard
          className="xl:col-span-2"
          title="Latency"
          description="Time to the complete response, median and 95th percentile"
          legend={
            <>
              <LegendKey color={P50_COLOR}>
                p50 <span className="font-medium text-foreground tabular-nums">{formatDuration(totals.p50_latency_ms)}</span>
              </LegendKey>
              <LegendKey color={P95_COLOR}>
                p95 <span className="font-medium text-foreground tabular-nums">{formatDuration(totals.p95_latency_ms)}</span>
              </LegendKey>
            </>
          }
          table={latencyTable}
          stale={stale}
        >
          <LatencyChart series={series} bucketSeconds={bucketSeconds} />
        </ChartCard>
        <RecentErrors alerts={data.alerts} stale={stale} />
      </div>
    </>
  )
}
