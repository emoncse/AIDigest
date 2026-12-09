import { Link } from 'react-router'

import { KindMark } from '@/components/provider-kind'
import { errorKindLabel, httpLabel, HttpStatus, httpTone, toneText } from '@/components/status'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useNow } from '@/hooks/use-now'
import { formatCount, formatDateTime, formatDuration, formatTimestamp } from '@/lib/format'
import type { LogSummary } from '@/lib/types'
import { cn } from '@/lib/utils'

import { ROUTING_MODES } from '../channels/draft'
import { OPENED_FROM_LIST } from './filters'

function Header() {
  return (
    <TableHeader>
      <TableRow className="hover:bg-transparent">
        <TableHead className="pl-4">Time</TableHead>
        <TableHead>Status</TableHead>
        <TableHead>Channel</TableHead>
        <TableHead>Served by</TableHead>
        <TableHead>Last message and answer</TableHead>
        <TableHead className="text-right">Latency</TableHead>
        <TableHead className="pr-4 text-right">Tokens</TableHead>
      </TableRow>
    </TableHeader>
  )
}

/** What happened, in a word or two, under the status code. Nothing for a plain success. */
function outcomeNote(row: LogSummary): { text: string; className: string } | null {
  if (row.status_code >= 400) {
    return { text: errorKindLabel(row.error_kind) ?? httpLabel(row.status_code), className: 'text-muted-foreground' }
  }
  if (row.attempt_count > 1) return { text: 'Failed over', className: 'text-serious-ink' }
  return null
}

function Row({
  row,
  selected,
  today,
  search,
  onOpen,
}: {
  row: LogSummary
  selected: boolean
  today: Date
  search: string
  onOpen: (id: string) => void
}) {
  const failed = row.status_code >= 400
  const note = outcomeNote(row)
  const model = row.model_used ?? row.model_requested
  const second = failed ? row.error_message : row.response_preview

  return (
    <TableRow
      data-state={selected ? 'selected' : undefined}
      className="cursor-pointer"
      // The whole row opens the request for a mouse. The link in the first
      // cell is the same action for the keyboard and for assistive technology.
      onClick={(event) => {
        if ((event.target as Element).closest('a, button')) return
        if (window.getSelection()?.toString()) return
        onOpen(row.id)
      }}
    >
      <TableCell className="py-2.5 pl-4 align-top">
        <Link
          to={{ search }}
          state={OPENED_FROM_LIST}
          className="rounded-sm font-mono text-xs tabular-nums outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
        >
          <time dateTime={row.created_at} title={formatDateTime(row.created_at)}>
            {formatTimestamp(row.created_at, today)}
          </time>
          <span className="sr-only">, open this request</span>
        </Link>
      </TableCell>

      <TableCell className="py-2.5 align-top">
        <HttpStatus status={row.status_code} compact />
        {note && <div className={cn('mt-1 max-w-36 truncate text-xs', note.className)}>{note.text}</div>}
      </TableCell>

      <TableCell className="py-2.5 align-top">
        <div className="max-w-40 truncate font-medium" title={row.channel_name}>
          {row.channel_name}
        </div>
        <div className="mt-0.5 text-xs text-muted-foreground">
          {ROUTING_MODES[row.routing_mode]?.label ?? row.routing_mode}
          {row.source === 'playground' && ' · playground'}
        </div>
      </TableCell>

      <TableCell className="py-2.5 align-top">
        <div className="flex items-start gap-2">
          {row.provider_kind && <KindMark kind={row.provider_kind} className="mt-0.5 size-5 text-[0.5rem]" />}
          <div className="min-w-0">
            <div className={cn('max-w-44 truncate', !row.provider_name && 'text-muted-foreground')}>
              {row.provider_name ?? 'No provider'}
            </div>
            <div className="mt-0.5 max-w-44 truncate font-mono text-xs text-muted-foreground" title={model || undefined}>
              {model || '—'}
              {row.attempt_count > 1 && <span className="font-sans"> · {row.attempt_count} attempts</span>}
            </div>
          </div>
        </div>
      </TableCell>

      {/* Zero maximum width with full width: the column takes what is left over and its text is cut to fit. */}
      <TableCell className="w-full max-w-0 min-w-64 py-2.5 align-top">
        <div className="truncate">
          {row.request_preview ?? <span className="text-muted-foreground">No message text</span>}
        </div>
        <div className={cn('mt-0.5 truncate text-xs', failed ? toneText(httpTone(row.status_code)) : 'text-muted-foreground')}>
          {second ?? (failed ? 'No error message' : row.status_code === 499 ? 'Client disconnected' : 'No text in the answer')}
        </div>
      </TableCell>

      <TableCell className="py-2.5 text-right align-top tabular-nums">
        <div>{formatDuration(row.latency_ms)}</div>
        <div className="mt-0.5 text-xs text-muted-foreground">
          {row.ttft_ms !== null ? `first token ${formatDuration(row.ttft_ms)}` : row.stream ? 'stream' : ''}
        </div>
      </TableCell>

      <TableCell className="py-2.5 pr-4 text-right align-top tabular-nums">
        <div>{row.total_tokens !== null ? formatCount(row.total_tokens) : '—'}</div>
        {row.prompt_tokens !== null && row.completion_tokens !== null && (
          <div className="mt-0.5 text-xs text-muted-foreground">
            {formatCount(row.prompt_tokens)} in · {formatCount(row.completion_tokens)} out
          </div>
        )}
      </TableCell>
    </TableRow>
  )
}

