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

/** The version this page writes. 2: stage 2's panel types (`jog` became
 *  `toolhead`; the heaters left Machine for `temperatures`, the factors
 *  and the offset left Job for `livetune`). */
export const LAYOUT_VERSION = 2;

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

export type Rows =
  { mode: "fixed"; px: number } | { mode: "fit"; count: number };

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
  view: "basic" | "advanced";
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
 *  this page; the panel is kept as it is): its minimum size and, for a
 *  type with an advanced view, that view's default size. */
export type Known = (type: string) => { min: Size; advanced?: Size } | null;

/** The outcome of reading a stored or imported text. */
export type Parsed =
  | { kind: "ok"; doc: LayoutDoc; problems: string[] }
  /** A newer version: kept as text, not interpreted. */
  | { kind: "newer"; v: number; text: string }
  /** Not a layout at all (bad JSON, wrong shape). */
  | { kind: "bad"; why: string; text: string };

/** Migrations: `MIGRATIONS[n]` turns a version `n` document into version
 *  `n + 1`. */
export type Migration = (
  doc: Record<string, unknown>,
) => Record<string, unknown>;
export const MIGRATIONS: Record<number, Migration> = { 1: stage2 };

/** Version 1 (stage 1) to 2, per tab: a `jog` panel becomes a `toolhead`
 *  panel in its place (its id and options kept); a tab with a `machine`
 *  panel and no `temperatures` panel gets one (the heaters moved there),
 *  and a tab with a `job` panel and no `livetune` panel gets one (the
 *  factors and the offset moved there), each below every panel, in its
 *  basic view. Nothing is dropped. */
function stage2(doc: Record<string, unknown>): Record<string, unknown> {
  if (!Array.isArray(doc.tabs)) return doc;
  const tabs = doc.tabs.map((t) => {
    if (!isObj(t) || !Array.isArray(t.panels)) return t;
    const panels: Record<string, unknown>[] = t.panels.map((p) =>
      isObj(p) && p.type === "jog" ? { ...p, type: "toolhead" } : p,
    ) as Record<string, unknown>[];
    const has = (type: string) =>
      panels.some((p) => isObj(p) && p.type === type);
    const ids = () => panels.filter(isObj).map((p) => String(p.id));
    const below = () =>
      panels
        .filter(isObj)
        .reduce(
          (m, p) => Math.max(m, (Number(p.y) || 0) + (Number(p.h) || 0)),
          0,
        );
    const columns =
      isObj(t.grid) && typeof t.grid.columns === "number" ? t.grid.columns : 12;
    const addAt = (type: string, w: number, h: number) =>
      panels.push({
        id: freshId(type, ids()),
        type,
        x: 0,
        y: below(),
        w: Math.min(w, columns),
        h,
        view: "basic",
        options: {},
      });
    if (has("machine") && !has("temperatures")) addAt("temperatures", 5, 5);
    if (has("job") && !has("livetune")) addAt("livetune", 4, 5);
    return { ...t, panels };
  });
  return { ...doc, tabs };
}

const clampInt = (v: unknown, lo: number, hi: number, dflt: number): number => {
  const n = typeof v === "number" && Number.isFinite(v) ? Math.round(v) : dflt;
  return Math.min(hi, Math.max(lo, n));
};

const isObj = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** The shipped Dashboard (decided 2026-12-15: 12 columns, 88 px fixed
 *  rows), the mockup's arrangement: Job, Temperatures and Live tune on
 *  the first band, Toolhead, Objects and Console on the second, Files,
 *  Macros and Machine below; every panel in its basic view. */
export function defaultDashboard(): TabLayout {
  const p = (
    id: string,
    type: string,
    x: number,
    y: number,
    w: number,
    h: number,
  ): PanelPlace => ({ id, type, x, y, w, h, view: "basic", options: {} });
  return {
    id: "dashboard",
    name: "Dashboard",
    icon: "layout-grid",
    grid: { columns: 12, rows: { mode: "fixed", px: 88 }, gap: 12 },
    panels: [
      p("job", "job", 0, 0, 4, 5),
      p("temperatures", "temperatures", 4, 0, 5, 5),
      p("livetune", "livetune", 9, 0, 3, 5),
      p("toolhead", "toolhead", 0, 5, 4, 4),
      p("objects", "objects", 4, 5, 3, 4),
      p("console", "console", 7, 5, 5, 4),
      p("files", "files", 0, 9, 5, 4),
      p("macros", "macros", 5, 9, 3, 4),
      p("machine", "machine", 8, 9, 4, 4),
    ],
  };
}

