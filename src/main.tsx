import './fonts.css'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { App } from './App'
import { installGrain } from './lib/grain'
import './styles.css'
import './styles/import.css'

async function start() {
  // In a plain browser during development there is no Rust backend, so a mock one answers instead.
  // The condition is a compile-time constant in production builds, so the mock is not bundled.
  if (import.meta.env.DEV && !('__TAURI_INTERNALS__' in window)) {
    const { installMockBackend } = await import('./dev/mock')
    installMockBackend()
  }
  installGrain()
  createRoot(document.getElementById('root') as HTMLElement).render(
    <StrictMode>
      <App />
    </StrictMode>
  )
}

void start()
