import { describe, expect, it } from 'vitest'

import { readSse, SseParser } from './sse'

describe('SseParser', () => {
  it('parses events split at arbitrary chunk boundaries', () => {
    const wire = 'event: metrics\ndata: {"a":1}\n\ndata: one\ndata: two\n\n'
    for (let size = 1; size <= wire.length; size++) {
      const parser = new SseParser()
      const events = []
      for (let at = 0; at < wire.length; at += size) events.push(...parser.feed(wire.slice(at, at + size)))
      expect(events, `chunk size ${size}`).toEqual([
        { event: 'metrics', data: '{"a":1}' },
        { event: 'message', data: 'one\ntwo' },
      ])
    }
  })

  it('ignores keep-alive comments and events without data', () => {
    const parser = new SseParser()
    expect(parser.feed(': keep-alive\n\nevent: ping\n\ndata: [DONE]\n\n')).toEqual([{ event: 'message', data: '[DONE]' }])
  })

  it('accepts CRLF and lone CR line endings, even when a CRLF is split', () => {
    const parser = new SseParser()
    expect(parser.feed('data: a\r')).toEqual([])
    expect(parser.feed('\n\r\ndata: b\r\rdata:c\n\n')).toEqual([
      { event: 'message', data: 'a' },
      { event: 'message', data: 'b' },
      { event: 'message', data: 'c' },
    ])
  })

  it('keeps the value verbatim apart from one leading space', () => {
    const parser = new SseParser()
    expect(parser.feed('data:  two spaces\ndata:{"k":"v: w"}\n\n')).toEqual([
      { event: 'message', data: ' two spaces\n{"k":"v: w"}' },
    ])
  })
})

describe('readSse', () => {
  it('decodes multi-byte characters split across chunks and drops an unterminated tail', async () => {
    const bytes = new TextEncoder().encode('data: héllo → wörld\n\ndata: unfinished')
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        for (let at = 0; at < bytes.length; at += 3) controller.enqueue(bytes.slice(at, at + 3))
        controller.close()
      },
    })
    const events = []
    for await (const event of readSse(body)) events.push(event)
    expect(events).toEqual([{ event: 'message', data: 'héllo → wörld' }])
  })
})
