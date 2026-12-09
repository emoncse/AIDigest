import {
  ArrowDown,
  ArrowUp,
  CircleCheck,
  Info,
  ListOrdered,
  Lock,
  LockOpen,
  Percent,
  Plus,
  RefreshCw,
  Trash2,
  TriangleAlert,
  type LucideIcon,
} from 'lucide-react'
import { useRef, useState } from 'react'
import { Link } from 'react-router'

import { SegmentedBar } from '@/components/charts/segmented-bar'
import { KindMark } from '@/components/provider-kind'
import { StatusPill } from '@/components/status'
import { Button } from '@/components/ui/button'
import { InputGroup, InputGroupAddon, InputGroupInput } from '@/components/ui/input-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Slider } from '@/components/ui/slider'
import { Switch } from '@/components/ui/switch'
import { Toggle } from '@/components/ui/toggle'
import { useProviderColors } from '@/hooks/use-providers'
import { slotColor } from '@/lib/series'
import type { Channel, ChannelRoute, Provider, RoutingMode } from '@/lib/types'
import { cn } from '@/lib/utils'
import { activate, activeTotal, deactivate, distributeEvenly, isBalanced, normalize, rebalance, TOTAL } from '@/lib/weights'

import {
  moveRoute,
  newRoute,
  ROUTING_MODES,
  seedWeights,
  withProvider,
  type ChannelDraft,
  type RouteDraft,
} from './draft'
import { ModelPicker } from './model-picker'
import { RouteStatusPill } from './route-status'

const MAX_ROUTES = 64

const MODE_ICONS: Record<RoutingMode, LucideIcon> = {
  sequential: ListOrdered,
  round_robin: RefreshCw,
  weighted: Percent,
}

interface RoutingSectionProps {
  draft: ChannelDraft
  update: (change: (draft: ChannelDraft) => ChannelDraft) => void
  modes: readonly RoutingMode[]
  providers: readonly Provider[]
  /** The channel as saved, for what each route is doing right now; null while creating. */
  saved: Channel | null
  /** A problem with the routes as a whole. */
  error?: string
  /** Problems with single routes, by route id. */
  routeErrors: Record<string, string>
}

