import { QueryClientProvider } from '@tanstack/react-query'
import { lazy } from 'react'
import { createBrowserRouter, isRouteErrorResponse, Link, useRouteError } from 'react-router'
import { RouterProvider } from 'react-router/dom'

import { AppShell } from '@/components/layout/app-shell'
import { ErrorState, LoadingState } from '@/components/query-state'
import { Button } from '@/components/ui/button'
import { Toaster } from '@/components/ui/sonner'
import { TooltipProvider } from '@/components/ui/tooltip'
import { useSession } from '@/hooks/use-session'
import { queryClient } from '@/lib/query'
import { LoginPage } from '@/pages/login'

// Each page is its own chunk: the charts, the code editor and the diff viewer
// are only downloaded by the pages that use them.
const OverviewPage = lazy(() => import('@/pages/overview'))
const ChannelsPage = lazy(() => import('@/pages/channels'))
const ChannelEditorPage = lazy(() => import('@/pages/channels/editor'))
const ProvidersPage = lazy(() => import('@/pages/providers'))
const PlaygroundPage = lazy(() => import('@/pages/playground'))
const LogsPage = lazy(() => import('@/pages/logs'))

/** Shows the app to a signed-in operator and the sign-in form to everyone else, at whatever URL they asked for. */
function SessionGate() {
  const session = useSession()

  if (session.isPending) return <LoadingState label="Connecting to the gateway…" className="min-h-svh" />
  if (session.isError) {
    return (
      <main className="flex min-h-svh items-center justify-center p-6">
        <ErrorState
          className="max-w-md"
          title="The gateway is not answering"
          error={session.error}
          onRetry={() => void session.refetch()}
        />
      </main>
    )
  }
  return session.data.authenticated ? <AppShell /> : <LoginPage />
}

function RouteError() {
  const error = useRouteError()
  const notFound = isRouteErrorResponse(error) && error.status === 404
  return (
    <main className="flex min-h-svh flex-col items-center justify-center gap-4 p-6 text-center">
      <h1 className="text-lg font-semibold">{notFound ? 'Page not found' : 'Something broke on this page'}</h1>
      <p className="max-w-md text-sm text-muted-foreground">
        {notFound
          ? 'There is nothing at this address.'
          : error instanceof Error
            ? error.message
            : 'An unexpected error stopped the page from rendering.'}
      </p>
      <Button asChild variant="outline">
        <a href="/">Back to the overview</a>
      </Button>
    </main>
  )
}

function NotFound() {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-4 p-10 text-center">
      <h1 className="text-lg font-semibold">Page not found</h1>
      <p className="text-sm text-muted-foreground">There is nothing at this address.</p>
      <Button asChild variant="outline">
        <Link to="/">Back to the overview</Link>
      </Button>
    </div>
  )
}

const router = createBrowserRouter([
  {
    element: <SessionGate />,
    errorElement: <RouteError />,
    children: [
      { index: true, element: <OverviewPage /> },
      { path: 'channels', element: <ChannelsPage /> },
      { path: 'channels/new', element: <ChannelEditorPage /> },
      { path: 'channels/:id', element: <ChannelEditorPage /> },
      { path: 'providers', element: <ProvidersPage /> },
      { path: 'playground', element: <PlaygroundPage /> },
      { path: 'logs', element: <LogsPage /> },
      { path: '*', element: <NotFound /> },
    ],
  },
])

export function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={250}>
        <RouterProvider router={router} />
        <Toaster position="bottom-right" closeButton />
      </TooltipProvider>
    </QueryClientProvider>
  )
}
