import { describe, expect, it } from 'vitest'

import {
  isFiltered,
  NO_FILTERS,
  OPENED_FROM_LIST,
  openedFromList,
  pageSummary,
  readFilters,
  toQuery,
  withLog,
  writeFilters,
} from './filters'

const CHANNEL = '0198c2f0-1111-7000-8000-000000000001'
const PROVIDER = '0198c2f0-2222-7000-8000-000000000002'

describe('readFilters', () => {
  it('reads every filter from the query string', () => {
    const params = new URLSearchParams(
      `q=timeout&channel_id=${CHANNEL}&provider_id=${PROVIDER}&source=api&outcome=failover&range=24h&page=3`,
    )
    expect(readFilters(params)).toEqual({
      q: 'timeout',
      channelId: CHANNEL,
      providerId: PROVIDER,
      source: 'api',
      outcome: 'failover',
      range: '24h',
      page: 3,
    })
  })

  it('falls back to no filter for anything it does not recognise', () => {
    const params = new URLSearchParams('channel_id=42&source=email&outcome=maybe&range=yesterday&page=-2')
    expect(readFilters(params)).toEqual(NO_FILTERS)
    expect(readFilters(new URLSearchParams('page=abc'))).toEqual(NO_FILTERS)
    // Names that exist on every object are not values.
    expect(readFilters(new URLSearchParams('source=toString&range=constructor'))).toEqual(NO_FILTERS)
  })
})

describe('writeFilters', () => {
  it('round-trips, and keeps parameters that are not its own', () => {
    const filters = { ...NO_FILTERS, q: ' rate limit ', channelId: CHANNEL, outcome: 'error' as const, page: 2 }
    const written = writeFilters(new URLSearchParams('log=abc'), filters)
    expect(written.get('log')).toBe('abc')
    expect(written.get('q')).toBe('rate limit')
    expect(readFilters(written)).toEqual({ ...filters, q: 'rate limit' })
  })

  it('leaves defaults out of the address', () => {
    expect(writeFilters(new URLSearchParams('q=x&page=4&range=1h'), NO_FILTERS).toString()).toBe('')
  })
})

describe('toQuery', () => {
  const anchor = Date.UTC(2026, 11, 8, 12, 0, 0)

  it('sends only what is set, with the page as an offset', () => {
    expect(toQuery(NO_FILTERS, anchor)).toEqual({ limit: 50, offset: 0 })
    expect(toQuery({ ...NO_FILTERS, q: ' hi ', source: 'playground', page: 3 }, anchor)).toEqual({
      q: 'hi',
      source: 'playground',
      limit: 50,
      offset: 100,
    })
  })

  it('measures a relative range back from the anchor', () => {
    expect(toQuery({ ...NO_FILTERS, range: '1h' }, anchor).from).toBe('2026-12-08T11:00:00.000Z')
    expect(toQuery({ ...NO_FILTERS, range: '7d' }, anchor).from).toBe('2026-12-01T12:00:00.000Z')
  })
})

describe('isFiltered', () => {
  it('ignores the page number', () => {
    expect(isFiltered({ ...NO_FILTERS, page: 9 })).toBe(false)
    expect(isFiltered({ ...NO_FILTERS, range: '15m' })).toBe(true)
    expect(isFiltered({ ...NO_FILTERS, q: '  ' })).toBe(false)
  })
})

describe('pageSummary', () => {
  it('gives a range when there is more than one page', () => {
    expect(pageSummary(0, 50, 81, false)).toBe('1–50 of 81 requests, newest first')
    expect(pageSummary(50, 31, 81, false)).toBe('51–81 of 81 requests, newest first')
  })

  it('gives just the count when everything is on screen', () => {
    expect(pageSummary(0, 5, 5, false)).toBe('5 requests, newest first')
    expect(pageSummary(0, 1, 1, false)).toBe('1 request')
  })

  it('marks a count the gateway stopped at', () => {
    expect(pageSummary(0, 50, 10_000, true)).toBe('1–50 of 10,000+ requests, newest first')
    expect(pageSummary(1500, 50, 10_000, true)).toBe('1,501–1,550 of 10,000+ requests, newest first')
  })
})

describe('withLog', () => {
  it('opens and closes the inspector without touching the filters', () => {
    const params = new URLSearchParams('outcome=error&page=2')
    expect(withLog(params, CHANNEL)).toBe(`?outcome=error&page=2&log=${CHANNEL}`)
    expect(withLog(new URLSearchParams(`outcome=error&log=${CHANNEL}`), PROVIDER)).toBe(`?outcome=error&log=${PROVIDER}`)
    expect(withLog(new URLSearchParams(`outcome=error&log=${CHANNEL}`), null)).toBe('?outcome=error')
    expect(withLog(new URLSearchParams(`log=${CHANNEL}`), null)).toBe('')
    // The input is not modified.
    expect(params.has('log')).toBe(false)
  })
})

describe('openedFromList', () => {
  it('recognises only its own marker', () => {
    expect(openedFromList(OPENED_FROM_LIST)).toBe(true)
    expect(openedFromList({ ...OPENED_FROM_LIST })).toBe(true)
    expect(openedFromList(null)).toBe(false)
    expect(openedFromList(undefined)).toBe(false)
    expect(openedFromList('list')).toBe(false)
    expect(openedFromList({ inspector: true })).toBe(false)
  })
})
