// The live feed: one streaming connection to `/api/admin/events`, shared by
// every component that shows live numbers.
//
// It reconnects by itself with a growing pause, drops the connection after the
// tab has been hidden for a while (nobody is looking, and the gateway should
// not hold a stream open for a background tab all night), and reports a lost
// session instead of retrying it forever.

import { ADMIN_BASE, notifyUnauthorized } from './api'
import { readSse } from './sse'
import type { MetricsSnapshot, RequestEvent } from './types'

export type LiveStatus = 'idle' | 'connecting' | 'open' | 'reconnecting'

export interface LiveState {
  status: LiveStatus
  metrics: MetricsSnapshot | null
  /** The most recent finished requests, newest first. */
  recent: RequestEvent[]
}

const RECENT_LIMIT = 50
const RETRY_DELAYS_MS = [1000, 2000, 5000, 10_000, 15_000]
const HIDDEN_GRACE_MS = 30_000

type Listener = () => void
type RequestListener = (event: RequestEvent) => void

class LiveFeed {
  private state: LiveState = { status: 'idle', metrics: null, recent: [] }
  private readonly listeners = new Set<Listener>()
  private readonly requestListeners = new Set<RequestListener>()
  private controller: AbortController | null = null
  private retryTimer: ReturnType<typeof setTimeout> | null = null
  private hiddenTimer: ReturnType<typeof setTimeout> | null = null
  private attempt = 0
  private wanted = false

  constructor() {
    document.addEventListener('visibilitychange', () => this.onVisibility())
  }

  getState = (): LiveState => this.state

  subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener)
    return () => this.listeners.delete(listener)
  }

  /** Called for every finished request as it is announced. */
  onRequest(listener: RequestListener): () => void {
    this.requestListeners.add(listener)
    return () => this.requestListeners.delete(listener)
  }

  start(): void {
    this.wanted = true
    if (!document.hidden) this.connect()
  }

  stop(): void {
    this.wanted = false
    this.disconnect()
    this.update({ status: 'idle', metrics: null, recent: [] })
  }

  private update(patch: Partial<LiveState>): void {
    this.state = { ...this.state, ...patch }
    for (const listener of this.listeners) listener()
  }

  private onVisibility(): void {
    if (!this.wanted) return
    if (document.hidden) {
      this.hiddenTimer ??= setTimeout(() => {
        this.hiddenTimer = null
        this.disconnect()
        this.update({ status: 'idle' })
      }, HIDDEN_GRACE_MS)
    } else {
      if (this.hiddenTimer) clearTimeout(this.hiddenTimer)
      this.hiddenTimer = null
      if (!this.controller) {
        this.attempt = 0
        this.connect()
      }
    }
  }

  private disconnect(): void {
    if (this.retryTimer) clearTimeout(this.retryTimer)
    this.retryTimer = null
    this.controller?.abort()
    this.controller = null
  }

  private connect(): void {
    if (this.controller) return
    if (this.retryTimer) clearTimeout(this.retryTimer)
    this.retryTimer = null

    const controller = new AbortController()
    this.controller = controller
    this.update({ status: this.attempt === 0 ? 'connecting' : 'reconnecting' })
    void this.run(controller)
  }

  private async run(controller: AbortController): Promise<void> {
    let lostSession = false
    try {
      const response = await fetch(`${ADMIN_BASE}/events`, {
        headers: { Accept: 'text/event-stream' },
        signal: controller.signal,
        cache: 'no-store',
      })
      if (response.status === 401) {
        lostSession = true
      } else if (response.ok && response.body) {
        this.attempt = 0
        this.update({ status: 'open' })
        for await (const event of readSse(response.body)) this.handle(event.event, event.data)
      }
    } catch {
      // Aborted by us, or the connection dropped: both end up below.
    }

    if (this.controller !== controller) return // superseded or stopped
    this.controller = null

    if (lostSession) {
      this.wanted = false
      this.update({ status: 'idle' })
      notifyUnauthorized()
      return
    }
    if (!this.wanted || document.hidden) {
      this.update({ status: 'idle' })
      return
    }
    const delay = RETRY_DELAYS_MS[Math.min(this.attempt, RETRY_DELAYS_MS.length - 1)] ?? 15_000
    this.attempt++
    this.update({ status: 'reconnecting' })
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null
      this.connect()
    }, delay)
  }

  private handle(event: string, data: string): void {
    let payload: unknown
    try {
      payload = JSON.parse(data)
    } catch {
      return
    }
    if (event === 'metrics') {
      this.update({ metrics: payload as MetricsSnapshot })
    } else if (event === 'request') {
      const request = payload as RequestEvent
      this.update({ recent: [request, ...this.state.recent].slice(0, RECENT_LIMIT) })
      for (const listener of this.requestListeners) listener(request)
    }
  }
}

export const liveFeed = new LiveFeed()
