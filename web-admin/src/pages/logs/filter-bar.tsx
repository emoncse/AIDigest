import { FilterX, Search, X } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'

import { Button } from '@/components/ui/button'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from '@/components/ui/input-group'
import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { Channel, LogOutcome, LogSource, Provider } from '@/lib/types'
import { cn } from '@/lib/utils'

import { type Filters, isFiltered, OUTCOMES, type RangeKey, RANGES, SOURCES } from './filters'

const SEARCH_DELAY_MS = 300
const MAX_SEARCH_CHARS = 200

/**
 * The search field. Typing is local and reaches the address (and so the
 * gateway) once it pauses. The address can also change underneath it, through
 * Back, a link or "Clear filters", and then the field follows the address.
 */
function SearchBox({ value, onCommit }: { value: string; onCommit: (text: string) => void }) {
  const [text, setText] = useState(value)
  // `sent` is what this field last asked for and `seen` the last value handed
  // down. A new value that is not our own request coming back replaces the text.
  const [sent, setSent] = useState(value)
  const [seen, setSeen] = useState(value)
  if (value !== seen) {
    setSeen(value)
    if (value !== sent) {
      setText(value)
      setSent(value)
    }
  }

  const commit = useRef(onCommit)
  useEffect(() => {
    commit.current = onCommit
  })

  const wanted = text.trim()
  useEffect(() => {
    if (wanted === sent) return
    const timer = setTimeout(() => {
      setSent(wanted)
      commit.current(wanted)
    }, SEARCH_DELAY_MS)
    return () => clearTimeout(timer)
  }, [wanted, sent])

  function commitNow(next: string) {
    setText(next)
    const trimmed = next.trim()
    if (trimmed !== sent) {
      setSent(trimmed)
      onCommit(trimmed)
    }
  }

  return (
    <InputGroup className="min-w-56 flex-1 basis-64">
      <InputGroupAddon>
        <Search aria-hidden="true" />
      </InputGroupAddon>
      <InputGroupInput
        type="search"
        value={text}
        maxLength={MAX_SEARCH_CHARS}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter') commitNow(text)
        }}
        placeholder="Search messages, errors, models and names, or paste a request id"
        aria-label="Search requests"
        autoComplete="off"
        spellCheck={false}
        // The clear button below replaces the browser's own.
        className="[&::-webkit-search-cancel-button]:hidden"
      />
      {text !== '' && (
        <InputGroupAddon align="inline-end">
          <InputGroupButton size="icon-xs" aria-label="Clear search" title="Clear search" onClick={() => commitNow('')}>
            <X />
          </InputGroupButton>
        </InputGroupAddon>
      )}
    </InputGroup>
  )
}

interface Option {
  value: string
  label: string
}

/** Radix's select has no "nothing chosen" item value, so "any" needs a name of its own. */
const ANY = 'any'

function FilterSelect({
  label,
  any,
  value,
  options,
  onChange,
}: {
  /** What is being filtered, for assistive technology: "Channel". */
  label: string
  /** The wording of no filter: "All channels". */
  any: string
  value: string
  options: readonly Option[]
  onChange: (value: string) => void
}) {
  return (
    <Select value={value || ANY} onValueChange={(next) => onChange(next === ANY ? '' : next)}>
      <SelectTrigger
        aria-label={label}
        // A filter that is narrowing the list looks different from one that is not.
        className={cn('max-w-52', value !== '' && 'border-brand/60 bg-brand/5 dark:bg-brand/10')}
      >
        <SelectValue />
      </SelectTrigger>
      <SelectContent position="popper" align="start" className="max-w-72">
        <SelectItem value={ANY}>{any}</SelectItem>
        {options.length > 0 && <SelectSeparator />}
        {options.map((option) => (
          <SelectItem key={option.value} value={option.value}>
            <span className="truncate">{option.label}</span>
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

/** The list's options plus the chosen value, when the list does not have it (a deleted channel still has log entries). */
function withChosen(options: Option[], value: string, loaded: boolean, missing: string): Option[] {
  if (value === '' || options.some((option) => option.value === value)) return options
  return [...options, { value, label: loaded ? missing : 'Loading…' }]
}

const RANGE_OPTIONS = (Object.keys(RANGES) as RangeKey[])
  .filter((key) => key !== 'all')
  .map((key) => ({ value: key, label: RANGES[key].label }))
const OUTCOME_OPTIONS = (Object.keys(OUTCOMES) as LogOutcome[]).map((key) => ({ value: key, label: OUTCOMES[key] }))
const SOURCE_OPTIONS = (Object.keys(SOURCES) as LogSource[]).map((key) => ({ value: key, label: SOURCES[key] }))

interface FilterBarProps {
  filters: Filters
  /** Undefined until loaded. */
  channels: readonly Channel[] | undefined
  providers: readonly Provider[] | undefined
  onChange: (patch: Partial<Filters>) => void
  onClear: () => void
}

export function FilterBar({ filters, channels, providers, onChange, onClear }: FilterBarProps) {
  const channelOptions = withChosen(
    (channels ?? []).map((channel) => ({ value: channel.id, label: channel.name })),
    filters.channelId,
    channels !== undefined,
    'Deleted channel',
  )
  const providerOptions = withChosen(
    (providers ?? []).map((provider) => ({ value: provider.id, label: provider.name })),
    filters.providerId,
    providers !== undefined,
    'Deleted provider',
  )

  return (
    <div role="search" aria-label="Filter requests" className="flex flex-wrap items-center gap-2 p-3">
      <SearchBox value={filters.q} onCommit={(q) => onChange({ q })} />
      <FilterSelect
        label="Channel"
        any="All channels"
        value={filters.channelId}
        options={channelOptions}
        onChange={(channelId) => onChange({ channelId })}
      />
      <FilterSelect
        label="Provider"
        any="All providers"
        value={filters.providerId}
        options={providerOptions}
        onChange={(providerId) => onChange({ providerId })}
      />
      <FilterSelect
        label="Outcome"
        any="Any outcome"
        value={filters.outcome}
        options={OUTCOME_OPTIONS}
        onChange={(outcome) => onChange({ outcome: outcome as LogOutcome | '' })}
      />
      <FilterSelect
        label="Source"
        any="Any source"
        value={filters.source}
        options={SOURCE_OPTIONS}
        onChange={(source) => onChange({ source: source as LogSource | '' })}
      />
      <FilterSelect
        label="Time range"
        any={RANGES.all.label}
        value={filters.range === 'all' ? '' : filters.range}
        options={RANGE_OPTIONS}
        onChange={(range) => onChange({ range: (range || 'all') as RangeKey })}
      />
      {isFiltered(filters) && (
        <Button variant="ghost" size="sm" onClick={onClear} className="text-muted-foreground">
          <FilterX data-icon="inline-start" />
          Clear filters
        </Button>
      )}
    </div>
  )
}
