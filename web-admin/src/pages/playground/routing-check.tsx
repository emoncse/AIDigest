import { useQueries } from '@tanstack/react-query'
import { Repeat2, Square } from 'lucide-react'
import { useMemo, useState } from 'react'

import { SegmentedBar } from '@/components/charts/segmented-bar'
import { HttpStatus, StatusPill } from '@/components/status'
import { Button } from '@/components/ui/button'
import { Spinner } from '@/components/ui/spinner'
import { useProviderColors } from '@/hooks/use-providers'
import { formatDuration, formatPercent, plural } from '@/lib/format'
import { logDetailQuery } from '@/lib/log-detail'
import { OTHER_COLOR } from '@/lib/series'
import type { Channel, Provider } from '@/lib/types'
import { cn } from '@/lib/utils'

import { ROUTING_MODES } from '../channels/draft'
import type { Exchange } from './client'
import { expectedShares } from './expected'

const REPEATS = [5, 10, 20] as const
const LISTED = 30

interface RoutingCheckProps {
  /** This session's requests to the current target, oldest first. */
  entries: readonly Exchange[]
  /** The channel being called, when it is known. */
  channel: Channel | null
  providers: readonly Provider[]
  selectedKey: string | null
  onSelect: (key: string) => void
  /** Progress of a repeat run in flight. */
  repeat: { done: number; total: number } | null
  canRepeat: boolean
  onRepeat: (times: number) => void
  onStop: () => void
}

interface Served {
  id: string
  providerId: string | null
  name: string
  count: number
  expected: number | null
}

/**
 * Who answered, counted: the observed split of this session's requests next
 * to the split the channel is configured for, so a weighted or round-robin
 * setup can be checked rather than trusted.
 */
