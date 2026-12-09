import { describe, expect, it } from 'vitest'

import {
  formatBytes,
  formatCount,
  formatDuration,
  formatInterval,
  formatMicros,
  formatPercent,
  formatRate,
  formatRelative,
  formatShare,
  formatUptime,
  plural,
  ratio,
} from './format'

describe('counts and rates', () => {
  it('writes counts in full until they stop being readable', () => {
    expect(formatCount(0)).toBe('0')
    expect(formatCount(9812)).toBe('9,812')
    expect(formatCount(12_900)).toBe('12.9K')
    expect(formatCount(4_200_000)).toBe('4.2M')
  })

  it('gives small rates one decimal and large ones none', () => {
    expect(formatRate(0)).toBe('0')
    expect(formatRate(0.44)).toBe('0.4')
    expect(formatRate(12.5)).toBe('12.5')
    expect(formatRate(1204.3)).toBe('1,204')
  })

  it('agrees the noun with the number', () => {
    expect(plural(0, 'route')).toBe('0 routes')
    expect(plural(1, 'route')).toBe('1 route')
    expect(plural(1200, 'request')).toBe('1,200 requests')
    expect(plural(2, 'cancelled', 'cancelled')).toBe('2 cancelled')
  })
})

describe('percentages', () => {
  it('keeps a decimal only where it says something', () => {
    expect(formatPercent(0)).toBe('0%')
    expect(formatPercent(0.0004)).toBe('<0.1%')
    expect(formatPercent(0.004)).toBe('0.4%')
    expect(formatPercent(0.12)).toBe('12%')
    expect(formatPercent(1)).toBe('100%')
    expect(formatPercent(Number.NaN)).toBe('0%')
  })

  it('treats a share of nothing as zero in sums and as no figure in print', () => {
    expect(ratio(3, 0)).toBe(0)
    expect(ratio(1, 4)).toBe(0.25)
    expect(formatShare(0, 0)).toBe('—')
    expect(formatShare(0, 20)).toBe('0%')
    expect(formatShare(1, 20)).toBe('5.0%')
  })
})

describe('durations', () => {
  it('reads as milliseconds, then seconds, then minutes', () => {
    expect(formatDuration(null)).toBe('—')
    expect(formatDuration(undefined)).toBe('—')
    expect(formatDuration(0)).toBe('<1 ms')
    expect(formatDuration(0.4)).toBe('<1 ms')
    expect(formatDuration(84)).toBe('84 ms')
    expect(formatDuration(1240)).toBe('1.24 s')
    expect(formatDuration(12_500)).toBe('12.5 s')
    expect(formatDuration(60_000)).toBe('1 min')
    expect(formatDuration(125_000)).toBe('2 min 5 s')
  })

  it('changes unit where the printed number does, never printing 1000 ms or 60.0 s', () => {
    expect(formatDuration(999.4)).toBe('999 ms')
    expect(formatDuration(999.6)).toBe('1.00 s')
    expect(formatDuration(9994)).toBe('9.99 s')
    expect(formatDuration(9996)).toBe('10.0 s')
    expect(formatDuration(59_940)).toBe('59.9 s')
    expect(formatDuration(59_960)).toBe('1 min')
    expect(formatDuration(119_600)).toBe('2 min')
  })

  it('writes configured intervals exactly', () => {
    expect(formatInterval(500)).toBe('500 ms')
    expect(formatInterval(8000)).toBe('8 s')
    expect(formatInterval(1500)).toBe('1.5 s')
    expect(formatInterval(30_000)).toBe('30 s')
    expect(formatInterval(120_000)).toBe('2 min')
    expect(formatInterval(90_000)).toBe('1 min 30 s')
    expect(formatInterval(119_600)).toBe('2 min')
  })

  it('writes the gateway overhead in microseconds until it is milliseconds', () => {
    expect(formatMicros(null)).toBe('—')
    expect(formatMicros(180)).toBe('180 µs')
    expect(formatMicros(999.7)).toBe('1.00 ms')
    expect(formatMicros(1400)).toBe('1.40 ms')
    expect(formatMicros(12_500)).toBe('12.5 ms')
  })
})

describe('sizes', () => {
  it('uses binary units', () => {
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(1536)).toBe('1.5 KB')
    expect(formatBytes(262_144)).toBe('256 KB')
    expect(formatBytes(2 * 1024 * 1024)).toBe('2.0 MB')
  })

  it('moves to the next unit instead of printing 1024 of the smaller one', () => {
    expect(formatBytes(1024 * 1024 - 1)).toBe('1.0 MB')
    expect(formatBytes(1023 * 1024)).toBe('1023 KB')
  })
})

describe('relative times', () => {
  const now = Date.parse('2026-12-08T12:00:00Z')
  const ago = (seconds: number) => new Date(now - seconds * 1000).toISOString()

  it('says how long ago in the largest unit that fits', () => {
    expect(formatRelative(ago(2), now)).toBe('just now')
    expect(formatRelative(ago(42), now)).toBe('42 s ago')
    expect(formatRelative(ago(5 * 60 + 30), now)).toBe('5 min ago')
    expect(formatRelative(ago(3 * 3600 + 5), now)).toBe('3 h ago')
    expect(formatRelative(ago(2 * 86_400 + 5), now)).toBe('2 d ago')
    expect(formatRelative('not a date', now)).toBe('—')
  })

  it('writes an uptime in at most two units', () => {
    expect(formatUptime(ago(42), now)).toBe('42 s')
    expect(formatUptime(ago(5 * 60 + 10), now)).toBe('5 min')
    expect(formatUptime(ago(3 * 3600 + 12 * 60), now)).toBe('3 h 12 min')
    expect(formatUptime(ago(4 * 86_400 + 2 * 3600), now)).toBe('4 d 2 h')
    expect(formatUptime('not a date', now)).toBe('—')
  })
})
