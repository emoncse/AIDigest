import { Sparkline } from '@/components/charts/sparkline'
import { StatTile } from '@/components/charts/stat-tile'
import type { Tone } from '@/components/status'
import { formatCount, formatDuration, formatInteger, formatPercent, formatRate, plural } from '@/lib/format'
import type { LiveStatus } from '@/lib/live'
import type { MetricsSnapshot } from '@/lib/types'

function errorStatus(rate: number, requests: number): { tone: Tone; label: string } | undefined {
  if (requests === 0 || rate < 0.01) return undefined
  return rate >= 0.05 ? { tone: 'critical', label: 'High' } : { tone: 'warning', label: 'Elevated' }
}

const FEED_NOTE: Record<LiveStatus, string> = {
  open: 'Updated every second',
  connecting: 'Connecting to the gateway…',
  reconnecting: 'Connection lost. Reconnecting…',
  idle: 'Paused while this tab was in the background',
}

/** What the gateway is doing right now: the last minute, refreshed every second over the live feed. */
export function LiveStrip({ metrics, status }: { metrics: MetricsSnapshot | null; status: LiveStatus }) {
  const blank = '—'
  const perSecond = metrics?.series.map((point) => point.requests) ?? []

  return (
    <section aria-label="Live metrics" className="flex flex-col gap-3">
      <div className="flex items-baseline justify-between gap-3">
        <h2 className="text-sm font-semibold tracking-tight">Right now</h2>
        <p className="text-xs text-muted-foreground" role="status">
          {FEED_NOTE[status]}
        </p>
      </div>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-3 2xl:grid-cols-6">
        <StatTile
          label="Requests per second"
          value={metrics ? formatRate(metrics.requests_per_second) : blank}
          detail={metrics ? `${plural(metrics.requests_1m, 'request')} in the last minute` : undefined}
          trend={
            perSecond.length > 1 ? (
              <Sparkline values={perSecond} label="Requests per second over the last minute" />
            ) : undefined
          }
        />
        <StatTile
          label="In flight"
          value={metrics ? formatInteger(metrics.in_flight) : blank}
          detail="Requests open at this moment"
        />
        <StatTile
          label="Error rate"
          value={metrics ? formatPercent(metrics.error_rate_1m) : blank}
          status={metrics ? errorStatus(metrics.error_rate_1m, metrics.requests_1m) : undefined}
          detail={
            metrics
              ? `${plural(metrics.errors_1m, 'error')} · ${plural(metrics.failovers_1m, 'failover')}, last minute`
              : undefined
          }
        />
        <StatTile
          label="Latency, p50"
          value={metrics ? formatDuration(metrics.p50_latency_ms) : blank}
          detail={metrics ? `p95 ${formatDuration(metrics.p95_latency_ms)}` : undefined}
        />
        <StatTile
          label="First token, p50"
          value={metrics ? formatDuration(metrics.p50_ttft_ms) : blank}
          detail={metrics ? `p95 ${formatDuration(metrics.p95_ttft_ms)}` : undefined}
        />
        <StatTile
          label="Tokens per minute"
          value={metrics ? formatCount(metrics.tokens_1m) : blank}
          detail="Prompt and completion together"
        />
      </div>
    </section>
  )
}
