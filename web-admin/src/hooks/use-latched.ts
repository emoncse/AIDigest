import { useState } from 'react'

/**
 * The last value that was not null.
 *
 * A dialog is opened by putting its subject in state and closed by clearing
 * it, but it is still on screen while it animates out. Reading the subject
 * through this keeps the dialog saying what it was about until it is gone.
 */
export function useLatched<T>(value: T | null): T | null {
  const [latched, setLatched] = useState(value)
  if (value !== null && value !== latched) setLatched(value)
  return value ?? latched
}
