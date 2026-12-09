import { FlaskConical, KeyRound } from 'lucide-react'

import { CopyButton } from '@/components/copy-button'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'

export interface RevealedKey {
  channelId: string
  channelName: string
  /** Held in memory by the page that opened this dialog, and nowhere else. */
  apiKey: string
  reason: 'created' | 'regenerated'
}

interface KeyDialogProps {
  revealed: RevealedKey | null
  /** `playground`: the operator wants to try the key straight away. */
  onClose: (next?: 'playground') => void
}

/**
 * Shows a channel key the one time it exists in readable form. There is no
 * way back to it, so the dialog cannot be dismissed by accident: not by
 * Escape, not by clicking outside.
 */
export function KeyDialog({ revealed, onClose }: KeyDialogProps) {
  return (
    <Dialog open={revealed !== null}>
      <DialogContent
        className="sm:max-w-lg"
        showCloseButton={false}
        onEscapeKeyDown={(event) => event.preventDefault()}
        onInteractOutside={(event) => event.preventDefault()}
      >
        {revealed && (
          <>
            <DialogHeader>
              <DialogTitle className="flex items-center gap-2">
                <KeyRound className="size-4 text-muted-foreground" aria-hidden="true" />
                Copy the key for {revealed.channelName}
              </DialogTitle>
              <DialogDescription>
                This is the only time it is shown. The gateway keeps a SHA-256 hash of the key, never the key itself.
                {revealed.reason === 'regenerated' && ' The previous key has already stopped working.'}
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-2.5">
              <div className="flex flex-col gap-2 sm:flex-row sm:items-stretch">
                {/* A name needs a role to hang on: on a bare <code> it is not announced. */}
                <div role="group" aria-label="API key" className="min-w-0 flex-1">
                  <code className="block h-full rounded-lg border bg-muted/40 px-3 py-2 text-[0.8125rem] leading-relaxed break-all select-all">
                    {revealed.apiKey}
                  </code>
                </div>
                <CopyButton
                  value={revealed.apiKey}
                  label="Copy key"
                  showLabel
                  variant="outline"
                  autoFocus
                  className="h-auto min-h-9 shrink-0"
                />
              </div>
              <p className="text-xs text-muted-foreground">
                Clients send it in the <code className="text-foreground">x-api-key</code> header, or as{' '}
                <code className="text-foreground">Authorization: Bearer</code>.
              </p>
            </div>

            <DialogFooter>
              <Button variant="outline" onClick={() => onClose('playground')}>
                <FlaskConical data-icon="inline-start" />
                Try it in the playground
              </Button>
              <Button onClick={() => onClose()}>I have copied it</Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  )
}
