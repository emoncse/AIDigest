import { describe, expect, it } from 'vitest'

import { orderKeys, prettyJson, readStoredBody } from './json'

describe('orderKeys', () => {
  it('puts a chat request back in reading order', () => {
    // The order PostgreSQL returns: shortest keys first.
    const stored = {
      model: 'gpt-x',
      stream: true,
      messages: [{ content: 'hi', role: 'user' }],
      temperature: 0.2,
    }
    expect(Object.keys(orderKeys(stored) as object)).toEqual(['model', 'messages', 'stream', 'temperature'])
    expect(prettyJson(stored)).toContain('"role": "user",\n      "content": "hi"')
  })

  it('orders a completion the way the API documents it', () => {
    const stored = {
      id: 'c1',
      model: 'm',
      usage: { total_tokens: 3, prompt_tokens: 1, completion_tokens: 2 },
      object: 'chat.completion',
      choices: [{ index: 0, message: { role: 'assistant', content: 'yo' }, finish_reason: 'stop' }],
      created: 1,
    }
    const ordered = orderKeys(stored) as Record<string, unknown>
    expect(Object.keys(ordered)).toEqual(['id', 'object', 'created', 'model', 'choices', 'usage'])
    expect(Object.keys(ordered.usage as object)).toEqual(['prompt_tokens', 'completion_tokens', 'total_tokens'])
  })

  it('keeps unknown keys, alphabetically, after the known ones', () => {
    expect(Object.keys(orderKeys({ zeta: 1, seed: 2, model: 'm', alpha: 3 }) as object)).toEqual([
      'model',
      'alpha',
      'seed',
      'zeta',
    ])
  })

  it('leaves values and array order alone', () => {
    const value = { messages: [{ role: 'user', content: [3, 1, 2] }], n: null, ok: false }
    expect(orderKeys(value)).toEqual(value)
    expect(orderKeys('text')).toBe('text')
    expect(orderKeys(null)).toBeNull()
  })
})

describe('readStoredBody', () => {
  it('recognises the envelopes the logger writes', () => {
    expect(readStoredBody(null)).toEqual({ kind: 'absent' })
    expect(readStoredBody({ _truncated: true, _bytes: 9000, _preview: '{"model"' })).toEqual({
      kind: 'truncated',
      bytes: 9000,
      preview: '{"model"',
    })
    expect(readStoredBody({ _invalid_json: true, _raw: 'not json' })).toEqual({ kind: 'invalid', raw: 'not json' })
  })

  it('passes ordinary bodies through, including ones that only look like envelopes', () => {
    expect(readStoredBody({ model: 'm' })).toEqual({ kind: 'stored', value: { model: 'm' } })
    expect(readStoredBody({ _truncated: 'yes' })).toEqual({ kind: 'stored', value: { _truncated: 'yes' } })
    expect(readStoredBody([1, 2])).toEqual({ kind: 'stored', value: [1, 2] })
  })
})
