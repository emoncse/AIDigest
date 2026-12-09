import { KindMark } from '@/components/provider-kind'
import { StatusPill, type Tone } from '@/components/status'
import { formatDuration } from '@/lib/format'
import type { Attempt, AttemptOutcome } from '@/lib/types'

const OUTCOMES: Record<AttemptOutcome, { tone: Tone; label: string }> = {
  success: { tone: 'good', label: 'Served' },
  failover: { tone: 'serious', label: 'Failed over' },
  rejected: { tone: 'critical', label: 'Rejected' },
  skipped: { tone: 'neutral', label: 'Skipped' },
}

// A retryable failure moves the request on to the next route. As the last
// entry of a chain there was no next route: the request failed there.
const EXHAUSTED = { tone: 'critical', label: 'Failed' } as const

/** The gateway's and the transport's error texts start in lower case; shown as a sentence they should not. */
function sentence(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1)
}

/** A request's failover chain, in the order the routes were tried. */
export function AttemptList({ attempts }: { attempts: readonly Attempt[] }) {
  if (attempts.length === 0) {
    return <p className="text-xs text-muted-foreground">No provider was tried: the request was refused before routing.</p>
  }
  return (
    <ol className="flex flex-col gap-1.5">
      {attempts.map((attempt, index) => {
        const last = index === attempts.length - 1
        const outcome =
          attempt.outcome === 'failover' && last
            ? EXHAUSTED
            : (OUTCOMES[attempt.outcome] ?? { tone: 'neutral' as Tone, label: attempt.outcome })
        return (
          <li key={index} className="rounded-lg border px-2.5 py-2">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span className="w-3 shrink-0 text-xs text-muted-foreground tabular-nums">{index + 1}</span>
              <KindMark kind={attempt.kind} className="size-5 text-[0.5rem]" />
              <span className="min-w-0 truncate text-sm font-medium">{attempt.provider}</span>
              {attempt.model && (
                <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{attempt.model}</span>
              )}
              <span className="ml-auto flex shrink-0 items-center gap-2">
                <span className="text-xs text-muted-foreground tabular-nums">
                  {attempt.status !== null ? `${attempt.status} · ` : ''}
                  {formatDuration(attempt.latency_ms)}
                </span>
                <StatusPill tone={outcome.tone}>{outcome.label}</StatusPill>
              </span>
            </div>
            {attempt.error && (
              <p className="mt-1.5 pl-5 text-xs break-words text-muted-foreground">{sentence(attempt.error)}</p>
            )}
          </li>
        )
      })}
    </ol>
  )
}
