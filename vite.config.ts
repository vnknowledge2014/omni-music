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
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('@lucide/svelte') || id.includes('lucide')) {
            return 'lucide'
          }
          if (id.includes('/marked') || id.includes('/dompurify')) {
            return 'markdown'
          }
          if (id.includes('/qrcode') || id.includes('/dijkstrajs') || id.includes('/pngjs')) {
            return 'qrcode'
          }
        },
      },
    },
  },
})
