import type { Provider, ProviderKind, ProviderKindInfo } from '@/lib/types'

/**
 * A base URL as the URL standard writes it (lower-case host, no default port,
 * dot segments resolved) and without a trailing slash: the form the gateway
 * compares. Text that is not a URL comes back as typed, so it differs from
 * any stored address and the gateway's own validation gets to say why.
 */
export function canonicalAddress(baseUrl: string | null | undefined): string | null {
  const text = baseUrl?.trim() ?? ''
  if (text === '') return null
  try {
    return new URL(text).href.replace(/\/+$/, '')
  } catch {
    return text
  }
}

/**
 * Whether the form points a saved provider somewhere other than where its key
 * was saved for: another vendor, or another address, a different path on the
 * same host included. The gateway releases a stored key only to the
 * destination it was saved for, so a change here means typing the key again.
 *
 * This mirrors the gateway's rule so the form can say so in advance. The
 * gateway is what enforces it.
 */
export function destinationChanged(
  provider: Pick<Provider, 'kind' | 'effective_base_url'>,
  kind: ProviderKind,
  baseUrl: string,
  kinds: readonly Pick<ProviderKindInfo, 'kind' | 'default_base_url'>[],
): boolean {
  if (kind !== provider.kind) return true
  const fallback = kinds.find((info) => info.kind === kind)?.default_base_url ?? null
  return canonicalAddress(baseUrl.trim() || fallback) !== canonicalAddress(provider.effective_base_url)
}
