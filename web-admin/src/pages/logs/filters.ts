// The audit log's filters live in the URL, so a filtered view can be linked,
// bookmarked and reloaded, and so "requests for this channel" elsewhere in the
// dashboard is just a link.

import { formatInteger } from '@/lib/format'
import { isUuid } from '@/lib/ids'
import type { LogOutcome, LogQuery, LogSource } from '@/lib/types'

export const PAGE_SIZE = 50

export const RANGES = {
  '15m': { label: 'Last 15 minutes', ms: 15 * 60_000 },
  '1h': { label: 'Last hour', ms: 3_600_000 },
  '24h': { label: 'Last 24 hours', ms: 86_400_000 },
  '7d': { label: 'Last 7 days', ms: 7 * 86_400_000 },
  all: { label: 'All time', ms: null },
} as const

export type RangeKey = keyof typeof RANGES

export const OUTCOMES: Record<LogOutcome, string> = {
  ok: 'Succeeded',
  error: 'Failed',
  failover: 'Failed over',
  cancelled: 'Client disconnected',
}

export const SOURCES: Record<LogSource, string> = {
  api: 'API clients',
  playground: 'Playground',
}

export interface Filters {
  q: string
  channelId: string
  providerId: string
  source: LogSource | ''
  outcome: LogOutcome | ''
  range: RangeKey
  /** 1-based. */
  page: number
}

export const NO_FILTERS: Filters = {
  q: '',
  channelId: '',
  providerId: '',
  source: '',
  outcome: '',
  range: 'all',
  page: 1,
}

function oneOf<Value extends string>(value: string | null, allowed: Record<Value, unknown>): Value | '' {
  // Own keys only: `in` would also accept `toString` and the rest of the prototype.
  return value !== null && Object.hasOwn(allowed, value) ? (value as Value) : ''
}

/** Reads filters from the query string, quietly dropping anything it does not recognise. */
export function readFilters(params: URLSearchParams): Filters {
  const page = Number.parseInt(params.get('page') ?? '', 10)
  const id = (name: string) => {
    const value = params.get(name) ?? ''
    return isUuid(value) ? value : ''
  }
  return {
    q: (params.get('q') ?? '').slice(0, 200),
    channelId: id('channel_id'),
    providerId: id('provider_id'),
    source: oneOf(params.get('source'), SOURCES),
    outcome: oneOf(params.get('outcome'), OUTCOMES),
    range: oneOf(params.get('range'), RANGES) || 'all',
    page: Number.isFinite(page) && page > 1 ? page : 1,
  }
}

/** Writes filters into a copy of `params`, leaving defaults out and other parameters alone. */
export function writeFilters(params: URLSearchParams, filters: Filters): URLSearchParams {
  const next = new URLSearchParams(params)
  const set = (name: string, value: string) => {
    if (value) next.set(name, value)
    else next.delete(name)
  }
  set('q', filters.q.trim())
  set('channel_id', filters.channelId)
  set('provider_id', filters.providerId)
  set('source', filters.source)
  set('outcome', filters.outcome)
  set('range', filters.range === 'all' ? '' : filters.range)
  set('page', filters.page > 1 ? String(filters.page) : '')
  return next
}

/** Whether anything narrows the list (the page number does not). */
export function isFiltered(filters: Filters): boolean {
  return (
    filters.q.trim() !== '' ||
    filters.channelId !== '' ||
    filters.providerId !== '' ||
    filters.source !== '' ||
    filters.outcome !== '' ||
    filters.range !== 'all'
  )
}

/**
 * The search request for `filters`. A relative range is measured back from
 * `anchor`, the moment the list was last asked to refresh, so that paging
 * through results does not slide the window along underneath the reader.
 */
export function toQuery(filters: Filters, anchor: number): LogQuery {
  const range = RANGES[filters.range].ms
  const query: LogQuery = { limit: PAGE_SIZE, offset: (filters.page - 1) * PAGE_SIZE }
  if (filters.q.trim()) query.q = filters.q.trim()
  if (filters.channelId) query.channel_id = filters.channelId
  if (filters.providerId) query.provider_id = filters.providerId
  if (filters.source) query.source = filters.source
  if (filters.outcome) query.outcome = filters.outcome
  if (range !== null) query.from = new Date(anchor - range).toISOString()
  return query
}

/**
 * Which rows are on screen, in words. A range only when there is more than
 * what is shown: "1–1 of 1 request" says the same thing three times.
 */
export function pageSummary(offset: number, shown: number, total: number, capped: boolean): string {
  if (offset === 0 && shown >= total && !capped) {
    return total === 1 ? '1 request' : `${formatInteger(total)} requests, newest first`
  }
  const range = `${formatInteger(offset + 1)}–${formatInteger(offset + shown)}`
  return `${range} of ${formatInteger(total)}${capped ? '+' : ''} requests, newest first`
}

// --- the inspector ----------------------------------------------------------
//
// Which request is open in the inspector is in the address too (`log=<id>`),
// which is what lets the overview, the playground and a colleague link
// straight to one request.

/** The query string of `params` with the inspector on `id`, or closed for `null`. */
export function withLog(params: URLSearchParams, id: string | null): string {
  const next = new URLSearchParams(params)
  if (id) next.set('log', id)
  else next.delete('log')
  const text = next.toString()
  return text ? `?${text}` : ''
}

/**
 * Router state for an inspector that was opened from the list. Opening adds a
 * history entry, so Back closes the inspector; closing it any other way has to
 * remove that same entry, and this is how the page knows there is one.
 */
export const OPENED_FROM_LIST = { inspector: 'list' } as const

export function openedFromList(state: unknown): boolean {
  return (
    state !== null &&
    typeof state === 'object' &&
    (state as { inspector?: unknown }).inspector === OPENED_FROM_LIST.inspector
  )
}
