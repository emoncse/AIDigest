import { useQuery } from '@tanstack/react-query'
import { useMemo } from 'react'

import { api } from '@/lib/api'
import { keys } from '@/lib/query'
import { providerSlots, slotColor } from '@/lib/series'

export function useProviders() {
  return useQuery({
    queryKey: keys.providers,
    queryFn: ({ signal }) => api.providers.list(signal),
  })
}

/**
 * The colour each provider wears wherever it is drawn. It depends on the
 * provider, not on the data being shown, so a provider is the same colour in
 * every chart and in every time window; unknown (deleted) providers are neutral.
 */
export function useProviderColors(): { slotOf: (id: string | null | undefined) => number | null; colorOf: (id: string | null | undefined) => string } {
  const { data } = useProviders()
  return useMemo(() => {
    const slots = providerSlots(data ?? [])
    const slotOf = (id: string | null | undefined) => (id ? (slots.get(id) ?? null) : null)
    return { slotOf, colorOf: (id) => slotColor(slotOf(id)) }
  }, [data])
}
