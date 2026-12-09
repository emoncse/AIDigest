import { describe, expect, it } from 'vitest'

import type { Channel, ChannelRoute } from '@/lib/types'

import { type Settings, settingsProblems } from './setup-panel'

const SETTINGS: Settings = {
  mode: 'channel',
  channelId: 'c',
  apiKey: '',
  model: '',
  stream: true,
  temperature: '',
  maxTokens: '',
  system: '',
}

function channel(...routes: Partial<ChannelRoute>[]): Channel {
  return { routes: routes.map((route) => ({ active: true, model: '', ...route })) } as unknown as Channel
}

describe('settingsProblems', () => {
  it('has nothing to say about empty optional settings', () => {
    expect(settingsProblems({ ...SETTINGS, model: 'gpt-4o-mini' }, null)).toEqual({})
    expect(settingsProblems(SETTINGS, null)).toEqual({})
  })

  it('asks for a model when no route that is on pins one', () => {
    expect(settingsProblems(SETTINGS, channel({}, {})).model).toMatch(/Name a model/)
    // A pinned route that is switched off does not help.
    expect(settingsProblems(SETTINGS, channel({}, { model: 'pinned', active: false })).model).toMatch(/Name a model/)
    expect(settingsProblems({ ...SETTINGS, model: '  ' }, channel({})).model).toMatch(/Name a model/)
  })

  it('does not ask when the request can be served without one', () => {
    // One pinned route is enough: the gateway passes over the others.
    expect(settingsProblems(SETTINGS, channel({}, { model: 'pinned' }))).toEqual({})
    expect(settingsProblems({ ...SETTINGS, model: 'gpt-4o-mini' }, channel({}, {}))).toEqual({})
    // No route is on: that is a different answer (503), and not this field's to give.
    expect(settingsProblems(SETTINGS, channel({ active: false }))).toEqual({})
  })

  it('checks the numbers', () => {
    expect(settingsProblems({ ...SETTINGS, temperature: '2.5' }, null).temperature).toBeDefined()
    expect(settingsProblems({ ...SETTINGS, temperature: '0.7' }, null).temperature).toBeUndefined()
    expect(settingsProblems({ ...SETTINGS, maxTokens: '0' }, null).maxTokens).toBeDefined()
    expect(settingsProblems({ ...SETTINGS, maxTokens: '512' }, null).maxTokens).toBeUndefined()
  })
})
