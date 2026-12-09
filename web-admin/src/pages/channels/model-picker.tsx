import { useQuery } from '@tanstack/react-query'
import { ChevronsUpDown } from 'lucide-react'
import { useState } from 'react'

import { Button } from '@/components/ui/button'
import { Command, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import { api, errorMessage } from '@/lib/api'
import { keys } from '@/lib/query'
import { cn } from '@/lib/utils'

interface ModelPickerProps {
  providerId: string
  providerName: string
  /** Empty: the model the client asks for is passed through. */
  value: string
  onChange: (model: string) => void
  invalid?: boolean
  className?: string
}

/**
 * Chooses the model a route pins. Suggestions come from the provider itself
 * (whatever its stored key may use), but any id can be typed: providers ship
 * models faster than they list them, and a custom endpoint may list none.
 */
export function ModelPicker({ providerId, providerName, value, onChange, invalid = false, className }: ModelPickerProps) {
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')

  const models = useQuery({
    queryKey: keys.providerModels(providerId),
    queryFn: ({ signal }) => api.providers.models(providerId, signal),
    enabled: open && providerId !== '',
    staleTime: 10 * 60_000,
    retry: false,
  })

  const typed = search.trim()
  const listed = models.data ?? []
  const offerTyped = typed !== '' && !listed.includes(typed)

  function choose(model: string) {
    onChange(model)
    setOpen(false)
    setSearch('')
  }

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (!next) setSearch('')
      }}
    >
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          role="combobox"
          aria-expanded={open}
          aria-invalid={invalid || undefined}
          aria-label={`Model for ${providerName}: ${value || 'the model the client asks for'}`}
          className={cn('w-full min-w-0 justify-between gap-2 px-2.5 font-normal', className)}
        >
          {value ? (
            <span className="truncate font-mono text-[0.8125rem]">{value}</span>
          ) : (
            <span className="truncate text-muted-foreground">Client’s choice</span>
          )}
          <ChevronsUpDown data-icon="inline-end" className="text-muted-foreground" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-(--radix-popover-trigger-width) min-w-72 p-0">
        <Command>
          <CommandInput value={search} onValueChange={setSearch} placeholder="Search or type a model id…" />
          <CommandList>
            <CommandGroup>
              <CommandItem value="__passthrough__" forceMount data-checked={value === ''} onSelect={() => choose('')}>
                <div className="flex min-w-0 flex-col">
                  <span>Client’s choice</span>
                  <span className="text-xs text-muted-foreground">Forward whatever model the request names</span>
                </div>
              </CommandItem>
              {offerTyped && (
                <CommandItem value={`__typed__${typed}`} forceMount onSelect={() => choose(typed)}>
                  <span className="truncate">
                    Use <span className="font-mono text-[0.8125rem]">{typed}</span>
                  </span>
                </CommandItem>
              )}
            </CommandGroup>

            {models.isFetching && !models.data && (
              <div className="flex items-center gap-2 px-3 py-3 text-xs text-muted-foreground" role="status">
                <Spinner className="size-3.5" />
                Asking {providerName} for its models…
              </div>
            )}
            {models.isError && (
              <p className="px-3 py-3 text-xs text-muted-foreground" role="status">
                {providerName} did not list its models ({errorMessage(models.error)}). Type the model id instead.
              </p>
            )}
            {models.isSuccess && listed.length === 0 && (
              <p className="px-3 py-3 text-xs text-muted-foreground" role="status">
                {providerName} lists no models. Type the model id instead.
              </p>
            )}
            {listed.length > 0 && (
              <CommandGroup heading={`Available to this key (${listed.length})`}>
                {listed.map((model) => (
                  <CommandItem key={model} value={model} data-checked={value === model} onSelect={() => choose(model)}>
                    <span className="truncate font-mono text-[0.8125rem]">{model}</span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  )
}
