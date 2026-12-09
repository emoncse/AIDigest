import { useQuery } from '@tanstack/react-query'

import { api } from '@/lib/api'
import { keys } from '@/lib/query'

export function useChannels() {
  return useQuery({
    queryKey: keys.channels,
    queryFn: ({ signal }) => api.channels.list(signal),
  })
}
