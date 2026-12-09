import { api, ApiError } from './api'
import { isUuid } from './ids'
import { keys } from './query'
import type { LogDetail } from './types'

/** How many times to look for an audit record that is not there yet, and how long to wait in between. */
const LOOKUPS = 9
const lookupDelay = (attempt: number) => Math.min(300 * 1.5 ** attempt, 1500)

/**
 * The query for one request's audit record. The gateway writes the record
 * after the response has gone out, in batches, so for the first half second or
 * so the answer is "not found yet": that is retried, anything else is not.
 */
export function logDetailQuery(requestId: string | null, enabled = true) {
  return {
    queryKey: keys.log(requestId ?? ''),
    queryFn: ({ signal }: { signal: AbortSignal }) => api.logs.get(requestId ?? '', signal),
    enabled: enabled && isUuid(requestId),
    // An audit record never changes once written.
    staleTime: Number.POSITIVE_INFINITY,
    retry: (failures: number, error: unknown) =>
      error instanceof ApiError && error.status === 404 && failures < LOOKUPS,
    retryDelay: lookupDelay,
  }
}

/**
 * Why a record carries no injected prompt. There are two reasons and they
 * read very differently: the channel had no prompt to inject, or the gateway
 * answered the request itself and never got as far as sending anything.
 */
export function noInjectionReason(detail: Pick<LogDetail, 'attempt_count'>): string {
  return detail.attempt_count > 0
    ? 'Nothing was injected: the channel had no system prompt, so the client’s messages went upstream as they were.'
    : 'Nothing was injected: the gateway answered this request itself, and nothing was sent to a provider.'
}
