/// <reference types="vitest/config" />
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

/** The API is on the same origin as the pages, as it will be in the binary. */
const proxy = Object.fromEntries(
  ['/v1', '/healthz', '/readyz'].map((path) => [
    path,
    process.env.PANEL_API ?? 'http://localhost:8080',
  ]),
);

/** What the build has to work under: nothing inline and nothing from elsewhere. */
const POLICY = [
  "default-src 'none'",
  "script-src 'self'",
  "style-src 'self'",
  "img-src 'self'",
  "connect-src 'self'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join('; ');

export default defineConfig({
  base: '/panel/',
  plugins: [react(), tailwindcss()],
  // Files as they are: the policy does not allow `data:`.
  build: { assetsInlineLimit: 0 },
  server: { proxy },
  preview: { proxy, headers: { 'Content-Security-Policy': POLICY } },
  test: {
    globals: true,
    environment: 'jsdom',
    include: ['src/**/*.test.{ts,tsx}'],
    setupFiles: ['./src/test/setup.ts'],
    css: false,
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,tsx}'],
      exclude: ['src/main.tsx', 'src/test/**'],
      thresholds: { lines: 85, branches: 85, functions: 85, statements: 85 },
    },
  },
});
