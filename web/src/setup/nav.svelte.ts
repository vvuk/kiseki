// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Setup's hash routes (proposal section 2): `#/` home, `#/file/<id>` the
// editor of a printer config, include or template, `#/board/<id>` a board
// file's editor, `#/boards`, `#/firmware`. A guard (an unsaved draft) can
// hold a change of route: the address goes back and the guard decides.
import type { FileId } from './types';

export type Route = { page: 'home' } | { page: 'boards' } | { page: 'firmware' } | { page: 'file'; id: FileId } | { page: 'unknown'; path: string };

export function parseRoute(hash: string): Route {
  const h = hash.replace(/^#/, '').split('?')[0] || '/';
  if (h === '/' || h === '') return { page: 'home' };
  if (h === '/boards') return { page: 'boards' };
  if (h === '/firmware') return { page: 'firmware' };
  if (h === '/printer') return { page: 'file', id: 'printer' };
  let m = /^\/file\/(.+)$/.exec(h);
  if (m) return { page: 'file', id: safeDecode(m[1]) };
  m = /^\/board\/(.+)$/.exec(h);
  if (m) return { page: 'file', id: `board:${safeDecode(m[1])}` };
  return { page: 'unknown', path: h };
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** The address of a file's editor. */
export function hrefFor(id: FileId): string {
  if (id.startsWith('board:')) return `#/board/${encodeURIComponent(id.slice(6))}`;
  return `#/file/${encodeURIComponent(id)}`;
}

/** Asked before the route changes: true lets it change. */
export type Guard = (to: string) => Promise<boolean>;

export class Nav {
  hash = $state(location.hash);
  route = $derived(parseRoute(this.hash));
  private guard: Guard | null = null;
  private passing: string | null = null;

  constructor() {
    addEventListener('hashchange', () => void this.changed());
  }

  setGuard(g: Guard | null): void {
    this.guard = g;
  }

  go(hash: string): void {
    if (location.hash === hash) return;
    location.hash = hash;
  }

  private async changed(): Promise<void> {
    const to = location.hash;
    if (to === this.hash) return;
    if (this.passing === to) {
      this.passing = null;
      this.hash = to;
      return;
    }
    if (this.guard) {
      const from = this.hash;
      // Back where the page is while the guard asks.
      history.replaceState(null, '', from || '#/');
      if (!(await this.guard(to))) return;
      this.passing = to;
      location.hash = to;
      return;
    }
    this.hash = to;
  }
}
