// One chat completion through the gateway, as the playground sends it.
//
// The request goes either to the admin playground endpoint (channel chosen by
// id, authorised by the session) or to the public `/v1` endpoint with a
// channel key, exactly as an application would call it. Both answer in the
// OpenAI format, streamed or not, and both stamp the response with the id of
// the audit record that describes how it was served.

import { ADMIN_BASE, notifyUnauthorized } from '@/lib/api'
import { contentText } from '@/lib/chat-body'
import { readSse } from '@/lib/sse'

export type Target = { kind: 'channel'; channelId: string } | { kind: 'key'; apiKey: string }

export interface WireMessage {
  role: 'system' | 'user' | 'assistant'
  content: string
}

export interface ChatBody {
  model?: string
  messages: WireMessage[]
  stream: boolean
  stream_options?: { include_usage: boolean }
  temperature?: number
  max_tokens?: number
}

export interface Usage {
  prompt: number
  completion: number
  total: number
}

export type ExchangeState = 'running' | 'done' | 'failed' | 'stopped'

/** Everything the browser itself saw of one request. The audit record fills in the rest. */
export interface Exchange {
  /** Local id, unique within the page. */
  key: string
  startedAt: number
  /** The gateway's `x-request-id`, which is also the audit record's id. */
  requestId: string | null
  state: ExchangeState
  /** HTTP status; null when no response arrived at all. */
  status: number | null
  error: string | null
  errorCode: string | null
  streamed: boolean
  text: string
  reasoning: string
  finishReason: string | null
  /** From the `x-aidigest-*` headers, when the gateway is configured to send them. */
  provider: string | null
  model: string | null
  attempts: number | null
  usage: Usage | null
  /** Milliseconds to the first piece of the answer, as measured here. */
  ttftMs: number | null
  latencyMs: number | null
}

/**
 * Whether the gateway wrote an audit record for this request. It writes none
 * for a request it refused with 401: a missing or unknown key belongs to no
 * channel, so there is nothing to file a record under (the overview counts
 * these as rejected keys). And without a response there is no id to look up.
 */
export function isRecorded(exchange: Pick<Exchange, 'requestId' | 'status'>): boolean {
  return exchange.requestId !== null && exchange.status !== 401
}

let sequence = 0

export function newExchange(streamed: boolean): Exchange {
  sequence += 1
  return {
    key: `x${sequence}`,
    startedAt: Date.now(),
    requestId: null,
    state: 'running',
    status: null,
    error: null,
    errorCode: null,
    streamed,
    text: '',
    reasoning: '',
    finishReason: null,
    provider: null,
    model: null,
    attempts: null,
    usage: null,
    ttftMs: null,
    latencyMs: null,
  }
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : null
}

function readUsage(value: unknown): Usage | null {
  const usage = record(value)
  if (!usage) return null
  const number = (field: unknown) => (typeof field === 'number' && Number.isFinite(field) ? field : 0)
  const prompt = number(usage.prompt_tokens)
  const completion = number(usage.completion_tokens)
  return { prompt, completion, total: number(usage.total_tokens) || prompt + completion }
}

/** The message and code of a gateway (or relayed provider) error body, if `value` is one. */
export function readError(value: unknown): { message: string; code: string | null } | null {
  const error = record(record(value)?.error)
  if (!error) return null
  return {
    message: typeof error.message === 'string' && error.message ? error.message : 'The gateway reported an error.',
    code: typeof error.code === 'string' ? error.code : null,
  }
}

/**
 * Folds one decoded stream frame into `exchange` and reports what it was.
 * `output` means the frame carried part of the answer (the first one stamps
 * the time to first token).
 */
export function applyFrame(exchange: Exchange, frame: unknown): 'output' | 'error' | 'other' {
  const failure = readError(frame)
  if (failure) {
    exchange.error = failure.message
    exchange.errorCode = failure.code
    return 'error'
  }
  const chunk = record(frame)
  if (!chunk) return 'other'

  const usage = readUsage(chunk.usage)
  if (usage) exchange.usage = usage
  if (!exchange.model && typeof chunk.model === 'string' && chunk.model) exchange.model = chunk.model

  const choices = Array.isArray(chunk.choices) ? chunk.choices : []
  let output = false
  for (const entry of choices) {
    const choice = record(entry)
    // The playground asks for one answer; further choices are ignored.
    if (!choice || (typeof choice.index === 'number' && choice.index !== 0)) continue
    const delta = record(choice.delta)
    if (delta) {
      const text = contentText(delta.content)
      const reasoning =
        typeof delta.reasoning_content === 'string'
          ? delta.reasoning_content
          : typeof delta.reasoning === 'string'
            ? delta.reasoning
            : ''
      if (text) exchange.text += text
      if (reasoning) exchange.reasoning += reasoning
      if (text || reasoning || Array.isArray(delta.tool_calls)) output = true
    }
    if (typeof choice.finish_reason === 'string') exchange.finishReason = choice.finish_reason
  }
  return output ? 'output' : 'other'
}

