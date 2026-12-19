import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['packages/*/src/**/*.test.ts'],
    passWithNoTests: false,
    coverage: {
      provider: 'v8',
      include: ['packages/*/src/**/*.ts'],
      exclude: ['**/*.test.ts', '**/testing/**', '**/wire/gen/**'],
      thresholds: { perFile: true, lines: 100, statements: 100, functions: 100, branches: 90 },
      reporter: ['text', 'lcov'],
    },
  },
});
