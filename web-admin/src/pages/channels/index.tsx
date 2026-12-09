import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Ellipsis, FlaskConical, Pencil, Plus, ScrollText, Trash2, Waypoints } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router'
import { toast } from 'sonner'

import { ConfirmDialog } from '@/components/confirm-dialog'
import { PageBody, PageHeader } from '@/components/page'
import { ErrorState, LoadingState } from '@/components/query-state'
import { RelativeTime } from '@/components/relative-time'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useChannels } from '@/hooks/use-channels'
import { useLatched } from '@/hooks/use-latched'
import { useProviders } from '@/hooks/use-providers'
import { api, errorMessage } from '@/lib/api'
import { keys } from '@/lib/query'
import type { Channel } from '@/lib/types'

import { channelToInput, INJECTION_MODES, ROUTING_MODES } from './draft'
import { RouteChip } from './route-status'

const VISIBLE_ROUTES = 3

function Routes({ channel }: { channel: Channel }) {
  if (channel.routes.length === 0) {
    return <span className="text-xs text-muted-foreground">No routes yet: requests are refused</span>
  }
  const weighted = channel.routing_mode === 'weighted'
  const total = channel.routes.reduce((sum, route) => sum + (route.enabled ? route.weight : 0), 0)
  const hidden = channel.routes.length - VISIBLE_ROUTES
  return (
    <div className="flex flex-wrap items-center gap-1">
      {channel.routes.slice(0, VISIBLE_ROUTES).map((route) => (
        <RouteChip
          key={route.id}
          route={route}
          share={weighted && route.enabled && total > 0 ? route.weight / total : undefined}
        />
      ))}
      {hidden > 0 && <span className="px-1 text-xs text-muted-foreground">+{hidden} more</span>}
    </div>
  )
}

export default function ChannelsPage() {
  const client = useQueryClient()
  const channels = useChannels()
  const providers = useProviders()
  const [deleting, setDeleting] = useState<Channel | null>(null)
  // What the delete dialog is about, kept while it animates out.
  const target = useLatched(deleting)

  const toggle = useMutation({
    mutationFn: (channel: Channel) =>
      api.channels.update(channel.id, { ...channelToInput(channel), enabled: !channel.enabled }),
    onSuccess: (saved) => {
      toast.success(`${saved.name} ${saved.enabled ? 'enabled' : 'disabled'}`)
    },
    onError: (error) => toast.error(errorMessage(error)),
    onSettled: () => client.invalidateQueries({ queryKey: keys.channels }),
  })

  const create = (
    <Button asChild>
      <Link to="/channels/new">
        <Plus data-icon="inline-start" />
        New channel
      </Link>
    </Button>
  )

  return (
    <>
      <PageHeader title="Channels" description="API keys, system prompts and routing" actions={create} />
      <PageBody>
        {channels.isPending ? (
          <LoadingState label="Loading channels…" />
        ) : channels.isError ? (
          <ErrorState error={channels.error} onRetry={() => void channels.refetch()} title="Could not load channels" />
        ) : channels.data.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Waypoints />
              </EmptyMedia>
              <EmptyTitle>No channels yet</EmptyTitle>
              <EmptyDescription>
                A channel is one API key for your applications. It carries a system prompt and decides which providers
                serve its requests.
                {providers.data?.length === 0 && ' Add a provider first, so the channel has somewhere to route to.'}
              </EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              {providers.data?.length === 0 ? (
                <Button asChild>
                  <Link to="/providers">Go to providers</Link>
                </Button>
              ) : (
                create
              )}
            </EmptyContent>
          </Empty>
        ) : (
          <div className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead className="pl-4">Channel</TableHead>
                  <TableHead>API key</TableHead>
                  <TableHead>Routing</TableHead>
                  <TableHead>System prompt</TableHead>
                  <TableHead>Updated</TableHead>
                  <TableHead>Enabled</TableHead>
                  <TableHead className="pr-4">
                    <span className="sr-only">Actions</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {channels.data.map((channel) => {
                  const prompt = channel.system_prompt.trim()
                  return (
                    <TableRow key={channel.id}>
                      <TableCell className="pl-4 align-top">
                        <Link
                          to={`/channels/${channel.id}`}
                          className="block max-w-56 truncate rounded-sm font-medium outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          {channel.name}
                        </Link>
                        {channel.description && (
                          <p className="mt-0.5 max-w-56 truncate text-xs text-muted-foreground" title={channel.description}>
                            {channel.description}
                          </p>
                        )}
                      </TableCell>
                      <TableCell className="align-top">
                        <code className="text-xs" title="Only the first characters are kept; the key itself is not stored.">
                          {channel.key_prefix}…
                        </code>
                      </TableCell>
                      <TableCell className="align-top whitespace-normal">
                        <div className="flex min-w-64 flex-col gap-1.5">
                          <span className="text-xs text-muted-foreground">
                            {ROUTING_MODES[channel.routing_mode].label}
                            <span aria-hidden="true"> · </span>
                            {ROUTING_MODES[channel.routing_mode].summary.toLowerCase()}
                          </span>
                          <Routes channel={channel} />
                        </div>
                      </TableCell>
                      <TableCell className="align-top whitespace-normal">
                        {prompt ? (
                          <div className="flex max-w-72 min-w-48 flex-col items-start gap-1.5">
                            <Badge variant="outline">{INJECTION_MODES[channel.injection_mode].label}</Badge>
                            <p className="line-clamp-2 text-xs text-muted-foreground">{prompt}</p>
                          </div>
                        ) : (
                          <span className="text-xs text-muted-foreground">None</span>
                        )}
                      </TableCell>
                      <TableCell className="align-top text-xs text-muted-foreground">
                        <RelativeTime iso={channel.updated_at} />
                      </TableCell>
                      <TableCell className="align-top">
                        <Switch
                          checked={channel.enabled}
                          disabled={toggle.isPending && toggle.variables?.id === channel.id}
                          onCheckedChange={() => toggle.mutate(channel)}
                          aria-label={`${channel.name} enabled`}
                        />
                      </TableCell>
                      <TableCell className="pr-4 align-top">
                        <div className="flex items-center justify-end gap-1">
                          <Button asChild variant="outline" size="sm">
                            <Link to={`/channels/${channel.id}`}>
                              <Pencil data-icon="inline-start" />
                              Edit
                            </Link>
                          </Button>
                          <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                              <Button variant="ghost" size="icon-sm" aria-label={`More actions for ${channel.name}`}>
                                <Ellipsis />
                              </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end" className="min-w-44">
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
                              <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(channel)}>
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

      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(next) => !next && setDeleting(null)}
        title={`Delete ${target?.name ?? 'channel'}?`}
        description={
          <p>
            Its API key stops working immediately, and applications using it get 401. Requests already in the audit log
            are kept. This cannot be undone.
          </p>
        }
        confirmLabel="Delete channel"
        destructive
        onConfirm={async () => {
          if (!deleting) return
          try {
            await api.channels.remove(deleting.id)
            toast.success(`Deleted ${deleting.name}`)
          } catch (error) {
            toast.error(errorMessage(error))
            throw error
          } finally {
            await client.invalidateQueries({ queryKey: keys.channels })
          }
        }}
      />
    </>
  )
}
