import { useQuery } from '@tanstack/react-query'
import { ListTree, MessagesSquare, RotateCcw, TriangleAlert } from 'lucide-react'
import { useEffect, useRef } from 'react'

import { CopyButton } from '@/components/copy-button'
import { errorDetail, errorKindLabel } from '@/components/status'
import { Button } from '@/components/ui/button'
import { formatDuration, formatInteger } from '@/lib/format'
import { logDetailQuery } from '@/lib/log-detail'
import { cn } from '@/lib/utils'

import { INJECTION_MODES } from '../channels/draft'
import { isRecorded, type Exchange } from './client'

export type Turn =
  | { id: string; role: 'user'; content: string }
  | { id: string; role: 'assistant'; exchangeKey: string }

interface TranscriptProps {
  turns: readonly Turn[]
  exchangeOf: (key: string) => Exchange | undefined
  /** The client's own system message, shown so the transcript says everything that is sent. */
  system: string
  selectedKey: string | null
  onInspect: (key: string) => void
  /** Asks again for the last answer; absent while a request is in flight. */
  onRegenerate?: () => void
}

export function Transcript({ turns, exchangeOf, system, selectedKey, onInspect, onRegenerate }: TranscriptProps) {
  const scroller = useRef<HTMLDivElement>(null)
  const content = useRef<HTMLDivElement>(null)
  // Follow the conversation as it grows, unless the reader has scrolled up to look at something.
  const following = useRef(true)
  const empty = turns.length === 0

  // The conversation grows for more reasons than new text: an error replaces
  // the waiting dots, and the line of facts under an answer arrives with its
  // trace. Watching the height covers all of them.
  useEffect(() => {
    const element = scroller.current
    const inner = content.current
    if (!element || !inner) return
    const follow = () => {
      if (following.current) element.scrollTop = element.scrollHeight
    }
    follow()
    const observer = new ResizeObserver(follow)
    observer.observe(inner)
    return () => observer.disconnect()
  }, [empty])

  // Sending a message always brings the reader back to the end.
  useEffect(() => {
    following.current = true
    const element = scroller.current
    if (element) element.scrollTop = element.scrollHeight
  }, [turns.length])

  if (turns.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
        <span className="flex size-10 items-center justify-center rounded-lg bg-muted text-muted-foreground">
          <MessagesSquare className="size-5" aria-hidden="true" />
        </span>
        <div>
          <p className="text-sm font-medium">Send a message through the gateway</p>
          <p className="mx-auto mt-1 max-w-sm text-sm text-muted-foreground">
            The request takes the same path a client’s would: the channel’s prompt is injected, a route is chosen, and
            the result is written to the audit log.
          </p>
        </div>
      </div>
    )
  }

  const lastAssistant = [...turns].reverse().find((turn) => turn.role === 'assistant')

  return (
    <div
      ref={scroller}
      // Jumps, not glides: part-way through a glide the position looks like a reader who has scrolled away.
      className="flex-1 overflow-y-auto"
      onScroll={(event) => {
        const element = event.currentTarget
        following.current = element.scrollHeight - element.scrollTop - element.clientHeight < 96
      }}
    >
      <div
        ref={content}
        className="mx-auto flex w-full max-w-3xl flex-col gap-5 p-4 sm:p-5"
        role="log"
        aria-label="Conversation"
      >
        {system.trim() !== '' && (
          <p className="rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
            <span className="font-medium text-foreground">Client system message: </span>
            <span className="break-words whitespace-pre-wrap">{system.trim()}</span>
          </p>
        )}
        {turns.map((turn) =>
          turn.role === 'user' ? (
            <div key={turn.id} className="flex justify-end">
              <div className="max-w-[85%] rounded-2xl rounded-br-md bg-secondary px-3.5 py-2 text-sm break-words whitespace-pre-wrap">
                <span className="sr-only">You: </span>
                {turn.content}
              </div>
            </div>
          ) : (
            <Answer
              key={turn.id}
              exchange={exchangeOf(turn.exchangeKey)}
              selected={selectedKey === turn.exchangeKey}
              onInspect={() => onInspect(turn.exchangeKey)}
              onRegenerate={turn.id === lastAssistant?.id ? onRegenerate : undefined}
            />
          ),
        )}
      </div>
    </div>
  )
}

interface AnswerProps {
  exchange: Exchange | undefined
  selected: boolean
  onInspect: () => void
  onRegenerate?: () => void
}

