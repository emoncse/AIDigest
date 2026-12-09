import { Suspense, useEffect } from 'react'
import { Outlet } from 'react-router'

import { LoadingState } from '@/components/query-state'
import { SidebarInset, SidebarProvider } from '@/components/ui/sidebar'
import { liveFeed } from '@/lib/live'

import { AppSidebar } from './app-sidebar'

/** The signed-in frame: navigation on the left, the current page on the right, one live feed for both. */
export function AppShell() {
  useEffect(() => {
    liveFeed.start()
    return () => liveFeed.stop()
  }, [])

  return (
    <SidebarProvider>
      <AppSidebar />
      <SidebarInset className="min-w-0">
        <Suspense fallback={<LoadingState />}>
          <Outlet />
        </Suspense>
      </SidebarInset>
    </SidebarProvider>
  )
}
