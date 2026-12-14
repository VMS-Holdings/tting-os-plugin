import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// Served from tting-os-plugin://folders/ (a custom scheme), so every asset path is relative.
export default defineConfig({
  base: './',
  plugins: [react()],
  build: { target: 'safari16', outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 1000 },
})
