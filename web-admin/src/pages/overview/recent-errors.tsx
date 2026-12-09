import { ArrowRight, CircleCheck } from 'lucide-react'
import { Link } from 'react-router'

import { RelativeTime } from '@/components/relative-time'
import { errorKindLabel, HttpStatus } from '@/components/status'
import type { ErrorAlert } from '@/lib/types'
import { cn } from '@/lib/utils'

const SHOWN = 6

function headline(alert: ErrorAlert): string {
  if (alert.status_code < 400) return alert.attempt_count > 1 ? 'Served after failover' : 'Served'
  return errorKindLabel(alert.error_kind) ?? 'Request failed'
}

/** The latest requests that failed, or only succeeded on a fallback provider. Each opens in the audit log. */
export function RecentErrors({ alerts, stale }: { alerts: readonly ErrorAlert[]; stale: boolean }) {
  return (
    <section
      aria-labelledby="recent-errors-heading"
      className="flex min-w-0 flex-col rounded-xl bg-card ring-1 ring-foreground/10"
    >
      <header className="px-4 pt-4">
        <h3 id="recent-errors-heading" className="text-sm font-medium">
          Recent errors
        </h3>
        <p className="mt-0.5 text-xs text-muted-foreground">Failed requests and failovers, newest first</p>
      </header>

      <div className={cn('flex-1 px-2 pt-2 transition-opacity duration-200', stale && 'opacity-60')}>
        {alerts.length === 0 ? (
          <div className="flex flex-col items-center gap-2 px-4 py-10 text-center">
            <CircleCheck aria-hidden="true" className="size-5 text-good-ink" />
            <p className="text-sm text-muted-foreground">Nothing failed in this window.</p>
          </div>
        ) : (
          <ul className="flex flex-col">
            {alerts.slice(0, SHOWN).map((alert) => (
              <li key={alert.id}>
                <Link
                  to={`/logs?log=${alert.id}`}
                  title={alert.error_message ?? undefined}
                  className="grid grid-cols-[auto_1fr_auto] items-center gap-x-2.5 rounded-md px-2 py-1.5 outline-none hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <HttpStatus status={alert.status_code} compact />
                  <span className="truncate text-sm font-medium">{headline(alert)}</span>
                  <RelativeTime iso={alert.created_at} className="text-xs text-muted-foreground tabular-nums" />
                  <span />
                  <span className="col-span-2 truncate text-xs text-muted-foreground">
                    {alert.channel_name}
                    {alert.provider_name ? ` → ${alert.provider_name}` : ''}
                    {alert.attempt_count > 1 ? ` · ${alert.attempt_count} attempts` : ''}
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        )}
      </div>

      <footer className="border-t px-4 py-2.5">
        <Link
          to="/logs?outcome=error"
          className="inline-flex items-center gap-1 rounded-sm text-xs font-medium text-brand outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
        >
          All errors in the audit log
          <ArrowRight aria-hidden="true" className="size-3" />
        </Link>
      </footer>
    </section>
  )
}
