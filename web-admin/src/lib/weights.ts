// Percentage weights that always add up to 100.
//
// The weighted routing mode takes one integer weight per route. The gateway
// treats them as relative, but an operator thinks in percentages, so the editor
// keeps the enabled routes' weights summing to exactly 100: moving one slider
// takes from, or gives to, the others in proportion to what they hold.

export interface Weighted {
  id: string
  weight: number
  /** Pinned by the operator: rebalancing leaves it alone. */
  locked: boolean
  /** Whether the route takes part in routing (it is enabled). Inactive routes keep their weight but are not counted. */
  active: boolean
}

export const TOTAL = 100

/**
 * Splits `total` into non-negative integers proportional to `shares`
 * (largest-remainder method). With no positive share, splits evenly.
 * Ties go to the earlier entry, so the result is deterministic.
 */
export function apportion(shares: readonly number[], total: number): number[] {
  if (shares.length === 0) return []
  const clean = shares.map((share) => (Number.isFinite(share) && share > 0 ? share : 0))
  const sum = clean.reduce((left, right) => left + right, 0)
  const exact = clean.map((share) => (sum > 0 ? (share / sum) * total : total / clean.length))

  const result = exact.map((value) => Math.floor(value + 1e-9))
  let remainder = total - result.reduce((left, right) => left + right, 0)
  const byFraction = exact
    .map((value, index) => ({ index, fraction: value - Math.floor(value + 1e-9) }))
    .sort((left, right) => right.fraction - left.fraction || left.index - right.index)
  for (const { index } of byFraction) {
    if (remainder <= 0) break
    result[index] = (result[index] ?? 0) + 1
    remainder--
  }
  return result
}

/** Sum of the weights that count: those of active items. */
export function activeTotal(items: readonly Weighted[]): number {
  return items.reduce((sum, item) => sum + (item.active ? item.weight : 0), 0)
}

/** Whether the active weights already read as percentages. */
export function isBalanced(items: readonly Weighted[]): boolean {
  return !items.some((item) => item.active) || activeTotal(items) === TOTAL
}

/**
 * Sets `id` to `value` and shares the rest of the 100 among the other active,
 * unlocked items in proportion to their weights in `basis`.
 *
 * `basis` is the state the gesture started from (for a drag, the weights when
 * the thumb was grabbed), which makes the drag reversible: going from 50 to
 * 100 and back restores the others exactly, instead of leaving them at
 * whatever rounding along the way produced.
 *
 * The value is clamped to what the locked items leave available, and when
 * nothing else can absorb the difference the item simply takes all of it.
 */
export function rebalance<T extends Weighted>(basis: readonly T[], id: string, value: number): T[] {
  const target = basis.find((item) => item.id === id)
  if (!target || !target.active) return [...basis]

  const lockedSum = basis.reduce(
    (sum, item) => sum + (item.active && item.locked && item.id !== id ? clampWeight(item.weight) : 0),
    0,
  )
  // Locked items that already exceed 100 between them leave nothing to hand out.
  const available = Math.max(0, TOTAL - lockedSum)
  const others = basis.filter((item) => item.active && !item.locked && item.id !== id)

  const next = others.length === 0 ? available : Math.min(available, clampWeight(value))
  const shares = apportion(
    others.map((item) => item.weight),
    available - next,
  )

  const assigned = new Map<string, number>([[id, next]])
  others.forEach((item, index) => assigned.set(item.id, shares[index] ?? 0))
  return basis.map((item) => (assigned.has(item.id) ? { ...item, weight: assigned.get(item.id) ?? 0 } : item))
}

/**
 * Rescales the active, unlocked weights so that all active weights sum to 100,
 * keeping their proportions. Locked weights stay as they are unless they
 * exceed 100 on their own, in which case everything is rescaled.
 */
export function normalize<T extends Weighted>(items: readonly T[]): T[] {
  const active = items.filter((item) => item.active)
  if (active.length === 0) return [...items]

  const locked = active.filter((item) => item.locked)
  const free = active.filter((item) => !item.locked)
  const lockedSum = locked.reduce((sum, item) => sum + clampWeight(item.weight), 0)

  const assigned = new Map<string, number>()
  if (free.length === 0 || lockedSum > TOTAL) {
    // Nothing can absorb the difference, or the pins are impossible: rescale all.
    const shares = apportion(
      active.map((item) => item.weight),
      TOTAL,
    )
    active.forEach((item, index) => assigned.set(item.id, shares[index] ?? 0))
  } else {
    const shares = apportion(
      free.map((item) => item.weight),
      TOTAL - lockedSum,
    )
    free.forEach((item, index) => assigned.set(item.id, shares[index] ?? 0))
  }
  return items.map((item) => (assigned.has(item.id) ? { ...item, weight: assigned.get(item.id) ?? 0 } : item))
}

/** Gives every active, unlocked item the same share of what the locked ones leave. */
export function distributeEvenly<T extends Weighted>(items: readonly T[]): T[] {
  return normalize(items.map((item) => (item.active && !item.locked ? { ...item, weight: 1 } : item)))
}

/**
 * Brings an item into the split (a route was added or switched on). It keeps
 * the weight it had if that is usable, otherwise it gets an even share; the
 * others make room in proportion.
 */
export function activate<T extends Weighted>(items: readonly T[], id: string): T[] {
  const activated = items.map((item) => (item.id === id ? { ...item, active: true } : item))
  const target = activated.find((item) => item.id === id)
  if (!target) return activated
  const count = activated.filter((item) => item.active).length
  const wanted = target.weight > 0 && target.weight < TOTAL ? target.weight : Math.round(TOTAL / count)
  return rebalance(activated, id, wanted)
}

/** Takes an item out of the split (a route was switched off); the others absorb its share in proportion. */
export function deactivate<T extends Weighted>(items: readonly T[], id: string): T[] {
  return normalize(items.map((item) => (item.id === id ? { ...item, active: false } : item)))
}

/** Each active item's share of the active total, as a 0..1 ratio (inactive items get 0). */
export function shares(items: readonly Weighted[]): Map<string, number> {
  const total = activeTotal(items)
  return new Map(items.map((item) => [item.id, item.active && total > 0 ? item.weight / total : 0]))
}

function clampWeight(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.min(TOTAL, Math.max(0, Math.round(value)))
}
