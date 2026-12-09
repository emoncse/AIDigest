// The channel editor's working copy.
//
// The form edits a draft, not the channel: nothing reaches the gateway until
// "Save". A draft route carries two things the API does not know about, a
// lock (pins its share while the others are rebalanced) and a colour slot
// (so a route keeps its colour while rows are added, removed and reordered).

import { pickSlot } from '@/lib/series'
import type { Channel, ChannelInput, InjectionMode, RoutingMode } from '@/lib/types'
import { activeTotal, distributeEvenly, type Weighted } from '@/lib/weights'

export interface RouteDraft extends Weighted {
  // From `Weighted`: `id` is a local key, stable for the life of the editor;
  // `active` is the route's own enabled switch.
  providerId: string
  /** Empty: pass through the model the client asked for. */
  model: string
  slot: number | null
}

export interface ChannelDraft {
  name: string
  description: string
  enabled: boolean
  /** Text, so a half-typed number is not coerced; parsed on save. */
  timeoutSeconds: string
  systemPrompt: string
  injectionMode: InjectionMode
  routingMode: RoutingMode
  routes: RouteDraft[]
}

let sequence = 0
function nextKey(): string {
  sequence += 1
  return `route-${sequence}`
}

type SlotOf = (providerId: string) => number | null

function takenSlots(routes: readonly RouteDraft[], except?: string): Set<number> {
  const taken = new Set<number>()
  for (const route of routes) {
    if (route.id !== except && route.slot !== null) taken.add(route.slot)
  }
  return taken
}

export function newDraft(defaultTimeoutMs: number): ChannelDraft {
  return {
    name: '',
    description: '',
    enabled: true,
    timeoutSeconds: String(defaultTimeoutMs / 1000),
    systemPrompt: '',
    injectionMode: 'prepend',
    routingMode: 'sequential',
    routes: [],
  }
}

export function draftFromChannel(channel: Channel, slotOf: SlotOf): ChannelDraft {
  const routes: RouteDraft[] = []
  for (const route of [...channel.routes].sort((left, right) => left.priority - right.priority)) {
    routes.push({
      id: nextKey(),
      providerId: route.provider_id,
      model: route.model,
      weight: route.weight,
      locked: false,
      active: route.enabled,
      slot: pickSlot(takenSlots(routes), slotOf(route.provider_id) ?? undefined),
    })
  }
  return {
    name: channel.name,
    description: channel.description,
    enabled: channel.enabled,
    timeoutSeconds: String(channel.timeout_ms / 1000),
    systemPrompt: channel.system_prompt,
    injectionMode: channel.injection_mode,
    routingMode: channel.routing_mode,
    routes,
  }
}

/** A new route for `providerId`, wearing that provider's colour when it is free. */
export function newRoute(routes: readonly RouteDraft[], providerId: string, slotOf: SlotOf): RouteDraft {
  return {
    id: nextKey(),
    providerId,
    model: '',
    weight: 0,
    locked: false,
    active: true,
    slot: pickSlot(takenSlots(routes), slotOf(providerId) ?? undefined),
  }
}

/** Points a route at another provider; its colour follows when the new provider's is free. */
export function withProvider(
  routes: readonly RouteDraft[],
  id: string,
  providerId: string,
  slotOf: SlotOf,
): RouteDraft[] {
  return routes.map((route) =>
    route.id === id
      ? { ...route, providerId, model: '', slot: pickSlot(takenSlots(routes, id), slotOf(providerId) ?? undefined) }
      : route,
  )
}

export function moveRoute(routes: readonly RouteDraft[], id: string, offset: -1 | 1): RouteDraft[] {
  const from = routes.findIndex((route) => route.id === id)
  const to = from + offset
  if (from < 0 || to < 0 || to >= routes.length) return [...routes]
  const next = [...routes]
  const [moved] = next.splice(from, 1)
  if (moved) next.splice(to, 0, moved)
  return next
}

/**
 * Entering weighted mode with nothing to go on (every enabled route weighs
 * zero, as routes created in another mode do) starts from an even split.
 * Weights that already exist are left exactly as they are.
 */
export function seedWeights(routes: readonly RouteDraft[]): RouteDraft[] {
  if (routes.some((route) => route.active) && activeTotal(routes) === 0) return distributeEvenly(routes)
  return [...routes]
}

export function timeoutMs(draft: ChannelDraft): number {
  const seconds = Number(draft.timeoutSeconds.trim())
  return draft.timeoutSeconds.trim() === '' || !Number.isFinite(seconds) ? Number.NaN : Math.round(seconds * 1000)
}

