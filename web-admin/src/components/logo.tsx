import { cn } from '@/lib/utils'

/** Three routes converging on one endpoint. */
export function LogoMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 32 32" fill="none" aria-hidden="true" className={cn('size-7 shrink-0', className)}>
      <rect width="32" height="32" rx="8" fill="currentColor" fillOpacity="0.07" />
      <path
        d="M8 9.5h4.5c3.6 0 4.9 6.5 8.5 6.5M8 16h13M8 22.5h4.5c3.6 0 4.9-6.5 8.5-6.5"
        stroke="var(--brand)"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <circle cx="23.5" cy="16" r="2.6" fill="currentColor" />
    </svg>
  )
}
