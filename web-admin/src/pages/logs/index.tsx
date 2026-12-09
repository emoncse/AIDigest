import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { ChevronLeft, ChevronRight, FlaskConical, RefreshCw, ScrollText, SearchX } from 'lucide-react'
import { useCallback, useMemo, useRef, useState } from 'react'
import { Link, useLocation, useNavigate, useSearchParams } from 'react-router'

import { PageBody, PageHeader } from '@/components/page'
import { ErrorState } from '@/components/query-state'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Spinner } from '@/components/ui/spinner'
import { useChannels } from '@/hooks/use-channels'
import { useRequestEvents } from '@/hooks/use-live'
import { useMeta } from '@/hooks/use-meta'
import { useProviders } from '@/hooks/use-providers'
import { api } from '@/lib/api'
import { formatBytes, formatInteger, plural } from '@/lib/format'
import { keys } from '@/lib/query'

import { FilterBar } from './filter-bar'
import {
  type Filters,
  isFiltered,
  NO_FILTERS,
  OPENED_FROM_LIST,
  openedFromList,
  PAGE_SIZE,
  pageSummary,
  readFilters,
  toQuery,
  withLog,
  writeFilters,
} from './filters'
import { Inspector } from './inspector'
import { LogTable, LogTableSkeleton } from './log-table'

