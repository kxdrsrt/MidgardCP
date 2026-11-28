import path from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import { tanstackRouter } from '@tanstack/router-plugin/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

// The Rust binary embeds dist/ and serves it; in development Vite proxies the API to `midgardcp serve`.
export default defineConfig({
  plugins: [tanstackRouter({ target: 'react', autoCodeSplitting: true }), react(), tailwindcss()],
  resolve: { alias: { '@': path.resolve(import.meta.dirname, './src') } },
  server: {
    port: 5173,
    proxy: { '/api': 'http://127.0.0.1:8080', '/healthz': 'http://127.0.0.1:8080', '/media': 'http://127.0.0.1:8080', '/theme.css': 'http://127.0.0.1:8080' },
  },
  build: { outDir: 'dist', sourcemap: false },
  test: { environment: 'jsdom', globals: false, exclude: ['e2e/**', 'node_modules/**'] },
})
