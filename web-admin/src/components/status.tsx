import { CircleAlert, CircleCheck, CircleSlash, OctagonAlert, TriangleAlert, type LucideIcon } from 'lucide-react'

import { cn } from '@/lib/utils'

/** The dashboard's status scale. Colour never carries it alone: every use pairs it with an icon and a label. */
export type Tone = 'good' | 'warning' | 'serious' | 'critical' | 'neutral'

const TONE_CLASSES: Record<Tone, string> = {
  good: 'border-good/25 bg-good/10 text-good-ink',
  warning: 'border-warning/30 bg-warning/10 text-warning-ink',
  serious: 'border-serious/30 bg-serious/10 text-serious-ink',
  critical: 'border-critical/30 bg-critical/10 text-critical-ink',
  neutral: 'border-border bg-muted/60 text-muted-foreground',
}

const TONE_TEXT: Record<Tone, string> = {
  good: 'text-good-ink',
  warning: 'text-warning-ink',
  serious: 'text-serious-ink',
  critical: 'text-critical-ink',
  neutral: 'text-muted-foreground',
}

const TONE_ICONS: Record<Tone, LucideIcon> = {
  good: CircleCheck,
  warning: TriangleAlert,
  serious: CircleAlert,
  critical: OctagonAlert,
  neutral: CircleSlash,
}

export function toneText(tone: Tone): string {
  return TONE_TEXT[tone]
}

export function ToneIcon({ tone, className }: { tone: Tone; className?: string }) {
  const Icon = TONE_ICONS[tone]
  return <Icon aria-hidden="true" className={cn('size-3.5 shrink-0', TONE_TEXT[tone], className)} />
}

interface StatusPillProps extends React.ComponentProps<'span'> {
  tone: Tone
  icon?: LucideIcon | false
}

export function StatusPill({ tone, icon, className, children, ...props }: StatusPillProps) {
  const Icon = icon === false ? null : (icon ?? TONE_ICONS[tone])
  return (
    <span
      className={cn(
        'inline-flex h-5 w-fit shrink-0 items-center gap-1 rounded-md border px-1.5 text-xs font-medium whitespace-nowrap',
        TONE_CLASSES[tone],
        className,
      )}
      {...props}
    >
      {Icon && <Icon aria-hidden="true" className="size-3 shrink-0" />}
      {children}
    </span>
  )
}

/** How an HTTP status reads to an operator: served, the caller's problem, or ours. */
export function httpTone(status: number): Tone {
  if (status >= 200 && status < 400) return 'good'
  if (status === 499) return 'neutral' // the client hung up
  if (status === 429) return 'serious'
  if (status >= 400 && status < 500) return 'warning'
  return 'critical'
}

const HTTP_LABELS: Record<number, string> = {
  200: 'OK',
  400: 'Bad request',
  401: 'Unauthorized',
  403: 'Forbidden',
  404: 'Not found',
  408: 'Timeout',
  413: 'Too large',
  415: 'Unsupported type',
  422: 'Unprocessable',
  429: 'Rate limited',
  499: 'Client closed',
  500: 'Server error',
  502: 'Bad gateway',
  503: 'Unavailable',
  504: 'Gateway timeout',
}

export function httpLabel(status: number): string {
  return HTTP_LABELS[status] ?? (status >= 500 ? 'Server error' : status >= 400 ? 'Client error' : 'OK')
}

/** A status code with its meaning: `200 OK`, `502 Bad gateway`. */
export function HttpStatus({ status, compact = false, className }: { status: number; compact?: boolean; className?: string }) {
  return (
    <StatusPill tone={httpTone(status)} className={cn('font-mono tabular-nums', className)} title={httpLabel(status)}>
      {status}
      {!compact && <span className="font-sans font-normal">{httpLabel(status)}</span>}
    </StatusPill>
  )
}

/** The gateway's error codes, said the way an operator would. */
const ERROR_KIND_LABELS: Record<string, string> = {
  client_closed: 'Client disconnected',
  missing_api_key: 'No API key sent',
  invalid_api_key: 'Unknown API key',
  channel_disabled: 'Channel disabled',
  upstream_rejected: 'Rejected by provider',
  upstream_rate_limited: 'Providers rate limited',
  upstream_timeout: 'Providers timed out',
  all_providers_failed: 'All providers failed',
  upstream_stream_error: 'Stream broke mid-response',
  upstream_idle_timeout: 'Stream stalled',
  stream_truncated: 'Stream cut short',
  no_routes: 'No route available',
  model_required: 'No model named',
  unsupported_request: 'Unsupported request',
  invalid_json: 'Invalid JSON',
  invalid_request: 'Invalid request',
  payload_too_large: 'Request too large',
  unreadable_body: 'Unreadable request body',
  request_timeout: 'Request timed out',
  internal_error: 'Gateway error',
}

export function errorKindLabel(kind: string | null | undefined): string | null {
  if (!kind) return null
  return ERROR_KIND_LABELS[kind] ?? kind.replace(/_/g, ' ').replace(/^./, (first) => first.toUpperCase())
}

/**
 * The gateway's own message for an error, when it says more than the label it
 * is shown under. "Unknown API key" under the heading "Unknown API key" is
 * the same thing twice.
 */
export function errorDetail(label: string, message: string | null | undefined): string | null {
  if (!message) return null
  const plain = (text: string) => text.trim().replace(/[.!]+$/, '').toLowerCase()
  return plain(message) === plain(label) ? null : message
}
