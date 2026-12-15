// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Plugin } from 'vite';

// The licence notices of the npm packages bundled into `dist`
// (`THIRD-PARTY-NOTICES.txt` beside `index.html`): each package whose code
// is in a chunk, with its name, version, licence and its LICENSE file as
// shipped (MIT and the like require the notice in every copy). Built from
// the modules Rollup actually bundled, so a package added or dropped
// follows by itself. Notices carry their authors' names: an accepted
// exception to "no personal names in files" (docs/decisions.md).
function notices(): Plugin {
  return {
    name: 'kiseki-third-party-notices',
    apply: 'build',
    generateBundle(_options, bundle) {
      const roots = new Set<string>();
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue;
        for (const id of chunk.moduleIds) {
          const m = /^(.*[\\/]node_modules[\\/](?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/.exec(id.replace(/^\0/, ''));
          if (m) roots.add(m[1]);
        }
      }
      const parts: string[] = [];
      for (const root of [...roots].sort()) {
        const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')) as { name: string; version: string; license?: string };
        const file = readdirSync(root).find((f) => /^(licen[cs]e|copying)(\.|$)/i.test(f));
        const text = file ? readFileSync(join(root, file), 'utf8').trim() : `(no licence file in the package; package.json says ${pkg.license ?? 'nothing'})`;
        parts.push(`${pkg.name} ${pkg.version} (${pkg.license ?? 'licence not stated'})\n\n${text}`);
      }
      const head = 'Kiseki web app: third-party software bundled in this build and its licence notices.\nKiseki itself is under the Mozilla Public License 2.0.';
      this.emitFile({ type: 'asset', fileName: 'THIRD-PARTY-NOTICES.txt', source: [head, ...parts].join('\n\n' + '-'.repeat(72) + '\n\n') + '\n' });
    },
  };
}

// `npm run dev` proxies the API and the monitor's feed to a running
// `ks-printer` (KISEKI_DAEMON overrides the address). The daemon checks
// the Origin of the WebSockets: start it with
// `--allow-origin http://localhost:5173`.
const daemon = process.env.KISEKI_DAEMON ?? 'http://127.0.0.1:8780';

export default defineConfig({
  // Tailwind 4 reads `src/styles/app.css` (not under vitest: the tests
  // need no styles); `$lib` is the alias the shadcn-svelte components in
  // `src/lib/ui` import from.
  plugins: [...(process.env.VITEST ? [] : [tailwindcss()]), svelte(), notices()],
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
  // The main chunk is about 500 kB (167 kB gzipped) with the Dashboard
  // (gridstack is its own chunk); splitting the routes is K-852. The
  // limit stays at 500 kB so the next panel shows the warning.
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 500 },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
  resolve: {
    alias: { $lib: fileURLToPath(new URL('./src/lib', import.meta.url)) },
    ...(process.env.VITEST ? { conditions: ['browser'] } : {}),
  },
});