export function RoutingCheck({
  entries,
  channel,
  providers,
  selectedKey,
  onSelect,
  repeat,
  canRepeat,
  onRepeat,
  onStop,
}: RoutingCheckProps) {
  const { colorOf } = useProviderColors()
  const [hovered, setHovered] = useState<string | null>(null)
  const traces = useQueries({
    queries: entries.map((entry) => logDetailQuery(entry.requestId, entry.state !== 'running')),
  })

  const { served, total, unserved, unresolved, resolved } = useMemo(() => {
    const byName = new Map(providers.map((provider) => [provider.name, provider]))
    const byId = new Map(providers.map((provider) => [provider.id, provider]))
    const buckets = new Map<string, Served>()
    const resolved: { providerName: string | null; model: string | null; status: number | null }[] = []
    let unserved = 0
    let unresolved = 0

    entries.forEach((entry, index) => {
      const detail = traces[index]?.data
      // The audit record is the authority; the response headers are the early word.
      const providerId = detail ? detail.provider_id : (byName.get(entry.provider ?? '')?.id ?? null)
      const providerName = detail ? detail.provider_name : entry.provider
      resolved.push({
        providerName,
        model: detail?.model_used ?? entry.model,
        status: detail?.status_code ?? entry.status,
      })
      if (entry.state === 'running') return
      if (providerId || providerName) {
        const id = providerId ?? `name:${providerName}`
        const bucket = buckets.get(id)
        if (bucket) bucket.count += 1
        else buckets.set(id, { id, providerId, name: providerName ?? 'Unknown provider', count: 1, expected: null })
      } else if (detail || entry.state !== 'done') {
        unserved += 1
      } else {
        // Answered, but the gateway hides routing headers and the record is not in yet.
        unresolved += 1
      }
    })

    if (channel) {
      for (const [providerId, share] of expectedShares(channel)) {
        const bucket = buckets.get(providerId)
        if (bucket) bucket.expected = share
        else {
          buckets.set(providerId, {
            id: providerId,
            providerId,
            name: byId.get(providerId)?.name ?? 'Unknown provider',
            count: 0,
            expected: share,
          })
        }
      }
    }

    const served = [...buckets.values()].sort(
      (left, right) => (right.expected ?? -1) - (left.expected ?? -1) || right.count - left.count,
    )
    return { served, total: served.reduce((sum, bucket) => sum + bucket.count, 0), unserved, unresolved, resolved }
  }, [entries, traces, providers, channel])

  const recent = entries.map((entry, index) => ({ entry, seen: resolved[index] })).slice(-LISTED).reverse()

  return (
    <div className="flex flex-col gap-5">
      <section className="flex flex-col gap-2.5">
        <div className="flex items-baseline justify-between gap-2">
          <h3 className="text-sm font-medium">Served by</h3>
          <span className="text-xs text-muted-foreground">
            {channel ? `${ROUTING_MODES[channel.routing_mode].label} routing` : 'This session'}
          </span>
        </div>

        {served.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            Nothing to count yet. Each request you send is added here by the provider that answered it.
          </p>
        ) : (
          <>
            <SegmentedBar
              label="Requests by provider"
              segments={served.map((bucket) => ({
                id: bucket.id,
                label: bucket.name,
                value: bucket.count,
                color: bucket.providerId ? colorOf(bucket.providerId) : OTHER_COLOR,
              }))}
              activeId={hovered}
              onActiveChange={setHovered}
            />
            <table className="w-full text-sm">
              <thead>
                <tr className="text-xs text-muted-foreground">
                  <th scope="col" className="pb-1 text-left font-normal">
                    Provider
                  </th>
                  <th scope="col" className="pb-1 text-right font-normal">
                    Requests
                  </th>
                  <th scope="col" className="w-16 pb-1 text-right font-normal">
                    Observed
                  </th>
                  {channel && (
                    <th
                      scope="col"
                      className="w-16 pb-1 text-right font-normal"
                      title="The share this channel is configured to send while every route is healthy"
                    >
                      Expected
                    </th>
                  )}
                </tr>
              </thead>
              <tbody>
                {served.map((bucket) => (
                  <tr
                    key={bucket.id}
                    onPointerEnter={() => setHovered(bucket.id)}
                    onPointerLeave={() => setHovered(null)}
                    className={cn('border-t transition-opacity', hovered && hovered !== bucket.id && 'opacity-50')}
                  >
                    <th scope="row" className="py-1.5 text-left font-normal">
                      <span className="flex min-w-0 items-center gap-2">
                        <span
                          aria-hidden="true"
                          className="size-2.5 shrink-0 rounded-[3px]"
                          style={{ backgroundColor: bucket.providerId ? colorOf(bucket.providerId) : OTHER_COLOR }}
                        />
                        <span className="truncate">{bucket.name}</span>
                      </span>
                    </th>
                    <td className="py-1.5 text-right tabular-nums">{bucket.count}</td>
                    <td className="py-1.5 text-right tabular-nums">
                      {total > 0 ? formatPercent(bucket.count / total) : '—'}
                    </td>
                    {channel && (
                      <td className="py-1.5 text-right text-muted-foreground tabular-nums">
                        {bucket.expected === null
                          ? '—'
                          : bucket.expected === 0
                            ? 'failover'
                            : formatPercent(bucket.expected)}
                      </td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </>
        )}
        {(unserved > 0 || unresolved > 0) && (
          <p className="text-xs text-muted-foreground">
            {unserved > 0 && `${plural(unserved, 'request')} got no answer from any provider. `}
            {unresolved > 0 && `${plural(unresolved, 'request')} still being looked up in the audit log.`}
          </p>
        )}
      </section>

      <section className="flex flex-col gap-2">
        <h3 className="text-sm font-medium">Send the last request again</h3>
        {repeat ? (
          <div className="flex items-center gap-3" role="status">
            <Spinner className="size-4" />
            <span className="text-sm tabular-nums">
              {repeat.done} of {repeat.total} sent
            </span>
            <Button type="button" variant="outline" size="sm" className="ml-auto" onClick={onStop}>
              <Square data-icon="inline-start" />
              Stop
            </Button>
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            {REPEATS.map((times) => (
              <Button
                key={times}
                type="button"
                variant="outline"
                size="sm"
                disabled={!canRepeat}
                onClick={() => onRepeat(times)}
              >
                <Repeat2 data-icon="inline-start" />
                {times} times
              </Button>
            ))}
          </div>
        )}
        <p className="text-xs text-muted-foreground">
          {canRepeat || repeat
            ? 'Enough requests make a split visible. Each one is a real call to a provider and is billed as one; they are sent one at a time, without streaming.'
            : 'Send a message first; it becomes the request that is repeated.'}
        </p>
      </section>

      {recent.length > 0 && (
        <section className="flex flex-col gap-2">
          <h3 className="text-sm font-medium">
            Requests this session
            <span className="ml-2 font-normal text-muted-foreground tabular-nums">{entries.length}</span>
          </h3>
          <ul className="flex flex-col">
            {recent.map(({ entry, seen }) => (
              <li key={entry.key} className="border-t first:border-t-0">
                <button
                  type="button"
                  onClick={() => onSelect(entry.key)}
                  aria-current={selectedKey === entry.key || undefined}
                  className="flex w-full items-center gap-2 rounded-md px-1.5 py-1.5 text-left text-sm outline-none hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring aria-[current]:bg-muted"
                >
                  {entry.state === 'running' ? (
                    <StatusPill tone="neutral" icon={false}>
                      <Spinner className="size-3" />
                    </StatusPill>
                  ) : entry.state === 'stopped' ? (
                    <StatusPill tone="neutral">Stopped</StatusPill>
                  ) : seen?.status ? (
                    <HttpStatus status={seen.status} compact />
                  ) : (
                    <StatusPill tone="critical">Failed</StatusPill>
                  )}
                  <span className="min-w-0 truncate">{seen?.providerName ?? '—'}</span>
                  {seen?.model && (
                    <span className="hidden min-w-0 truncate font-mono text-xs text-muted-foreground sm:inline">
                      {seen.model}
                    </span>
                  )}
                  <span className="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">
                    {entry.latencyMs !== null ? formatDuration(entry.latencyMs) : ''}
                  </span>
                </button>
              </li>
            ))}
          </ul>
          {entries.length > LISTED && (
            <p className="text-xs text-muted-foreground">Showing the latest {LISTED}. All of them are in the audit log.</p>
          )}
        </section>
      )}
    </div>
  )
}
