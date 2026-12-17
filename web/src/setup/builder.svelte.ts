// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the printer builder reads besides the draft: the files the config
// includes (read and outlined, so the components they define show and the
// checklist sees the merged config) and the resources of the devices'
// boards. Loaded as the draft names them, each once per page.
import { SvelteMap } from 'svelte/reactivity';
import { argOf, type Layer } from './builder';
import type { Session } from './session.svelte';
import type { BoardResources, OutlineNode } from './types';

export type Included = { nodes: OutlineNode[]; text: string } | { error: string };

export class BuilderData {
  readonly includes = new SvelteMap<string, Included>();
  /** Per board id; null: it could not be read. */
  readonly boards = new SvelteMap<string, BoardResources | null>();
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping, not shown
  private asked = new Set<string>();

  constructor(private session: Session) {}

  /** Read what `nodes` (the draft's top level) needs and is not read. */
  sync(includes: string[], boards: string[]): void {
    for (const name of includes) this.loadInclude(name);
    for (const b of boards) this.loadBoard(b);
  }

  private loadInclude(name: string): void {
    const k = `include:${name}`;
    if (this.asked.has(k)) return;
    this.asked.add(k);
    void (async () => {
      let v: Included;
      try {
        const r = await this.session.api.read(k);
        const o = await this.session.api.outline(r.text, 'include');
        v = 'nodes' in o ? { nodes: o.nodes, text: r.text } : { error: o.parse_error.message };
      } catch (e) {
        v = { error: e instanceof Error ? e.message : String(e) };
      }
      this.includes.set(name, v);
      // An include's own includes come before it.
      if ('nodes' in v) for (const n of v.nodes) if (n.name === 'include' && argOf(n)) this.loadInclude(argOf(n)!);
    })();
  }

  private loadBoard(board: string): void {
    const k = `board:${board}`;
    if (!board || this.asked.has(k)) return;
    this.asked.add(k);
    this.session.boardResources(board).then(
      (r) => this.boards.set(board, r),
      () => this.boards.set(board, null),
    );
  }

  /** Read a board again (a draft changed it, or it failed). */
  retryBoard(board: string): void {
    this.asked.delete(`board:${board}`);
    this.session.forgetBoard(board);
    this.loadBoard(board);
  }
}

/** The layers of the config: each include (its own includes first), then
 *  this file. An include not read yet adds nothing. */
export function layersOf(own: OutlineNode[], includes: ReadonlyMap<string, Included>): Layer[] {
  const out: Layer[] = [];
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local to the walk
  const seen = new Set<string>();
  const walk = (nodes: OutlineNode[]) => {
    for (const n of nodes) {
      const name = n.name === 'include' ? argOf(n) : null;
      if (!name || seen.has(name)) continue;
      seen.add(name);
      const inc = includes.get(name);
      if (inc && 'nodes' in inc) {
        walk(inc.nodes);
        out.push({ from: name, nodes: inc.nodes });
      }
    }
  };
  walk(own);
  out.push({ from: null, nodes: own });
  return out;
}
