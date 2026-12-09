import { useNow } from '@/hooks/use-now'
import { formatDateTime, formatRelative } from '@/lib/format'

/** "5 min ago", with the exact time on hover and for assistive technology. */
export function RelativeTime({ iso, className }: { iso: string; className?: string }) {
  const now = useNow()
  return (
    <time dateTime={iso} title={formatDateTime(iso)} className={className}>
      {formatRelative(iso, now)}
    </time>
  )
}
