import { useQuery } from '@tanstack/react-query'
import { ArrowUpRight, Info } from 'lucide-react'
import { Link } from 'react-router'

import { CopyButton } from '@/components/copy-button'
import { AttemptList } from '@/components/attempt-list'
import { errorDetail, errorKindLabel, HttpStatus, StatusPill } from '@/components/status'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Spinner } from '@/components/ui/spinner'
import { upstreamSystem } from '@/lib/chat-body'
import { formatDuration, formatInteger, formatMicros } from '@/lib/format'
import { logDetailQuery, noInjectionReason } from '@/lib/log-detail'
import type { LogDetail } from '@/lib/types'

import { INJECTION_MODES } from '../channels/draft'
import { isRecorded, type Exchange } from './client'

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[5.5rem_minmax(0,1fr)] gap-2 py-1.5 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </div>
  )
}

function Injection({ detail }: { detail: LogDetail }) {
  if (!detail.injection_mode) {
    return (
      <p className="text-sm text-muted-foreground">{noInjectionReason(detail)}</p>
    )
  }
  const system = upstreamSystem(detail.upstream_body)
  return (
    <div className="flex flex-col gap-2">
      <p className="flex flex-wrap items-center gap-2 text-sm">
        <Badge variant="outline">{INJECTION_MODES[detail.injection_mode].label}</Badge>
        <span className="text-muted-foreground">{INJECTION_MODES[detail.injection_mode].summary}</span>
      </p>
      <div className="flex flex-col gap-1">
        <span className="text-xs text-muted-foreground">
          {system !== null ? 'System prompt the provider received' : 'Channel prompt that was injected'}
        </span>
        <pre className="max-h-56 overflow-auto rounded-lg border bg-muted/30 px-3 py-2 font-mono text-xs leading-relaxed break-words whitespace-pre-wrap">
          {system ?? detail.injected_prompt ?? ''}
        </pre>
      </div>
    </div>
  )
}

/** Everything known about one playground request: what the browser saw, then what the gateway recorded. */
export function TracePanel({ exchange }: { exchange: Exchange | null }) {
  const finished = exchange !== null && exchange.state !== 'running'
  const recorded = exchange !== null && isRecorded(exchange)
  const trace = useQuery(logDetailQuery(exchange?.requestId ?? null, finished && recorded))
  const detail = trace.data

  if (!exchange) {
    return (
      <p className="py-8 text-center text-sm text-muted-foreground">
        Send a message, then come here to see which provider answered, what was tried first and what the system prompt
        became.
      </p>
    )
  }

  const provider = detail?.provider_name ?? exchange.provider
  const model = detail?.model_used ?? exchange.model
  const errorLabel = errorKindLabel(detail?.error_kind ?? exchange.errorCode) ?? 'Failed'
  const usage =
    detail && detail.prompt_tokens !== null && detail.completion_tokens !== null
      ? { prompt: detail.prompt_tokens, completion: detail.completion_tokens }
      : exchange.usage

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        {exchange.state === 'running' ? (
          <StatusPill tone="neutral" icon={false}>
            <Spinner className="size-3" />
            In flight
          </StatusPill>
        ) : exchange.state === 'stopped' ? (
          <StatusPill tone="neutral">Stopped by you</StatusPill>
        ) : exchange.status !== null ? (
          <HttpStatus status={detail?.status_code ?? exchange.status} />
        ) : (
          <StatusPill tone="critical">No response</StatusPill>
        )}
        {recorded && (
          <Button asChild variant="ghost" size="xs" className="ml-auto text-muted-foreground">
            <Link to={`/logs?log=${exchange.requestId}`}>
              Full record
              <ArrowUpRight data-icon="inline-end" />
            </Link>
          </Button>
        )}
      </div>

      {exchange.error && (
        <p className="rounded-lg border border-critical/30 bg-critical/10 px-3 py-2 text-sm break-words" role="alert">
          <span className="font-medium">{errorLabel}.</span> {errorDetail(errorLabel, exchange.error)}
        </p>
      )}

      <dl className="divide-y">
        <Row label="Served by">
          {provider ? (
            <span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
              <span className="font-medium">{provider}</span>
              {model && <span className="truncate font-mono text-xs text-muted-foreground">{model}</span>}
            </span>
          ) : detail || (finished && !recorded) ? (
            <span className="text-muted-foreground">No provider served this request</span>
          ) : (
            <span className="text-muted-foreground">Waiting for the audit record…</span>
          )}
        </Row>
        <Row label="Timing">
          <span className="tabular-nums">
            {exchange.streamed && exchange.ttftMs !== null && <>first token {formatDuration(exchange.ttftMs)} · </>}
            total {formatDuration(exchange.latencyMs)}
          </span>
          {/* The overhead is what the gateway added before calling a provider; a request it refused has none. */}
          {detail && detail.overhead_us > 0 && (
            <span className="block text-xs text-muted-foreground tabular-nums">
              gateway overhead {formatMicros(detail.overhead_us)}
              {detail.attempt_count > 1 ? ` · ${detail.attempt_count} attempts` : ''}
            </span>
          )}
        </Row>
        <Row label="Tokens">
          {usage ? (
            <span className="tabular-nums">
              {formatInteger(usage.prompt)} in · {formatInteger(usage.completion)} out
            </span>
          ) : (
            <span className="text-muted-foreground">Not reported</span>
          )}
        </Row>
        {(detail?.finish_reason ?? exchange.finishReason) && (
          <Row label="Finished">
            <code className="text-xs">{detail?.finish_reason ?? exchange.finishReason}</code>
          </Row>
        )}
        {exchange.requestId && (
          <Row label="Request id">
            <span className="flex min-w-0 items-center gap-1">
              <code className="truncate text-xs">{exchange.requestId}</code>
              <CopyButton value={exchange.requestId} label="Copy request id" size="icon-xs" />
            </span>
          </Row>
        )}
      </dl>

      {detail ? (
        <>
          <section className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-muted-foreground">Route taken</h3>
            <AttemptList attempts={detail.attempts} />
          </section>
          <section className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-muted-foreground">Prompt injection</h3>
            <Injection detail={detail} />
          </section>
        </>
      ) : finished && exchange.status === 401 ? (
        <p className="flex items-start gap-2 text-xs text-muted-foreground">
          <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
          <span>
            There is no audit record of this request. A missing or unknown key belongs to no channel, so the gateway has
            nothing to file one under; it counts the refusal instead, under Rejected API keys on the overview.
          </span>
        </p>
      ) : finished && recorded ? (
        trace.isError ? (
          <p className="flex items-start gap-2 text-xs text-muted-foreground">
            <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
            <span>
              The audit record has not appeared yet. The log writer may be behind; the record can be found later under
              Audit logs by this request id.{' '}
              <button type="button" className="text-brand underline-offset-4 hover:underline" onClick={() => void trace.refetch()}>
                Look again
              </button>
            </span>
          </p>
        ) : (
          <p className="flex items-center gap-2 text-xs text-muted-foreground" role="status">
            <Spinner className="size-3.5" />
            Waiting for the gateway to write the audit record…
          </p>
        )
      ) : null}
    </div>
  )
}
