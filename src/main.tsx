import './fonts.css'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { App } from './App'
import { ErrorBoundary, reportClientError } from './components/ErrorBoundary'
import { installAppearance } from './lib/appearance'
import { installGrain } from './lib/grain'
import { installAwayPause } from './lib/motion'
import './styles/tokens.css'
import './styles.css'
import './styles/import.css'
import './styles/saves.css'
import './styles/badges.css'
import './styles/achievements.css'
import './styles/watch.css'
import './styles/profile.css'
import './styles/hearth.css'
import './styles/themes.css'

// The chosen theme goes on <html> before anything renders, so the window never flashes the default.
installAppearance()

async function start() {
  // In a plain browser during development there is no Rust backend, so a mock one answers instead.
  // The condition is a compile-time constant in production builds, so the mock is not bundled.
  if (import.meta.env.DEV && !('__TAURI_INTERNALS__' in window)) {
    const { installMockBackend } = await import('./dev/mock')
    installMockBackend()
  }
  // Errors outside rendering (an event handler, a promise nobody awaited) go to fireplace.log too.
  window.addEventListener('error', (e) => reportClientError('uncaught error', e.error ?? e.message))
  window.addEventListener('unhandledrejection', (e) => reportClientError('unhandled rejection', e.reason))
  installGrain()
  installAwayPause()
  createRoot(document.getElementById('root') as HTMLElement).render(
    <StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </StrictMode>
  )
}

void start()
