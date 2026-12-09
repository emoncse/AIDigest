import { Columns2, Info, Rows2, TriangleAlert, WrapText } from 'lucide-react'
import { useMemo } from 'react'

import { CodeView } from '@/components/code/code-view'
import { DiffView } from '@/components/code/diff-view'
import { prettyJson, readStoredBody, type StoredBody } from '@/components/code/json'
import { CopyButton } from '@/components/copy-button'
import { Toggle } from '@/components/ui/toggle'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { formatBytes } from '@/lib/format'

export type DiffLayout = 'split' | 'unified'

/** Where a payload would be, when there is none to show. */
function Blank({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex flex-1 items-center justify-center p-10">
      <p className="max-w-md text-center text-sm text-balance text-muted-foreground">{children}</p>
    </div>
  )
}

function Notice({ children }: { children: React.ReactNode }) {
  return (
    <p className="flex items-start gap-2 border-b bg-warning/10 px-4 py-2 text-xs">
      <TriangleAlert aria-hidden="true" className="mt-px size-3.5 shrink-0 text-warning-ink" />
      <span>{children}</span>
    </p>
  )
}

function Toolbar({ caption, children }: { caption: React.ReactNode; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b px-4 py-2">
      <p className="min-w-0 flex-1 basis-56 text-xs text-muted-foreground">{caption}</p>
      <div className="flex shrink-0 items-center gap-1.5">{children}</div>
    </div>
  )
}

/** Why the keys may not be in the order the sender wrote them. */
function KeyOrderHint() {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label="About the order of keys"
          className="flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Info aria-hidden="true" className="size-3.5" />
        </button>
      </TooltipTrigger>
      <TooltipContent side="bottom" className="max-w-64">
        The database stores JSON without the sender’s key order. Keys are shown in a conventional reading order; every
        value is exactly as stored.
      </TooltipContent>
    </Tooltip>
  )
}

function bodyText(stored: StoredBody): string {
  switch (stored.kind) {
    case 'stored':
      return prettyJson(stored.value)
    case 'truncated':
      return stored.preview
    case 'invalid':
      return stored.raw
    case 'absent':
      return ''
  }
}

interface PayloadPanelProps {
  /** The body as the audit log returned it. */
  body: unknown
  /** Names the viewer: "Client request". */
  label: string
  /** One line on what this payload is. */
  caption: React.ReactNode
  /** Said in place of the viewer when nothing was recorded. */
  absent: React.ReactNode
  /** The gateway's size limit for stored bodies. */
  limitBytes: number | null
  wrap: boolean
  onWrapChange: (wrap: boolean) => void
}

/** One recorded payload: JSON when it was stored whole, text when only a part or a non-JSON body was kept. */
export function PayloadPanel({ body, label, caption, absent, limitBytes, wrap, onWrapChange }: PayloadPanelProps) {
  const stored = useMemo(() => readStoredBody(body), [body])
  const text = useMemo(() => bodyText(stored), [stored])

  if (stored.kind === 'absent') return <Blank>{absent}</Blank>

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <Toolbar caption={caption}>
        {stored.kind === 'stored' && <KeyOrderHint />}
        <Toggle
          size="sm"
          pressed={wrap}
          onPressedChange={onWrapChange}
          aria-label="Wrap long lines"
          title="Wrap long lines"
        >
          <WrapText />
        </Toggle>
        <CopyButton
          value={text}
          label={stored.kind === 'stored' ? 'Copy JSON' : 'Copy text'}
          showLabel
          variant="outline"
        />
      </Toolbar>
      {stored.kind === 'truncated' && (
        <Notice>
          This body was {formatBytes(stored.bytes)}
          {limitBytes !== null && `, over the ${formatBytes(limitBytes)} the gateway stores per body`}. Only the
          beginning was kept, so it is shown as text and stops mid-way.
        </Notice>
      )}
      {stored.kind === 'invalid' && <Notice>This body was not valid JSON. It is shown as it arrived.</Notice>}
      <CodeView
        text={text}
        label={label}
        language={stored.kind === 'stored' ? 'json' : 'text'}
        wrap={wrap}
        className="flex-1"
      />
    </div>
  )
}

function Swatch({ color, children }: { color: string; children: React.ReactNode }) {
  return (
    <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
      <span aria-hidden="true" className="size-2.5 rounded-xs" style={{ backgroundColor: `var(${color})` }} />
      {children}
    </span>
  )
}

function whyNoDiff(request: StoredBody, upstream: StoredBody): string {
  if (upstream.kind === 'absent') {
    return 'Nothing was sent to a provider for this request, so there is nothing to compare the client’s request with.'
  }
  if (request.kind === 'absent') return 'The client’s request body was not recorded, so there is nothing to compare.'
  return 'One of the two bodies was not stored as whole JSON (it was too large, or was not JSON), so they cannot be compared line by line. Each is on its own tab.'
}

interface DiffPanelProps {
  /** What the client sent. */
  request: unknown
  /** What the gateway sent upstream. */
  upstream: unknown
  /** Who the upstream request went to: "OpenRouter". */
  target: string | null
  layout: DiffLayout
  onLayoutChange: (layout: DiffLayout) => void
}

/** The client's request beside what the gateway made of it: the injected prompt, the route's model, the vendor's format. */
export function DiffPanel({ request, upstream, target, layout, onLayoutChange }: DiffPanelProps) {
  const before = useMemo(() => readStoredBody(request), [request])
  const after = useMemo(() => readStoredBody(upstream), [upstream])
  const texts = useMemo(
    () =>
      before.kind === 'stored' && after.kind === 'stored'
        ? { before: prettyJson(before.value), after: prettyJson(after.value) }
        : null,
    [before, after],
  )

  if (!texts) return <Blank>{whyNoDiff(before, after)}</Blank>
  if (texts.before === texts.after) {
    return <Blank>The gateway sent this request upstream exactly as the client wrote it: nothing was added or changed.</Blank>
  }

  const sentTo = target ? `Sent to ${target}` : 'Sent upstream'
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <Toolbar
        caption={
          <span className="flex flex-wrap items-center gap-x-4 gap-y-1">
            <Swatch color="--code-removed-strong">Only in the client’s request</Swatch>
            <Swatch color="--code-added-strong">Only in what went upstream</Swatch>
          </span>
        }
      >
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={layout}
          onValueChange={(value) => value && onLayoutChange(value as DiffLayout)}
          aria-label="Diff layout"
        >
          <ToggleGroupItem value="split">
            <Columns2 data-icon="inline-start" />
            Side by side
          </ToggleGroupItem>
          <ToggleGroupItem value="unified">
            <Rows2 data-icon="inline-start" />
            Inline
          </ToggleGroupItem>
        </ToggleGroup>
      </Toolbar>
      {layout === 'split' && (
        <div className="grid grid-cols-2 border-b text-xs font-medium text-muted-foreground" aria-hidden="true">
          <span className="px-4 py-1.5">Client request</span>
          <span className="border-l px-4 py-1.5">{sentTo}</span>
        </div>
      )}
      <DiffView
        before={texts.before}
        after={texts.after}
        beforeLabel="Client request"
        afterLabel={sentTo}
        layout={layout}
        className="flex-1"
      />
    </div>
  )
}
