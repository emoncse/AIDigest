import { ArrowDown, Ban } from 'lucide-react'
import { useId } from 'react'

import { CodeEditor } from '@/components/code/code-editor'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { estimateTokens, formatInteger } from '@/lib/format'
import type { InjectionMode } from '@/lib/types'
import { cn } from '@/lib/utils'

import { INJECTION_MODES } from './draft'

interface PromptSectionProps {
  prompt: string
  mode: InjectionMode
  modes: readonly InjectionMode[]
  onPromptChange: (prompt: string) => void
  onModeChange: (mode: InjectionMode) => void
  error?: string
}

/** The channel's system prompt and how it meets the system prompt a client sends. */
export function PromptSection({ prompt, mode, modes, onPromptChange, onModeChange, error }: PromptSectionProps) {
  const labelId = useId()
  const helpId = useId()
  const blank = prompt.trim() === ''

  return (
    <div className="grid gap-5 lg:grid-cols-[minmax(0,1fr)_17rem]">
      <div className="flex min-w-0 flex-col gap-2">
        <div className="flex items-baseline justify-between gap-3">
          <span id={labelId} className="text-sm font-medium">
            Prompt
          </span>
          <span className="text-xs text-muted-foreground tabular-nums">
            {formatInteger(prompt.length)} characters
            <span aria-hidden="true"> · </span>about {formatInteger(estimateTokens(prompt))} tokens
          </span>
        </div>
        <CodeEditor
          value={prompt}
          onChange={onPromptChange}
          labelledBy={labelId}
          describedBy={helpId}
          invalid={!!error}
          placeholder="You are a support assistant for Acme. Answer briefly and never discuss pricing."
        />
        {error ? (
          <p className="text-sm text-destructive" role="alert">
            {error}
          </p>
        ) : (
          <p id={helpId} className="text-xs text-muted-foreground">
            Applied to every request on this channel before it is sent upstream. Leave it empty to send requests through
            untouched. Markdown is highlighted; Ctrl/Cmd+F searches.
          </p>
        )}
      </div>

      <div className="flex flex-col gap-3">
        <div className="flex flex-col gap-2">
          <span className="text-sm font-medium" id={`${labelId}-mode`}>
            When the client sends its own
          </span>
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={mode}
            onValueChange={(value) => value && onModeChange(value as InjectionMode)}
            aria-labelledby={`${labelId}-mode`}
            className="w-full"
          >
            {modes.map((option) => (
              <ToggleGroupItem key={option} value={option} className="flex-1">
                {INJECTION_MODES[option].label}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        </div>

        <figure className={cn('flex flex-col gap-1.5', blank && 'opacity-60')}>
          <figcaption className="text-xs text-muted-foreground">The system message the provider receives</figcaption>
          <div className="flex flex-col gap-1 rounded-lg border bg-muted/30 p-2">
            {mode === 'append' ? (
              <>
                <Block kind="client" />
                <Joint />
                <Block kind="channel" />
              </>
            ) : mode === 'prepend' ? (
              <>
                <Block kind="channel" />
                <Joint />
                <Block kind="client" />
              </>
            ) : (
              <>
                <Block kind="channel" />
                <Block kind="client" dropped />
              </>
            )}
          </div>
        </figure>

        <p className="text-xs text-muted-foreground">
          {blank
            ? 'With no prompt set, nothing is injected and the client’s system message passes through as sent.'
            : mode === 'override'
              ? 'Every system message the client sends is removed. Only this prompt reaches the provider.'
              : 'The two are joined into one system message, separated by a blank line, so providers that accept only one are not upset. If the client sends none, this prompt is the system message.'}
        </p>
      </div>
    </div>
  )
}

function Block({ kind, dropped = false }: { kind: 'channel' | 'client'; dropped?: boolean }) {
  return (
    <div
      className={cn(
        'flex items-center gap-2 rounded-md border px-2.5 py-1.5 text-xs',
        kind === 'channel' ? 'border-brand/40 bg-brand/10 font-medium' : 'bg-background',
        dropped && 'border-dashed text-muted-foreground line-through',
      )}
    >
      {dropped && <Ban className="size-3.5 shrink-0 no-underline" aria-hidden="true" />}
      {kind === 'channel' ? 'This channel’s prompt' : 'The client’s system message'}
      {dropped && <span className="sr-only"> (removed)</span>}
    </div>
  )
}

function Joint() {
  return (
    <div className="flex items-center gap-1.5 pl-2.5 text-[0.6875rem] text-muted-foreground" aria-hidden="true">
      <ArrowDown className="size-3" />
      blank line
    </div>
  )
}
