import { QueryClient } from '@tanstack/react-query'

import { ApiError } from './api'
import type { LogQuery, StatsWindow } from './types'

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 10_000,
      refetchOnWindowFocus: true,
      // A 4xx will not get better by asking again; a network blip or a 5xx might.
      retry: (failureCount, error) => {
        if (error instanceof ApiError && error.status >= 400 && error.status < 500) return false
        return failureCount < 2
      },
    },
    mutations: { retry: false },
  },
})

export const keys = {
  session: ['session'] as const,
  meta: ['meta'] as const,
  readiness: ['readiness'] as const,
  providers: ['providers'] as const,
  providerModels: (id: string) => ['providers', id, 'models'] as const,
  channels: ['channels'] as const,
  channel: (id: string) => ['channels', id] as const,
  overview: (window: StatsWindow) => ['overview', window] as const,
  overviewAll: ['overview'] as const,
  /** `asOf` separates one refresh of the same search from the next. */
  logs: (query: LogQuery, asOf = 0) => ['logs', 'search', query, asOf] as const,
  logsAll: ['logs'] as const,
  log: (id: string) => ['logs', 'detail', id] as const,
}
