import { describe, expect, it } from 'vitest'

import { errorDetail, errorKindLabel } from './status'

describe('errorKindLabel', () => {
  it('names the kinds the gateway mints', () => {
    expect(errorKindLabel('invalid_api_key')).toBe('Unknown API key')
    expect(errorKindLabel('channel_disabled')).toBe('Channel disabled')
  })

  it('makes a readable label of a kind it has never seen', () => {
    expect(errorKindLabel('quota_exhausted')).toBe('Quota exhausted')
    expect(errorKindLabel(null)).toBeNull()
    expect(errorKindLabel('')).toBeNull()
  })
})

describe('errorDetail', () => {
  it('drops a message that only repeats its label', () => {
    expect(errorDetail('Unknown API key', 'Unknown API key.')).toBeNull()
    expect(errorDetail('Unknown API key', '  unknown api key ')).toBeNull()
  })

  it('keeps a message that says more', () => {
    expect(errorDetail('Channel disabled', 'This channel is disabled.')).toBe('This channel is disabled.')
    expect(errorDetail('Rejected by provider', 'max_tokens is too large')).toBe('max_tokens is too large')
  })

  it('has nothing to add when there is no message', () => {
    expect(errorDetail('Request failed', null)).toBeNull()
    expect(errorDetail('Request failed', '')).toBeNull()
  })
})