/** `tab` with panel `id` switched to `view`. Switching to advanced grows
 *  the panel to that view's default size where it is smaller (the width
 *  scaled to the tab's columns; in a fit-rows tab at most the rows that
 *  fit, so it stays on the screen). It grows wider only where the widened
 *  columns, over every row of the grown height, hold no other panel;
 *  otherwise it keeps its width and grows down only. Panels it then
 *  overlaps move down (`settle`, as gridstack would push them). It
 *  remembers (`restore`) its own place and size and where each panel it
 *  pushed down was. Switching back to basic restores its size and, if it
 *  was not moved meanwhile, its x; and puts each pushed panel back where
 *  it was if it is still where the growth left it (one the user moved
 *  since stays where they put it). A size set in edit mode while advanced
 *  is not kept on the way back to basic. */
export function withView(
  tab: TabLayout,
  id: string,
  view: "basic" | "advanced",
  known: Known,
): TabLayout {
  const p = tab.panels.find((q) => q.id === id);
  if (!p || p.view === view) return tab;
  const cols = tab.grid.columns;
  let next: PanelPlace = { ...p, view };
  const adv = known(p.type)?.advanced;
  if (view === "advanced" && adv) {
    let h = Math.max(p.h, adv.h);
    if (tab.grid.rows.mode === "fit")
      h = Math.max(p.h, Math.min(h, tab.grid.rows.count));
    let w = Math.min(cols, Math.max(p.w, Math.round((adv.w * cols) / 12)));
    let x = Math.min(p.x, cols - w);
    // The columns the widening adds, left and right of the panel.
    const extra = [
      [x, p.x],
      [p.x + p.w, x + w],
    ].filter(([a, b]) => b > a);
    const inWay = (q: PanelPlace) =>
      q.id !== id &&
      q.y < p.y + h &&
      p.y < q.y + q.h &&
      extra.some(([a, b]) => q.x < b && a < q.x + q.w);
    if (w !== p.w && tab.panels.some(inWay)) {
      w = p.w;
      x = p.x;
    }
    if (w === p.w && h === p.h)
      return {
        ...tab,
        panels: tab.panels.map((q) => (q.id === id ? next : q)),
      };
    next = { ...next, w, h, x };
    const grown = settle(tab.panels.map((q) => (q.id === id ? next : q)));
    const moved: Record<string, [number, number]> = {};
    grown.forEach((q, i) => {
      const o = tab.panels[i];
      if (q.id !== id && q.y !== o.y) moved[q.id] = [o.y, q.y];
    });
    const restore = { x: p.x, w: p.w, h: p.h, gx: x, moved };
    return {
      ...tab,
      panels: grown.map((q) => (q.id === id ? { ...q, restore } : q)),
    };
  }
  if (view === "basic" && isObj(p.restore)) {
    const { restore, ...rest } = next;
    const r = restore as Record<string, unknown>;
    const r2 = validPanel(
      { ...rest, x: r.gx === p.x && typeof r.x === "number" ? r.x : p.x, w: r.w, h: r.h },
      cols,
      known,
    );
    next = r2 ?? (rest as PanelPlace);
    const moved = isObj(r.moved) ? r.moved : {};
    const back = (q: PanelPlace): PanelPlace => {
      const m = moved[q.id];
      if (
        Array.isArray(m) &&
        m.length === 2 &&
        Number.isInteger(m[0]) &&
        m[0] >= 0 &&
        q.y === m[1]
      )
        return { ...q, y: m[0] as number };
      return q;
    };
    return {
      ...tab,
      panels: settle(tab.panels.map((q) => (q.id === id ? next : back(q)))),
    };
  }
  return {
    ...tab,
    panels: settle(tab.panels.map((q) => (q.id === id ? next : q))),
  };
}

export function defaultLayout(): LayoutDoc {
  return { v: LAYOUT_VERSION, tabs: [defaultDashboard()] };
}

/** Bring a document of an older version up to `LAYOUT_VERSION` through
 *  `migrations`; a version without a migration stops there (and is read
 *  as it is). */
export function migrate(
  raw: Record<string, unknown>,
  migrations: Record<number, Migration> = MIGRATIONS,
  target = LAYOUT_VERSION,
): Record<string, unknown> {
  let doc = raw;
  let v = typeof doc.v === "number" ? doc.v : 1;
  while (v < target && migrations[v]) {
    doc = migrations[v](doc);
    v += 1;
    doc = { ...doc, v };
  }
  return doc;
}

