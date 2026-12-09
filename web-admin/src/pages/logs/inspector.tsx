import { useQuery } from '@tanstack/react-query'
import { ArrowRight, ChevronDown, ChevronUp, SearchX } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router'

import { AttemptList } from '@/components/attempt-list'
import { CopyButton } from '@/components/copy-button'
import { KindMark } from '@/components/provider-kind'
import { ErrorState } from '@/components/query-state'
import { RelativeTime } from '@/components/relative-time'
import { errorDetail, errorKindLabel, HttpStatus, httpTone, StatusPill, type Tone } from '@/components/status'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Spinner } from '@/components/ui/spinner'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useChannels } from '@/hooks/use-channels'
import { useMeta } from '@/hooks/use-meta'
import { useIsMobile } from '@/hooks/use-mobile'
import { ApiError } from '@/lib/api'
import { upstreamSystem } from '@/lib/chat-body'
import { formatDateTime, formatDuration, formatInteger, formatMicros, plural } from '@/lib/format'
import { isUuid } from '@/lib/ids'
import { logDetailQuery, noInjectionReason } from '@/lib/log-detail'
import type { LogDetail, LogSummary } from '@/lib/types'
import { cn } from '@/lib/utils'

import { INJECTION_MODES, ROUTING_MODES } from '../channels/draft'
import { SOURCES } from './filters'
import { type DiffLayout, DiffPanel, PayloadPanel } from './payload'

const CALLOUT: Record<Tone, string> = {
  good: 'border-good/25 bg-good/10',
  warning: 'border-warning/30 bg-warning/10',
  serious: 'border-serious/30 bg-serious/10',
  critical: 'border-critical/30 bg-critical/10',
  neutral: 'border-border bg-muted/60',
}

function Facts({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="flex min-w-0 flex-col gap-2">
      <h3 className="text-xs font-medium text-muted-foreground">{title}</h3>
      <dl className="divide-y rounded-lg border">{children}</dl>
    </section>
  )
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[6.5rem_minmax(0,1fr)] gap-3 px-3 py-2 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  )
}

const muted = 'text-muted-foreground'

function PromptBox({ title, text }: { title: string; text: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs text-muted-foreground">{title}</span>
        <CopyButton value={text} label={`Copy: ${title}`} size="icon-xs" />
      </div>
      <pre className="max-h-64 overflow-auto rounded-lg border bg-muted/30 px-3 py-2 font-mono text-xs leading-relaxed break-words whitespace-pre-wrap">
        {text}
      </pre>
    </div>
  )
}

function Injection({ detail, onCompare }: { detail: LogDetail; onCompare: () => void }) {
  if (!detail.injection_mode) {
    return (
      <p className="text-sm text-muted-foreground">
        {noInjectionReason(detail)}
      </p>
    )
  }
  const mode = INJECTION_MODES[detail.injection_mode]
  const received = upstreamSystem(detail.upstream_body)
  return (
    <div className="flex flex-col gap-3">
      <p className="flex flex-wrap items-center gap-2 text-sm">
        <Badge variant="outline">{mode.label}</Badge>
        <span className="text-muted-foreground">{mode.summary}</span>
      </p>
      <div className="grid gap-3 lg:grid-cols-2">
        <PromptBox title="The channel’s prompt at the time" text={detail.injected_prompt ?? ''} />
        {received !== null ? (
          <PromptBox title="System prompt the provider received" text={received} />
        ) : (
          <p className="self-center text-xs text-muted-foreground">
            The system prompt the provider received could not be read from the upstream request (none was sent, or the
            body was not stored whole).
          </p>
        )}
      </div>
      <Button variant="link" size="sm" className="h-auto self-start p-0 text-brand" onClick={onCompare}>
        Compare the client’s request with what went upstream
        <ArrowRight data-icon="inline-end" />
      </Button>
    </div>
  )
}

