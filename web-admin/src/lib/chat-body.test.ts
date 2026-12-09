import { describe, expect, it } from 'vitest'

import { contentText, upstreamSystem } from './chat-body'

describe('upstreamSystem', () => {
  it('reads system messages from an OpenAI-style request', () => {
    expect(
      upstreamSystem({
        model: 'gpt-x',
        messages: [
          { role: 'system', content: 'Channel prompt.\n\nClient prompt.' },
          { role: 'user', content: 'hi' },
        ],
      }),
    ).toBe('Channel prompt.\n\nClient prompt.')
    expect(upstreamSystem({ messages: [{ role: 'developer', content: [{ type: 'text', text: 'Be terse.' }] }] })).toBe(
      'Be terse.',
    )
    expect(upstreamSystem({ messages: [{ role: 'user', content: 'hi' }] })).toBeNull()
  })

  it('reads Anthropic’s top-level system, as text or as blocks', () => {
    expect(upstreamSystem({ system: 'Be kind.', messages: [{ role: 'user', content: 'hi' }] })).toBe('Be kind.')
    expect(
      upstreamSystem({
        system: [
          { type: 'text', text: 'One. ' },
          { type: 'text', text: 'Two.' },
        ],
        messages: [],
      }),
    ).toBe('One. Two.')
  })

  it('reads Gemini’s system instruction', () => {
    expect(
      upstreamSystem({ systemInstruction: { parts: [{ text: 'Answer in French.' }] }, contents: [] }),
    ).toBe('Answer in French.')
  })

  it('gives up on bodies that were not stored whole', () => {
    expect(upstreamSystem(null)).toBeNull()
    expect(upstreamSystem({ _truncated: true, _bytes: 1, _preview: '{"system":"x"' })).toBeNull()
    expect(upstreamSystem({ _invalid_json: true, _raw: 'x' })).toBeNull()
    expect(upstreamSystem([1, 2, 3])).toBeNull()
  })
})

describe('contentText', () => {
  it('flattens content given as parts', () => {
    expect(contentText('plain')).toBe('plain')
    expect(contentText([{ type: 'text', text: 'a' }, { type: 'image_url' }, { type: 'text', text: 'b' }])).toBe('ab')
    expect(contentText(null)).toBe('')
  })
})
