// The admin API client. One function per endpoint, all returning parsed JSON
// and all failing with `ApiError`, which carries what the gateway said.

import type {
  Channel,
  ChannelInput,
  ChannelWithKey,
  LogDetail,
  LogPage,
  LogQuery,
  Meta,
  Overview,
  Provider,
  ProviderInput,
  ProviderTestInput,
  ProviderTestResult,
  Readiness,
  Session,
  StatsWindow,
} from './types'

export const ADMIN_BASE = '/api/admin'

/** Field-level problems from a 409/422, keyed by the request's field name. */
export type FieldErrors = Record<string, string>

export class ApiError extends Error {
  readonly status: number
  /** The gateway's machine-readable code, e.g. `validation_failed`. */
  readonly code: string
  readonly fields: FieldErrors
  /** Seconds, from `Retry-After`, when the gateway asked us to back off. */
  readonly retryAfter: number | null

  constructor(status: number, code: string, message: string, fields: FieldErrors = {}, retryAfter: number | null = null) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.fields = fields
    this.retryAfter = retryAfter
  }

  /** The gateway could not be reached at all. */
  get isNetwork(): boolean {
    return this.status === 0
  }
}

/** A message fit for a toast or an inline alert, whatever was thrown. */
export function errorMessage(error: unknown): string {
  if (error instanceof ApiError) return error.message
  if (error instanceof Error && error.message) return error.message
  return 'Something went wrong.'
}

/**
 * The gateway words a field problem as a predicate ("is required", "must be at
 * most 100 characters"). This turns one into a sentence about `label`.
 */
export function fieldMessage(label: string, problem: string | undefined): string | undefined {
  return problem ? sentence(`${label} ${problem}`) : undefined
}

/** Capitalised and closed with a full stop, for messages the gateway sends as fragments. */
export function sentence(text: string | undefined): string | undefined {
  if (!text) return undefined
  const capitalised = text.charAt(0).toUpperCase() + text.slice(1)
  return /[.!?]$/.test(capitalised) ? capitalised : `${capitalised}.`
}

// The session ends in three ways the page cannot see coming: it expires, it is
// revoked, or the gateway restarts with another secret. Every one of them
// surfaces as a 401 on some unrelated request, so the client reports it here
// and the app shell swaps to the sign-in screen.
type Listener = () => void
const unauthorizedListeners = new Set<Listener>()

export function onUnauthorized(listener: Listener): () => void {
  unauthorizedListeners.add(listener)
  return () => unauthorizedListeners.delete(listener)
}

export function notifyUnauthorized(): void {
  for (const listener of unauthorizedListeners) listener()
}

interface ErrorEnvelope {
  error?: { message?: unknown; code?: unknown; fields?: unknown }
}

/** Turns a failed response into an `ApiError`, reading the gateway's error envelope when there is one. */
export async function toApiError(response: Response): Promise<ApiError> {
  let code = 'http_error'
  let message = `The gateway answered ${response.status}${response.statusText ? ` ${response.statusText}` : ''}.`
  let fields: FieldErrors = {}
  try {
    const envelope = (await response.json()) as ErrorEnvelope
    const error = envelope.error
    if (error && typeof error === 'object') {
      if (typeof error.message === 'string' && error.message) message = error.message
      if (typeof error.code === 'string' && error.code) code = error.code
      if (error.fields && typeof error.fields === 'object') {
        fields = Object.fromEntries(
          Object.entries(error.fields as Record<string, unknown>).filter(
            (entry): entry is [string, string] => typeof entry[1] === 'string',
          ),
        )
      }
    }
  } catch {
    // Not JSON (a proxy's error page, say): the status line is all we have.
  }
  const retryAfter = Number.parseInt(response.headers.get('retry-after') ?? '', 10)
  return new ApiError(response.status, code, message, fields, Number.isFinite(retryAfter) ? retryAfter : null)
}

type Query = Record<string, string | number | boolean | null | undefined>

