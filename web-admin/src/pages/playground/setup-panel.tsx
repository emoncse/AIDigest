import { Eye, EyeOff, KeyRound, Waypoints } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router'

import { StatusPill } from '@/components/status'
import { Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from '@/components/ui/input-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import type { Channel } from '@/lib/types'

import { INJECTION_MODES, ROUTING_MODES } from '../channels/draft'
import { RouteChip } from '../channels/route-status'

export interface Settings {
  /** Call a channel by id through the admin session, or `/v1` with a key, as an application would. */
  mode: 'channel' | 'key'
  channelId: string
  /** Typed or handed over from the dialog that revealed it. Lives in this page's memory only. */
  apiKey: string
  model: string
  stream: boolean
  temperature: string
  maxTokens: string
  /** A system message of the client's own, to see how the channel's injection mode combines the two. */
  system: string
}

export interface SettingsProblems {
  model?: string
  temperature?: string
  maxTokens?: string
}

/**
 * What stops these settings from being sent. `channel` is the channel the
 * request will reach, when the page can tell which one that is.
 */
export function settingsProblems(settings: Settings, channel: Channel | null): SettingsProblems {
  const problems: SettingsProblems = {}
  // A route with no model of its own forwards the client's. When none of the
  // routes that are on pins one, a request that names no model has nowhere to
  // go: the gateway answers 400 without calling a provider.
  const active = channel?.routes.filter((route) => route.active) ?? []
  if (settings.model.trim() === '' && active.length > 0 && active.every((route) => route.model === '')) {
    problems.model = 'Name a model. None of this channel’s routes pins one, so the gateway would refuse the request.'
  }
  const temperature = settings.temperature.trim()
  if (temperature !== '') {
    const value = Number(temperature)
    if (!Number.isFinite(value) || value < 0 || value > 2) problems.temperature = 'Enter a number from 0 to 2, or leave it empty.'
  }
  const maxTokens = settings.maxTokens.trim()
  if (maxTokens !== '' && !/^[1-9]\d{0,6}$/.test(maxTokens)) {
    problems.maxTokens = 'Enter a whole number above zero, or leave it empty.'
  }
  return problems
}

interface SetupPanelProps {
  settings: Settings
  onChange: (change: Partial<Settings>) => void
  channels: readonly Channel[]
  /** The channel the current target resolves to, if any. */
  channel: Channel | null
  problems: SettingsProblems
  disabled: boolean
}

export function SetupPanel({ settings, onChange, channels, channel, problems, disabled }: SetupPanelProps) {
  const [showKey, setShowKey] = useState(false)

  const active = channel?.routes.filter((route) => route.active) ?? []
  const passthrough = active.some((route) => route.model === '')
  const weighted = channel?.routing_mode === 'weighted'
  const weight = active.reduce((sum, route) => sum + route.weight, 0)

  return (
    <FieldGroup>
      <Field>
        <FieldLabel id="playground-target-label">Call the gateway</FieldLabel>
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={settings.mode}
          onValueChange={(value) => value && onChange({ mode: value as Settings['mode'] })}
          aria-labelledby="playground-target-label"
          className="w-full"
          disabled={disabled}
        >
          <ToggleGroupItem value="channel" className="flex-1">
            <Waypoints data-icon="inline-start" />
            By channel
          </ToggleGroupItem>
          <ToggleGroupItem value="key" className="flex-1">
            <KeyRound data-icon="inline-start" />
            With an API key
          </ToggleGroupItem>
        </ToggleGroup>
      </Field>

      {settings.mode === 'channel' ? (
        <Field>
          <FieldLabel htmlFor="playground-channel">Channel</FieldLabel>
          <Select value={settings.channelId} onValueChange={(value) => onChange({ channelId: value })} disabled={disabled}>
            <SelectTrigger id="playground-channel" className="w-full">
              <SelectValue placeholder={channels.length === 0 ? 'No channels yet' : 'Choose a channel'} />
            </SelectTrigger>
            <SelectContent>
              {channels.map((option) => (
                <SelectItem key={option.id} value={option.id}>
                  <span className="truncate">{option.name}</span>
                  {!option.enabled && <span className="text-xs text-muted-foreground">disabled</span>}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <FieldDescription>
            Authorised by your admin session, so no key is needed and a disabled channel can still be tried. Recorded in
            the audit log as coming from the playground.
          </FieldDescription>
        </Field>
      ) : (
        <Field>
          <FieldLabel htmlFor="playground-key">Channel API key</FieldLabel>
          <InputGroup>
            <InputGroupInput
              id="playground-key"
              type={showKey ? 'text' : 'password'}
              value={settings.apiKey}
              onChange={(event) => onChange({ apiKey: event.target.value.trim() })}
              placeholder="aid_…"
              spellCheck={false}
              autoComplete="off"
              className="font-mono"
              disabled={disabled}
            />
            <InputGroupAddon align="inline-end">
              <InputGroupButton
                size="icon-xs"
                onClick={() => setShowKey((shown) => !shown)}
                aria-label={showKey ? 'Hide the key' : 'Show the key'}
                aria-pressed={showKey}
              >
                {showKey ? <EyeOff /> : <Eye />}
              </InputGroupButton>
            </InputGroupAddon>
          </InputGroup>
          <FieldDescription>
            Sent as <code className="text-foreground">x-api-key</code> to{' '}
            <code className="text-foreground">/v1/chat/completions</code>, exactly as an application would. It stays in
            this page’s memory and is gone when you leave.
          </FieldDescription>
        </Field>
      )}

      {channel ? (
        <div className="flex flex-col gap-2 rounded-lg border bg-muted/30 p-3">
          <div className="flex items-center justify-between gap-2">
            <span className="min-w-0 truncate text-sm font-medium">{channel.name}</span>
            <Link to={`/channels/${channel.id}`} className="shrink-0 text-xs text-brand underline-offset-4 hover:underline">
              Edit channel
            </Link>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {!channel.enabled && <StatusPill tone="neutral">Disabled</StatusPill>}
            <span className="text-xs text-muted-foreground">
              {ROUTING_MODES[channel.routing_mode].label} routing
              <span aria-hidden="true"> · </span>
              {channel.system_prompt.trim() ? INJECTION_MODES[channel.injection_mode].applied : 'no system prompt'}
            </span>
          </div>
          {channel.routes.length > 0 ? (
            <div className="flex flex-wrap gap-1">
              {channel.routes.map((route) => (
                <RouteChip
                  key={route.id}
                  route={route}
                  share={weighted && route.active && weight > 0 ? route.weight / weight : undefined}
                />
              ))}
            </div>
          ) : (
            <p className="text-xs text-warning-ink">This channel has no routes, so every request will get 503.</p>
          )}
          {settings.mode === 'key' && !channel.enabled && (
            <p className="text-xs text-warning-ink">The channel is disabled, so its key is answered with 403.</p>
          )}
        </div>
      ) : (
        settings.mode === 'key' &&
        settings.apiKey !== '' && (
          <p className="text-xs text-warning-ink">
            No channel has a key starting like this one. The gateway will answer 401 unless the key is complete and
            current.
          </p>
        )
      )}

      <Field data-invalid={!!problems.model || undefined}>
        <FieldLabel htmlFor="playground-model">Model</FieldLabel>
        <Input
          id="playground-model"
          value={settings.model}
          onChange={(event) => onChange({ model: event.target.value })}
          placeholder={channel && !passthrough && active.length > 0 ? 'Set by the route' : 'gpt-4o-mini'}
          spellCheck={false}
          autoComplete="off"
          className="font-mono"
          aria-invalid={!!problems.model || undefined}
        />
        {problems.model ? (
          <FieldError>{problems.model}</FieldError>
        ) : (
          <FieldDescription>
            {channel && active.length > 0
              ? passthrough
                ? 'At least one route forwards the model the client names, so name one here.'
                : 'Every route pins its own model. What you type is recorded as requested, but the route’s model is used.'
              : 'The model the request asks for. A route that pins a model replaces it.'}
          </FieldDescription>
        )}
      </Field>

      <Field orientation="horizontal">
        <FieldContent>
          <FieldLabel htmlFor="playground-stream">Stream the answer</FieldLabel>
          <FieldDescription>Server-sent events, token by token. Off: one JSON response.</FieldDescription>
        </FieldContent>
        <Switch id="playground-stream" checked={settings.stream} onCheckedChange={(checked) => onChange({ stream: checked })} />
      </Field>

      <div className="grid grid-cols-2 gap-3">
        <Field data-invalid={!!problems.temperature || undefined}>
          <FieldLabel htmlFor="playground-temperature">Temperature</FieldLabel>
          <Input
            id="playground-temperature"
            inputMode="decimal"
            value={settings.temperature}
            onChange={(event) => onChange({ temperature: event.target.value })}
            placeholder="Provider default"
            autoComplete="off"
            className="tabular-nums"
            aria-invalid={!!problems.temperature || undefined}
          />
          <FieldError>{problems.temperature}</FieldError>
        </Field>
        <Field data-invalid={!!problems.maxTokens || undefined}>
          <FieldLabel htmlFor="playground-max-tokens">Max tokens</FieldLabel>
          <Input
            id="playground-max-tokens"
            inputMode="numeric"
            value={settings.maxTokens}
            onChange={(event) => onChange({ maxTokens: event.target.value })}
            placeholder="Provider default"
            autoComplete="off"
            className="tabular-nums"
            aria-invalid={!!problems.maxTokens || undefined}
          />
          <FieldError>{problems.maxTokens}</FieldError>
        </Field>
      </div>

      <Field>
        <FieldLabel htmlFor="playground-system">Client system message</FieldLabel>
        <Textarea
          id="playground-system"
          value={settings.system}
          onChange={(event) => onChange({ system: event.target.value })}
          placeholder="Answer in French."
          rows={3}
          className="max-h-48 font-mono text-[0.8125rem]"
        />
        <FieldDescription>
          Optional. Sent as the request’s own system message, to see how the channel’s prompt is combined with it. The
          Trace tab shows what the provider actually received.
        </FieldDescription>
      </Field>
    </FieldGroup>
  )
}
