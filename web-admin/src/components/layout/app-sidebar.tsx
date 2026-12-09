import { FlaskConical, LayoutDashboard, LogOut, ScrollText, Vault, Waypoints, type LucideIcon } from 'lucide-react'
import { NavLink, useLocation } from 'react-router'

import { LogoMark } from '@/components/logo'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarRail,
  SidebarSeparator,
  useSidebar,
} from '@/components/ui/sidebar'
import { useLive } from '@/hooks/use-live'
import { useMeta } from '@/hooks/use-meta'
import { useNow } from '@/hooks/use-now'
import { useLogout } from '@/hooks/use-session'
import { formatRate, formatUptime } from '@/lib/format'
import type { LiveStatus } from '@/lib/live'
import { cn } from '@/lib/utils'

import { ThemeMenuButton } from './theme-toggle'

interface NavItem {
  to: string
  label: string
  icon: LucideIcon
  /** Matches only the exact path (the overview lives at "/"). */
  end?: boolean
}

const NAVIGATION: NavItem[] = [
  { to: '/', label: 'Overview', icon: LayoutDashboard, end: true },
  { to: '/channels', label: 'Channels', icon: Waypoints },
  { to: '/providers', label: 'Providers', icon: Vault },
  { to: '/playground', label: 'Playground', icon: FlaskConical },
  { to: '/logs', label: 'Audit logs', icon: ScrollText },
]

const LIVE_LABEL: Record<LiveStatus, string> = {
  open: 'Live',
  connecting: 'Connecting…',
  reconnecting: 'Reconnecting…',
  idle: 'Paused',
}

/** The feed's state, as a dot with words beside it (or in its tooltip when the sidebar is collapsed). */
function GatewayStatus() {
  const { status, metrics } = useLive()
  const meta = useMeta()
  const now = useNow(30_000)
  const { state } = useSidebar()

  const live = status === 'open'
  const dot = (
    <span className="relative flex size-2 shrink-0" aria-hidden="true">
      <span
        className={cn(
          'size-2 rounded-full',
          live ? 'animate-pulse-dot bg-good' : status === 'idle' ? 'bg-muted-foreground/50' : 'bg-warning',
        )}
      />
    </span>
  )
  const summary = live && metrics ? `${formatRate(metrics.requests_per_second)} req/s` : LIVE_LABEL[status]

  if (state === 'collapsed') {
    return (
      <div className="flex h-8 items-center justify-center" title={`Gateway feed: ${summary}`}>
        {dot}
        <span className="sr-only">Gateway feed: {summary}</span>
      </div>
    )
  }
  return (
    <div className="rounded-lg border bg-background/60 px-2.5 py-2 text-xs">
      <div className="flex items-center gap-2">
        {dot}
        <span className="font-medium">{LIVE_LABEL[status]}</span>
        {live && metrics && (
          <span className="ml-auto text-muted-foreground tabular-nums">
            {formatRate(metrics.requests_per_second)} req/s
          </span>
        )}
      </div>
      {meta.data && (
        <p className="mt-1 truncate text-muted-foreground">
          v{meta.data.version} · up {formatUptime(meta.data.started_at, now)}
        </p>
      )}
    </div>
  )
}

export function AppSidebar() {
  const location = useLocation()
  const logout = useLogout()
  const { isMobile, setOpenMobile } = useSidebar()

  return (
    <Sidebar collapsible="icon">
      <SidebarHeader>
        <div className="flex h-10 items-center gap-2.5 px-1 group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:px-0">
          <LogoMark />
          <div className="min-w-0 leading-tight group-data-[collapsible=icon]:hidden">
            <p className="truncate text-sm font-semibold tracking-tight">AIDigest</p>
            <p className="truncate text-xs text-muted-foreground">AI API gateway</p>
          </div>
        </div>
      </SidebarHeader>

      <SidebarContent>
        <SidebarGroup>
          <SidebarGroupContent>
            <SidebarMenu>
              {NAVIGATION.map((item) => {
                const active = item.end ? location.pathname === item.to : location.pathname.startsWith(item.to)
                return (
                  <SidebarMenuItem key={item.to}>
                    <SidebarMenuButton asChild isActive={active} tooltip={item.label}>
                      <NavLink to={item.to} end={item.end} onClick={() => isMobile && setOpenMobile(false)}>
                        <item.icon className={cn(active && 'text-brand')} />
                        <span>{item.label}</span>
                      </NavLink>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                )
              })}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>

      <SidebarFooter>
        <GatewayStatus />
        <SidebarSeparator className="mx-0" />
        <SidebarMenu>
          <SidebarMenuItem>
            <ThemeMenuButton />
          </SidebarMenuItem>
          <SidebarMenuItem>
            <SidebarMenuButton tooltip="Sign out" onClick={() => logout.mutate()} disabled={logout.isPending}>
              <LogOut />
              <span>Sign out</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  )
}
