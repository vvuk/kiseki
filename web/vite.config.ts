// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// `npm run dev` proxies the monitor's endpoints to a running
// `kiseki-monitor --web` (KISEKI_MONITOR overrides the address).
const monitor = process.env.KISEKI_MONITOR ?? 'http://127.0.0.1:8765';

export default defineConfig({
  plugins: [svelte()],
  base: './',
  server: {
    proxy: {
      '/ws': { target: monitor.replace(/^http/, 'ws'), ws: true },
      '/history': monitor,
    },
  },
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 400 },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
});
