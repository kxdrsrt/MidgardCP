import { defineConfig, devices } from '@playwright/test'

// End-to-end tests against a running `midgardcp serve`; ../scripts/e2e.sh starts everything.
export default defineConfig({
  testDir: 'e2e',
  timeout: 120_000,
  retries: 0,
  reporter: [['list']],
  use: {
    baseURL: process.env.MIDGARD_E2E_URL ?? 'http://127.0.0.1:18080',
    locale: 'en-US',
    trace: 'retain-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
})
