import type { Channel } from '@/lib/types'

/**
 * The share of requests each provider should receive from a channel while
 * every route is healthy, keyed by provider id (a provider with several
 * routes gets the sum). Only routes the gateway is actually using count.
 *
 * A provider that is in the channel but would only be reached by failover
 * (everything after the first route of a sequential channel, a zero-weight
 * route) appears with a share of zero.
 */
export function expectedShares(channel: Pick<Channel, 'routing_mode' | 'routes'>): Map<string, number> {
  const active = [...channel.routes].filter((route) => route.active).sort((left, right) => left.priority - right.priority)
  const shares = new Map<string, number>()
  const add = (providerId: string, share: number) => shares.set(providerId, (shares.get(providerId) ?? 0) + share)

  if (channel.routing_mode === 'sequential') {
    active.forEach((route, index) => add(route.provider_id, index === 0 ? 1 : 0))
    return shares
  }
  const weight = channel.routing_mode === 'weighted' ? active.reduce((sum, route) => sum + route.weight, 0) : 0
  for (const route of active) {
    // Round robin, and a weighted channel whose weights are all zero, rotate evenly.
    add(route.provider_id, weight > 0 ? route.weight / weight : 1 / active.length)
  }
  return shares
}
