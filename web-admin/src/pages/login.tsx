import { KeyRound } from 'lucide-react'
import { useState } from 'react'

import { LogoMark } from '@/components/logo'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Spinner } from '@/components/ui/spinner'
import { useLogin } from '@/hooks/use-session'
import { ApiError, errorMessage } from '@/lib/api'

function describe(error: unknown): { title: string; detail: string } {
  if (error instanceof ApiError) {
    if (error.status === 429) {
      const wait = error.retryAfter ? ` Try again in ${Math.ceil(error.retryAfter / 60)} min.` : ''
      return { title: 'Too many attempts', detail: `Sign-in is paused for this address.${wait}` }
    }
    if (error.status === 401) {
      return { title: 'That token is not right', detail: 'Check the ADMIN_TOKEN the gateway was started with.' }
    }
  }
  return { title: 'Could not sign in', detail: errorMessage(error) }
}

export function LoginPage() {
  const [token, setToken] = useState('')
  const login = useLogin()
  const problem = login.isError ? describe(login.error) : null

  return (
    <main className="flex min-h-svh items-center justify-center bg-background p-6">
      <div className="w-full max-w-sm">
        <div className="mb-8 flex items-center gap-3">
          <LogoMark className="size-9" />
          <div className="leading-tight">
            <p className="text-base font-semibold tracking-tight">AIDigest</p>
            <p className="text-sm text-muted-foreground">Gateway administration</p>
          </div>
        </div>

        <form
          className="flex flex-col gap-5 rounded-xl bg-card p-5 ring-1 ring-foreground/10"
          onSubmit={(event) => {
            event.preventDefault()
            if (token.trim()) login.mutate(token.trim())
          }}
        >
          <Field>
            <FieldLabel htmlFor="admin-token">Admin token</FieldLabel>
            <Input
              id="admin-token"
              type="password"
              autoComplete="current-password"
              autoFocus
              required
              spellCheck={false}
              value={token}
              onChange={(event) => setToken(event.target.value)}
              aria-invalid={login.isError || undefined}
              aria-describedby="admin-token-help"
              className="font-mono"
            />
            <FieldDescription id="admin-token-help">
              The value of <code className="text-foreground">ADMIN_TOKEN</code> in the gateway’s environment. It is
              exchanged for a session cookie and not stored in this browser.
            </FieldDescription>
          </Field>

          {problem && (
            <Alert variant="destructive">
              <AlertTitle>{problem.title}</AlertTitle>
              <AlertDescription>{problem.detail}</AlertDescription>
            </Alert>
          )}

          <Button type="submit" disabled={login.isPending || !token.trim()}>
            {login.isPending ? <Spinner data-icon="inline-start" /> : <KeyRound data-icon="inline-start" />}
            Sign in
          </Button>
        </form>
      </div>
    </main>
  )
}