function Overview({ detail, onCompare }: { detail: LogDetail; onCompare: () => void }) {
  const channels = useChannels()
  const channelExists = channels.data?.some((channel) => channel.id === detail.channel_id)
  const failed = detail.status_code >= 400
  const errorLabel = errorKindLabel(detail.error_kind) ?? 'Request failed'
  const tokens =
    detail.prompt_tokens !== null && detail.completion_tokens !== null
      ? `${formatInteger(detail.prompt_tokens)} in · ${formatInteger(detail.completion_tokens)} out · ${formatInteger(
          detail.total_tokens ?? detail.prompt_tokens + detail.completion_tokens,
        )} total`
      : null

  return (
    <div className="flex flex-col gap-5">
      {(failed || detail.error_message) && (
        <p className={cn('rounded-lg border px-3 py-2 text-sm break-words', CALLOUT[httpTone(detail.status_code)])}>
          <span className="font-medium">{errorLabel}.</span> {errorDetail(errorLabel, detail.error_message)}
        </p>
      )}

      <div className="grid gap-5 lg:grid-cols-2">
        <Facts title="Request">
          <Fact label="Received">
            {formatDateTime(detail.created_at)}{' '}
            <RelativeTime iso={detail.created_at} className={cn('text-xs', muted)} />
          </Fact>
          <Fact label="Channel">
            {channelExists ? (
              <Link
                to={`/channels/${detail.channel_id}`}
                className="rounded-sm font-medium text-brand outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
              >
                {detail.channel_name}
              </Link>
            ) : (
              <span className="font-medium">{detail.channel_name}</span>
            )}
            {channelExists === false && <span className={cn('text-xs', muted)}> (since deleted)</span>}
            <span className={cn('block text-xs', muted)}>
              {ROUTING_MODES[detail.routing_mode]?.label ?? detail.routing_mode} routing
            </span>
          </Fact>
          <Fact label="Source">{SOURCES[detail.source] ?? detail.source}</Fact>
          <Fact label="Model asked">
            {detail.model_requested ? (
              <code className="text-xs">{detail.model_requested}</code>
            ) : (
              // Without an attempt the request never reached routing, and may not even have been read.
              <span className={muted}>
                {detail.attempts.length > 0 ? 'None named; left to the route' : 'None recorded'}
              </span>
            )}
          </Fact>
          <Fact label="Client">
            {detail.client_ip ?? <span className={muted}>Address not recorded</span>}
            <span className={cn('block text-xs', muted)}>{detail.user_agent ?? 'No user agent sent'}</span>
          </Fact>
        </Facts>

        <Facts title="Response">
          <Fact label="Status">
            <span className="flex flex-wrap items-center gap-2">
              <HttpStatus status={detail.status_code} />
              <span className={cn('text-xs', muted)}>{detail.stream ? 'streamed' : 'sent in one piece'}</span>
            </span>
          </Fact>
          <Fact label="Served by">
            {detail.provider_name ? (
              <span className="flex min-w-0 items-center gap-2">
                {detail.provider_kind && <KindMark kind={detail.provider_kind} className="size-5 text-[0.5rem]" />}
                <span className="min-w-0">
                  <span className="font-medium">{detail.provider_name}</span>
                  {detail.model_used && <code className={cn('block truncate text-xs', muted)}>{detail.model_used}</code>}
                </span>
              </span>
            ) : (
              <span className={muted}>No provider served this request</span>
            )}
          </Fact>
          <Fact label="Latency">
            <span className="tabular-nums">{formatDuration(detail.latency_ms)}</span>
            {detail.ttft_ms !== null && (
              <span className={cn('text-xs tabular-nums', muted)}> · first token after {formatDuration(detail.ttft_ms)}</span>
            )}
            {/* Measured up to the first upstream call, so there is none for a request that never had one. */}
            {detail.overhead_us > 0 && (
              <span className={cn('block text-xs tabular-nums', muted)}>
                {formatMicros(detail.overhead_us)} of it spent in the gateway itself
              </span>
            )}
          </Fact>
          <Fact label="Tokens">
            {tokens ? <span className="tabular-nums">{tokens}</span> : <span className={muted}>Not reported</span>}
          </Fact>
          {detail.finish_reason && (
            <Fact label="Finished">
              <code className="text-xs">{detail.finish_reason}</code>
            </Fact>
          )}
        </Facts>
      </div>

      <section className="flex flex-col gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">
          Route taken
          {detail.attempt_count > 1 && ` · ${plural(detail.attempt_count, 'attempt')}`}
        </h3>
        <AttemptList attempts={detail.attempts} />
      </section>

      <section className="flex flex-col gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">Prompt injection</h3>
        <Injection detail={detail} onCompare={onCompare} />
      </section>
    </div>
  )
}

type TabKey = 'overview' | 'request' | 'upstream' | 'response' | 'diff'

