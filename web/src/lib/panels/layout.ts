// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The layout document (docs/proposals/web-ui-proposal.md section 4): the
// tabs a user arranges, each a grid of panels. Pure functions: parse and
// validate a stored or imported text, migrate an older version, the
// shipped default, and the text written back. Nothing here touches
// `localStorage` (`store.svelte.ts` does).
//
// What a reader cannot use is kept, never dropped: a panel of an unknown
// type stays in the document with every field (shown as a placeholder);
// a document of a newer version is kept as text and not interpreted;
// fields this version does not know stay on their object.

/** The version this page writes. */
export const LAYOUT_VERSION = 1;

export const COLUMNS_MIN = 1;
export const COLUMNS_MAX = 24;
export const ROW_PX_MIN = 40;
export const ROW_PX_MAX = 800;
export const ROWS_FIT_MIN = 1;
export const ROWS_FIT_MAX = 48;
export const GAP_MIN = 0;
export const GAP_MAX = 48;

export interface Size {
  w: number;
  h: number;
}

export type Rows = { mode: 'fixed'; px: number } | { mode: 'fit'; count: number };

export interface GridSpec {
  columns: number;
  rows: Rows;
  /** Space between panels, px. */
  gap: number;
}

export interface PanelPlace {
  id: string;
  type: string;
  x: number;
  y: number;
  w: number;
  h: number;
  view: 'basic' | 'advanced';
  options: Record<string, unknown>;
  /** Fields of a newer version, kept as they are. */
  [more: string]: unknown;
}

export interface TabLayout {
  id: string;
  name: string;
  icon: string;
  grid: GridSpec;
  panels: PanelPlace[];
  [more: string]: unknown;
}

export interface LayoutDoc {
  v: number;
  tabs: TabLayout[];
  [more: string]: unknown;
}

/** What validation needs to know of a panel type (null: not known to
 *  this page; the panel is kept as it is). */
export type Known = (type: string) => { min: Size } | null;

/** The outcome of reading a stored or imported text. */
export type Parsed =
  | { kind: 'ok'; doc: LayoutDoc; problems: string[] }
  /** A newer version: kept as text, not interpreted. */
  | { kind: 'newer'; v: number; text: string }
  /** Not a layout at all (bad JSON, wrong shape). */
  | { kind: 'bad'; why: string; text: string };

/** Migrations: `MIGRATIONS[n]` turns a version `n` document into version
 *  `n + 1`. Empty while there is only version 1. */
export type Migration = (doc: Record<string, unknown>) => Record<string, unknown>;
export const MIGRATIONS: Record<number, Migration> = {};

const clampInt = (v: unknown, lo: number, hi: number, dflt: number): number => {
  const n = typeof v === 'number' && Number.isFinite(v) ? Math.round(v) : dflt;
  return Math.min(hi, Math.max(lo, n));
};

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

/** The shipped Dashboard (decided 2026-12-15: 12 columns, 88 px fixed
 *  rows): today's control page, panel by panel. */
export function defaultDashboard(): TabLayout {
  const p = (id: string, type: string, x: number, y: number, w: number, h: number): PanelPlace => ({ id, type, x, y, w, h, view: 'basic', options: {} });
  return {
    id: 'dashboard',
    name: 'Dashboard',
    icon: 'layout-grid',
    grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 },
    panels: [
      p('machine', 'machine', 0, 0, 5, 6),
      p('job', 'job', 5, 0, 7, 6),
      p('objects', 'objects', 0, 6, 12, 5),
      p('jog', 'jog', 0, 11, 5, 4),
      p('files', 'files', 5, 11, 7, 4),
      p('macros', 'macros', 0, 15, 12, 2),
      p('console', 'console', 0, 17, 7, 5),
      p('events', 'events', 7, 17, 5, 5),
    ],
  };
}

export function defaultLayout(): LayoutDoc {
  return { v: LAYOUT_VERSION, tabs: [defaultDashboard()] };
}

