import { afterEach, describe, expect, it, vi } from 'vitest'

import { applyCompletion, applyFrame, isRecorded, newExchange, readError, runChat } from './client'

function sse(frames: string[]): Response {
  const encoder = new TextEncoder()
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const frame of frames) controller.enqueue(encoder.encode(frame))
      controller.close()
    },
  })
  return new Response(body, {
    status: 200,
    headers: {
      'content-type': 'text/event-stream',
      'x-request-id': '0198c2f0-0000-7000-8000-000000000001',
      'x-aidigest-provider': 'OpenRouter',
      'x-aidigest-model': 'vendor/model-x',
      'x-aidigest-attempts': '2',
    },
  })
}

const chunk = (delta: object, extra: object = {}) =>
  `data: ${JSON.stringify({ id: 'c1', model: 'model-x', choices: [{ index: 0, delta, finish_reason: null }], ...extra })}\n\n`

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('applyFrame', () => {
  it('accumulates text and reasoning and remembers how the answer ended', () => {
    const exchange = newExchange(true)
    expect(applyFrame(exchange, { choices: [{ index: 0, delta: { role: 'assistant' } }] })).toBe('other')
    expect(applyFrame(exchange, { choices: [{ index: 0, delta: { reasoning_content: 'hm. ' } }] })).toBe('output')
    expect(applyFrame(exchange, { choices: [{ index: 0, delta: { content: 'Hel' } }] })).toBe('output')
    expect(applyFrame(exchange, { choices: [{ index: 0, delta: { content: 'lo' }, finish_reason: 'stop' }] })).toBe('output')
    expect(exchange).toMatchObject({ text: 'Hello', reasoning: 'hm. ', finishReason: 'stop' })
  })

  it('takes usage from the trailing chunk, which has no choices', () => {
    const exchange = newExchange(true)
    expect(applyFrame(exchange, { choices: [], usage: { prompt_tokens: 7, completion_tokens: 5, total_tokens: 12 } })).toBe(
      'other',
    )
    expect(exchange.usage).toEqual({ prompt: 7, completion: 5, total: 12 })
  })

  it('recognises an in-band error', () => {
    const exchange = newExchange(true)
    const frame = { error: { message: 'the provider closed the stream', type: 'upstream_error', code: 'stream_truncated' } }
    expect(applyFrame(exchange, frame)).toBe('error')
    expect(exchange).toMatchObject({ error: 'the provider closed the stream', errorCode: 'stream_truncated' })
  })

  it('ignores other choices and malformed frames', () => {
    const exchange = newExchange(true)
    expect(applyFrame(exchange, { choices: [{ index: 1, delta: { content: 'second' } }] })).toBe('other')
    expect(applyFrame(exchange, 'nonsense')).toBe('other')
    expect(applyFrame(exchange, { choices: 'nope' })).toBe('other')
    expect(exchange.text).toBe('')
  })
})

describe('applyCompletion and helpers', () => {
  it('reads a complete answer', () => {
    const exchange = newExchange(false)
    applyCompletion(exchange, {
      model: 'm',
      choices: [{ index: 0, message: { role: 'assistant', content: 'Hi there' }, finish_reason: 'length' }],
      usage: { prompt_tokens: 3, completion_tokens: 2 },
    })
    expect(exchange).toMatchObject({ text: 'Hi there', finishReason: 'length', model: 'm' })
    expect(exchange.usage).toEqual({ prompt: 3, completion: 2, total: 5 })
  })

  it('reads the gateway’s error envelope', () => {
    expect(readError({ error: { message: 'Unknown API key.', code: 'invalid_api_key' } })).toEqual({
      message: 'Unknown API key.',
      code: 'invalid_api_key',
    })
    expect(readError({ choices: [] })).toBeNull()
  })
})