const TABS: { value: TabKey; label: string }[] = [
  { value: 'overview', label: 'Overview' },
  { value: 'request', label: 'Client request' },
  { value: 'upstream', label: 'Upstream request' },
  { value: 'response', label: 'Response' },
  { value: 'diff', label: 'Diff' },
]

const PAYLOAD_TAB = 'flex min-h-0 flex-col'

function RecordTabs({
  detail,
  tab,
  onTabChange,
}: {
  detail: LogDetail
  tab: TabKey
  onTabChange: (tab: TabKey) => void
}) {
  const meta = useMeta()
  const mobile = useIsMobile()
  const [wrap, setWrap] = useState(true)
  const [chosenLayout, setChosenLayout] = useState<DiffLayout | null>(null)
  const layout = chosenLayout ?? (mobile ? 'unified' : 'split')
  const limit = meta.data?.log_max_body_bytes ?? null
  // The upstream body on record is the one sent to the provider tried last.
  const target = detail.attempts.findLast((attempt) => attempt.outcome !== 'skipped')?.provider ?? detail.provider_name

  return (
    <Tabs value={tab} onValueChange={(next) => onTabChange(next as TabKey)} className="min-h-0 flex-1 gap-0">
      {/* The bottom padding keeps the active tab's underline inside the scrolling strip. */}
      <div className="overflow-x-auto border-b px-3 pt-2 pb-0.5">
        <TabsList variant="line" className="justify-start">
          {TABS.map((item) => (
            <TabsTrigger key={item.value} value={item.value} className="flex-none px-2">
              {item.label}
            </TabsTrigger>
          ))}
        </TabsList>
      </div>

      <TabsContent value="overview" className="min-h-0 overflow-y-auto p-4">
        <Overview detail={detail} onCompare={() => onTabChange('diff')} />
      </TabsContent>

      <TabsContent value="request" className={PAYLOAD_TAB}>
        <PayloadPanel
          body={detail.request_body}
          label="Client request"
          caption="What the client sent to the gateway, before the channel’s prompt was applied."
          absent="No request body was recorded. The request was refused before its body was read."
          limitBytes={limit}
          wrap={wrap}
          onWrapChange={setWrap}
        />
      </TabsContent>

      <TabsContent value="upstream" className={PAYLOAD_TAB}>
        <PayloadPanel
          body={detail.upstream_body}
          label="Upstream request"
          caption={
            <>
              What the gateway sent to {target ?? 'the provider'}, in that vendor’s own format
              {detail.attempts.length > 1 && ' (the provider tried last)'}.
            </>
          }
          absent="Nothing was sent to a provider. The request was refused, or no route was available, before any provider was called."
          limitBytes={limit}
          wrap={wrap}
          onWrapChange={setWrap}
        />
      </TabsContent>

      <TabsContent value="response" className={PAYLOAD_TAB}>
        <PayloadPanel
          body={detail.response_body}
          label="Response"
          caption={
            detail.stream
              ? 'What the client received. It was sent as a stream; the log keeps the chunks joined into one completion.'
              : 'What the client received.'
          }
          absent="No response body was recorded."
          limitBytes={limit}
          wrap={wrap}
          onWrapChange={setWrap}
        />
      </TabsContent>

      <TabsContent value="diff" className={PAYLOAD_TAB}>
        <DiffPanel
          request={detail.request_body}
          upstream={detail.upstream_body}
          target={target}
          layout={layout}
          onLayoutChange={setChosenLayout}
        />
      </TabsContent>
    </Tabs>
  )
}

/** The body of the inspector while there is no record to show. */
function Missing({ id, error, waiting, onRetry }: { id: string; error: unknown; waiting: boolean; onRetry: () => void }) {
  if (!isUuid(id)) {
    return (
      <Placeholder icon={<SearchX aria-hidden="true" className="size-5 text-muted-foreground" />} title="Not a request id">
        The address names a request the audit log cannot have: “{id}” is not a request id.
      </Placeholder>
    )
  }
  if (error === null) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 p-10 text-sm text-muted-foreground" role="status">
        <Spinner />
        {waiting ? 'Waiting for the gateway to write this record…' : 'Loading the record…'}
      </div>
    )
  }
  if (error instanceof ApiError && error.status === 404) {
    return (
      <Placeholder icon={<SearchX aria-hidden="true" className="size-5 text-muted-foreground" />} title="No record with this id">
        The audit log has no entry for this request. It may have been removed by log retention, or dropped because the
        log queue was full when it finished.
        <Button variant="outline" size="sm" className="mt-4" onClick={onRetry}>
          Look again
        </Button>
      </Placeholder>
    )
  }
  return (
    <div className="flex flex-1 p-4">
      <ErrorState error={error} onRetry={onRetry} title="Could not load this record" />
    </div>
  )
}