export function draftToInput(draft: ChannelDraft): ChannelInput {
  return {
    name: draft.name.trim(),
    description: draft.description.trim(),
    system_prompt: draft.systemPrompt,
    injection_mode: draft.injectionMode,
    routing_mode: draft.routingMode,
    timeout_ms: timeoutMs(draft),
    enabled: draft.enabled,
    // The order of the list is the priority.
    routes: draft.routes.map((route, index) => ({
      provider_id: route.providerId,
      model: route.model.trim(),
      priority: index,
      weight: route.weight,
      enabled: route.active,
    })),
  }
}

/** The same request a channel would be saved with, from the channel itself: for toggling one field from a list. */
export function channelToInput(channel: Channel): ChannelInput {
  return {
    name: channel.name,
    description: channel.description,
    system_prompt: channel.system_prompt,
    injection_mode: channel.injection_mode,
    routing_mode: channel.routing_mode,
    timeout_ms: channel.timeout_ms,
    enabled: channel.enabled,
    routes: channel.routes.map((route) => ({
      provider_id: route.provider_id,
      model: route.model,
      priority: route.priority,
      weight: route.weight,
      enabled: route.enabled,
    })),
  }
}

/** What "unsaved changes" compares: everything that would be sent, nothing that would not (locks, colours). */
export function fingerprint(draft: ChannelDraft): string {
  return JSON.stringify(draftToInput(draft))
}

export interface DraftProblems {
  /** Keyed like the gateway's own field errors, so both can be shown in the same places. */
  fields: Record<string, string>
  /** Keyed by route id. */
  routes: Record<string, string>
}

export interface Limits {
  timeoutMinMs: number
  timeoutMaxMs: number
}

/** The checks the gateway will make, made first, so most mistakes never cost a round trip. */
export function validateDraft(draft: ChannelDraft, limits: Limits): DraftProblems {
  const fields: Record<string, string> = {}
  const routes: Record<string, string> = {}

  const name = draft.name.trim()
  if (!name) fields.name = 'Give the channel a name.'
  else if ([...name].length > 100) fields.name = 'Use at most 100 characters.'
  if ([...draft.description].length > 1000) fields.description = 'Use at most 1000 characters.'
  if ([...draft.systemPrompt].length > 200_000) fields.system_prompt = 'Use at most 200,000 characters.'

  const timeout = timeoutMs(draft)
  if (Number.isNaN(timeout) || timeout < limits.timeoutMinMs || timeout > limits.timeoutMaxMs) {
    fields.timeout_ms = `Enter a number of seconds between ${limits.timeoutMinMs / 1000} and ${limits.timeoutMaxMs / 1000}.`
  }

  const seen = new Set<string>()
  for (const route of draft.routes) {
    const model = route.model.trim()
    if (!route.providerId) {
      routes[route.id] = 'Choose a provider.'
      continue
    }
    if ([...model].length > 200) routes[route.id] = 'The model id is too long.'
    const pair = `${route.providerId}\n${model}`
    if (seen.has(pair)) routes[route.id] = 'This provider and model are already listed above.'
    seen.add(pair)
  }
  if (draft.routes.length > 64) fields.routes = 'A channel can have at most 64 routes.'

  if (draft.routingMode === 'weighted' && draft.routes.some((route) => route.active) && activeTotal(draft.routes) === 0) {
    fields.routes = 'Give at least one enabled route a share above zero.'
  }
  return { fields, routes }
}

export function hasProblems(problems: DraftProblems): boolean {
  return Object.keys(problems.fields).length > 0 || Object.keys(problems.routes).length > 0
}

export const ROUTING_MODES: Record<RoutingMode, { label: string; summary: string; detail: string }> = {
  sequential: {
    label: 'Sequential',
    summary: 'Strict priority order',
    detail:
      'Every request goes to the first route. The next one is tried only when a provider answers 429 or 5xx, or times out.',
  },
  round_robin: {
    label: 'Round robin',
    summary: 'Even rotation',
    detail:
      'Requests take the routes in turn, one after another. A route that fails hands the request to the next in the rotation.',
  },
  weighted: {
    label: 'Weighted',
    summary: 'Percentage split',
    detail:
      'Each route takes the share of requests you give it, spread evenly rather than in bursts. If the chosen provider fails, the others are tried, largest share first.',
  },
}

export const INJECTION_MODES: Record<InjectionMode, { label: string; summary: string; applied: string }> = {
  prepend: { label: 'Prepend', summary: 'Channel prompt first, then the client’s', applied: 'prompt prepended' },
  append: { label: 'Append', summary: 'The client’s prompt first, then the channel’s', applied: 'prompt appended' },
  override: {
    label: 'Override',
    summary: 'Only the channel prompt; the client’s is dropped',
    applied: 'prompt overrides the client’s',
  },
}