/** Bring a document of an older version up to `LAYOUT_VERSION` through
 *  `migrations`; a version without a migration stops there (and is read
 *  as it is). */
export function migrate(raw: Record<string, unknown>, migrations: Record<number, Migration> = MIGRATIONS, target = LAYOUT_VERSION): Record<string, unknown> {
  let doc = raw;
  let v = typeof doc.v === 'number' ? doc.v : 1;
  while (v < target && migrations[v]) {
    doc = migrations[v](doc);
    v += 1;
    doc = { ...doc, v };
  }
  return doc;
}

/** Read `text` (a stored or imported document). */
export function parseLayout(text: string, known: Known, migrations: Record<number, Migration> = MIGRATIONS): Parsed {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch (e) {
    return { kind: 'bad', why: `not JSON: ${e instanceof Error ? e.message : String(e)}`, text };
  }
  if (!isObj(raw)) return { kind: 'bad', why: 'not a JSON object', text };
  const v = raw.v;
  if (typeof v !== 'number' || !Number.isInteger(v) || v < 1) return { kind: 'bad', why: 'no version ("v")', text };
  if (v > LAYOUT_VERSION) return { kind: 'newer', v, text };
  const m = migrate(raw, migrations);
  if (!Array.isArray(m.tabs)) return { kind: 'bad', why: 'no "tabs" list', text };
  const problems: string[] = [];
  const tabs: TabLayout[] = [];
  const tabIds = new Set<string>();
  m.tabs.forEach((t, i) => {
    const tab = validTab(t, i, known, problems);
    if (!tab) return;
    if (tabIds.has(tab.id)) {
      problems.push(`tab ${tab.id}: a second tab with this id was left out`);
      return;
    }
    tabIds.add(tab.id);
    tabs.push(tab);
  });
  return { kind: 'ok', doc: { ...m, v: LAYOUT_VERSION, tabs }, problems };
}

/** The grid settings, each clamped into its range. */
export function validGrid(g: unknown, problems: string[] = [], where = 'grid'): GridSpec {
  const d = defaultDashboard().grid;
  const o = isObj(g) ? g : {};
  if (!isObj(g)) problems.push(`${where}: missing, the default is used`);
  const columns = clampInt(o.columns, COLUMNS_MIN, COLUMNS_MAX, d.columns);
  if (o.columns !== columns && isObj(g)) problems.push(`${where}: columns ${String(o.columns)} -> ${columns}`);
  const gap = clampInt(o.gap, GAP_MIN, GAP_MAX, d.gap);
  const r = isObj(o.rows) ? o.rows : {};
  let rows: Rows;
  if (r.mode === 'fit') rows = { mode: 'fit', count: clampInt(r.count, ROWS_FIT_MIN, ROWS_FIT_MAX, 6) };
  else rows = { mode: 'fixed', px: clampInt(r.px, ROW_PX_MIN, ROW_PX_MAX, 88) };
  return { columns, rows, gap };
}

function validTab(t: unknown, i: number, known: Known, problems: string[]): TabLayout | null {
  if (!isObj(t) || typeof t.id !== 'string' || !t.id) {
    problems.push(`tab ${i + 1}: no id, left out`);
    return null;
  }
  const grid = validGrid(t.grid, problems, `tab ${t.id}`);
  const panels: PanelPlace[] = [];
  const ids = new Set<string>();
  (Array.isArray(t.panels) ? t.panels : []).forEach((p, k) => {
    const v = validPanel(p, grid.columns, known);
    if (!v) {
      problems.push(`tab ${t.id}: panel ${k + 1} has no id or type, left out`);
      return;
    }
    if (ids.has(v.id)) v.id = freshId(v.type, ids);
    ids.add(v.id);
    panels.push(v);
  });
  const settled = settle(panels);
  const moved = settled.filter((p, k) => p.y !== panels[k].y).map((p) => p.id);
  if (moved.length) problems.push(`tab ${t.id}: overlapping panels moved down (${moved.join(', ')})`);
  return {
    ...t,
    id: t.id,
    name: typeof t.name === 'string' && t.name ? t.name : t.id,
    icon: typeof t.icon === 'string' ? t.icon : 'layout-grid',
    grid,
    panels: settled,
  };
}

