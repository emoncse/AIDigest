import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Ellipsis, FlaskConical, KeyRound, RotateCcw, ScrollText, Trash2, TriangleAlert } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Link, useBlocker, useNavigate, useParams } from 'react-router'
import { toast } from 'sonner'

import { ConfirmDialog } from '@/components/confirm-dialog'
import { CopyButton } from '@/components/copy-button'
import { PageBody, PageHeader } from '@/components/page'
import { ErrorState, LoadingState } from '@/components/query-state'
import { RelativeTime } from '@/components/relative-time'
import { Alert, AlertAction, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { InputGroup, InputGroupAddon, InputGroupInput } from '@/components/ui/input-group'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { useMeta } from '@/hooks/use-meta'
import { useProviderColors, useProviders } from '@/hooks/use-providers'
import { api, ApiError, errorMessage, fieldMessage, sentence, type FieldErrors } from '@/lib/api'
import { handOffKey } from '@/lib/handoff'
import { keys } from '@/lib/query'
import type { Channel, ChannelInput, ChannelWithKey, Meta, Provider } from '@/lib/types'

import {
  draftFromChannel,
  draftToInput,
  fingerprint,
  hasProblems,
  newDraft,
  validateDraft,
  type ChannelDraft,
} from './draft'
import { KeyDialog, type RevealedKey } from './key-dialog'
import { PromptSection } from './prompt-section'
import { RoutingSection } from './routing-section'

const BACK = { to: '/channels', label: 'Back to channels' }

export default function ChannelEditorPage() {
  const { id } = useParams()
  const meta = useMeta()
  const providers = useProviders()
  const channel = useQuery({
    queryKey: keys.channel(id ?? ''),
    queryFn: ({ signal }) => api.channels.get(id ?? '', signal),
    enabled: id !== undefined,
  })

  const failure = meta.error ?? providers.error ?? (id !== undefined ? channel.error : null)
  if (failure) {
    const missing = failure instanceof ApiError && failure.status === 404
    return (
      <>
        <PageHeader title={id ? 'Channel' : 'New channel'} back={BACK} />
        <PageBody>
          <ErrorState
            title={missing ? 'This channel does not exist' : 'Could not load this channel'}
            error={missing ? new Error('It may have been deleted. Go back to the list to see what is there.') : failure}
            onRetry={
              missing
                ? undefined
                : () => {
                    void meta.refetch()
                    void providers.refetch()
                    if (id !== undefined) void channel.refetch()
                  }
            }
          />
        </PageBody>
      </>
    )
  }

  if (!meta.data || !providers.data || (id !== undefined && !channel.data)) {
    return (
      <>
        <PageHeader title={id ? 'Channel' : 'New channel'} back={BACK} />
        <LoadingState label="Loading the channel…" />
      </>
    )
  }

  return (
    <ChannelForm
      // A fresh form for each channel, so one never shows another's draft.
      key={id ?? 'new'}
      channel={id !== undefined ? (channel.data ?? null) : null}
      meta={meta.data}
      providers={providers.data}
    />
  )
}

interface ChannelFormProps {
  /** The channel as saved; null when creating one. */
  channel: Channel | null
  meta: Meta
  providers: Provider[]
}

function ChannelForm({ channel, meta, providers }: ChannelFormProps) {
  const client = useQueryClient()
  const navigate = useNavigate()
  const { slotOf } = useProviderColors()

  const [draft, setDraft] = useState<ChannelDraft>(() =>
    channel ? draftFromChannel(channel, slotOf) : newDraft(meta.limits.timeout_ms.default),
  )
  // What the draft looked like when it last matched the gateway.
  const [baseline, setBaseline] = useState(() => fingerprint(draft))
  const [attempted, setAttempted] = useState(false)
  const [serverFields, setServerFields] = useState<FieldErrors>({})
  const [formError, setFormError] = useState<string | null>(null)
  const [revealed, setRevealed] = useState<RevealedKey | null>(null)
  const [confirming, setConfirming] = useState<'regenerate' | 'delete' | null>(null)

  const current = useMemo(() => fingerprint(draft), [draft])
  const dirty = current !== baseline
  const server = useMemo(() => (channel ? fingerprint(draftFromChannel(channel, slotOf)) : null), [channel, slotOf])
  // The saved channel is no longer what this draft started from, and is not what the draft says either.
  const conflict = dirty && server !== null && server !== baseline && server !== current

  // Set just before a navigation the form itself starts (after a save or a
  // delete), so the unsaved-changes guard lets it through.
  const leaving = useRef(false)

  const adopt = useCallback(
    (next: Channel) => {
      const fresh = draftFromChannel(next, slotOf)
      setDraft(fresh)
      setBaseline(fingerprint(fresh))
      setAttempted(false)
      setServerFields({})
      setFormError(null)
    },
    [slotOf],
  )

  // The channel changed on the gateway (another tab, another operator). An
  // untouched form simply follows; one with edits keeps them and says so.
  useEffect(() => {
    if (!channel || server === null || server === baseline) return
    if (server === current) setBaseline(server)
    else if (!dirty) adopt(channel)
  }, [server, baseline, current, dirty, channel, adopt])

  const limits = useMemo(
    () => ({ timeoutMinMs: meta.limits.timeout_ms.min, timeoutMaxMs: meta.limits.timeout_ms.max }),
    [meta],
  )
  const problems = useMemo(() => validateDraft(draft, limits), [draft, limits])
  const shown = attempted ? problems : { fields: {}, routes: {} }

  function update(change: (draft: ChannelDraft) => ChannelDraft) {
    setDraft(change)
  }

  function set<Key extends keyof ChannelDraft>(key: Key, value: ChannelDraft[Key], field?: string) {
    setDraft((previous) => ({ ...previous, [key]: value }))
    if (field && field in serverFields) {
      setServerFields(({ [field]: _cleared, ...rest }) => rest)
    }
  }

  const save = useMutation({
    mutationFn: (input: ChannelInput): Promise<Channel | ChannelWithKey> =>
      channel ? api.channels.update(channel.id, input) : api.channels.create(input),
    onSuccess: (saved) => {
      // The key, when there is one, goes to the dialog and nowhere else.
      const { api_key: apiKey, ...stored } = saved as ChannelWithKey
      client.setQueryData(keys.channel(stored.id), stored)
      void client.invalidateQueries({ queryKey: keys.channels, exact: true })
      adopt(stored)
      if (apiKey) {
        setRevealed({ channelId: stored.id, channelName: stored.name, apiKey, reason: 'created' })
      } else {
        toast.success(`Saved ${stored.name}`)
      }
    },
    onError: (error) => {
      if (error instanceof ApiError && Object.keys(error.fields).length > 0) {
        setServerFields(error.fields)
        toast.error('The gateway did not accept this channel. See the highlighted fields.')
      } else {
        setFormError(errorMessage(error))
      }
    },
  })

  const regenerate = useMutation({
    mutationFn: (id: string) => api.channels.regenerateKey(id),
    onSuccess: ({ api_key: apiKey, ...stored }) => {
      client.setQueryData(keys.channel(stored.id), stored)
      void client.invalidateQueries({ queryKey: keys.channels, exact: true })
      setRevealed({ channelId: stored.id, channelName: stored.name, apiKey, reason: 'regenerated' })
    },
  })

  function submit() {
    setAttempted(true)
    setFormError(null)
    setServerFields({})
    if (hasProblems(problems)) {
      toast.error('Some fields need attention before this can be saved.')
      return
    }
    save.mutate(draftToInput(draft))
  }

  function discard() {
    if (channel) adopt(channel)
    else {
      const fresh = newDraft(meta.limits.timeout_ms.default)
      setDraft(fresh)
      setBaseline(fingerprint(fresh))
      setAttempted(false)
      setServerFields({})
      setFormError(null)
    }
  }

  function closeKeyDialog(next?: 'playground') {
    const shownKey = revealed
    setRevealed(null)
    if (!shownKey) return
    if (next === 'playground') {
      handOffKey(shownKey.channelId, shownKey.apiKey)
      leaving.current = true
      void navigate(`/playground?channel=${shownKey.channelId}`)
    } else if (!channel) {
      // The channel exists now: continue on its own page.
      leaving.current = true
      void navigate(`/channels/${shownKey.channelId}`, { replace: true })
    }
  }

  // --- leaving with unsaved changes -----------------------------------------

  const dirtyNow = useRef(dirty)
  useEffect(() => {
    dirtyNow.current = dirty
  }, [dirty])

  const blocker = useBlocker(
    useCallback(
      ({ currentLocation, nextLocation }: { currentLocation: { pathname: string }; nextLocation: { pathname: string } }) =>
        dirtyNow.current && !leaving.current && currentLocation.pathname !== nextLocation.pathname,
      [],
    ),
  )

  useEffect(() => {
    if (!dirty) return
    const warn = (event: BeforeUnloadEvent) => event.preventDefault()
    window.addEventListener('beforeunload', warn)
    return () => window.removeEventListener('beforeunload', warn)
  }, [dirty])

  // --- rendering --------------------------------------------------------------

  const errors = {
    name: shown.fields.name ?? fieldMessage('The name', serverFields.name),
    description: shown.fields.description ?? fieldMessage('The description', serverFields.description),
    timeout: shown.fields.timeout_ms ?? fieldMessage('The timeout', serverFields.timeout_ms),
    prompt: shown.fields.system_prompt ?? fieldMessage('The prompt', serverFields.system_prompt),
    routes: shown.fields.routes ?? sentence(serverFields.routes),
    other:
      fieldMessage('The injection mode', serverFields.injection_mode) ??
      fieldMessage('The routing mode', serverFields.routing_mode),
  }

  const busy = save.isPending
  const origin = window.location.origin
  const example = [
    `curl ${origin}/v1/chat/completions \\`,
    `  -H "x-api-key: $AIDIGEST_API_KEY" \\`,
    `  -H "content-type: application/json" \\`,
    `  -d '{"model": "${draft.routes.find((route) => route.active && route.model.trim())?.model.trim() ?? 'gpt-4o-mini'}", "messages": [{"role": "user", "content": "Hello"}]}'`,
  ].join('\n')

  return (
    <>
      <PageHeader
        title={channel ? channel.name : 'New channel'}
        description={dirty ? 'Unsaved changes' : channel ? 'All changes saved' : undefined}
        back={BACK}
        actions={
          <>
            {dirty && (
              <Button type="button" variant="ghost" onClick={discard} disabled={busy}>
                <RotateCcw data-icon="inline-start" />
                Discard
              </Button>
            )}
            <Button type="submit" form="channel-form" disabled={busy || (!dirty && channel !== null)}>
              {busy && <Spinner data-icon="inline-start" />}
              {channel ? 'Save changes' : 'Create channel'}
            </Button>
            {channel && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="outline" size="icon" aria-label="More actions for this channel">
                    <Ellipsis />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="min-w-48">
                  <DropdownMenuItem asChild>
                    <Link to={`/playground?channel=${channel.id}`}>
                      <FlaskConical />
                      Try in playground
                    </Link>
                  </DropdownMenuItem>
                  <DropdownMenuItem asChild>
                    <Link to={`/logs?channel_id=${channel.id}`}>
                      <ScrollText />
                      View requests
                    </Link>
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" onSelect={() => setConfirming('delete')}>
                    <Trash2 />
                    Delete channel
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </>
        }
      />

      <PageBody>
        <form
          id="channel-form"
          noValidate
          className="mx-auto flex w-full max-w-5xl flex-col gap-5"
          onSubmit={(event) => {
            event.preventDefault()
            submit()
          }}
        >
          {conflict && (
            <Alert>
              <TriangleAlert />
              <AlertTitle>This channel was changed somewhere else</AlertTitle>
              <AlertDescription>
                Saving will replace those changes with what is on this page. Discard your edits to see the current
                version first.
              </AlertDescription>
              <AlertAction>
                <Button type="button" variant="outline" size="sm" onClick={discard}>
                  Discard my edits
                </Button>
              </AlertAction>
            </Alert>
          )}
          {(formError || errors.other) && (
            <Alert variant="destructive">
              <TriangleAlert />
              <AlertTitle>The channel was not saved</AlertTitle>
              <AlertDescription>{formError ?? errors.other}</AlertDescription>
            </Alert>
          )}

          <Card>
            <CardHeader>
              <CardTitle>General</CardTitle>
              <CardDescription>What the channel is called and whether it accepts requests.</CardDescription>
            </CardHeader>
            <CardContent>
              <FieldGroup>
                <div className="grid gap-4 md:grid-cols-[minmax(0,1fr)_14rem]">
                  <Field data-invalid={!!errors.name || undefined}>
                    <FieldLabel htmlFor="channel-name">Name</FieldLabel>
                    <Input
                      id="channel-name"
                      value={draft.name}
                      onChange={(event) => set('name', event.target.value, 'name')}
                      placeholder="support-bot-production"
                      maxLength={100}
                      required
                      autoFocus={!channel}
                      autoComplete="off"
                      aria-invalid={!!errors.name || undefined}
                    />
                    <FieldError>{errors.name}</FieldError>
                  </Field>

                  <Field data-invalid={!!errors.timeout || undefined}>
                    <FieldLabel htmlFor="channel-timeout">Provider timeout</FieldLabel>
                    <InputGroup>
                      <InputGroupInput
                        id="channel-timeout"
                        inputMode="decimal"
                        value={draft.timeoutSeconds}
                        onChange={(event) => set('timeoutSeconds', event.target.value, 'timeout_ms')}
                        autoComplete="off"
                        className="tabular-nums"
                        aria-invalid={!!errors.timeout || undefined}
                        aria-describedby="channel-timeout-help"
                      />
                      <InputGroupAddon align="inline-end">seconds</InputGroupAddon>
                    </InputGroup>
                    <FieldError>{errors.timeout}</FieldError>
                  </Field>
                </div>
                <p id="channel-timeout-help" className="-mt-3 text-xs text-muted-foreground">
                  The timeout applies to each attempt: how long a provider may take to answer, or, when streaming, to
                  send the first token and then the longest pause between tokens. After that the next route is tried.
                </p>

                <Field data-invalid={!!errors.description || undefined}>
                  <FieldLabel htmlFor="channel-description">Description</FieldLabel>
                  <Textarea
                    id="channel-description"
                    value={draft.description}
                    onChange={(event) => set('description', event.target.value, 'description')}
                    placeholder="Who uses this channel, and what for."
                    maxLength={1000}
                    rows={2}
                    aria-invalid={!!errors.description || undefined}
                  />
                  <FieldError>{errors.description}</FieldError>
                </Field>

                <Field orientation="horizontal">
                  <FieldContent>
                    <FieldLabel htmlFor="channel-enabled">Enabled</FieldLabel>
                    <FieldDescription>
                      A disabled channel answers 403 to its key. The playground can still reach it, so it can be tried
                      before it goes live.
                    </FieldDescription>
                  </FieldContent>
                  <Switch
                    id="channel-enabled"
                    checked={draft.enabled}
                    onCheckedChange={(checked) => set('enabled', checked)}
                  />
                </Field>
              </FieldGroup>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>API key</CardTitle>
              <CardDescription>
                Applications authenticate with this key. Only its SHA-256 hash and first characters are stored.
              </CardDescription>
            </CardHeader>
            <CardContent className="flex flex-col gap-4">
              {channel ? (
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-3">
                    <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
                      <KeyRound className="size-4" aria-hidden="true" />
                    </span>
                    <div className="min-w-0">
                      <code className="text-sm">{channel.key_prefix}…</code>
                      <p className="text-xs text-muted-foreground">
                        Created <RelativeTime iso={channel.key_rotated_at} />. The rest of the key cannot be shown again.
                      </p>
                    </div>
                  </div>
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => setConfirming('regenerate')}
                    disabled={regenerate.isPending}
                  >
                    {regenerate.isPending ? <Spinner data-icon="inline-start" /> : <RotateCcw data-icon="inline-start" />}
                    Regenerate key
                  </Button>
                </div>
              ) : (
                <p className="text-sm text-muted-foreground">
                  A key starting with <code className="text-foreground">{meta.channel_key_prefix}</code> is generated
                  when you create the channel. It is shown once, so have somewhere to put it.
                </p>
              )}

              <div className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-muted-foreground">Calling this channel</span>
                  <CopyButton value={example} label="Copy the example" size="icon-xs" />
                </div>
                <pre className="overflow-x-auto rounded-lg border bg-muted/30 px-3 py-2.5 text-xs leading-relaxed">
                  <code>{example}</code>
                </pre>
                <p className="text-xs text-muted-foreground">
                  The endpoint speaks the OpenAI chat-completions format, so an OpenAI SDK pointed at{' '}
                  <code className="text-foreground">{origin}/v1</code> works with the key as its API key.
                </p>
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>System prompt</CardTitle>
              <CardDescription>Injected into every request on this channel before it is dispatched.</CardDescription>
            </CardHeader>
            <CardContent>
              <PromptSection
                prompt={draft.systemPrompt}
                mode={draft.injectionMode}
                modes={meta.injection_modes}
                onPromptChange={(prompt) => set('systemPrompt', prompt, 'system_prompt')}
                onModeChange={(mode) => set('injectionMode', mode, 'injection_mode')}
                error={errors.prompt}
              />
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Routing</CardTitle>
              <CardDescription>Which providers serve this channel, and how requests are shared between them.</CardDescription>
            </CardHeader>
            <CardContent>
              <RoutingSection
                draft={draft}
                update={(change) => {
                  update(change)
                  if ('routes' in serverFields || 'routing_mode' in serverFields) {
                    setServerFields(({ routes: _routes, routing_mode: _mode, ...rest }) => rest)
                  }
                }}
                modes={meta.routing_modes}
                providers={providers}
                saved={channel}
                error={errors.routes}
                routeErrors={shown.routes}
              />
            </CardContent>
          </Card>
        </form>
      </PageBody>

      <KeyDialog revealed={revealed} onClose={closeKeyDialog} />

      <ConfirmDialog
        open={confirming === 'regenerate'}
        onOpenChange={(open) => !open && setConfirming(null)}
        title="Regenerate this channel’s key?"
        description={
          <p>
            The current key stops working the moment a new one is created. Every application using it gets 401 until it
            is given the new key.
          </p>
        }
        confirmLabel="Regenerate key"
        destructive
        onConfirm={async () => {
          if (!channel) return
          try {
            await regenerate.mutateAsync(channel.id)
          } catch (error) {
            toast.error(errorMessage(error))
            throw error
          }
        }}
      />

      <ConfirmDialog
        open={confirming === 'delete'}
        onOpenChange={(open) => !open && setConfirming(null)}
        title={`Delete ${channel?.name ?? 'this channel'}?`}
        description={
          <p>
            Its API key stops working immediately, and applications using it get 401. Requests already in the audit log
            are kept. This cannot be undone.
          </p>
        }
        confirmLabel="Delete channel"
        destructive
        onConfirm={async () => {
          if (!channel) return
          try {
            await api.channels.remove(channel.id)
          } catch (error) {
            toast.error(errorMessage(error))
            throw error
          }
          toast.success(`Deleted ${channel.name}`)
          client.removeQueries({ queryKey: keys.channel(channel.id) })
          void client.invalidateQueries({ queryKey: keys.channels, exact: true })
          leaving.current = true
          void navigate('/channels')
        }}
      />

      <ConfirmDialog
        open={blocker.state === 'blocked'}
        onOpenChange={(open) => {
          if (!open && blocker.state === 'blocked' && !leaving.current) blocker.reset()
        }}
        title="Leave without saving?"
        description={<p>The changes you made to this channel have not been saved, and will be lost.</p>}
        confirmLabel="Discard changes"
        destructive
        onConfirm={async () => {
          if (blocker.state !== 'blocked') return
          leaving.current = true
          blocker.proceed()
        }}
      />
    </>
  )
}
