import { defineConfig, devices } from '@playwright/test';

import { SPANISH } from './e2e/servers.ts';

// `BROWSERS=chromium,firefox,webkit pnpm e2e` runs the others too.
const browsers = (process.env.BROWSERS ?? 'chromium').split(',');

export default defineConfig({
  testDir: 'e2e',
  globalSetup: './e2e/servers.ts',
  // The tests of one server book in the same agenda.
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: process.env.CI ? [['github'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: SPANISH,
    locale: 'es-ES',
    timezoneId: 'Europe/Madrid',
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [
    { name: 'chromium', use: { ...devices['Pixel 7'] } },
    // Firefox has no phone emulation: only the size.
    { name: 'firefox', use: { ...devices['Desktop Firefox'], viewport: { width: 412, height: 839 } } },
    { name: 'webkit', use: { ...devices['iPhone 14'] } },
  ]
    .filter(({ name }) => browsers.includes(name))
    .map(({ name, use }) => ({
      name,
      use: { ...use, locale: 'es-ES', timezoneId: 'Europe/Madrid' },
    })),
});
