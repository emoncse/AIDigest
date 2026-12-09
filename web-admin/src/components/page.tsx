import { ArrowLeft } from 'lucide-react'
import { Link } from 'react-router'

import { Button } from '@/components/ui/button'
import { Separator } from '@/components/ui/separator'
import { SidebarTrigger } from '@/components/ui/sidebar'
import { cn } from '@/lib/utils'

interface PageHeaderProps {
  title: React.ReactNode
  description?: React.ReactNode
  /** Where the back arrow leads, for pages one level down. */
  back?: { to: string; label: string }
  actions?: React.ReactNode
}

/** The single bar at the top of every page: navigation toggle, where you are, what you can do. */
export function PageHeader({ title, description, back, actions }: PageHeaderProps) {
  return (
    <header className="sticky top-0 z-20 flex min-h-14 shrink-0 items-center gap-2 border-b bg-background/85 px-3 backdrop-blur-sm sm:px-5">
      <SidebarTrigger className="-ml-1 text-muted-foreground" />
      <Separator orientation="vertical" className="mr-1 data-vertical:h-4 data-vertical:self-center" />
      {back && (
        <Button asChild variant="ghost" size="icon-sm" className="-ml-1 text-muted-foreground">
          <Link to={back.to} aria-label={back.label} title={back.label}>
            <ArrowLeft />
          </Link>
        </Button>
      )}
      <div className="flex min-w-0 flex-1 items-baseline gap-3 py-2">
        <h1 className="truncate text-[0.95rem] font-semibold tracking-tight">{title}</h1>
        {description && <p className="hidden truncate text-sm text-muted-foreground md:block">{description}</p>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
    </header>
  )
}

export function PageBody({ className, ...props }: React.ComponentProps<'div'>) {
  return <div className={cn('flex flex-1 flex-col gap-5 p-3 sm:p-5', className)} {...props} />
}

/** A titled group of content inside a page. */
export function SectionHeading({
  title,
  description,
  actions,
  className,
}: {
  title: React.ReactNode
  description?: React.ReactNode
  actions?: React.ReactNode
  className?: string
}) {
  return (
    <div className={cn('flex flex-wrap items-end justify-between gap-x-4 gap-y-2', className)}>
      <div className="min-w-0">
        <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
        {description && <p className="mt-0.5 text-sm text-muted-foreground">{description}</p>}
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  )
}
