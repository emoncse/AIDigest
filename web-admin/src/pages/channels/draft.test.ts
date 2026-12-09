import { describe, expect, it } from 'vitest'

import type { Channel, ChannelRoute } from '@/lib/types'

import {
  channelToInput,
  draftFromChannel,
  draftToInput,
  fingerprint,
  hasProblems,
  moveRoute,
  newDraft,
  newRoute,
  seedWeights,
  validateDraft,
  withProvider,
} from './draft'

const LIMITS = { timeoutMinMs: 1_000, timeoutMaxMs: 900_000 }
const slots: Record<string, number> = { alpha: 0, beta: 1, gamma: 2 }
const slotOf = (id: string) => slots[id] ?? null

function route(provider: string, model: string, priority: number, weight = 0, enabled = true): ChannelRoute {
  return {
    id: `${provider}-${model}`,
    provider_id: provider,
    provider_name: provider,
    provider_kind: 'openai',
    provider_enabled: true,
    model,
    priority,
    weight,
    enabled,
    active: enabled,
    health: null,
  }
}

function channel(routes: ChannelRoute[], overrides: Partial<Channel> = {}): Channel {
  return {
    id: 'c1',
    name: 'support',
    description: 'Support bot',
    key_prefix: 'aid_abc',
    system_prompt: 'Be brief.',
    injection_mode: 'prepend',
    routing_mode: 'sequential',
    timeout_ms: 120_000,
    enabled: true,
    routes,
    key_rotated_at: '2026-01-01T00:00:00Z',
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    ...overrides,
  }
}

describe('draftFromChannel', () => {
  it('round-trips a channel unchanged', () => {
    const original = channel([route('alpha', 'gpt-x', 0, 60), route('beta', '', 1, 40, false)], {
      routing_mode: 'weighted',
    })
    expect(draftToInput(draftFromChannel(original, slotOf))).toEqual(channelToInput(original))
  })

  it('orders routes by priority and renumbers them from zero on save', () => {
    const draft = draftFromChannel(channel([route('beta', 'm', 7), route('alpha', 'm', 3)]), slotOf)
    expect(draft.routes.map((entry) => entry.providerId)).toEqual(['alpha', 'beta'])
    expect(draftToInput(draft).routes.map((entry) => entry.priority)).toEqual([0, 1])
  })

  it('gives each route its provider’s colour, and a free one when that is taken', () => {
    const draft = draftFromChannel(channel([route('beta', 'a', 0), route('beta', 'b', 1), route('alpha', 'a', 2)]), slotOf)
    // beta is slot 1; its second route takes the lowest free slot (0), which pushes alpha to the next one.
    expect(draft.routes.map((entry) => entry.slot)).toEqual([1, 0, 2])
  })
})

describe('editing routes', () => {
  it('keeps the colours of existing routes when one is added or moved', () => {
    const draft = draftFromChannel(channel([route('alpha', 'a', 0), route('beta', 'a', 1)]), slotOf)
    const added = [...draft.routes, newRoute(draft.routes, 'gamma', slotOf)]
    expect(added.map((entry) => entry.slot)).toEqual([0, 1, 2])

    const first = added[0]
    if (!first) throw new Error('missing route')
    const moved = moveRoute(added, first.id, 1)
    expect(moved.map((entry) => entry.providerId)).toEqual(['beta', 'alpha', 'gamma'])
    expect(moved.map((entry) => entry.slot)).toEqual([1, 0, 2])
    expect(moveRoute(moved, first.id, 1).map((entry) => entry.providerId)).toEqual(['beta', 'gamma', 'alpha'])
    // Moving past either end changes nothing.
    expect(moveRoute(added, first.id, -1).map((entry) => entry.providerId)).toEqual(['alpha', 'beta', 'gamma'])
  })

  it('clears the model and recolours when a route changes provider', () => {
    const draft = draftFromChannel(channel([route('alpha', 'gpt-x', 0), route('beta', 'm', 1)]), slotOf)
    const first = draft.routes[0]
    if (!first) throw new Error('missing route')
    const changed = withProvider(draft.routes, first.id, 'gamma', slotOf)
    expect(changed[0]).toMatchObject({ providerId: 'gamma', model: '', slot: 2 })
    expect(changed[1]?.slot).toBe(1)
  })

  it('seeds an even split only when there are no weights to respect', () => {
    const unweighted = draftFromChannel(channel([route('alpha', 'a', 0), route('beta', 'a', 1), route('gamma', 'a', 2)]), slotOf)
    expect(seedWeights(unweighted.routes).map((entry) => entry.weight)).toEqual([34, 33, 33])

    const weighted = draftFromChannel(channel([route('alpha', 'a', 0, 5), route('beta', 'a', 1, 1)]), slotOf)
    expect(seedWeights(weighted.routes).map((entry) => entry.weight)).toEqual([5, 1])

    const disabled = draftFromChannel(channel([route('alpha', 'a', 0, 0, false)]), slotOf)
    expect(seedWeights(disabled.routes).map((entry) => entry.weight)).toEqual([0])
  })
})