export default function LogsPage() {
  const [params, setParams] = useSearchParams()
  const location = useLocation()
  const navigate = useNavigate()
  const filters = useMemo(() => readFilters(params), [params])
  const openId = params.get('log')

  const channels = useChannels()
  const providers = useProviders()
  const meta = useMeta()

  // The list is a snapshot: it shows the log as of the last refresh and does
  // not move while it is being read. `asOf` is when that was.
  const [asOf, setAsOf] = useState(() => Date.now())
  const query = useMemo(() => toQuery(filters, asOf), [filters, asOf])
  const logs = useQuery({
    queryKey: keys.logs(query, asOf),
    queryFn: ({ signal }) => api.logs.search(query, signal),
    placeholderData: keepPreviousData,
    refetchOnWindowFocus: false,
  })

  // Requests that have finished since the snapshot, so the reader knows there is more to fetch.
  const [arrived, setArrived] = useState(0)
  useRequestEvents(useCallback(() => setArrived((count) => count + 1), []))

  const refresh = useCallback(() => {
    setAsOf(Date.now())
    setArrived(0)
  }, [])

  const top = useRef<HTMLDivElement>(null)

  /** Changes what is listed. A different search starts from its first page and from a fresh snapshot. */
  const changeFilters = useCallback(
    (patch: Partial<Filters>) => {
      refresh()
      setParams((current) => writeFilters(current, { ...readFilters(current), page: 1, ...patch }), { replace: true })
    },
    [refresh, setParams],
  )

  function goToPage(page: number) {
    setParams((current) => writeFilters(current, { ...readFilters(current), page }), { replace: true })
    top.current?.scrollIntoView({ block: 'nearest' })
  }

  // Opening a request adds a history entry, so Back closes the inspector.
  // Closing it by any other means takes that entry away again; an inspector
  // that was arrived at by a link has no such entry, and just drops the id.
  const searchFor = useCallback((id: string) => withLog(params, id), [params])
  const openLog = useCallback(
    (id: string) => navigate({ search: withLog(params, id) }, { state: OPENED_FROM_LIST }),
    [navigate, params],
  )
  const stepTo = useCallback(
    (id: string) => navigate({ search: withLog(params, id) }, { replace: true, state: location.state }),
    [navigate, params, location.state],
  )
  const closeLog = useCallback(() => {
    if (openedFromList(location.state)) navigate(-1)
    else navigate({ search: withLog(params, null) }, { replace: true })
  }, [navigate, params, location.state])

  const page = logs.data
  const rows = page?.data ?? []
  const filtered = isFiltered(filters)
  const offset = (filters.page - 1) * PAGE_SIZE
  const hasOlder = page ? (page.total_capped ? rows.length === PAGE_SIZE : offset + rows.length < page.total) : false
  const pageCount = page && !page.total_capped ? Math.max(1, Math.ceil(page.total / PAGE_SIZE)) : null

  const openIndex = openId ? rows.findIndex((row) => row.id === openId) : -1
  const openRow = openIndex >= 0 ? (rows[openIndex] ?? null) : null

  const refreshLabel =
    arrived > 0 ? `Refresh: ${plural(arrived, 'request')} finished since this list was loaded` : 'Refresh the list'

  return (
    <>
      <PageHeader
        title="Audit logs"
        description="Every request, recorded after its response was sent"
        actions={
          <Button variant="outline" size="sm" onClick={refresh} aria-label={refreshLabel} title={refreshLabel}>
            {logs.isFetching ? <Spinner data-icon="inline-start" /> : <RefreshCw data-icon="inline-start" />}
            Refresh
            {arrived > 0 && (
              <Badge className="h-4 px-1.5 text-[0.65rem] tabular-nums">{arrived > 99 ? '99+' : arrived} new</Badge>
            )}
          </Button>
        }
      />
      <PageBody>
        <div ref={top} className="scroll-mt-16 overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
          <FilterBar
            filters={filters}
            channels={channels.data}
            providers={providers.data}
            onChange={changeFilters}
            onClear={() => changeFilters(NO_FILTERS)}
          />

          <div className="border-t">
            {logs.isPending ? (
              <LogTableSkeleton />
            ) : logs.isError ? (
              <ErrorState
                className="rounded-none border-0"
                title="Could not load the audit log"
                error={logs.error}
                onRetry={() => void logs.refetch()}
              />
            ) : rows.length > 0 ? (
              <LogTable
                rows={rows}
                selectedId={openId}
                searchFor={searchFor}
                onOpen={openLog}
                stale={logs.isPlaceholderData}
              />
            ) : filters.page > 1 ? (
              <Empty>
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <SearchX />
                  </EmptyMedia>
                  <EmptyTitle>Nothing on page {formatInteger(filters.page)}</EmptyTitle>
                  <EmptyDescription>The results end before this page.</EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  <Button variant="outline" size="sm" onClick={() => goToPage(1)}>
                    Back to the first page
                  </Button>
                </EmptyContent>
              </Empty>
            ) : filtered ? (
              <Empty>
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <SearchX />
                  </EmptyMedia>
                  <EmptyTitle>No requests match</EmptyTitle>
                  <EmptyDescription>Nothing in the audit log fits these filters.</EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  <Button variant="outline" size="sm" onClick={() => changeFilters(NO_FILTERS)}>
                    Clear filters
                  </Button>
                </EmptyContent>
              </Empty>
            ) : (
              <Empty>
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <ScrollText />
                  </EmptyMedia>
                  <EmptyTitle>No requests yet</EmptyTitle>
                  <EmptyDescription>
                    Each request through a channel is recorded here once its response has been sent: what the client
                    asked, what went upstream, and what came back.
                  </EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  <Button asChild variant="outline" size="sm">
                    <Link to="/playground">
                      <FlaskConical data-icon="inline-start" />
                      Send one from the playground
                    </Link>
                  </Button>
                </EmptyContent>
              </Empty>
            )}
          </div>

          {page && rows.length > 0 && (
            <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t px-4 py-2.5">
              <p className="text-sm text-muted-foreground tabular-nums" role="status">
                {pageSummary(offset, rows.length, page.total, page.total_capped)}
              </p>
              <div className="flex items-center gap-2">
                <span className="text-xs text-muted-foreground tabular-nums">
                  Page {formatInteger(filters.page)}
                  {pageCount !== null && ` of ${formatInteger(pageCount)}`}
                </span>
                <Button variant="outline" size="sm" disabled={filters.page <= 1} onClick={() => goToPage(filters.page - 1)}>
                  <ChevronLeft data-icon="inline-start" />
                  Newer
                </Button>
                <Button variant="outline" size="sm" disabled={!hasOlder} onClick={() => goToPage(filters.page + 1)}>
                  Older
                  <ChevronRight data-icon="inline-end" />
                </Button>
              </div>
            </div>
          )}
        </div>

        {meta.data && (
          <p className="px-1 text-xs text-muted-foreground">
            {meta.data.log_retention_days !== null
              ? `Entries are deleted after ${plural(meta.data.log_retention_days, 'day')}.`
              : 'Entries are kept until they are deleted from the database.'}{' '}
            A request or response body over {formatBytes(meta.data.log_max_body_bytes)} is stored as its first part only.
          </p>
        )}
      </PageBody>

      <Inspector
        id={openId}
        summary={openRow}
        newerId={openIndex > 0 ? (rows[openIndex - 1]?.id ?? null) : null}
        olderId={openIndex >= 0 ? (rows[openIndex + 1]?.id ?? null) : null}
        onStep={stepTo}
        onClose={closeLog}
      />
    </>
  )
}
