// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// `npm run dev` proxies the monitor's endpoints to a running
// `kiseki-monitor --web` (KISEKI_MONITOR overrides the address).
const monitor = process.env.KISEKI_MONITOR ?? 'http://127.0.0.1:8765';
// The control page's API is proxied to a running `kiseki-printer`
// (KISEKI_DAEMON overrides the address). The daemon checks the Origin of
// the WebSocket: start it with `--allow-origin http://localhost:5173`.
const daemon = process.env.KISEKI_DAEMON ?? 'http://127.0.0.1:8780';

export default defineConfig({
  plugins: [svelte()],
  base: './',
  server: {
    proxy: {
      '/monitor/ws': { target: monitor.replace(/^http/, 'ws'), ws: true },
      '/monitor/history': monitor,
      '/api/ws': { target: daemon.replace(/^http/, 'ws'), ws: true },
      // Uploads and the token's login paths.
      '/api': daemon,
    },
  },
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 400 },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
});
