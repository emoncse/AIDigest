// Colour follows the entity, never its rank.
//
// A provider keeps the same hue everywhere and across every time window: its
// slot comes from its position in the vault (oldest first), not from how much
// traffic it happens to carry right now. There are eight categorical slots;
// anything past the eighth is drawn in the neutral "other" colour rather than
// in a generated hue that would be indistinguishable from an existing one.

export const SERIES_SLOTS = 8

export const OTHER_COLOR = 'var(--series-other)'

/** The CSS colour of a categorical slot (0-based); out-of-range slots are neutral. */
export function slotColor(slot: number | null | undefined): string {
  if (slot === null || slot === undefined || slot < 0 || slot >= SERIES_SLOTS) return OTHER_COLOR
  return `var(--series-${slot + 1})`
}

interface Identified {
  id: string
  created_at: string
}

/** Assigns slots by age, so adding a provider never repaints the existing ones. */
export function providerSlots(providers: readonly Identified[]): Map<string, number> {
  const ordered = [...providers].sort(
    (left, right) => left.created_at.localeCompare(right.created_at) || left.id.localeCompare(right.id),
  )
  return new Map(ordered.map((provider, index) => [provider.id, index]))
}

/**
 * Picks a slot for one more item among `taken`: the preferred slot when it is
 * free (so a route usually wears its provider's colour), otherwise the lowest
 * free one, otherwise none (drawn neutral).
 */
export function pickSlot(taken: ReadonlySet<number>, preferred?: number): number | null {
  if (preferred !== undefined && preferred >= 0 && preferred < SERIES_SLOTS && !taken.has(preferred)) return preferred
  for (let slot = 0; slot < SERIES_SLOTS; slot++) {
    if (!taken.has(slot)) return slot
  }
  return null
}