function Answer({ exchange, selected, onInspect, onRegenerate }: AnswerProps) {
  const finished = exchange !== undefined && exchange.state !== 'running'
  const trace = useQuery(logDetailQuery(exchange?.requestId ?? null, finished && isRecorded(exchange)))
  if (!exchange) return null

  const detail = trace.data
  const errorLabel = errorKindLabel(detail?.error_kind ?? exchange.errorCode) ?? 'Request failed'
  const errorText = errorDetail(errorLabel, exchange.error)
  const provider = detail?.provider_name ?? exchange.provider
  const model = detail?.model_used ?? exchange.model
  const attempts = detail?.attempt_count ?? exchange.attempts
  const usage =
    detail && detail.prompt_tokens !== null && detail.completion_tokens !== null
      ? { prompt: detail.prompt_tokens, completion: detail.completion_tokens }
      : exchange.usage
  const waiting = exchange.state === 'running' && exchange.text === '' && exchange.reasoning === ''

  const facts: string[] = []
  if (exchange.streamed && exchange.ttftMs !== null) facts.push(`first token ${formatDuration(exchange.ttftMs)}`)
  if (exchange.latencyMs !== null) facts.push(`total ${formatDuration(exchange.latencyMs)}`)
  if (usage) facts.push(`${formatInteger(usage.prompt)} in, ${formatInteger(usage.completion)} out`)
  if (attempts !== null && attempts > 1) facts.push(`${attempts} attempts`)
  if (detail) facts.push(detail.injection_mode ? INJECTION_MODES[detail.injection_mode].applied : 'no prompt injected')

  return (
    <div className="flex flex-col gap-2">
      <span className="sr-only">Answer: </span>
      {exchange.reasoning && (
        <details className="group rounded-lg border bg-muted/30 text-xs text-muted-foreground">
          <summary className="cursor-pointer px-3 py-1.5 font-medium outline-none select-none focus-visible:ring-2 focus-visible:ring-ring">
            Reasoning
          </summary>
          <p className="border-t px-3 py-2 break-words whitespace-pre-wrap">{exchange.reasoning}</p>
        </details>
      )}

      {waiting ? (
        <div className="flex h-6 items-center gap-1" role="status" aria-label="Waiting for the first token">
          {[0, 1, 2].map((dot) => (
            <span
              key={dot}
              className="size-1.5 animate-pulse-dot rounded-full bg-muted-foreground"
              style={{ animationDelay: `${dot * 180}ms` }}
            />
          ))}
        </div>
      ) : (
        exchange.text !== '' && (
          <div className="text-sm leading-relaxed break-words whitespace-pre-wrap">
            {exchange.text}
            {exchange.state === 'running' && (
              <span className="ml-0.5 inline-block h-4 w-1.5 animate-pulse-dot bg-foreground align-text-bottom" aria-hidden="true" />
            )}
          </div>
        )
      )}

      {exchange.state === 'done' && exchange.text === '' && exchange.reasoning === '' && (
        <p className="text-sm text-muted-foreground">
          The provider returned no text{exchange.finishReason ? ` (finish reason: ${exchange.finishReason})` : ''}.
        </p>
      )}
      {exchange.state === 'stopped' && <p className="text-xs text-muted-foreground">Stopped by you.</p>}
      {exchange.state === 'failed' && (
        <div className="flex items-start gap-2 rounded-lg border border-critical/30 bg-critical/10 px-3 py-2 text-sm" role="alert">
          <TriangleAlert className="mt-0.5 size-4 shrink-0 text-critical-ink" aria-hidden="true" />
          <div className="min-w-0">
            <p className="font-medium">
              {exchange.status !== null ? `${exchange.status} · ` : ''}
              {errorLabel}
            </p>
            {errorText && <p className="break-words text-muted-foreground">{errorText}</p>}
          </div>
        </div>
      )}

      {finished && (
        <div
          className={cn(
            '-mx-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 rounded-md px-1.5 py-1 text-xs text-muted-foreground',
            selected && 'bg-muted/60',
          )}
        >
          {provider ? (
            <span className="flex min-w-0 items-baseline gap-1.5">
              <span className="font-medium text-foreground">{provider}</span>
              {model && <span className="max-w-56 truncate font-mono text-[0.6875rem]">{model}</span>}
            </span>
          ) : (
            exchange.state === 'done' && isRecorded(exchange) && <span>Looking up the route…</span>
          )}
          {facts.length > 0 && <span className="tabular-nums">{facts.join(' · ')}</span>}
          <span className="ml-auto flex shrink-0 items-center gap-0.5">
            {exchange.text !== '' && <CopyButton value={exchange.text} label="Copy the answer" size="icon-xs" />}
            {onRegenerate && (
              <Button type="button" variant="ghost" size="icon-xs" onClick={onRegenerate} aria-label="Ask again" title="Ask again">
                <RotateCcw />
              </Button>
            )}
            <Button type="button" variant="ghost" size="xs" onClick={onInspect} aria-pressed={selected}>
              <ListTree data-icon="inline-start" />
              Trace
            </Button>
          </span>
        </div>
      )}
    </div>
  )
}
