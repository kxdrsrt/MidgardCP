// The appearance follows the system unless the user picks one (HIG dark-mode.md: people expect apps to respond to
// their systemwide choice). The choice is stored locally; public/theme-init.js applies it before the first paint.
export type Mode = 'dark' | 'light' | 'system'

const KEY = 'midgard.theme'
const listeners = new Set<() => void>()
const systemLight = () => window.matchMedia('(prefers-color-scheme: light)')

export function getMode(): Mode {
  const v = localStorage.getItem(KEY)
  return v === 'light' || v === 'dark' ? v : 'system'
}

export function applyMode(mode: Mode) {
  const light = mode === 'light' || (mode === 'system' && systemLight().matches)
  document.documentElement.classList.toggle('light', light)
  document.documentElement.classList.toggle('dark', !light)
}

export function setMode(mode: Mode) {
  localStorage.setItem(KEY, mode)
  applyMode(mode)
  listeners.forEach((l) => l())
}

export function subscribeMode(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/** Keeps "system" in step when the OS switches (e.g. automatic dark mode at sunset). */
export function followSystem() {
  systemLight().addEventListener('change', () => {
    if (getMode() === 'system') applyMode('system')
  })
}
