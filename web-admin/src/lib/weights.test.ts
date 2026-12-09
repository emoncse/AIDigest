import { describe, expect, it } from 'vitest'

import {
  activate,
  activeTotal,
  apportion,
  deactivate,
  distributeEvenly,
  isBalanced,
  normalize,
  rebalance,
  shares,
  type Weighted,
} from './weights'

function items(...weights: number[]): Weighted[] {
  return weights.map((weight, index) => ({ id: String.fromCharCode(97 + index), weight, locked: false, active: true }))
}

function weights(list: Weighted[]): number[] {
  return list.map((item) => item.weight)
}

describe('apportion', () => {
  it('splits proportionally and always sums to the total', () => {
    expect(apportion([50, 30, 20], 100)).toEqual([50, 30, 20])
    expect(apportion([1, 1, 1], 100)).toEqual([34, 33, 33])
    expect(apportion([30, 20], 40)).toEqual([24, 16])
    expect(apportion([2, 1], 100)).toEqual([67, 33])
  })

  it('splits evenly when nothing has weight, and tolerates junk', () => {
    expect(apportion([0, 0, 0, 0], 10)).toEqual([3, 3, 2, 2])
    expect(apportion([Number.NaN, -5, 10], 9)).toEqual([0, 0, 9])
    expect(apportion([], 100)).toEqual([])
    expect(apportion([7], 0)).toEqual([0])
  })

  it('never loses or invents a unit', () => {
    for (let seed = 1; seed <= 300; seed++) {
      const count = 1 + (seed % 9)
      const sharesIn = Array.from({ length: count }, (_, index) => ((seed * 7919 + index * 104_729) % 101) / 3)
      for (const total of [0, 1, 37, 100]) {
        const out = apportion(sharesIn, total)
        expect(out.reduce((left, right) => left + right, 0)).toBe(total)
        expect(out.every((value) => Number.isInteger(value) && value >= 0)).toBe(true)
      }
    }
  })
})

describe('rebalance', () => {
  it('moves one weight and shares the difference in proportion', () => {
    expect(weights(rebalance(items(50, 30, 20), 'a', 60))).toEqual([60, 24, 16])
    expect(weights(rebalance(items(50, 30, 20), 'c', 0))).toEqual([63, 37, 0])
    expect(weights(rebalance(items(50, 30, 20), 'b', 100))).toEqual([0, 100, 0])
  })

  it('is reversible when every step of a drag is computed from where the drag began', () => {
    const start = items(50, 30, 20)
    let current = start
    for (const value of [60, 85, 100, 97, 70, 50]) current = rebalance(start, 'a', value)
    expect(weights(current)).toEqual([50, 30, 20])
  })

  it('splits evenly among others that all sit at zero', () => {
    expect(weights(rebalance(items(100, 0, 0), 'a', 40))).toEqual([40, 30, 30])
  })

  it('leaves locked and inactive items alone and clamps to what the locked ones allow', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 40, locked: false, active: true },
      { id: 'b', weight: 30, locked: true, active: true },
      { id: 'c', weight: 30, locked: false, active: true },
      { id: 'd', weight: 55, locked: false, active: false },
    ]
    const result = rebalance(basis, 'a', 95)
    expect(weights(result)).toEqual([70, 30, 0, 55])
    expect(activeTotal(result)).toBe(100)
  })

  it('gives a lone adjustable item everything that is left, whatever was asked', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 60, locked: false, active: true },
      { id: 'b', weight: 40, locked: true, active: true },
    ]
    expect(weights(rebalance(basis, 'a', 10))).toEqual([60, 40])
    expect(weights(rebalance(items(100), 'a', 3))).toEqual([100])
  })

  it('rounds and clamps what it is given, and ignores unknown or inactive targets', () => {
    expect(weights(rebalance(items(50, 50), 'a', 33.6))).toEqual([34, 66])
    expect(weights(rebalance(items(50, 50), 'a', -20))).toEqual([0, 100])
    expect(weights(rebalance(items(50, 50), 'a', 500))).toEqual([100, 0])
    expect(weights(rebalance(items(50, 50), 'zz', 10))).toEqual([50, 50])
    const off: Weighted[] = [
      { id: 'a', weight: 50, locked: false, active: false },
      { id: 'b', weight: 100, locked: false, active: true },
    ]
    expect(weights(rebalance(off, 'a', 10))).toEqual([50, 100])
  })

  it('keeps the total at 100 for every slider position', () => {
    const basis = items(13, 29, 7, 51)
    for (let value = 0; value <= 100; value++) {
      for (const id of ['a', 'b', 'c', 'd']) {
        const result = rebalance(basis, id, value)
        expect(activeTotal(result)).toBe(100)
        expect(result.find((item) => item.id === id)?.weight).toBe(value)
      }
    }
  })
})