interface LogTableProps {
  rows: readonly LogSummary[]
  /** The request open in the inspector, if it is one of these. */
  selectedId: string | null
  /** The query string that opens a request in the inspector. */
  searchFor: (id: string) => string
  onOpen: (id: string) => void
  /** These rows are from the previous search while the next one loads. */
  stale: boolean
}

export function LogTable({ rows, selectedId, searchFor, onOpen, stale }: LogTableProps) {
  const today = new Date(useNow(60_000))
  return (
    <Table className={cn('transition-opacity duration-200', stale && 'opacity-60')} aria-busy={stale}>
      <Header />
      <TableBody>
        {rows.map((row) => (
          <Row
            key={row.id}
            row={row}
            selected={row.id === selectedId}
            today={today}
            search={searchFor(row.id)}
            onOpen={onOpen}
          />
        ))}
      </TableBody>
    </Table>
  )
}

const SKELETON_ROWS = 10

/** The table's shape while the first page loads. */
export function LogTableSkeleton() {
  return (
    <Table aria-hidden="true">
      <Header />
      <TableBody>
        {Array.from({ length: SKELETON_ROWS }, (_, index) => (
          <TableRow key={index} className="hover:bg-transparent">
            <TableCell className="py-2.5 pl-4 align-top">
              <Skeleton className="h-4 w-16" />
            </TableCell>
            <TableCell className="py-2.5 align-top">
              <Skeleton className="h-5 w-10" />
            </TableCell>
            <TableCell className="py-2.5 align-top">
              <Skeleton className="h-4 w-24" />
              <Skeleton className="mt-1.5 h-3 w-16" />
            </TableCell>
            <TableCell className="py-2.5 align-top">
              <Skeleton className="h-4 w-28" />
              <Skeleton className="mt-1.5 h-3 w-20" />
            </TableCell>
            <TableCell className="w-full py-2.5 align-top">
              <Skeleton className="h-4 w-4/5" />
              <Skeleton className="mt-1.5 h-3 w-3/5" />
            </TableCell>
            <TableCell className="py-2.5 align-top">
              <Skeleton className="ml-auto h-4 w-12" />
            </TableCell>
            <TableCell className="py-2.5 pr-4 align-top">
              <Skeleton className="ml-auto h-4 w-10" />
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}
