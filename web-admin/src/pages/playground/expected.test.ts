import { describe, expect, it } from 'vitest'

import type { ChannelRoute, RoutingMode } from '@/lib/types'

import { expectedShares } from './expected'

function route(provider: string, priority: number, weight: number, active = true): ChannelRoute {
  return {
    id: `${provider}-${priority}`,
    provider_id: provider,
    provider_name: provider,
    provider_kind: 'openai',
    provider_enabled: true,
    model: '',
    priority,
    weight,
    enabled: active,
    active,
    health: null,
  }
}

const shares = (mode: RoutingMode, routes: ChannelRoute[]) =>
  Object.fromEntries(expectedShares({ routing_mode: mode, routes }))

describe('expectedShares', () => {
  it('sends everything to the first route of a sequential channel', () => {
    expect(shares('sequential', [route('b', 1, 0), route('a', 0, 0), route('c', 2, 0)])).toEqual({ a: 1, b: 0, c: 0 })
  })

  it('splits a round-robin channel evenly, adding up a provider’s routes', () => {
    expect(shares('round_robin', [route('a', 0, 0), route('b', 1, 0), route('a', 2, 0), route('c', 3, 0)])).toEqual({
      a: 0.5,
      b: 0.25,
      c: 0.25,
    })
  })

  it('follows the weights, whatever they add up to', () => {
    expect(shares('weighted', [route('a', 0, 50), route('b', 1, 30), route('c', 2, 20)])).toEqual({
      a: 0.5,
      b: 0.3,
      c: 0.2,
    })
    expect(shares('weighted', [route('a', 0, 3), route('b', 1, 1), route('c', 2, 0)])).toEqual({ a: 0.75, b: 0.25, c: 0 })
  })

  it('rotates evenly when no route has a weight', () => {
    expect(shares('weighted', [route('a', 0, 0), route('b', 1, 0)])).toEqual({ a: 0.5, b: 0.5 })
  })

  it('leaves out routes the gateway is not using', () => {
    expect(shares('weighted', [route('a', 0, 50), route('b', 1, 50, false)])).toEqual({ a: 1 })
    expect(shares('sequential', [route('a', 0, 0, false), route('b', 1, 0)])).toEqual({ b: 1 })
    expect(shares('round_robin', [])).toEqual({})
  })
})
