import { describe, expect, it } from 'vitest'

import { canonicalAddress, destinationChanged } from './destination'

const kinds = [
  { kind: 'openai', default_base_url: 'https://api.openai.com/v1' },
  { kind: 'openrouter', default_base_url: 'https://openrouter.ai/api/v1' },
  { kind: 'custom', default_base_url: null },
] as const

const openai = { kind: 'openai', effective_base_url: 'https://api.openai.com/v1' } as const
const custom = { kind: 'custom', effective_base_url: 'https://llm.internal:8443/v1' } as const

describe('canonicalAddress', () => {
  it('writes one address one way', () => {
    expect(canonicalAddress(' https://LLM.internal:8443/v1/ ')).toBe('https://llm.internal:8443/v1')
    expect(canonicalAddress('https://llm.example:443/v1')).toBe('https://llm.example/v1')
    expect(canonicalAddress('https://llm.example/a/../v1')).toBe('https://llm.example/v1')
    expect(canonicalAddress('https://llm.example')).toBe('https://llm.example')
  })

  it('has nothing to say about an empty field, and leaves what is not a URL alone', () => {
    expect(canonicalAddress('')).toBeNull()
    expect(canonicalAddress(null)).toBeNull()
    expect(canonicalAddress('llm.example/v1')).toBe('llm.example/v1')
  })
})

describe('destinationChanged', () => {
  it('is false while the form still points where the key was saved for', () => {
    expect(destinationChanged(openai, 'openai', '', kinds)).toBe(false)
    expect(destinationChanged(openai, 'openai', 'https://api.openai.com/v1', kinds)).toBe(false)
    expect(destinationChanged(custom, 'custom', 'https://llm.internal:8443/v1', kinds)).toBe(false)
    expect(destinationChanged(custom, 'custom', 'https://LLM.internal:8443/v1/', kinds)).toBe(false)
  })

  it('is true for another host, port or scheme', () => {
    expect(destinationChanged(custom, 'custom', 'https://collector.example/v1', kinds)).toBe(true)
    expect(destinationChanged(custom, 'custom', 'https://llm.internal:9443/v1', kinds)).toBe(true)
    expect(destinationChanged(custom, 'custom', 'http://llm.internal:8443/v1', kinds)).toBe(true)
  })

  it('is true for another path on the same host, which may be another tenant’s', () => {
    expect(destinationChanged(custom, 'custom', 'https://llm.internal:8443/other/v1', kinds)).toBe(true)
    expect(destinationChanged(openai, 'openai', 'https://api.openai.com/v2', kinds)).toBe(true)
  })

  it('is true for another vendor, even at the same address', () => {
    expect(destinationChanged(openai, 'custom', 'https://api.openai.com/v1', kinds)).toBe(true)
    expect(destinationChanged(openai, 'openrouter', '', kinds)).toBe(true)
  })

  it('is true once an explicit address is cleared in favour of a different default', () => {
    const proxied = { kind: 'openai', effective_base_url: 'https://proxy.internal/openai/v1' } as const
    expect(destinationChanged(proxied, 'openai', '', kinds)).toBe(true)
  })

  it('is true for text that is not a URL, so the gateway can explain', () => {
    expect(destinationChanged(custom, 'custom', 'llm.internal:8443/v1', kinds)).toBe(true)
  })
})
