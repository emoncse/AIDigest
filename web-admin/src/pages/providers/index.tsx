import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Ellipsis, Pencil, PlugZap, Plus, Trash2, TriangleAlert, Vault } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'

import { ConfirmDialog } from '@/components/confirm-dialog'
import { PageBody, PageHeader } from '@/components/page'
import { KindMark } from '@/components/provider-kind'
import { ErrorState, LoadingState } from '@/components/query-state'
import { RelativeTime } from '@/components/relative-time'
import { StatusPill } from '@/components/status'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useChannels } from '@/hooks/use-channels'
import { useLatched } from '@/hooks/use-latched'
import { useMeta } from '@/hooks/use-meta'
import { useProviders } from '@/hooks/use-providers'
import { api, errorMessage } from '@/lib/api'
import { formatDuration, plural } from '@/lib/format'
import { keys } from '@/lib/query'
import type { Provider } from '@/lib/types'

import { InUseDialog } from './in-use-dialog'
import { ProviderDialog } from './provider-dialog'

type Editing = { provider: Provider | null; key: number }

export default function ProvidersPage() {
  const client = useQueryClient()
  const providers = useProviders()
  const meta = useMeta()
  const [editing, setEditing] = useState<Editing | null>(null)
  const [deleting, setDeleting] = useState<Provider | null>(null)
  // What the delete dialogs are about, kept while they animate out.
  const target = useLatched(deleting)
  const inUse = (target?.route_count ?? 0) > 0
  const channels = useChannels()
  const [testing, setTesting] = useState<ReadonlySet<string>>(new Set())

  const refresh = () =>
    Promise.all([
      client.invalidateQueries({ queryKey: keys.providers }),
      client.invalidateQueries({ queryKey: keys.channels }),
    ])

  const toggle = useMutation({
    mutationFn: (provider: Provider) =>
      api.providers.update(provider.id, {
        name: provider.name,
        kind: provider.kind,
        base_url: provider.base_url,
        enabled: !provider.enabled,
      }),
    onSuccess: (saved) => {
      toast.success(`${saved.name} ${saved.enabled ? 'enabled' : 'disabled'}`)
    },
    onError: (error) => toast.error(errorMessage(error)),
    onSettled: refresh,
  })

  async function test(provider: Provider) {
    setTesting((current) => new Set(current).add(provider.id))
    try {
      const result = await api.providers.test({ id: provider.id })
      if (result.ok) toast.success(`${provider.name}: ${result.message}`)
      else toast.error(`${provider.name}: ${result.message}`)
    } catch (error) {
      toast.error(`${provider.name}: ${errorMessage(error)}`)
    } finally {
      setTesting((current) => {
        const next = new Set(current)
        next.delete(provider.id)
        return next
      })
      void client.invalidateQueries({ queryKey: keys.providers })
    }
  }

  const open = (provider: Provider | null) => setEditing({ provider, key: Date.now() })
  const kinds = meta.data?.provider_kinds ?? []

  return (
    <>
      <PageHeader
        title="Providers"
        description="Vendor credentials, encrypted at rest"
        actions={
          <Button onClick={() => open(null)} disabled={kinds.length === 0}>
            <Plus data-icon="inline-start" />
            Add provider
          </Button>
        }
      />
      <PageBody>
        {providers.isPending ? (
          <LoadingState label="Loading providers…" />
        ) : providers.isError ? (
          <ErrorState error={providers.error} onRetry={() => void providers.refetch()} title="Could not load providers" />
        ) : providers.data.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Vault />
              </EmptyMedia>
              <EmptyTitle>No providers yet</EmptyTitle>
              <EmptyDescription>
                Add the vendors this gateway may call: OpenAI, Gemini, Anthropic, OpenRouter, OmniRouter, or any
                OpenAI-compatible endpoint. Channels then route to them.
              </EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button onClick={() => open(null)} disabled={kinds.length === 0}>
                <Plus data-icon="inline-start" />
                Add provider
              </Button>
            </EmptyContent>
          </Empty>
        ) : (
          <div className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead className="pl-4">Provider</TableHead>
                  <TableHead>Endpoint</TableHead>
                  <TableHead>API key</TableHead>
                  <TableHead>Last connection test</TableHead>
                  <TableHead className="text-right">Used by</TableHead>
                  <TableHead>Enabled</TableHead>
                  <TableHead className="pr-4 text-right">
                    <span className="sr-only">Actions</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {providers.data.map((provider) => {
                  const busy = testing.has(provider.id)
                  return (
                    <TableRow key={provider.id}>
                      <TableCell className="pl-4">
                        <div className="flex items-center gap-2.5">
                          <KindMark kind={provider.kind} />
                          <div className="min-w-0">
                            <p className="max-w-52 truncate font-medium">{provider.name}</p>
                            <p className="text-xs text-muted-foreground">{provider.kind_label}</p>
                          </div>
                        </div>
                      </TableCell>
                      <TableCell>
                        <span
                          className="block max-w-64 truncate font-mono text-xs text-muted-foreground"
                          title={provider.effective_base_url ?? undefined}
                        >
                          {provider.effective_base_url ?? '—'}
                        </span>
                      </TableCell>
                      <TableCell>
                        {provider.key_ok ? (
                          <code className="text-xs">{provider.api_key_hint}</code>
                        ) : (
                          <StatusPill
                            tone="critical"
                            icon={TriangleAlert}
                            title="The stored key cannot be decrypted with the gateway's current MASTER_KEY. Edit the provider and enter the key again."
                          >
                            Unreadable, re-enter
                          </StatusPill>
                        )}
                      </TableCell>
                      <TableCell>
                        {provider.last_test ? (
                          <div className="flex items-center gap-2" title={provider.last_test.message ?? undefined}>
                            <StatusPill tone={provider.last_test.ok ? 'good' : 'critical'}>
                              {provider.last_test.ok ? 'Connected' : 'Failed'}
                            </StatusPill>
                            <span className="text-xs text-muted-foreground tabular-nums">
                              {provider.last_test.latency_ms !== null
                                ? `${formatDuration(provider.last_test.latency_ms)} · `
                                : ''}
                              <RelativeTime iso={provider.last_test.at} />
                            </span>
                          </div>
                        ) : (
                          <span className="text-xs text-muted-foreground">Never tested</span>
                        )}
                      </TableCell>
                      <TableCell className="text-right text-muted-foreground tabular-nums">
                        {plural(provider.route_count, 'route')}
                      </TableCell>
                      <TableCell>
                        <Switch
                          checked={provider.enabled}
                          disabled={toggle.isPending && toggle.variables?.id === provider.id}
                          onCheckedChange={() => toggle.mutate(provider)}
                          aria-label={`${provider.name} enabled`}
                        />
                      </TableCell>
                      <TableCell className="pr-4">
                        <div className="flex items-center justify-end gap-1">
                          <Button variant="outline" size="sm" onClick={() => void test(provider)} disabled={busy}>
                            {busy ? <Spinner data-icon="inline-start" /> : <PlugZap data-icon="inline-start" />}
                            Test
                          </Button>
                          <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                              <Button variant="ghost" size="icon-sm" aria-label={`More actions for ${provider.name}`}>
                                <Ellipsis />
                              </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end" className="min-w-36">
                              <DropdownMenuItem onSelect={() => open(provider)}>
                                <Pencil />
                                Edit
                              </DropdownMenuItem>
                              <DropdownMenuSeparator />
                              <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(provider)}>
                                <Trash2 />
                                Delete
                              </DropdownMenuItem>
                            </DropdownMenuContent>
                          </DropdownMenu>
                        </div>
                      </TableCell>
                    </TableRow>
                  )
                })}
              </TableBody>
            </Table>
          </div>
        )}
      </PageBody>

      {editing && (
        <ProviderDialog
          key={editing.key}
          provider={editing.provider}
          kinds={kinds}
          open
          onOpenChange={(next) => !next && setEditing(null)}
        />
      )}

      <ConfirmDialog
        open={deleting !== null && !inUse}
        onOpenChange={(next) => !next && setDeleting(null)}
        title={`Delete ${target?.name ?? 'provider'}?`}
        description={<p>Its stored API key is erased. This cannot be undone.</p>}
        confirmLabel="Delete provider"
        destructive
        onConfirm={async () => {
          if (!deleting) return
          try {
            await api.providers.remove(deleting.id)
            toast.success(`Deleted ${deleting.name}`)
          } catch (error) {
            toast.error(errorMessage(error))
            throw error
          } finally {
            await refresh()
          }
        }}
      />

      <InUseDialog
        provider={target}
        channels={channels.data}
        open={deleting !== null && inUse}
        onOpenChange={(next) => !next && setDeleting(null)}
      />
    </>
  )
}
