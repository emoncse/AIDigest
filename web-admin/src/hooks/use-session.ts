import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'

import { api, onUnauthorized } from '@/lib/api'
import { liveFeed } from '@/lib/live'
import { keys } from '@/lib/query'
import type { Session } from '@/lib/types'

const SIGNED_OUT: Session = { authenticated: false }

/** Whether this browser holds a valid admin session, kept current as requests come back 401. */
export function useSession() {
  const client = useQueryClient()
  const query = useQuery({
    queryKey: keys.session,
    queryFn: ({ signal }) => api.auth.session(signal),
    staleTime: 60_000,
    retry: 1,
  })

  useEffect(
    () =>
      onUnauthorized(() => {
        client.setQueryData(keys.session, SIGNED_OUT)
      }),
    [client],
  )

  return query
}

export function useLogin() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (token: string) => api.auth.login(token),
    onSuccess: (session) => {
      client.setQueryData(keys.session, session)
    },
  })
}

export function useLogout() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: () => api.auth.logout(),
    onSettled: () => {
      // Signed out as far as this page is concerned even if the call failed:
      // drop everything that was fetched with the session.
      liveFeed.stop()
      client.clear()
      client.setQueryData(keys.session, SIGNED_OUT)
    },
  })
}
