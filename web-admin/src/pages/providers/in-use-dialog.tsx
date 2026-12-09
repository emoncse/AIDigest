import { Link } from 'react-router'

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { plural } from '@/lib/format'
import type { Channel, Provider } from '@/lib/types'

interface InUseDialogProps {
  /** The provider someone tried to delete. */
  provider: Provider | null
  /** Every channel, when the list has loaded: the ones that route to the provider are picked out here. */
  channels: readonly Channel[] | undefined
  open: boolean
  onOpenChange: (open: boolean) => void
}

/**
 * Shown instead of a delete confirmation when channels still route to the
 * provider. The gateway refuses that delete, so the dialog does not offer it:
 * it says where the provider is used and how to get it out of the way.
 */
export function InUseDialog({ provider, channels, open, onOpenChange }: InUseDialogProps) {
  const users = (channels ?? [])
    .map((channel) => ({
      channel,
      routes: channel.routes.filter((route) => route.provider_id === provider?.id).length,
    }))
    .filter((entry) => entry.routes > 0)

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{provider?.name ?? 'This provider'} is in use</DialogTitle>
          <DialogDescription>
            {plural(provider?.route_count ?? 0, 'channel route')} still {provider?.route_count === 1 ? 'sends' : 'send'}{' '}
            requests to it, and a provider cannot be deleted while a channel routes to it. Remove it from{' '}
            {users.length === 1 ? 'this channel' : 'these channels'} first. To stop traffic to it straight away, switch
            it off instead: every channel then skips it.
          </DialogDescription>
        </DialogHeader>

        {users.length > 0 && (
          <ul className="flex flex-col divide-y rounded-lg border">
            {users.map(({ channel, routes }) => (
              <li key={channel.id} className="flex items-baseline justify-between gap-4 px-3 py-2">
                <Link
                  to={`/channels/${channel.id}`}
                  className="min-w-0 truncate rounded-sm font-medium text-brand outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {channel.name}
                </Link>
                {routes > 1 && (
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{plural(routes, 'route')}</span>
                )}
              </li>
            ))}
          </ul>
        )}

        <DialogFooter showCloseButton />
      </DialogContent>
    </Dialog>
  )
}
