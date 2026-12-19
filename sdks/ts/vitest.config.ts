import { defineConfig } from 'vitest/config';

import { GRACE_MS } from './packages/sdk/src/testing/bounded.js';

export default defineConfig({
  test: {
    include: ['packages/*/src/**/*.test.ts'],
    passWithNoTests: false,
    // `bounded` names what it waited for once GRACE_MS has passed; a test must outlive it, or the failure names nothing.
    testTimeout: GRACE_MS + 5_000,
    coverage: {
      provider: 'v8',
      include: ['packages/*/src/**/*.ts'],
      exclude: ['**/*.test.ts', '**/testing/**', '**/wire/gen/**'],
      thresholds: { perFile: true, lines: 100, statements: 100, functions: 100, branches: 90 },
      reporter: ['text', 'lcov'],
    },
  },
});
