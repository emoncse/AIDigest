import { describe, expect, it } from 'vitest'

import { durationAxis } from './time-axis'

const labels = (max: number) => {
  const axis = durationAxis(max)
  return axis.ticks.map(axis.format)
}

describe('durationAxis', () => {
  it('rounds the top up to even steps', () => {
    expect(durationAxis(741).ticks).toEqual([0, 250, 500, 750])
    expect(durationAxis(760).ticks).toEqual([0, 200, 400, 600, 800])
    expect(durationAxis(800).top).toBe(800)
    expect(durationAxis(801).ticks).toEqual([0, 250, 500, 750, 1000])
    expect(durationAxis(95).ticks).toEqual([0, 25, 50, 75, 100])
  })

  it('writes every tick in one unit, without a breaking space', () => {
    expect(labels(760)).toEqual(['0', '200\u00a0ms', '400\u00a0ms', '600\u00a0ms', '800\u00a0ms'])
    expect(labels(1600)).toEqual(['0', '0.5\u00a0s', '1\u00a0s', '1.5\u00a0s', '2\u00a0s'])
    expect(labels(100_000)).toEqual(['0', '0.5\u00a0min', '1\u00a0min', '1.5\u00a0min', '2\u00a0min'])
  })

  it('takes the round scale with the least empty space above the data', () => {
    // Four steps of 20 s would reach 80 s; five steps of 10 s stop at 50 s.
    expect(labels(42_000)).toEqual(['0', '10\u00a0s', '20\u00a0s', '30\u00a0s', '40\u00a0s', '50\u00a0s'])
    // Three steps of 20 s cover a minute exactly.
    expect(durationAxis(59_999).ticks).toEqual([0, 20_000, 40_000, 60_000])
  })

  it('always covers the largest value', () => {
    for (const max of [1, 3, 7, 49, 51, 999, 1000, 1001, 12_345, 59_999, 60_000, 3_600_000]) {
      const axis = durationAxis(max)
      expect(axis.top).toBeGreaterThanOrEqual(max)
      expect(axis.ticks.at(-1)).toBe(axis.top)
      expect(new Set(axis.ticks.map(axis.format)).size).toBe(axis.ticks.length)
    }
  })

  it('has a sensible axis when there is nothing to plot', () => {
    expect(durationAxis(0).top).toBe(1000)
    expect(durationAxis(Number.NaN).top).toBe(1000)
    expect(durationAxis(1).ticks).toEqual([0, 1, 2, 3])
  })
})