export function RoutingSection({ draft, update, modes, providers, saved, error, routeErrors }: RoutingSectionProps) {
  const { slotOf } = useProviderColors()
  const [hovered, setHovered] = useState<string | null>(null)
  // The weights as they were when the operator began adjusting one route.
  // Rebalancing from that snapshot instead of from the previous frame makes
  // the adjustment reversible: 50 → 100 → 50 leaves the other routes exactly
  // where they were, however many steps it took. The snapshot lasts until
  // another route is adjusted or the set of routes changes.
  const gesture = useRef<{ id: string; shape: string; basis: readonly RouteDraft[] } | null>(null)

  const weighted = draft.routingMode === 'weighted'
  const routes = draft.routes
  const setRoutes = (change: (routes: RouteDraft[]) => RouteDraft[]) =>
    update((current) => ({ ...current, routes: change(current.routes) }))

  function setMode(mode: RoutingMode) {
    gesture.current = null
    update((current) => ({
      ...current,
      routingMode: mode,
      routes: mode === 'weighted' ? seedWeights(current.routes) : current.routes,
    }))
  }

  function setShare(id: string, value: number) {
    // Who takes part, and who is pinned: if that changed, the old snapshot no longer applies.
    const shape = routes.map((route) => `${route.id}:${route.active ? 1 : 0}${route.locked ? 1 : 0}`).join(' ')
    let current = gesture.current
    if (!current || current.id !== id || current.shape !== shape) {
      current = { id, shape, basis: routes }
      gesture.current = current
    }
    const weights = new Map(rebalance(current.basis, id, value).map((route) => [route.id, route.weight]))
    setRoutes((list) => list.map((route) => ({ ...route, weight: weights.get(route.id) ?? route.weight })))
  }

  /** Replaces the weights wholesale, which ends any adjustment in progress. */
  function reweigh(change: (routes: RouteDraft[]) => RouteDraft[]) {
    gesture.current = null
    setRoutes(change)
  }

  function addRoute() {
    const used = new Set(routes.map((route) => route.providerId))
    const provider =
      providers.find((candidate) => candidate.enabled && !used.has(candidate.id)) ??
      providers.find((candidate) => candidate.enabled) ??
      providers[0]
    if (!provider) return
    setRoutes((current) => {
      const added = newRoute(current, provider.id, slotOf)
      const next = [...current, added]
      return weighted ? activate(next, added.id) : next
    })
  }

  function removeRoute(id: string) {
    setRoutes((current) => {
      const next = current.filter((route) => route.id !== id)
      return weighted ? normalize(next) : next
    })
  }

  function setEnabled(id: string, enabled: boolean) {
    setRoutes((current) => {
      if (weighted) return enabled ? activate(current, id) : deactivate(current, id)
      return current.map((route) => (route.id === id ? { ...route, active: enabled } : route))
    })
  }

  const patch = (id: string, change: Partial<RouteDraft>) =>
    setRoutes((current) => current.map((route) => (route.id === id ? { ...route, ...change } : route)))

  const providerOf = (id: string) => providers.find((provider) => provider.id === id)
  const savedRoute = (route: RouteDraft): ChannelRoute | undefined =>
    saved?.routes.find((entry) => entry.provider_id === route.providerId && entry.model === route.model.trim())

  const activeRoutes = routes.filter((route) => route.active)
  const total = activeTotal(routes)
  const balanced = isBalanced(routes)
  const unlockedActive = activeRoutes.filter((route) => !route.locked).length

  const List = draft.routingMode === 'sequential' ? 'ol' : 'ul'

  return (
    <div className="flex flex-col gap-4">
      <fieldset>
        <legend className="sr-only">Routing mode</legend>
        <div className="grid gap-2 sm:grid-cols-3">
          {modes.map((mode) => {
            const Icon = MODE_ICONS[mode]
            return (
              <label
                key={mode}
                className="relative flex cursor-pointer flex-col gap-1 rounded-lg border p-3 transition-colors hover:bg-muted/40 has-checked:border-brand has-checked:bg-brand/5 has-focus-visible:ring-3 has-focus-visible:ring-ring/50"
              >
                <input
                  type="radio"
                  name="routing-mode"
                  value={mode}
                  checked={draft.routingMode === mode}
                  onChange={() => setMode(mode)}
                  className="peer sr-only"
                />
                <span className="flex items-center gap-2 text-sm font-medium">
                  <Icon className="size-4 text-muted-foreground" aria-hidden="true" />
                  {ROUTING_MODES[mode].label}
                </span>
                <span className="text-xs text-muted-foreground">{ROUTING_MODES[mode].summary}</span>
                <CircleCheck
                  className="absolute top-3 right-3 size-4 text-brand opacity-0 transition-opacity peer-checked:opacity-100"
                  aria-hidden="true"
                />
              </label>
            )
          })}
        </div>
        <p className="mt-2.5 text-sm text-muted-foreground">{ROUTING_MODES[draft.routingMode].detail}</p>
      </fieldset>

      {weighted && routes.length > 0 && (
        <div className="flex flex-col gap-2.5 rounded-lg border bg-muted/30 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-sm font-medium">
              Traffic split
              <span className="ml-2 font-normal text-muted-foreground tabular-nums">
                {activeRoutes.length === 0 ? 'no route is on' : `adds up to ${total}%`}
              </span>
            </p>
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={unlockedActive === 0}
              onClick={() => reweigh((current) => distributeEvenly(current))}
            >
              Distribute evenly
            </Button>
          </div>
          <SegmentedBar
            label="Traffic split between routes"
            segments={activeRoutes.map((route) => ({
              id: route.id,
              label: `${providerOf(route.providerId)?.name ?? 'Unknown provider'}${route.model.trim() ? ` ${route.model.trim()}` : ''}`,
              value: route.weight,
              color: slotColor(route.slot),
            }))}
            // A route that is off has no segment: pointing at it must not dim the ones that do.
            activeId={activeRoutes.some((route) => route.id === hovered) ? hovered : null}
            onActiveChange={setHovered}
          />
          {!balanced && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs text-warning-ink" role="status">
              <span className="flex items-center gap-1.5">
                <TriangleAlert className="size-3.5 shrink-0" aria-hidden="true" />
                The shares add up to {total}, not {TOTAL}. The gateway reads them as proportions, so they still work.
              </span>
              <Button type="button" variant="outline" size="xs" onClick={() => reweigh((current) => normalize(current))}>
                Scale to 100%
              </Button>
            </div>
          )}
          <p className="text-xs text-muted-foreground">
            Moving one share rebalances the others in proportion. Lock a share to keep it where it is.
          </p>
        </div>
      )}

      {error && (
        <p className="flex items-center gap-1.5 text-sm text-destructive" role="alert">
          <TriangleAlert className="size-4 shrink-0" aria-hidden="true" />
          {error}
        </p>
      )}

      {routes.length === 0 ? (
        <div className="rounded-lg border border-dashed px-4 py-8 text-center">
          <p className="text-sm font-medium">No routes yet</p>
          <p className="mx-auto mt-1 max-w-md text-sm text-muted-foreground">
            {providers.length === 0
              ? 'There are no providers in the vault to route to. Add one, then come back.'
              : 'Until this channel has a route, the gateway answers its requests with 503.'}
          </p>
        </div>
      ) : (
        <List className="flex flex-col gap-2" aria-label="Routes">
          {routes.map((route, index) => {
            const provider = providerOf(route.providerId)
            const persisted = savedRoute(route)
            const problem = routeErrors[route.id]
            const name = provider?.name ?? 'this route'
            const others = activeRoutes.filter((other) => other.id !== route.id && !other.locked).length
            return (
              <li
                key={route.id}
                onPointerEnter={() => weighted && route.active && setHovered(route.id)}
                onPointerLeave={() => setHovered(null)}
                className={cn(
                  'flex flex-col gap-2.5 rounded-lg border p-3 transition-colors',
                  weighted && hovered === route.id && 'border-foreground/30',
                  problem && 'border-destructive/60',
                )}
              >
                <div className="flex flex-wrap items-center gap-2">
                  {draft.routingMode === 'sequential' && (
                    <span
                      className="flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-medium tabular-nums"
                      title={index === 0 ? 'Tried first' : `Tried after the ${index === 1 ? 'route' : 'routes'} above`}
                    >
                      {index + 1}
                    </span>
                  )}
                  {weighted && (
                    <span
                      aria-hidden="true"
                      className={cn('size-3 shrink-0 rounded-[3px]', !route.active && 'opacity-30')}
                      style={{ backgroundColor: slotColor(route.slot) }}
                    />
                  )}

                  <div className="grid min-w-0 flex-1 basis-80 gap-2 sm:grid-cols-2">
                    <Select
                      value={route.providerId}
                      onValueChange={(value) => setRoutes((current) => withProvider(current, route.id, value, slotOf))}
                    >
                      <SelectTrigger className="w-full min-w-0" aria-label={`Provider for route ${index + 1}`}>
                        <SelectValue placeholder="Choose a provider" />
                      </SelectTrigger>
                      <SelectContent>
                        {providers.map((option) => (
                          <SelectItem key={option.id} value={option.id}>
                            <KindMark kind={option.kind} className="size-5 text-[0.5rem]" />
                            <span className="truncate">{option.name}</span>
                            {!option.enabled && <span className="text-xs text-muted-foreground">disabled</span>}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                    <ModelPicker
                      providerId={route.providerId}
                      providerName={name}
                      value={route.model}
                      onChange={(model) => patch(route.id, { model })}
                      invalid={!!problem}
                    />
                  </div>

                  <div className="ml-auto flex shrink-0 items-center gap-1.5">
                    {saved &&
                      (persisted && persisted.enabled === route.active ? (
                        <RouteStatusPill route={persisted} />
                      ) : (
                        <StatusPill tone="neutral" icon={false} title="This route is not saved yet.">
                          Unsaved
                        </StatusPill>
                      ))}
                    <Switch
                      checked={route.active}
                      onCheckedChange={(checked) => setEnabled(route.id, checked)}
                      aria-label={`Route ${index + 1} (${name}) enabled`}
                      className="mx-1"
                    />
                    {draft.routingMode === 'sequential' && (
                      <>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          disabled={index === 0}
                          onClick={() => setRoutes((current) => moveRoute(current, route.id, -1))}
                          aria-label={`Move ${name} up`}
                          title="Try earlier"
                        >
                          <ArrowUp />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          disabled={index === routes.length - 1}
                          onClick={() => setRoutes((current) => moveRoute(current, route.id, 1))}
                          aria-label={`Move ${name} down`}
                          title="Try later"
                        >
                          <ArrowDown />
                        </Button>
                      </>
                    )}
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      className="text-muted-foreground hover:text-destructive"
                      onClick={() => removeRoute(route.id)}
                      aria-label={`Remove ${name}`}
                      title="Remove this route"
                    >
                      <Trash2 />
                    </Button>
                  </div>
                </div>

                {weighted && (
                  <div className="flex items-center gap-3">
                    <Slider
                      value={[route.active ? route.weight : 0]}
                      min={0}
                      max={TOTAL}
                      step={1}
                      disabled={!route.active || route.locked}
                      onValueChange={(values) => setShare(route.id, values[0] ?? 0)}
                      aria-label={`Share of traffic for ${name}`}
                      style={{ '--route-color': slotColor(route.slot) } as React.CSSProperties}
                      className="min-w-24 flex-1 **:data-[slot=slider-range]:bg-(--route-color)"
                    />
                    <ShareInput
                      value={route.active ? route.weight : 0}
                      disabled={!route.active || route.locked}
                      label={`Share of traffic for ${name}, in percent`}
                      onChange={(value) => setShare(route.id, value)}
                    />
                    <Toggle
                      size="sm"
                      variant="outline"
                      pressed={route.locked}
                      disabled={!route.active}
                      onPressedChange={(pressed) => patch(route.id, { locked: pressed })}
                      aria-label={`Lock the share for ${name}`}
                      title={route.locked ? 'Locked: rebalancing leaves this share alone' : 'Lock this share'}
                    >
                      {route.locked ? <Lock /> : <LockOpen className="text-muted-foreground" />}
                    </Toggle>
                  </div>
                )}

                {problem && (
                  <p className="text-xs text-destructive" role="alert">
                    {problem}
                  </p>
                )}
                {provider && !provider.enabled && (
                  <RouteNote>
                    {provider.name} is disabled in the vault, so this route is skipped until it is switched back on.
                  </RouteNote>
                )}
                {provider && !provider.key_ok && (
                  <RouteNote>
                    The key stored for {provider.name} can no longer be decrypted, so this route cannot be used. Enter
                    the key again in the vault.
                  </RouteNote>
                )}
                {weighted && !route.active && route.weight > 0 && (
                  <RouteNote>
                    Off: takes no traffic. Its share of {route.weight}% is remembered for when it is switched back on.
                  </RouteNote>
                )}
                {weighted && route.active && !route.locked && others === 0 && activeRoutes.length > 1 && (
                  <RouteNote>Every other share is locked, so this one has nowhere to move. Unlock another to change it.</RouteNote>
                )}
              </li>
            )
          })}
        </List>
      )}

      <div className="flex flex-wrap items-center gap-3">
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={addRoute}
          disabled={providers.length === 0 || routes.length >= MAX_ROUTES}
        >
          <Plus data-icon="inline-start" />
          Add route
        </Button>
        {providers.length === 0 && (
          <Link to="/providers" className="text-sm text-brand underline-offset-4 hover:underline">
            Add a provider to the vault
          </Link>
        )}
        {routes.length >= MAX_ROUTES && (
          <span className="text-xs text-muted-foreground">A channel can have at most {MAX_ROUTES} routes.</span>
        )}
      </div>
    </div>
  )
}

function RouteNote({ children }: { children: React.ReactNode }) {
  return (
    <p className="flex items-start gap-1.5 text-xs text-muted-foreground">
      <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
      <span>{children}</span>
    </p>
  )
}

interface ShareInputProps {
  value: number
  disabled: boolean
  label: string
  onChange: (value: number) => void
}

/** A share typed as a whole number. While focused it shows what was typed; on blur, what the split settled on. */
function ShareInput({ value, disabled, label, onChange }: ShareInputProps) {
  const [text, setText] = useState<string | null>(null)

  function commit(next: number) {
    const clamped = Math.min(TOTAL, Math.max(0, next))
    setText(String(clamped))
    onChange(clamped)
  }

  return (
    <InputGroup className="w-[4.75rem] shrink-0">
      <InputGroupInput
        inputMode="numeric"
        autoComplete="off"
        value={text ?? String(value)}
        disabled={disabled}
        aria-label={label}
        className="text-right tabular-nums"
        onFocus={(event) => {
          setText(String(value))
          event.target.select()
        }}
        onChange={(event) => {
          const digits = event.target.value.replace(/\D/g, '').slice(0, 3)
          setText(digits)
          if (digits !== '') onChange(Math.min(TOTAL, Number(digits)))
        }}
        onKeyDown={(event) => {
          if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
            event.preventDefault()
            commit(value + (event.key === 'ArrowUp' ? 1 : -1))
          }
        }}
        onBlur={() => setText(null)}
      />
      <InputGroupAddon align="inline-end">%</InputGroupAddon>
    </InputGroup>
  )
}
