import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Eye, EyeOff, PlugZap } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'

import { StatusPill } from '@/components/status'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from '@/components/ui/input-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { api, ApiError, errorMessage, fieldMessage, type FieldErrors } from '@/lib/api'
import { formatDuration } from '@/lib/format'
import { keys } from '@/lib/query'
import type { Provider, ProviderInput, ProviderKind, ProviderKindInfo, ProviderTestResult } from '@/lib/types'

import { destinationChanged } from './destination'

interface ProviderDialogProps {
  /** The provider being edited; null to add one. */
  provider: Provider | null
  kinds: readonly ProviderKindInfo[]
  open: boolean
  onOpenChange: (open: boolean) => void
}

interface FormState {
  name: string
  kind: ProviderKind
  baseUrl: string
  apiKey: string
  enabled: boolean
}

function initial(provider: Provider | null): FormState {
  return {
    name: provider?.name ?? '',
    kind: provider?.kind ?? 'openai',
    baseUrl: provider?.base_url ?? '',
    apiKey: '',
    enabled: provider?.enabled ?? true,
  }
}

/** Mounted fresh for each provider (see the `key` at the call site), so the form never shows another one's values. */
export function ProviderDialog({ provider, kinds, open, onOpenChange }: ProviderDialogProps) {
  const client = useQueryClient()
  const [form, setForm] = useState<FormState>(() => initial(provider))
  const [showKey, setShowKey] = useState(false)
  const [fieldErrors, setFieldErrors] = useState<FieldErrors>({})
  const [formError, setFormError] = useState<string | null>(null)
  const [testResult, setTestResult] = useState<ProviderTestResult | null>(null)

  const kindInfo = kinds.find((info) => info.kind === form.kind)
  const editing = provider !== null
  // A stored key is bound to the destination it was saved for. Point the
  // provider somewhere else and the gateway wants the key typed again, so it
  // can never be sent to an address its owner did not choose.
  const moved = editing && destinationChanged(provider, form.kind, form.baseUrl, kinds)
  const keyRequired = !editing || moved

  function set<Key extends keyof FormState>(key: Key, value: FormState[Key]) {
    setForm((current) => ({ ...current, [key]: value }))
    setTestResult(null)
    setFieldErrors((current) => {
      const field = key === 'baseUrl' ? 'base_url' : key === 'apiKey' ? 'api_key' : key
      if (!(field in current)) return current
      const { [field]: _cleared, ...rest } = current
      return rest
    })
  }

  function report(error: unknown) {
    if (error instanceof ApiError && Object.keys(error.fields).length > 0) {
      setFieldErrors(error.fields)
      setFormError(null)
    } else {
      setFormError(errorMessage(error))
    }
  }

  const save = useMutation({
    mutationFn: () => {
      const input: ProviderInput = {
        name: form.name.trim(),
        kind: form.kind,
        base_url: form.baseUrl.trim() || null,
        enabled: form.enabled,
        ...(form.apiKey ? { api_key: form.apiKey } : {}),
      }
      return editing ? api.providers.update(provider.id, input) : api.providers.create(input)
    },
    onSuccess: async (saved) => {
      // Channels show their routes' provider names and states, so they go stale too.
      await Promise.all([
        client.invalidateQueries({ queryKey: keys.providers }),
        client.invalidateQueries({ queryKey: keys.channels }),
      ])
      toast.success(editing ? `Saved ${saved.name}` : `Added ${saved.name}`)
      onOpenChange(false)
    },
    onError: report,
  })

  const test = useMutation({
    mutationFn: () =>
      api.providers.test({
        ...(editing ? { id: provider.id } : {}),
        kind: form.kind,
        base_url: form.baseUrl.trim() || null,
        ...(form.apiKey ? { api_key: form.apiKey } : {}),
      }),
    onSuccess: (result) => {
      setTestResult(result)
      setFormError(null)
      // Testing a saved provider records the outcome on it.
      if (editing) void client.invalidateQueries({ queryKey: keys.providers })
    },
    onError: (error) => {
      setTestResult(null)
      report(error)
    },
  })

  const busy = save.isPending || test.isPending
  const canTest = !busy && (form.apiKey.length > 0 || (editing && !moved))

  return (
    <Dialog open={open} onOpenChange={(next) => !save.isPending && onOpenChange(next)}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{editing ? `Edit ${provider.name}` : 'Add a provider'}</DialogTitle>
          <DialogDescription>
            The API key is encrypted with AES-256-GCM before it is stored, and is never shown again.
          </DialogDescription>
        </DialogHeader>

        <form
          id="provider-form"
          noValidate
          onSubmit={(event) => {
            event.preventDefault()
            setFormError(null)
            save.mutate()
          }}
        >
          <FieldGroup>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field data-invalid={!!fieldErrors.kind || undefined}>
                <FieldLabel htmlFor="provider-kind">Vendor</FieldLabel>
                <Select value={form.kind} onValueChange={(value) => set('kind', value as ProviderKind)}>
                  <SelectTrigger id="provider-kind" className="w-full" aria-invalid={!!fieldErrors.kind || undefined}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {kinds.map((info) => (
                      <SelectItem key={info.kind} value={info.kind}>
                        {info.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                <FieldError>{fieldMessage('Vendor', fieldErrors.kind)}</FieldError>
              </Field>

              <Field data-invalid={!!fieldErrors.name || undefined}>
                <FieldLabel htmlFor="provider-name">Name</FieldLabel>
                <Input
                  id="provider-name"
                  value={form.name}
                  onChange={(event) => set('name', event.target.value)}
                  placeholder={kindInfo && kindInfo.kind !== 'custom' ? `${kindInfo.label} production` : 'Internal vLLM'}
                  maxLength={100}
                  required
                  autoFocus={!editing}
                  autoComplete="off"
                  aria-invalid={!!fieldErrors.name || undefined}
                />
                <FieldError>{fieldMessage('Name', fieldErrors.name)}</FieldError>
              </Field>
            </div>

            <Field data-invalid={!!fieldErrors.base_url || undefined}>
              <FieldLabel htmlFor="provider-base-url">Base URL</FieldLabel>
              <Input
                id="provider-base-url"
                type="url"
                inputMode="url"
                value={form.baseUrl}
                onChange={(event) => set('baseUrl', event.target.value)}
                placeholder={kindInfo?.default_base_url ?? 'https://llm.example.com/v1'}
                spellCheck={false}
                autoComplete="off"
                className="font-mono"
                aria-invalid={!!fieldErrors.base_url || undefined}
                aria-describedby="provider-base-url-help"
              />
              {fieldErrors.base_url ? (
                <FieldError id="provider-base-url-help">{fieldMessage('Base URL', fieldErrors.base_url)}</FieldError>
              ) : (
                <FieldDescription id="provider-base-url-help">
                  {kindInfo?.default_base_url
                    ? 'Optional. Leave empty to use the vendor’s own endpoint.'
                    : 'Required: the root of an OpenAI-compatible API, the part before /chat/completions.'}
                </FieldDescription>
              )}
            </Field>

            <Field data-invalid={!!fieldErrors.api_key || undefined}>
              <FieldLabel htmlFor="provider-api-key">API key</FieldLabel>
              <InputGroup>
                <InputGroupInput
                  id="provider-api-key"
                  type={showKey ? 'text' : 'password'}
                  value={form.apiKey}
                  onChange={(event) => set('apiKey', event.target.value)}
                  placeholder={editing && !moved ? `Stored: ${provider.api_key_hint}` : 'Paste the key'}
                  required={keyRequired}
                  spellCheck={false}
                  autoComplete="new-password"
                  className="font-mono"
                  aria-invalid={!!fieldErrors.api_key || undefined}
                  aria-describedby="provider-api-key-help"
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
              {fieldErrors.api_key ? (
                <FieldError id="provider-api-key-help">{fieldMessage('API key', fieldErrors.api_key)}</FieldError>
              ) : (
                <FieldDescription id="provider-api-key-help">
                  {!editing
                    ? 'Stored encrypted. Only a masked hint is ever shown afterwards.'
                    : moved
                      ? 'Enter the key again: a stored key is only ever sent to the vendor and address it was saved for.'
                      : 'Leave empty to keep the stored key, or enter a new one to replace it.'}
                </FieldDescription>
              )}
            </Field>

            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="provider-enabled">Enabled</FieldLabel>
                <FieldDescription>
                  A disabled provider is skipped by every channel that routes to it.
                </FieldDescription>
              </FieldContent>
              <Switch id="provider-enabled" checked={form.enabled} onCheckedChange={(checked) => set('enabled', checked)} />
            </Field>

            {testResult && (
              <div
                className="flex flex-col gap-1.5 rounded-lg border bg-muted/40 px-3 py-2.5"
                role="status"
                aria-live="polite"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <StatusPill tone={testResult.ok ? 'good' : 'critical'}>
                    {testResult.ok ? 'Connected' : 'Failed'}
                  </StatusPill>
                  {/* The message below already names the HTTP status when there was one. */}
                  <span className="text-xs text-muted-foreground tabular-nums">
                    {formatDuration(testResult.latency_ms)}
                  </span>
                </div>
                <p className="text-sm break-words">{testResult.message}</p>
              </div>
            )}

            {formError && (
              <Alert variant="destructive">
                <AlertDescription>{formError}</AlertDescription>
              </Alert>
            )}
          </FieldGroup>
        </form>

        <DialogFooter className="sm:justify-between">
          <Button
            type="button"
            variant="outline"
            onClick={() => test.mutate()}
            disabled={!canTest}
            title={canTest ? undefined : 'Enter the API key to test this connection'}
          >
            {test.isPending ? <Spinner data-icon="inline-start" /> : <PlugZap data-icon="inline-start" />}
            Test connection
          </Button>
          <div className="flex flex-col-reverse gap-2 sm:flex-row">
            <Button type="button" variant="ghost" onClick={() => onOpenChange(false)} disabled={save.isPending}>
              Cancel
            </Button>
            <Button type="submit" form="provider-form" disabled={busy}>
              {save.isPending && <Spinner data-icon="inline-start" />}
              {editing ? 'Save changes' : 'Add provider'}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
