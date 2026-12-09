import { useQuery } from '@tanstack/react-query'

import { api } from '@/lib/api'
import { keys } from '@/lib/query'

/** Static facts about this gateway build and its configuration. */
export function useMeta() {
  return useQuery({
    queryKey: keys.meta,
    queryFn: ({ signal }) => api.meta(signal),
    staleTime: 5 * 60_000,
  })
}
