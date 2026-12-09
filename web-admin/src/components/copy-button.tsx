import { Check, Copy } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'

import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'

/**
 * Copies text to the clipboard. The async clipboard API only exists in secure
 * contexts, and a gateway is often reached over plain HTTP on a private
 * network, so this falls back to a hidden textarea and `execCommand`.
 */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text)
      return true
    }
  } catch {
    // Permission denied or unavailable: try the fallback.
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.style.position = 'fixed'
  area.style.opacity = '0'
  document.body.appendChild(area)
  area.select()
  let copied = false
  try {
    copied = document.execCommand('copy')
  } catch {
    copied = false
  }
  area.remove()
  return copied
}

interface CopyButtonProps extends Omit<React.ComponentProps<typeof Button>, 'onClick' | 'value'> {
  value: string
  /** What is being copied, for the accessible name: "Copy request id". */
  label?: string
  /** Show the label next to the icon instead of an icon-only button. */
  showLabel?: boolean
}

export function CopyButton({
  value,
  label = 'Copy',
  showLabel = false,
  variant = 'ghost',
  size,
  className,
  ...props
}: CopyButtonProps) {
  const [copied, setCopied] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => () => void (timer.current && clearTimeout(timer.current)), [])

  async function copy() {
    if (await copyText(value)) {
      setCopied(true)
      if (timer.current) clearTimeout(timer.current)
      timer.current = setTimeout(() => setCopied(false), 1600)
    } else {
      toast.error('Could not copy. Select the text and copy it manually.')
    }
  }

  const Icon = copied ? Check : Copy
  return (
    <Button
      type="button"
      variant={variant}
      size={size ?? (showLabel ? 'sm' : 'icon-sm')}
      className={cn(copied && 'text-good-ink', className)}
      onClick={copy}
      aria-label={showLabel ? undefined : label}
      title={showLabel ? undefined : label}
      {...props}
    >
      <Icon data-icon={showLabel ? 'inline-start' : undefined} />
      {showLabel && (copied ? 'Copied' : label)}
      <span className="sr-only" role="status">
        {copied ? 'Copied to clipboard' : ''}
      </span>
    </Button>
  )
}