describe('runChat', () => {
  it('streams an answer through the admin endpoint and reads the routing headers', async () => {
    const fetchMock = vi.fn(async (_url: string, _init: RequestInit) =>
      sse([
        chunk({ role: 'assistant' }),
        chunk({ content: 'Hel' }),
        ': keep-alive\n\n',
        chunk({ content: 'lo' }),
        `data: ${JSON.stringify({ choices: [], usage: { prompt_tokens: 4, completion_tokens: 2, total_tokens: 6 } })}\n\n`,
        'data: [DONE]\n\n',
      ]),
    )
    vi.stubGlobal('fetch', fetchMock)

    const seen: string[] = []
    const exchange = await runChat({
      target: { kind: 'channel', channelId: 'abc' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: new AbortController().signal,
      onProgress: (current) => seen.push(current.text),
    })

    expect(fetchMock).toHaveBeenCalledOnce()
    const [url, init] = fetchMock.mock.calls[0] ?? []
    expect(url).toBe('/api/admin/playground/abc/chat/completions')
    expect(((init?.headers ?? {}) as Record<string, string>)['x-api-key']).toBeUndefined()

    expect(exchange).toMatchObject({
      state: 'done',
      status: 200,
      text: 'Hello',
      requestId: '0198c2f0-0000-7000-8000-000000000001',
      provider: 'OpenRouter',
      model: 'vendor/model-x',
      attempts: 2,
      usage: { prompt: 4, completion: 2, total: 6 },
    })
    expect(exchange.ttftMs).not.toBeNull()
    expect(seen).toContain('Hel')
  })

  it('sends a channel key to the public endpoint', async () => {
    const fetchMock = vi.fn(async (_url: string, _init: RequestInit) =>
      Response.json({ choices: [{ index: 0, message: { role: 'assistant', content: 'ok' }, finish_reason: 'stop' }] }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const exchange = await runChat({
      target: { kind: 'key', apiKey: 'aid_secret' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: false },
      signal: new AbortController().signal,
    })
    const [url, init] = fetchMock.mock.calls[0] ?? []
    expect(url).toBe('/v1/chat/completions')
    expect(((init?.headers ?? {}) as Record<string, string>)['x-api-key']).toBe('aid_secret')
    expect(exchange).toMatchObject({ state: 'done', text: 'ok', streamed: false })
  })

  it('reports a refusal with the gateway’s own words', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        Response.json({ error: { message: 'This channel is disabled.', code: 'channel_disabled' } }, { status: 403 }),
      ),
    )
    const exchange = await runChat({
      target: { kind: 'key', apiKey: 'aid_secret' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: new AbortController().signal,
    })
    expect(exchange).toMatchObject({
      state: 'failed',
      status: 403,
      error: 'This channel is disabled.',
      errorCode: 'channel_disabled',
    })
  })

  it('treats a stream that ends without [DONE] as a failure, keeping what arrived', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => sse([chunk({ content: 'Partial' })])))
    const exchange = await runChat({
      target: { kind: 'channel', channelId: 'abc' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: new AbortController().signal,
    })
    expect(exchange).toMatchObject({ state: 'failed', text: 'Partial' })
    expect(exchange.error).toMatch(/before the answer was complete/)
  })

  it('stops at an in-band error frame', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        sse([
          chunk({ content: 'Half' }),
          `data: ${JSON.stringify({ error: { message: 'the provider sent a malformed stream', code: 'upstream_stream_error' } })}\n\n`,
        ]),
      ),
    )
    const exchange = await runChat({
      target: { kind: 'channel', channelId: 'abc' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: new AbortController().signal,
    })
    expect(exchange).toMatchObject({ state: 'failed', text: 'Half', errorCode: 'upstream_stream_error' })
  })

  it('reports a stop as a stop and a network failure as a failure', async () => {
    const controller = new AbortController()
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        controller.abort()
        throw new DOMException('aborted', 'AbortError')
      }),
    )
    const stopped = await runChat({
      target: { kind: 'channel', channelId: 'abc' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: controller.signal,
    })
    expect(stopped.state).toBe('stopped')

    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        throw new TypeError('Failed to fetch')
      }),
    )
    const failed = await runChat({
      target: { kind: 'channel', channelId: 'abc' },
      body: { messages: [{ role: 'user', content: 'hi' }], stream: true },
      signal: new AbortController().signal,
    })
    expect(failed).toMatchObject({ state: 'failed', status: null })
    expect(failed.error).toMatch(/Could not reach the gateway/)
  })
})

describe('isRecorded', () => {
  const id = '0198c2f0-0000-7000-8000-000000000001'

  it('expects a record for whatever a channel answered, a refusal for being switched off included', () => {
    expect(isRecorded({ requestId: id, status: 200 })).toBe(true)
    expect(isRecorded({ requestId: id, status: 403 })).toBe(true)
    expect(isRecorded({ requestId: id, status: 504 })).toBe(true)
  })

  it('expects none for a key the gateway did not know, or when nothing came back', () => {
    expect(isRecorded({ requestId: id, status: 401 })).toBe(false)
    expect(isRecorded({ requestId: null, status: null })).toBe(false)
  })
})