describe('normalize', () => {
  it('turns relative weights into percentages', () => {
    expect(weights(normalize(items(1, 1, 1)))).toEqual([34, 33, 33])
    expect(weights(normalize(items(5, 3, 2)))).toEqual([50, 30, 20])
    expect(weights(normalize(items(0, 0)))).toEqual([50, 50])
  })

  it('respects locks when it can and rescales everything when it cannot', () => {
    const pinned: Weighted[] = [
      { id: 'a', weight: 20, locked: true, active: true },
      { id: 'b', weight: 10, locked: false, active: true },
      { id: 'c', weight: 30, locked: false, active: true },
    ]
    expect(weights(normalize(pinned))).toEqual([20, 20, 60])

    const impossible: Weighted[] = [
      { id: 'a', weight: 90, locked: true, active: true },
      { id: 'b', weight: 90, locked: true, active: true },
    ]
    expect(weights(normalize(impossible))).toEqual([50, 50])
  })

  it('does nothing when no route is active', () => {
    const off: Weighted[] = [{ id: 'a', weight: 40, locked: false, active: false }]
    expect(normalize(off)).toEqual(off)
    expect(isBalanced(off)).toBe(true)
  })
})

describe('adding and removing routes', () => {
  it('makes room for a route that is switched on', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 60, locked: false, active: true },
      { id: 'b', weight: 40, locked: false, active: true },
      { id: 'c', weight: 0, locked: false, active: false },
    ]
    const result = activate(basis, 'c')
    expect(weights(result)).toEqual([40, 27, 33])
    expect(activeTotal(result)).toBe(100)
  })

  it('restores a remembered weight when a route comes back', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 100, locked: false, active: true },
      { id: 'b', weight: 20, locked: false, active: false },
    ]
    expect(weights(activate(basis, 'b'))).toEqual([80, 20])
  })

  it('hands a switched-off route’s share to the others in proportion', () => {
    const result = deactivate(items(50, 30, 20), 'a')
    expect(weights(result)).toEqual([50, 60, 40])
    expect(result[0]?.active).toBe(false)
    expect(activeTotal(result)).toBe(100)
  })

  it('distributes evenly around locked routes', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 70, locked: true, active: true },
      { id: 'b', weight: 25, locked: false, active: true },
      { id: 'c', weight: 5, locked: false, active: true },
    ]
    expect(weights(distributeEvenly(basis))).toEqual([70, 15, 15])
    expect(weights(distributeEvenly(items(90, 5, 5)))).toEqual([34, 33, 33])
  })
})

describe('shares', () => {
  it('reports each active route’s fraction of the total', () => {
    const basis: Weighted[] = [
      { id: 'a', weight: 1, locked: false, active: true },
      { id: 'b', weight: 3, locked: false, active: true },
      { id: 'c', weight: 9, locked: false, active: false },
    ]
    const result = shares(basis)
    expect(result.get('a')).toBeCloseTo(0.25)
    expect(result.get('b')).toBeCloseTo(0.75)
    expect(result.get('c')).toBe(0)
  })
})
