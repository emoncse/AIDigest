import { Link } from 'react-router'

import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { formatCount, formatDuration, formatInteger, formatPercent, ratio } from '@/lib/format'
import type { ChannelStat } from '@/lib/types'
import { cn } from '@/lib/utils'

/** Per-channel totals for the window. Already a table: more classes than a chart could colour. */
export function ChannelsTable({ channels, stale }: { channels: readonly ChannelStat[]; stale: boolean }) {
  return (
    <section
      aria-labelledby="channel-activity-heading"
      className="flex min-w-0 flex-col rounded-xl bg-card ring-1 ring-foreground/10"
    >
      <header className="px-4 pt-4 pb-2">
        <h3 id="channel-activity-heading" className="text-sm font-medium">
          Channels
        </h3>
        <p className="mt-0.5 text-xs text-muted-foreground">Activity per channel, busiest first</p>
      </header>
      <div className={cn('transition-opacity duration-200', stale && 'opacity-60')}>
        {channels.length === 0 ? (
          <p className="px-4 py-10 text-center text-sm text-muted-foreground">No requests in this window.</p>
        ) : (
          <Table>
            <TableHeader>
              <TableRow className="hover:bg-transparent">
                <TableHead className="pl-4">Channel</TableHead>
                <TableHead className="text-right">Requests</TableHead>
                <TableHead className="text-right">Errors</TableHead>
                <TableHead className="text-right">Tokens</TableHead>
                <TableHead className="pr-4 text-right">Avg latency</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {channels.map((channel) => (
                <TableRow key={channel.channel_id}>
                  <TableCell className="max-w-56 truncate pl-4 font-medium">
                    <Link
                      to={`/logs?channel_id=${channel.channel_id}`}
                      className="rounded-sm outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                      title="Open this channel's requests in the audit log"
                    >
                      {channel.channel_name}
                    </Link>
                  </TableCell>
                  <TableCell className="text-right tabular-nums">{formatInteger(channel.requests)}</TableCell>
                  <TableCell className="text-right tabular-nums">
                    {formatInteger(channel.errors)}
                    <span className="ml-1.5 text-muted-foreground">
                      {formatPercent(ratio(channel.errors, channel.requests))}
                    </span>
                  </TableCell>
                  <TableCell className="text-right tabular-nums">{formatCount(channel.tokens)}</TableCell>
                  <TableCell className="pr-4 text-right tabular-nums">{formatDuration(channel.avg_latency_ms)}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      </div>
    </section>
  )
}