function Placeholder({ icon, title, children }: { icon: React.ReactNode; title: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 p-10 text-center">
      {icon}
      <p className="text-sm font-medium">{title}</p>
      <div className="flex max-w-sm flex-col items-center text-sm text-balance text-muted-foreground">{children}</div>
    </div>
  )
}

interface InspectorProps {
  /** The request to show, from the address. Null closes the inspector. */
  id: string | null
  /** Its row, when it is on the page behind: shown at once, while the full record loads. */
  summary: LogSummary | null
  /** Its neighbours on the page behind, for stepping through the list without closing. */
  newerId: string | null
  olderId: string | null
  onStep: (id: string) => void
  onClose: () => void
}

/** One request in full: how it was served, each payload, and the client's request against what went upstream. */
export function Inspector({ id, summary, newerId, olderId, onStep, onClose }: InspectorProps) {
  // The sheet animates shut after the address has let go of the id; keep
  // showing the last request until it is gone.
  const [shown, setShown] = useState(id)
  if (id !== null && id !== shown) setShown(id)
  // The tab is kept from one request to the next, so stepping through the
  // list can compare the same payload across requests.
  const [tab, setTab] = useState<TabKey>('overview')

  const open = id !== null
  const record = useQuery(logDetailQuery(shown, open))
  const detail = record.data ?? null
  const head: LogSummary | null = detail ?? (summary?.id === shown ? summary : null)

  return (
    <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
      <SheetContent
        className="gap-0 outline-none data-[side=right]:w-full data-[side=right]:sm:max-w-5xl"
        // Focus goes to the panel, not to its first button: the next Tab
        // reaches the controls, and a mouse user sees no stray focus ring.
        onOpenAutoFocus={(event) => {
          event.preventDefault()
          if (event.currentTarget instanceof HTMLElement) event.currentTarget.focus()
        }}
        onEscapeKeyDown={(event) => {
          // Escape in a viewer's search field closes the search, not the inspector.
          if (event.target instanceof Element && event.target.closest('.cm-search')) event.preventDefault()
        }}
      >
        {/* The first row is as tall as the close button and starts where it does, so the two line up. */}
        <SheetHeader className="gap-1.5 border-b pt-3 pr-12 pb-4 pl-4">
          <div className="flex min-h-7 flex-wrap items-center gap-2">
            <SheetTitle>Request</SheetTitle>
            {head && (
              <>
                <HttpStatus status={head.status_code} />
                {head.attempt_count > 1 && <StatusPill tone="serious">{head.attempt_count} attempts</StatusPill>}
                {head.source === 'playground' && <Badge variant="outline">Playground</Badge>}
              </>
            )}
            {(newerId !== null || olderId !== null) && (
              <div className="ml-auto flex items-center gap-1">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={newerId === null}
                  onClick={() => newerId && onStep(newerId)}
                  aria-label="Newer request"
                  title="Newer request"
                >
                  <ChevronUp />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={olderId === null}
                  onClick={() => olderId && onStep(olderId)}
                  aria-label="Older request"
                  title="Older request"
                >
                  <ChevronDown />
                </Button>
              </div>
            )}
          </div>
          <SheetDescription className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            {head ? (
              <>
                <span>{formatDateTime(head.created_at)}</span>
                <span aria-hidden="true">·</span>
                <span className="truncate">
                  {head.channel_name}
                  {head.provider_name ? ` → ${head.provider_name}` : ''}
                </span>
              </>
            ) : (
              <span>One request from the audit log</span>
            )}
          </SheetDescription>
          {shown && isUuid(shown) && (
            <div className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
              <span className="shrink-0">Request id</span>
              <code className="truncate">{shown}</code>
              <CopyButton value={shown} label="Copy request id" size="icon-xs" />
            </div>
          )}
        </SheetHeader>

        {detail ? (
          <RecordTabs detail={detail} tab={tab} onTabChange={setTab} />
        ) : (
          shown !== null && (
            <Missing
              id={shown}
              error={record.isError ? record.error : null}
              waiting={record.failureCount > 0}
              onRetry={() => void record.refetch()}
            />
          )
        )}
      </SheetContent>
    </Sheet>
  )
}
