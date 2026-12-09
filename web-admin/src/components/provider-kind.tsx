import type { ProviderKind } from '@/lib/types'
import { cn } from '@/lib/utils'

const MONOGRAMS: Record<ProviderKind, string> = {
  openai: 'OA',
  gemini: 'GE',
  anthropic: 'AN',
  openrouter: 'OR',
  omnirouter: 'OM',
  custom: '{ }',
}

export const KIND_LABELS: Record<ProviderKind, string> = {
  openai: 'OpenAI',
  gemini: 'Google Gemini',
  anthropic: 'Anthropic',
  openrouter: 'OpenRouter',
  omnirouter: 'OmniRouter',
  custom: 'OpenAI-compatible',
}

/** A two-letter tile for a vendor. Deliberately not a logo: it marks the kind, the name beside it says which. */
export function KindMark({ kind, className }: { kind: ProviderKind; className?: string }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        'flex size-7 shrink-0 items-center justify-center rounded-md bg-muted font-mono text-[0.625rem] font-semibold tracking-tight text-muted-foreground ring-1 ring-foreground/10',
        className,
      )}
    >
      {MONOGRAMS[kind] ?? '?'}
    </span>
  )
}
