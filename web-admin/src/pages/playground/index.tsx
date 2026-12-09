import { ArrowUp, Eraser, Square } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useSearchParams } from 'react-router'

import { PageHeader } from '@/components/page'
import { ErrorState, LoadingState } from '@/components/query-state'
import { Button } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { useChannels } from '@/hooks/use-channels'
import { useProviders } from '@/hooks/use-providers'
import { takeHandedOffKey } from '@/lib/handoff'
import type { Channel } from '@/lib/types'

import { runChat, type ChatBody, type Exchange, type Target, type WireMessage } from './client'
import { RoutingCheck } from './routing-check'
import { SetupPanel, settingsProblems, type Settings } from './setup-panel'
import { TracePanel } from './trace'
import { Transcript, type Turn } from './transcript'

/** A request of this session, and which channel (or key) it was sent to. */
interface Entry {
  exchange: Exchange
  scope: string
}

let turnSequence = 0
function turnId(): string {
  turnSequence += 1
  return `t${turnSequence}`
}

export default function PlaygroundPage() {
  const channels = useChannels()
  const providers = useProviders()
  const [params, setParams] = useSearchParams()

  const [settings, setSettings] = useState<Settings>(() => ({
    mode: 'channel',
    channelId: params.get('channel') ?? '',
    apiKey: '',
    model: '',
    stream: true,
    temperature: '',
    maxTokens: '',
    system: '',
  }))
  const [turns, setTurns] = useState<Turn[]>([])
  const [entries, setEntries] = useState<Entry[]>([])
  const [selected, setSelected] = useState<string | null>(null)
  const [draft, setDraft] = useState('')
  const [running, setRunning] = useState(false)
  const [repeat, setRepeat] = useState<{ done: number; total: number } | null>(null)
  const [tab, setTab] = useState('setup')
  // The request most recently sent from the composer: what a repeat run sends again.
  const [lastBody, setLastBody] = useState<ChatBody | null>(null)

  const abort = useRef<AbortController | null>(null)
  const composer = useRef<HTMLTextAreaElement>(null)

  // A key revealed a moment ago in the channel editor arrives here once, in memory.
  useEffect(() => {
    const handed = takeHandedOffKey()
    if (handed) setSettings((current) => ({ ...current, mode: 'key', apiKey: handed.key, channelId: handed.channelId }))
  }, [])

  // Leaving the page abandons whatever is in flight; the gateway records it as a client disconnect.
  useEffect(() => () => abort.current?.abort(), [])

  // With nothing chosen and channels to choose from, start on the first enabled one.
  const list = channels.data
  useEffect(() => {
    if (!list || list.length === 0) return
    setSettings((current) => {
      if (current.channelId !== '' && list.some((channel) => channel.id === current.channelId)) return current
      const first = list.find((channel) => channel.enabled) ?? list[0]
      return first ? { ...current, channelId: first.id } : current
    })
  }, [list])

  const change = useCallback(
    (patch: Partial<Settings>) => {
      setSettings((current) => ({ ...current, ...patch }))
      if (patch.channelId !== undefined) {
        // Keep the choice across a reload. Never the key: that must not reach the address bar.
        setParams(
          (previous) => {
            const next = new URLSearchParams(previous)
            next.set('channel', patch.channelId ?? '')
            return next
          },
          { replace: true },
        )
      }
    },
    [setParams],
  )

  // The channel the current target resolves to. A key is matched by its visible prefix.
  const channel: Channel | null = useMemo(() => {
    if (!list) return null
    if (settings.mode === 'channel') return list.find((candidate) => candidate.id === settings.channelId) ?? null
    if (settings.apiKey === '') return null
    return list.find((candidate) => settings.apiKey.startsWith(candidate.key_prefix)) ?? null
  }, [list, settings.mode, settings.channelId, settings.apiKey])

  const target: Target | null =
    settings.mode === 'channel'
      ? settings.channelId
        ? { kind: 'channel', channelId: settings.channelId }
        : null
      : settings.apiKey
        ? { kind: 'key', apiKey: settings.apiKey }
        : null
  // Requests are counted per channel: the same channel is the same router, however it is called.
  const scope = channel?.id ?? (settings.mode === 'key' ? `key:${settings.apiKey.slice(0, 16)}` : '')

  const problems = settingsProblems(settings, channel)
  const blocked = Object.keys(problems).length > 0
  const busy = running || repeat !== null

  const exchanges = useMemo(() => new Map(entries.map((entry) => [entry.exchange.key, entry.exchange])), [entries])
  const exchangeOf = useCallback((key: string) => exchanges.get(key), [exchanges])
  const scoped = useMemo(
    () => entries.filter((entry) => entry.scope === scope).map((entry) => entry.exchange),
    [entries, scope],
  )

  const put = useCallback((exchange: Exchange, entryScope: string) => {
    setEntries((current) => {
      const index = current.findIndex((entry) => entry.exchange.key === exchange.key)
      if (index === -1) return [...current, { exchange, scope: entryScope }]
      const next = [...current]
      next[index] = { exchange, scope: entryScope }
      return next
    })
  }, [])

  function buildBody(history: readonly Turn[]): ChatBody {
    const messages: WireMessage[] = []
    if (settings.system.trim() !== '') messages.push({ role: 'system', content: settings.system })
    for (const turn of history) {
      if (turn.role === 'user') {
        messages.push({ role: 'user', content: turn.content })
        continue
      }
      // A failed answer is not part of the conversation; a stopped one is, as far as it got.
      const answer = exchanges.get(turn.exchangeKey)
      if (answer && answer.state !== 'failed' && answer.text !== '') {
        messages.push({ role: 'assistant', content: answer.text })
      }
    }
    const body: ChatBody = { messages, stream: settings.stream }
    if (settings.model.trim() !== '') body.model = settings.model.trim()
    // Ask for the usage chunk, so a stream reports its token counts too.
    if (settings.stream) body.stream_options = { include_usage: true }
    if (settings.temperature.trim() !== '') body.temperature = Number(settings.temperature)
    if (settings.maxTokens.trim() !== '') body.max_tokens = Number(settings.maxTokens)
    return body
  }

  /** Sends `body`, showing the answer as the turn after `history`. */
  async function dispatch(sendTo: Target, body: ChatBody, history: Turn[]) {
    const controller = new AbortController()
    abort.current = controller
    setLastBody(body)
    setRunning(true)

    const entryScope = scope
    let shown = false
    let frame = 0
    let latest: Exchange | null = null
    const paint = () => {
      frame = 0
      if (latest) put({ ...latest }, entryScope)
    }

    const exchange = await runChat({
      target: sendTo,
      body,
      signal: controller.signal,
      onProgress: (current) => {
        latest = current
        if (!shown) {
          shown = true
          put({ ...current }, entryScope)
          setTurns([...history, { id: turnId(), role: 'assistant', exchangeKey: current.key }])
          setSelected(current.key)
          return
        }
        // Tokens can arrive faster than the screen refreshes: paint once per frame.
        if (frame === 0) frame = requestAnimationFrame(paint)
      },
    })
    if (frame !== 0) cancelAnimationFrame(frame)
    put({ ...exchange }, entryScope)
    if (abort.current === controller) abort.current = null
    setRunning(false)
  }

  function send() {
    const text = draft.trim()
    if (!target || busy || blocked || text === '') return
    const history: Turn[] = [...turns, { id: turnId(), role: 'user', content: text }]
    setTurns(history)
    setDraft('')
    void dispatch(target, buildBody(history), history)
  }

  function regenerate() {
    if (!target || busy || blocked) return
    const index = turns.findLastIndex((turn) => turn.role === 'assistant')
    if (index === -1) return
    const history = turns.slice(0, index)
    setTurns(history)
    void dispatch(target, buildBody(history), history)
  }

  async function runRepeat(times: number) {
    const body = lastBody
    if (!target || busy || !body) return
    const controller = new AbortController()
    abort.current = controller
    const entryScope = scope
    // The same request, but answered in one piece: nothing is being read as it arrives.
    const { stream_options: _streaming, ...plain } = body
    setRepeat({ done: 0, total: times })
    for (let sent = 0; sent < times && !controller.signal.aborted; sent++) {
      const exchange = await runChat({ target, body: { ...plain, stream: false }, signal: controller.signal })
      put({ ...exchange }, entryScope)
      setRepeat({ done: sent + 1, total: times })
      // A refused key or a missing channel will not get better by asking again.
      if (exchange.status === 401 || exchange.status === 403 || exchange.status === 404) break
    }
    if (abort.current === controller) abort.current = null
    setRepeat(null)
  }

  function stop() {
    abort.current?.abort()
  }

  function reset() {
    stop()
    setTurns([])
    setEntries([])
    setSelected(null)
    setLastBody(null)
    composer.current?.focus()
  }

  function inspect(key: string) {
    setSelected(key)
    setTab('trace')
  }

  const header = (
    <PageHeader
      title="Playground"
      description="Real requests, through a channel, with the route they took"
      actions={
        <Button variant="outline" onClick={reset} disabled={turns.length === 0 && entries.length === 0}>
          <Eraser data-icon="inline-start" />
          New session
        </Button>
      }
    />
  )

  if (channels.isPending || providers.isPending) {
    return (
      <>
        {header}
        <LoadingState label="Loading channels…" />
      </>
    )
  }
  const failure = channels.error ?? providers.error
  if (failure || !channels.data || !providers.data) {
    return (
      <>
        {header}
        <div className="p-3 sm:p-5">
          <ErrorState
            error={failure}
            title="Could not load the playground"
            onRetry={() => {
              void channels.refetch()
              void providers.refetch()
            }}
          />
        </div>
      </>
    )
  }

  const selectedExchange = selected ? (exchanges.get(selected) ?? null) : null
  const hint = !target
    ? settings.mode === 'channel'
      ? channels.data.length === 0
        ? 'Create a channel first.'
        : 'Choose a channel in Setup.'
      : 'Enter a channel API key in Setup.'
    : blocked
      ? problems.model && Object.keys(problems).length === 1
        ? 'Name a model in Setup: this channel’s routes do not pin one.'
        : 'Fix the highlighted settings in Setup.'
      : 'Enter to send · Shift+Enter for a new line'

  return (
    <>
      {header}
      {/* On wide screens the two panels fill the viewport and scroll inside. The
          height has to be the grid's own (flex-none), with a row that cannot
          outgrow it: as a growing flex item it would be sized by its content. */}
      <div className="grid flex-1 gap-4 p-3 sm:p-5 lg:h-[calc(100svh-3.5rem)] lg:flex-none lg:grid-cols-[minmax(0,1fr)_26rem] lg:grid-rows-[minmax(0,1fr)] lg:overflow-hidden">
        <section
          aria-label="Conversation"
          className="flex h-[70svh] min-h-96 flex-col overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10 lg:h-auto lg:min-h-0"
        >
          <Transcript
            turns={turns}
            exchangeOf={exchangeOf}
            system={settings.system}
            selectedKey={selected}
            onInspect={inspect}
            onRegenerate={busy || !target || blocked ? undefined : regenerate}
          />
          <form
            className="border-t p-3"
            onSubmit={(event) => {
              event.preventDefault()
              send()
            }}
          >
            <div className="mx-auto flex w-full max-w-3xl flex-col gap-2">
              <Textarea
                ref={composer}
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault()
                    send()
                  }
                }}
                placeholder={channel ? `Message ${channel.name}…` : 'Message the gateway…'}
                rows={2}
                className="max-h-48 min-h-14 resize-none"
                aria-label="Your message"
              />
              <div className="flex items-center justify-between gap-3">
                <p className="min-w-0 truncate text-xs text-muted-foreground">{hint}</p>
                {running ? (
                  <Button type="button" variant="outline" onClick={stop}>
                    <Square data-icon="inline-start" />
                    Stop
                  </Button>
                ) : (
                  <Button type="submit" disabled={!target || busy || blocked || draft.trim() === ''}>
                    <ArrowUp data-icon="inline-start" />
                    Send
                  </Button>
                )}
              </div>
            </div>
          </form>
        </section>

        <aside
          aria-label="Request setup and results"
          className="flex min-h-0 flex-col overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10"
        >
          <Tabs value={tab} onValueChange={setTab} className="min-h-0 flex-1 gap-0">
            <div className="border-b px-3 pt-2">
              <TabsList variant="line" className="w-full justify-start">
                <TabsTrigger value="setup" className="flex-none px-2">
                  Setup
                </TabsTrigger>
                <TabsTrigger value="trace" className="flex-none px-2">
                  Trace
                </TabsTrigger>
                <TabsTrigger value="routing" className="flex-none px-2">
                  Routing check
                  {scoped.length > 0 && (
                    <span className="ml-0.5 text-xs text-muted-foreground tabular-nums">{scoped.length}</span>
                  )}
                </TabsTrigger>
              </TabsList>
            </div>
            <TabsContent value="setup" className="min-h-0 overflow-y-auto p-4">
              <SetupPanel
                settings={settings}
                onChange={change}
                channels={channels.data}
                channel={channel}
                problems={problems}
                disabled={busy}
              />
            </TabsContent>
            <TabsContent value="trace" className="min-h-0 overflow-y-auto p-4">
              <TracePanel exchange={selectedExchange} />
            </TabsContent>
            <TabsContent value="routing" className="min-h-0 overflow-y-auto p-4">
              <RoutingCheck
                entries={scoped}
                channel={channel}
                providers={providers.data}
                selectedKey={selected}
                onSelect={inspect}
                repeat={repeat}
                canRepeat={!busy && target !== null && lastBody !== null}
                onRepeat={(times) => void runRepeat(times)}
                onStop={stop}
              />
            </TabsContent>
          </Tabs>
        </aside>
      </div>
    </>
  )
}
