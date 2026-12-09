import { useQuery } from '@tanstack/react-query'

import { Meter } from '@/components/charts/meter'
import { ToneIcon, toneText, type Tone } from '@/components/status'
import { useMeta } from '@/hooks/use-meta'
import { useNow } from '@/hooks/use-now'
import { readiness } from '@/lib/api'
import { formatBytes, formatInteger, formatInterval, formatUptime } from '@/lib/format'
import { keys } from '@/lib/query'
import type { MetricsSnapshot } from '@/lib/types'
import { cn } from '@/lib/utils'

function Fact({ label, children, tone }: { label: string; children: React.ReactNode; tone?: Tone }) {
  return (
    <div className="flex items-baseline justify-between gap-4 py-1.5">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className={cn('flex items-center gap-1.5 text-right text-sm tabular-nums', tone && toneText(tone))}>
        {tone && <ToneIcon tone={tone} className="size-3 self-center" />}
        {children}
      </dd>
    </div>
  )
}

/** The gateway's own vital signs: is the audit log keeping up, is the database there, what is it configured to do. */
export function GatewayCard({ metrics }: { metrics: MetricsSnapshot | null }) {
  const meta = useMeta()
  const now = useNow(30_000)
  const ready = useQuery({
    queryKey: keys.readiness,
    queryFn: ({ signal }) => readiness(signal),
    refetchInterval: 15_000,
    retry: false,
  })

  const database: { tone: Tone; label: string } = ready.isError
    ? { tone: 'critical', label: 'Unreachable' }
    : ready.data
      ? ready.data.database
        ? { tone: 'good', label: 'Connected' }
        : { tone: 'critical', label: 'Not responding' }
      : { tone: 'neutral', label: 'Checking…' }

  const lost = metrics ? metrics.logs_dropped + metrics.logs_failed : 0

  return (
    <section
      aria-labelledby="gateway-heading"
      className="flex min-w-0 flex-col rounded-xl bg-card px-4 pt-4 pb-3 ring-1 ring-foreground/10"
    >
      <h3 id="gateway-heading" className="text-sm font-medium">
        Gateway
      </h3>
      <p className="mt-0.5 text-xs text-muted-foreground">Audit pipeline, storage and configuration</p>

      <div className="mt-4 flex flex-col gap-1.5">
        <div className="flex items-baseline justify-between text-xs">
          <span className="text-muted-foreground">Audit log queue</span>
          <span className="tabular-nums">
            {metrics ? `${formatInteger(metrics.log_queue_depth)} / ${formatInteger(metrics.log_queue_capacity)}` : '—'}
          </span>
        </div>
        <Meter
          value={metrics?.log_queue_depth ?? 0}
          max={metrics?.log_queue_capacity ?? 1}
          label="Audit log queue fill"
        />
      </div>

      <dl className="mt-3 divide-y">
        <Fact label="Database" tone={database.tone}>
          {database.label}
        </Fact>
        <Fact label="Log records written">{metrics ? formatInteger(metrics.logs_written) : '—'}</Fact>
        <Fact label="Log records lost" tone={lost > 0 ? 'critical' : undefined}>
          {metrics ? (lost > 0 ? `${formatInteger(lost)} (queue full or write failed)` : '0') : '—'}
        </Fact>
        <Fact label="Rejected API keys">{metrics ? formatInteger(metrics.auth_failures) : '—'}</Fact>
        <Fact label="Configuration version">{metrics ? formatInteger(metrics.config_generation) : '—'}</Fact>
        {meta.data && (
          <>
            <Fact label="Circuit breaker">
              {meta.data.breaker.failure_threshold > 0
                ? `${meta.data.breaker.failure_threshold} failures, ${formatInterval(meta.data.breaker.cooldown_ms)} cool-down`
                : 'Off'}
            </Fact>
            <Fact label="Log retention">
              {meta.data.log_retention_days ? `${meta.data.log_retention_days} days` : 'Forever'}
            </Fact>
            <Fact label="Captured payload limit">{formatBytes(meta.data.log_max_body_bytes)}</Fact>
            <Fact label="Uptime">{formatUptime(meta.data.started_at, now)}</Fact>
            <Fact label="Version">{meta.data.version}</Fact>
          </>
        )}
      </dl>
    </section>
  )
}