/** Fills `exchange` from a complete (non-streamed) completion body. */
export function applyCompletion(exchange: Exchange, body: unknown): void {
  const completion = record(body)
  if (!completion) return
  exchange.usage = readUsage(completion.usage)
  if (!exchange.model && typeof completion.model === 'string' && completion.model) exchange.model = completion.model
  const first = record(Array.isArray(completion.choices) ? completion.choices[0] : null)
  const message = record(first?.message)
  if (message) {
    exchange.text = contentText(message.content)
    const reasoning = message.reasoning_content ?? message.reasoning
    if (typeof reasoning === 'string') exchange.reasoning = reasoning
  }
  if (typeof first?.finish_reason === 'string') exchange.finishReason = first.finish_reason
}

interface RunOptions {
  target: Target
  body: ChatBody
  signal: AbortSignal
  /** Called with the same (mutated) exchange whenever there is something new to show. */
  onProgress?: (exchange: Exchange) => void
}

/**
 * Sends one request and resolves when it is over, however it ended: the
 * returned exchange says whether it completed, failed or was stopped. It never
 * rejects.
 */
export async function runChat({ target, body, signal, onProgress }: RunOptions): Promise<Exchange> {
  const exchange = newExchange(body.stream)
  const started = performance.now()
  const elapsed = () => Math.round(performance.now() - started)
  const finish = (state: ExchangeState) => {
    exchange.state = state
    exchange.latencyMs = elapsed()
    onProgress?.(exchange)
    return exchange
  }
  onProgress?.(exchange)

  const url =
    target.kind === 'channel'
      ? `${ADMIN_BASE}/playground/${encodeURIComponent(target.channelId)}/chat/completions`
      : '/v1/chat/completions'
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    Accept: body.stream ? 'text/event-stream' : 'application/json',
  }
  if (target.kind === 'key') headers['x-api-key'] = target.apiKey

  try {
    const response = await fetch(url, { method: 'POST', headers, body: JSON.stringify(body), signal })
    exchange.status = response.status
    exchange.requestId = response.headers.get('x-request-id')
    exchange.provider = response.headers.get('x-aidigest-provider')
    exchange.model = response.headers.get('x-aidigest-model')
    const attempts = Number.parseInt(response.headers.get('x-aidigest-attempts') ?? '', 10)
    exchange.attempts = Number.isFinite(attempts) ? attempts : null

    if (!response.ok) {
      let failure: ReturnType<typeof readError> = null
      try {
        failure = readError(await response.json())
      } catch {
        // Not JSON: a proxy's error page, most likely.
      }
      exchange.error = failure?.message ?? `The gateway answered ${response.status}.`
      exchange.errorCode = failure?.code ?? null
      // On the admin endpoint a 401 means the session is gone; with a key it means the key is wrong.
      if (response.status === 401 && target.kind === 'channel') notifyUnauthorized()
      return finish('failed')
    }

    const streamed = (response.headers.get('content-type') ?? '').includes('text/event-stream')
    if (!streamed || !response.body) {
      applyCompletion(exchange, await response.json())
      exchange.ttftMs = elapsed()
      return finish('done')
    }

    let complete = false
    for await (const event of readSse(response.body)) {
      if (event.data === '[DONE]') {
        complete = true
        break
      }
      let frame: unknown
      try {
        frame = JSON.parse(event.data)
      } catch {
        continue
      }
      const kind = applyFrame(exchange, frame)
      if (kind === 'error') return finish('failed')
      if (kind === 'output' && exchange.ttftMs === null) exchange.ttftMs = elapsed()
      onProgress?.(exchange)
    }
    if (!complete) {
      // The gateway ends a broken stream without `[DONE]` so that nobody mistakes a partial answer for a whole one.
      exchange.error = 'The stream ended before the answer was complete.'
      return finish('failed')
    }
    return finish('done')
  } catch (error) {
    if (signal.aborted) return finish('stopped')
    exchange.error =
      error instanceof TypeError
        ? 'Could not reach the gateway. Check that it is running and try again.'
        : error instanceof Error
          ? error.message
          : 'The request failed.'
    return finish('failed')
  }
}