function withQuery(path: string, query?: Query): string {
  if (!query) return path
  const params = new URLSearchParams()
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== null && value !== '') params.set(key, String(value))
  }
  const text = params.toString()
  return text ? `${path}?${text}` : path
}

interface RequestOptions {
  query?: Query
  body?: unknown
  signal?: AbortSignal
  /** Auth endpoints answer 401 as part of their contract; do not treat it as a lost session. */
  quiet401?: boolean
}

async function request<T>(method: string, path: string, options: RequestOptions = {}): Promise<T> {
  const init: RequestInit = { method, signal: options.signal, headers: { Accept: 'application/json' } }
  if (options.body !== undefined) {
    init.body = JSON.stringify(options.body)
    init.headers = { ...init.headers, 'Content-Type': 'application/json' }
  }

  let response: Response
  try {
    response = await fetch(withQuery(`${ADMIN_BASE}${path}`, options.query), init)
  } catch (error) {
    if (error instanceof DOMException && error.name === 'AbortError') throw error
    throw new ApiError(0, 'network_error', 'Could not reach the gateway. Check that it is running and try again.')
  }

  if (!response.ok) {
    const error = await toApiError(response)
    if (response.status === 401 && !options.quiet401) notifyUnauthorized()
    throw error
  }
  if (response.status === 204) return undefined as T
  return (await response.json()) as T
}

interface List<T> {
  data: T[]
}

export const api = {
  auth: {
    session: (signal?: AbortSignal) => request<Session>('GET', '/auth/session', { signal, quiet401: true }),
    login: (token: string) => request<Session>('POST', '/auth/login', { body: { token }, quiet401: true }),
    logout: () => request<void>('POST', '/auth/logout', { quiet401: true }),
  },

  meta: (signal?: AbortSignal) => request<Meta>('GET', '/meta', { signal }),

  providers: {
    list: async (signal?: AbortSignal) => (await request<List<Provider>>('GET', '/providers', { signal })).data,
    create: (input: ProviderInput) => request<Provider>('POST', '/providers', { body: input }),
    update: (id: string, input: ProviderInput) => request<Provider>('PUT', `/providers/${id}`, { body: input }),
    remove: (id: string) => request<void>('DELETE', `/providers/${id}`),
    /** Always resolves with a result; a provider that says no is `ok: false`, not an exception. */
    test: (input: ProviderTestInput) => request<ProviderTestResult>('POST', '/providers/test', { body: input }),
    models: async (id: string, signal?: AbortSignal) =>
      (await request<List<string>>('GET', `/providers/${id}/models`, { signal })).data,
  },

  channels: {
    list: async (signal?: AbortSignal) => (await request<List<Channel>>('GET', '/channels', { signal })).data,
    get: (id: string, signal?: AbortSignal) => request<Channel>('GET', `/channels/${id}`, { signal }),
    create: (input: ChannelInput) => request<ChannelWithKey>('POST', '/channels', { body: input }),
    update: (id: string, input: ChannelInput) => request<Channel>('PUT', `/channels/${id}`, { body: input }),
    remove: (id: string) => request<void>('DELETE', `/channels/${id}`),
    regenerateKey: (id: string) => request<ChannelWithKey>('POST', `/channels/${id}/regenerate-key`),
  },

  logs: {
    search: (query: LogQuery, signal?: AbortSignal) => request<LogPage>('GET', '/logs', { query: { ...query }, signal }),
    get: (id: string, signal?: AbortSignal) => request<LogDetail>('GET', `/logs/${id}`, { signal }),
  },

  overview: (window: StatsWindow, signal?: AbortSignal) =>
    request<Overview>('GET', '/stats/overview', { query: { window }, signal }),
}

/** The public readiness probe (not under the admin API, and needs no session). */
export async function readiness(signal?: AbortSignal): Promise<Readiness> {
  const response = await fetch('/readyz', { signal, headers: { Accept: 'application/json' } })
  // A degraded gateway answers 503 with the same body.
  return (await response.json()) as Readiness
}
