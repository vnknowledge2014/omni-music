import { defineConfig } from 'vitest/config'
import { svelte } from '@sveltejs/vite-plugin-svelte'

export default defineConfig({
  plugins: [svelte()],
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
    globals: true,
    maxWorkers: 4,
    hookTimeout: 20000,
    testTimeout: 20000,
    setupFiles: ['src/test/setup.ts'],
  },
})
