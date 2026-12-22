import { defineConfig } from 'vitest/config';

// Each test starts a container and waits for the line the node prints when it is ready, which the kit bounds at
// thirty seconds; a test outlives that, so the failure that ends it is the kit's and names what it waited for.
export default defineConfig({
  test: {
    include: ['examples/**/*.test.ts'],
    passWithNoTests: false,
    testTimeout: 90_000,
    hookTimeout: 90_000,
  },
});