/** A panel's place, fitted into `columns`: x, y, w, h whole numbers, the
 *  width at most the grid's, a known type at least its minimum size. An
 *  unknown type keeps every field (its size only fitted to the grid). */
export function validPanel(p: unknown, columns: number, known: Known): PanelPlace | null {
  if (!isObj(p) || typeof p.id !== 'string' || !p.id || typeof p.type !== 'string' || !p.type) return null;
  const k = known(p.type);
  const min = k?.min ?? { w: 1, h: 1 };
  const w = clampInt(p.w, Math.min(min.w, columns), columns, Math.min(columns, Math.max(min.w, 4)));
  const h = clampInt(p.h, min.h, 200, Math.max(min.h, 3));
  const x = clampInt(p.x, 0, columns - w, 0);
  const y = clampInt(p.y, 0, 10000, 0);
  return {
    ...p,
    id: p.id,
    type: p.type,
    x,
    y,
    w,
    h,
    view: p.view === 'advanced' ? 'advanced' : 'basic',
    options: isObj(p.options) ? p.options : {},
  };
}

/** An id of the form `type-N` not in `taken`. */
export function freshId(type: string, taken: Iterable<string>): string {
  const t = new Set(taken);
  for (let n = 1; ; n++) {
    const id = `${type}-${n}`;
    if (!t.has(id)) return id;
  }
}

/** The text stored and exported. */
export function layoutText(doc: LayoutDoc): string {
  return JSON.stringify(doc, null, 2);
}

/** Refit every panel after the column count changed from `from` to the
 *  tab's: x and w scaled by the ratio (so the arrangement keeps its
 *  shape: both edges scale), then fitted (at least the type's minimum, inside the grid). */
export function refit(tab: TabLayout, known: Known, from = tab.grid.columns): TabLayout {
  const to = tab.grid.columns;
  const k = to / from;
  const panels = tab.panels.map((p) => {
    // Both edges scaled: neighbours stay neighbours.
    const x = Math.round(p.x * k);
    const scaled = from === to ? p : { ...p, x, w: Math.max(1, Math.round((p.x + p.w) * k) - x) };
    return validPanel(scaled, to, known) ?? p;
  });
  // A type's minimum width can make neighbours overlap: the later one (in
  // reading order) goes down, in the document itself, so the grid shows
  // what is stored.
  return { ...tab, panels: settle(panels) };
}

const overlaps = (a: Place, b: Place) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
type Place = { x: number; y: number; w: number; h: number };

/** The panels with none overlapping another: in reading order each keeps
 *  its place unless it overlaps one placed before it, then it goes down
 *  just below those (as gridstack would push it, but written in the
 *  document). The order of the list is kept. */
export function settle<T extends Place>(panels: readonly T[]): T[] {
  const placed: T[] = [];
  const at = new Map<T, T>();
  for (const p of readingOrder(panels)) {
    let q = p;
    for (;;) {
      const hit = placed.filter((o) => overlaps(o, q));
      if (!hit.length) break;
      q = { ...q, y: Math.max(...hit.map((o) => o.y + o.h)) };
    }
    placed.push(q);
    at.set(p, q);
  }
  return panels.map((p) => at.get(p)!);
}

/** Where a new panel of size `s` goes: the first row below every panel,
 *  at the left. */
export function placeBelow(panels: readonly PanelPlace[], s: Size, columns: number): { x: number; y: number; w: number; h: number } {
  const y = panels.reduce((m, p) => Math.max(m, p.y + p.h), 0);
  return { x: 0, y, w: Math.min(s.w, columns), h: s.h };
}

/** The panels in reading order (top to bottom, then left to right): the
 *  order of the one column below 900 px. */
export function readingOrder<T extends { x: number; y: number }>(panels: readonly T[]): T[] {
  return [...panels].sort((a, b) => a.y - b.y || a.x - b.x);
}
