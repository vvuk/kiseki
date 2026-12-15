// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';

// `npm run dev` proxies the API and the monitor's feed to a running
// `ks-printer` (KISEKI_DAEMON overrides the address). The daemon checks
// the Origin of the WebSockets: start it with
// `--allow-origin http://localhost:5173`.
const daemon = process.env.KISEKI_DAEMON ?? 'http://127.0.0.1:8780';

export default defineConfig({
  // Tailwind 4 reads `src/styles/app.css` (not under vitest: the tests
  // need no styles); `$lib` is the alias the shadcn-svelte components in
  // `src/lib/ui` import from.
  plugins: [...(process.env.VITEST ? [] : [tailwindcss()]), svelte()],
  base: './',
  server: {
    proxy: {
      '/monitor/ws': { target: daemon.replace(/^http/, 'ws'), ws: true },
      '/monitor/history': daemon,
      '/api/ws': { target: daemon.replace(/^http/, 'ws'), ws: true },
      // Uploads and the token's login paths.
      '/api': daemon,
    },
  },
  // One chunk of about 465 kB (155 kB gzipped) since Bits UI joined;
  // splitting the routes is a later step.
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 500 },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
  resolve: {
    alias: { $lib: fileURLToPath(new URL('./src/lib', import.meta.url)) },
    ...(process.env.VITEST ? { conditions: ['browser'] } : {}),
  },
});
