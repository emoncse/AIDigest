import { useCallback, useSyncExternalStore } from 'react'

export type Theme = 'dark' | 'light' | 'system'

const STORAGE_KEY = 'aidigest-theme'
const listeners = new Set<() => void>()
const systemDark = window.matchMedia('(prefers-color-scheme: dark)')

function stored(): Theme {
  try {
    const value = localStorage.getItem(STORAGE_KEY)
    if (value === 'dark' || value === 'light' || value === 'system') return value
  } catch {
    // Storage is unavailable (private mode, blocked): the default applies.
  }
  return 'dark'
}

let current: Theme = stored()

function resolve(theme: Theme): 'dark' | 'light' {
  if (theme === 'system') return systemDark.matches ? 'dark' : 'light'
  return theme
}

function apply(): void {
  const dark = resolve(current) === 'dark'
  const root = document.documentElement
  root.classList.toggle('dark', dark)
  root.style.colorScheme = dark ? 'dark' : 'light'
}

function emit(): void {
  apply()
  for (const listener of listeners) listener()
}

// Follow the operating system while "system" is selected, and other tabs always.
systemDark.addEventListener('change', () => {
  if (current === 'system') emit()
})
window.addEventListener('storage', (event) => {
  if (event.key === STORAGE_KEY) {
    current = stored()
    emit()
  }
})

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useTheme(): { theme: Theme; resolved: 'dark' | 'light'; setTheme: (theme: Theme) => void } {
  const theme = useSyncExternalStore(subscribe, () => current)
  // Re-read on every notification: with "system" selected the preference
  // stays the same while what it resolves to changes.
  const resolved = useSyncExternalStore(subscribe, () => resolve(current))

  const setTheme = useCallback((next: Theme) => {
    current = next
    try {
      localStorage.setItem(STORAGE_KEY, next)
    } catch {
      // Not persisted; still applied for this visit.
    }
    emit()
  }, [])

  return { theme, resolved, setTheme }
}