describe('fingerprint', () => {
  it('ignores what is not saved and notices what is', () => {
    const draft = draftFromChannel(channel([route('alpha', 'a', 0, 50), route('beta', 'a', 1, 50)]), slotOf)
    const before = fingerprint(draft)

    const locked = { ...draft, routes: draft.routes.map((entry) => ({ ...entry, locked: true, slot: 7 })) }
    expect(fingerprint(locked)).toBe(before)
    // Surrounding whitespace is trimmed on save, so it is not a change either.
    expect(fingerprint({ ...draft, name: ' support ' })).toBe(before)

    expect(fingerprint({ ...draft, systemPrompt: 'Be brief. ' })).not.toBe(before)
    expect(fingerprint({ ...draft, routes: [...draft.routes].reverse() })).not.toBe(before)
  })
})

describe('validateDraft', () => {
  it('accepts a fresh draft once it has a name', () => {
    const draft = { ...newDraft(120_000), name: 'support' }
    expect(hasProblems(validateDraft(draft, LIMITS))).toBe(false)
    expect(draftToInput(draft).timeout_ms).toBe(120_000)
  })

  it('reports the name, the timeout and a duplicate route together', () => {
    const draft = draftFromChannel(channel([route('alpha', 'm', 0), route('alpha', ' m ', 1)]), slotOf)
    const problems = validateDraft({ ...draft, name: '  ', timeoutSeconds: '0.5' }, LIMITS)
    expect(Object.keys(problems.fields).sort()).toEqual(['name', 'timeout_ms'])
    const second = draft.routes[1]
    if (!second) throw new Error('missing route')
    expect(problems.routes).toEqual({ [second.id]: 'This provider and model are already listed above.' })
  })

  it('rejects a timeout that is not a number', () => {
    const draft = { ...newDraft(120_000), name: 'x' }
    for (const text of ['', 'soon', '901', '-5']) {
      expect(validateDraft({ ...draft, timeoutSeconds: text }, LIMITS).fields.timeout_ms).toBeDefined()
    }
    for (const text of ['1', '30', '2.5', '900']) {
      expect(validateDraft({ ...draft, timeoutSeconds: text }, LIMITS).fields.timeout_ms).toBeUndefined()
    }
  })

  it('wants a share on some enabled route in weighted mode, but allows none enabled', () => {
    const zero = draftFromChannel(channel([route('alpha', 'm', 0, 0), route('beta', 'm', 1, 60, false)]), slotOf)
    expect(validateDraft({ ...zero, routingMode: 'weighted' }, LIMITS).fields.routes).toBeDefined()
    expect(validateDraft({ ...zero, routingMode: 'sequential' }, LIMITS).fields.routes).toBeUndefined()

    const off = draftFromChannel(channel([route('alpha', 'm', 0, 0, false)]), slotOf)
    expect(validateDraft({ ...off, routingMode: 'weighted' }, LIMITS).fields.routes).toBeUndefined()
  })
})
