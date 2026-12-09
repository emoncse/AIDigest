import { useEffect, useSyncExternalStore } from 'react'

import { liveFeed, type LiveState } from '@/lib/live'
import type { RequestEvent } from '@/lib/types'

/** The live feed's current state; re-renders about once a second while it is open. */
export function useLive(): LiveState {
  return useSyncExternalStore(liveFeed.subscribe, liveFeed.getState)
}

/** Runs `handler` for every request the gateway finishes while the component is mounted. */
export function useRequestEvents(handler: (event: RequestEvent) => void): void {
  useEffect(() => liveFeed.onRequest(handler), [handler])
}
