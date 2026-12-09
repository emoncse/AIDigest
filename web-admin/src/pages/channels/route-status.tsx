import { StatusPill, ToneIcon, type Tone } from '@/components/status'
import { formatDuration, formatInteger, plural } from '@/lib/format'
import type { ChannelRoute } from '@/lib/types'
import { cn } from '@/lib/utils'

export interface RouteStatus {
  tone: Tone
  label: string
  detail: string
}

/** What the gateway is doing with a saved route right now, and why. */
export function routeStatus(route: ChannelRoute): RouteStatus {
  if (!route.enabled) return { tone: 'neutral', label: 'Off', detail: 'This route is switched off.' }
  if (!route.provider_enabled) {
    return {
      tone: 'neutral',
      label: 'Provider off',
      detail: `${route.provider_name} is disabled in the vault, so this route is skipped.`,
    }
  }
  if (!route.active) {
    return {
      tone: 'critical',
      label: 'Key unreadable',
      detail: `The gateway cannot decrypt the key stored for ${route.provider_name}. Enter it again in the vault.`,
    }
  }
  const health = route.health
  if (health?.state === 'open') {
    return {
      tone: 'serious',
      label: 'Cooling down',
      detail: `${plural(health.consecutive_failures, 'failure')} in a row. For the next ${formatDuration(health.cooldown_remaining_ms)} it is tried only after the healthy routes.`,
    }
  }
  if (health && health.consecutive_failures > 0) {
    return {
      tone: 'warning',
      label: 'Failing',
      detail: `${plural(health.consecutive_failures, 'failure')} in a row; still in rotation.`,
    }
  }
  return {
    tone: 'good',
    label: 'Healthy',
    detail: health
      ? `${formatInteger(health.successes)} served and ${formatInteger(health.failures)} failed since the gateway started.`
      : 'No failures recorded.',
  }
}

export function RouteStatusPill({ route, className }: { route: ChannelRoute; className?: string }) {
  const status = routeStatus(route)
  return (
    <StatusPill tone={status.tone} title={status.detail} className={className}>
      {status.label}
    </StatusPill>
  )
}

/** A route in one line: its state, its provider, its model and, in a weighted channel, its share. */
export function RouteChip({ route, share, className }: { route: ChannelRoute; share?: number; className?: string }) {
  const status = routeStatus(route)
  return (
    <span
      title={`${route.provider_name}${route.model ? ` · ${route.model}` : ''}: ${status.label}. ${status.detail}`}
      className={cn(
        'inline-flex h-6 max-w-72 items-center gap-1.5 rounded-md border bg-muted/40 px-1.5 text-xs',
        status.tone === 'neutral' && 'text-muted-foreground',
        className,
      )}
    >
      <ToneIcon tone={status.tone} className="size-3" />
      <span className="sr-only">{status.label}:</span>
      {/* When the chip runs out of room the model gives way first: the provider is what identifies the route. */}
      <span className="truncate font-medium">{route.provider_name}</span>
      {route.model && (
        <span className="min-w-8 shrink-[8] truncate font-mono text-[0.6875rem] text-muted-foreground">{route.model}</span>
      )}
      {share !== undefined && (
        <span className="shrink-0 text-muted-foreground tabular-nums">{Math.round(share * 100)}%</span>
      )}
    </span>
  )
}