/** Read `text` (a stored or imported document). */
export function parseLayout(
  text: string,
  known: Known,
  migrations: Record<number, Migration> = MIGRATIONS,
): Parsed {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch (e) {
    return {
      kind: "bad",
      why: `not JSON: ${e instanceof Error ? e.message : String(e)}`,
      text,
    };
  }
  if (!isObj(raw)) return { kind: "bad", why: "not a JSON object", text };
  const v = raw.v;
  if (typeof v !== "number" || !Number.isInteger(v) || v < 1)
    return { kind: "bad", why: 'no version ("v")', text };
  if (v > LAYOUT_VERSION) return { kind: "newer", v, text };
  const m = migrate(raw, migrations);
  if (!Array.isArray(m.tabs))
    return { kind: "bad", why: 'no "tabs" list', text };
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
  return { kind: "ok", doc: { ...m, v: LAYOUT_VERSION, tabs }, problems };
}

/** The grid settings, each clamped into its range. */
export function validGrid(
  g: unknown,
  problems: string[] = [],
  where = "grid",
): GridSpec {
  const d = defaultDashboard().grid;
  const o = isObj(g) ? g : {};
  if (!isObj(g)) problems.push(`${where}: missing, the default is used`);
  const columns = clampInt(o.columns, COLUMNS_MIN, COLUMNS_MAX, d.columns);
  if (o.columns !== columns && isObj(g))
    problems.push(`${where}: columns ${String(o.columns)} -> ${columns}`);
  const gap = clampInt(o.gap, GAP_MIN, GAP_MAX, d.gap);
  const r = isObj(o.rows) ? o.rows : {};
  let rows: Rows;
  if (r.mode === "fit")
    rows = {
      mode: "fit",
      count: clampInt(r.count, ROWS_FIT_MIN, ROWS_FIT_MAX, 6),
    };
  else rows = { mode: "fixed", px: clampInt(r.px, ROW_PX_MIN, ROW_PX_MAX, 88) };
  return { columns, rows, gap };
}

function validTab(
  t: unknown,
  i: number,
  known: Known,
  problems: string[],
): TabLayout | null {
  if (!isObj(t) || typeof t.id !== "string" || !t.id) {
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
  if (moved.length)
    problems.push(
      `tab ${t.id}: overlapping panels moved down (${moved.join(", ")})`,
    );
  return {
    ...t,
    id: t.id,
    name: typeof t.name === "string" && t.name ? t.name : t.id,
    icon: typeof t.icon === "string" ? t.icon : "layout-grid",
    grid,
    panels: settled,
  };
}

/** A panel's place, fitted into `columns`: x, y, w, h whole numbers, the
 *  width at most the grid's, a known type at least its minimum size. An
 *  unknown type keeps every field (its size only fitted to the grid). */
export function validPanel(
  p: unknown,
  columns: number,
  known: Known,
): PanelPlace | null {
  if (
    !isObj(p) ||
    typeof p.id !== "string" ||
    !p.id ||
    typeof p.type !== "string" ||
    !p.type
  )
    return null;
  const k = known(p.type);
  const min = k?.min ?? { w: 1, h: 1 };
  const w = clampInt(
    p.w,
    Math.min(min.w, columns),
    columns,
    Math.min(columns, Math.max(min.w, 4)),
  );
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
    view: p.view === "advanced" ? "advanced" : "basic",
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
export function refit(
  tab: TabLayout,
  known: Known,
  from = tab.grid.columns,
): TabLayout {
  const to = tab.grid.columns;
  const k = to / from;
  const panels = tab.panels.map((p) => {
    // Both edges scaled: neighbours stay neighbours.
    const x = Math.round(p.x * k);
    const scaled =
      from === to
        ? p
        : { ...p, x, w: Math.max(1, Math.round((p.x + p.w) * k) - x) };
    return validPanel(scaled, to, known) ?? p;
  });
  // A type's minimum width can make neighbours overlap: the later one (in
  // reading order) goes down, in the document itself, so the grid shows
  // what is stored.
  return { ...tab, panels: settle(panels) };
}

const overlaps = (a: Place, b: Place) =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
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
export function placeBelow(
  panels: readonly PanelPlace[],
  s: Size,
  columns: number,
): { x: number; y: number; w: number; h: number } {
  const y = panels.reduce((m, p) => Math.max(m, p.y + p.h), 0);
  return { x: 0, y, w: Math.min(s.w, columns), h: s.h };
}

/** The panels in reading order (top to bottom, then left to right): the
 *  order of the one column below 900 px. */
export function readingOrder<T extends { x: number; y: number }>(
  panels: readonly T[],
): T[] {
  return [...panels].sort((a, b) => a.y - b.y || a.x - b.x);
}
