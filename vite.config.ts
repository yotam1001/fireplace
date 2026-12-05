import { defineConfig } from 'vitest/config'
import react from '@vitejs/plugin-react'

// Tauri expects a fixed dev port and serves the built files from ./dist.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: '127.0.0.1', watch: { ignored: ['**/src-tauri/**'] } },
  // Two pages: the app, and the small window that pops up over games for achievements.
  build: { target: 'chrome120', outDir: 'dist', emptyOutDir: true, rollupOptions: { input: { main: 'index.html', overlay: 'overlay.html' } } },
  test: { environment: 'node', include: ['src/**/*.test.ts'] }
})
