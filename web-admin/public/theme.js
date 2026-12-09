// Applies the saved theme before the first paint, so a light-mode user never
// sees a dark flash. Kept as a file (not an inline script) because the
// gateway's Content-Security-Policy only allows scripts from its own origin.
(function () {
  var theme = 'dark'
  try {
    theme = localStorage.getItem('aidigest-theme') || 'dark'
  } catch {
    /* storage unavailable: stay dark */
  }
  var dark = theme === 'dark' || (theme === 'system' && matchMedia('(prefers-color-scheme: dark)').matches)
  var root = document.documentElement
  root.classList.toggle('dark', dark)
  root.style.colorScheme = dark ? 'dark' : 'light'
})()
