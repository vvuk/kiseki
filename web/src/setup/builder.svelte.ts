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
import type { BoardResources, FileId, OutlineNode } from './types';

/** An include as read (`id`: the file found), or why not. */
export type Included = { id: FileId; nodes: OutlineNode[]; text: string } | { error: string };

/** The key of an include in `BuilderData.includes`: a name means another
 *  file in another including file. `from`: that file, null for the config. */
export const includeKey = (from: FileId | null, name: string): string => (from ? `${pathOf(from)} > ${name}` : name);

const pathOf = (id: FileId): string => id.slice('include:'.length);

export class BuilderData {
  /** By `includeKey`. */
  readonly includes = new SvelteMap<string, Included>();
  /** Per board id; null: it could not be read. */
  readonly boards = new SvelteMap<string, BoardResources | null>();
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping, not shown
  private asked = new Set<string>();

  constructor(private session: Session) {}

  /** Read what `nodes` (the draft's top level) needs and is not read. */
  sync(includes: string[], boards: string[]): void {
    for (const name of includes) this.loadInclude(null, name);
    for (const b of boards) this.loadBoard(b);
  }

  private loadInclude(from: FileId | null, name: string): void {
    const key = includeKey(from, name);
    if (this.asked.has(`include:${key}`)) return;
    this.asked.add(`include:${key}`);
    void (async () => {
      let v: Included;
      try {
        const r = await this.session.api.read(`include:${name}`, undefined, from ?? 'printer');
        const o = await this.session.api.outline(r.text, 'include');
        v = 'nodes' in o ? { id: r.info.id, nodes: o.nodes, text: r.text } : { error: o.parse_error.message };
      } catch (e) {
        v = { error: e instanceof Error ? e.message : String(e) };
      }
      this.includes.set(key, v);
      // An include's own includes come before it.
      if ('nodes' in v) for (const n of v.nodes) if (n.name === 'include' && argOf(n)) this.loadInclude(v.id, argOf(n)!);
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
  const walk = (nodes: OutlineNode[], from: FileId | null) => {
    for (const n of nodes) {
      const name = n.name === 'include' ? argOf(n) : null;
      const inc = name ? includes.get(includeKey(from, name)) : undefined;
      if (!inc || !('nodes' in inc) || seen.has(inc.id)) continue;
      seen.add(inc.id);
      walk(inc.nodes, inc.id);
      out.push({ from: pathOf(inc.id), nodes: inc.nodes });
    }
  };
  walk(own, null);
  out.push({ from: null, nodes: own });
  return out;
}

/** The text of the included file a layer is from (`Layer.from`). */
export function includeText(includes: ReadonlyMap<string, Included>, from: string): string | null {
  for (const v of includes.values()) if ('id' in v && pathOf(v.id) === from) return v.text;
  return null;
}
