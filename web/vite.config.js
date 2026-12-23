import solid from '@solidjs/vite-plugin'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [solid()],
  // Prepare every page's packages up front, so none reloads halfway.
  optimizeDeps: { entries: ['example/index.html', 'test/*.ts'] }
})
