import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'

// https://vite.dev/config/
export default defineConfig({
  plugins: [svelte()],
  // Tauri expects a fixed port; if this port is not available, it will fail.
  server: {
    port: 5173,
    strictPort: true,
  },
})