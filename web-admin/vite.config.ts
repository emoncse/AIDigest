import { fileURLToPath, URL } from 'node:url'

import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// `pnpm dev` serves the dashboard with hot reload and forwards everything the
// gateway owns to a gateway running locally. The Host header is left as the
// browser sent it, so the gateway's same-origin check on writes still passes.
const gateway = process.env.AIDIGEST_DEV_GATEWAY ?? 'http://127.0.0.1:8787'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
  },
  server: {
    proxy: Object.fromEntries(
      ['/api', '/v1', '/healthz', '/readyz'].map((path) => [path, { target: gateway, changeOrigin: false }]),
    ),
  },
  build: {
    // Embedded into the gateway binary by rust-embed.
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    target: 'es2023',
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            // React and the router are over half of the start-up code and
            // change far less often than the dashboard does. In a file of
            // their own they stay in the browser's cache across upgrades.
            {
              name: 'framework',
              test: /[\\/]node_modules[\\/](?:react|react-dom|react-router|scheduler)[\\/]/,
              priority: 10,
            },
            // The editor core, shared by the prompt editor and the log viewers.
            // The language parsers stay with the page that uses them.
            {
              name: 'codemirror',
              test: /[\\/]node_modules[\\/](?:@codemirror[\\/](?:state|view|language|search)|@lezer[\\/](?:common|lr|highlight)|style-mod|w3c-keyname|crelt|@marijn[\\/]find-cluster-break)[\\/]/,
              priority: 5,
            },
          ],
        },
      },
    },
  },
})
