import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { RouterProvider, createRouter } from '@tanstack/react-router'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './i18n'
import { ApiError } from './lib/api'
import './index.css'
import { routeTree } from './routeTree.gen'
import { followSystem } from './theme/theme'

followSystem()

// A refusal (module off, not signed in, not found) will not change on a second try; only a broken connection or a 5xx may.
const retryOnce = (count: number, error: Error) => count < 1 && !(error instanceof ApiError && error.status < 500)
const queryClient = new QueryClient({ defaultOptions: { queries: { retry: retryOnce, refetchOnWindowFocus: false } } })
const router = createRouter({ routeTree, context: { queryClient }, defaultPreload: 'intent' })

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router
  }
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  </StrictMode>,
)
