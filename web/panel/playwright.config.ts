import { defineConfig, devices } from '@playwright/test';

import { PAGES } from './e2e/servers.ts';

export default defineConfig({
  testDir: 'e2e',
  globalSetup: './e2e/servers.ts',
  // They share one server and its mailbox.
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: process.env.CI ? [['github'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: PAGES,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Pixel 7'], locale: 'en-GB' } }],
});
