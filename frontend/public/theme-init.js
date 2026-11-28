// Sets the colour scheme before the first paint (no flash). A file, not an inline script: the CSP allows
// only same-origin scripts.
try {
  var m = localStorage.getItem('midgard.theme') || 'system'
  var light = m === 'light' || (m === 'system' && matchMedia('(prefers-color-scheme: light)').matches)
  document.documentElement.className = light ? 'light' : 'dark'
} catch {}
