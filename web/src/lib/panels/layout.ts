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
 *  and the offset left Job for `livetune`). 3: stage 3's shipped tabs
 *  (Monitor and Calibrate are layout tabs). */
export const LAYOUT_VERSION = 3;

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
  /** A shipped tab put away (not in the tab strip; its address still
   *  works). Absent: shown. */
  hidden?: true;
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
  | {
      kind: "ok";
      doc: LayoutDoc;
      problems: string[];
      /** Shipped tabs the text lacked, added by reading it (an import of
       *  one tab does not replace them). */
      filled?: string[];
    }
  /** A newer version: kept as text, not interpreted. */
  | { kind: "newer"; v: number; text: string }
  /** Not a layout at all (bad JSON, wrong shape). */
  | { kind: "bad"; why: string; text: string };

/** Migrations: `MIGRATIONS[n]` turns a version `n` document into version
 *  `n + 1`. */
export type Migration = (
  doc: Record<string, unknown>,
) => Record<string, unknown>;
export const MIGRATIONS: Record<number, Migration> = { 1: stage2, 2: stage3 };

/** Version 2 to 3: the Monitor and Calibrate tabs became layout tabs.
 *  Each shipped tab the document does not have (by id) is added after
 *  its tabs with its shipped layout, in the shipped order; every tab the
 *  document has (the user's Dashboard, any other) stays as it is. Applied
 *  twice it changes nothing more. */
export function stage3(doc: Record<string, unknown>): Record<string, unknown> {
  if (!Array.isArray(doc.tabs)) return doc;
  const have = new Set(doc.tabs.filter(isObj).map((t) => t.id));
  const add = [defaultMonitor(), defaultCalibrate()].filter(
    (t) => !have.has(t.id),
  );
  return add.length ? { ...doc, tabs: [...doc.tabs, ...add] } : doc;
}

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
    const advC = cellsFor(adv, tab.grid);
    let h = Math.max(p.h, advC.h);
    if (tab.grid.rows.mode === "fit")
      h = Math.max(p.h, Math.min(h, tab.grid.rows.count));
    let w = Math.min(cols, Math.max(p.w, advC.w));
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
      {
        ...rest,
        x: r.gx === p.x && typeof r.x === "number" ? r.x : p.x,
        w: r.w,
        h: r.h,
      },
      tab.grid,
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

/** The shipped Monitor tab: the old Monitor page's arrangement in
 *  panels (12 columns, 88 px rows): the controls and the health strip
 *  across, Queue health with the toolhead trace, Segment queues with
 *  Motors, then Motion, Thermal, Links and clocks across, Events with
 *  Host cost. */
export function defaultMonitor(): TabLayout {
  const p = (
    type: string,
    x: number,
    y: number,
    w: number,
    h: number,
  ): PanelPlace => ({
    id: type.replace(/^monitor-/, ""),
    type,
    x,
    y,
    w,
    h,
    view: "basic",
    options: {},
  });
  return {
    id: "monitor",
    name: "Monitor",
    icon: "activity",
    grid: { columns: 12, rows: { mode: "fixed", px: 88 }, gap: 12 },
    panels: [
      p("monitor-controls", 0, 0, 12, 2),
      p("monitor-health", 0, 2, 12, 2),
      p("monitor-queue", 0, 4, 8, 4),
      p("monitor-trace", 8, 4, 4, 4),
      p("monitor-segments", 0, 8, 6, 4),
      p("monitor-motors", 6, 8, 6, 4),
      p("monitor-motion", 0, 12, 12, 3),
      p("monitor-thermal", 0, 15, 12, 3),
      p("monitor-links", 0, 18, 12, 4),
      p("monitor-events", 0, 22, 6, 3),
      p("monitor-hostcost", 6, 22, 6, 3),
    ],
  };
}

/** The shipped Calibrate tab: the guided calibration page as one panel
 *  filling the window (fit rows: 8 rows of the window's height). */
export function defaultCalibrate(): TabLayout {
  return {
    id: "calibrate",
    name: "Calibrate",
    icon: "crosshair",
    grid: { columns: 12, rows: { mode: "fit", count: 8 }, gap: 12 },
    panels: [
      {
        id: "calibration",
        type: "calibration",
        x: 0,
        y: 0,
        w: 12,
        h: 8,
        view: "basic",
        options: {},
      },
    ],
  };
}

/** A tab with no panels (Reset of a tab that is not shipped). */
export function emptyTab(id: string): TabLayout {
  return { id, name: id, icon: "layout-grid", grid: defaultDashboard().grid, panels: [] };
}

/** A tab id: a short lower-case slug (it is the tab's address, `#/<id>`). */
export const TAB_ID = /^[a-z0-9][a-z0-9_-]{0,31}$/;
export const TAB_ID_MAX = 32;
/** A tab's name: at most this many characters (after trimming). */
export const TAB_NAME_MAX = 32;
/** Control characters (C0, DEL, C1): never in a tab name. */
// eslint-disable-next-line no-control-regex
export const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/g;

/** A name as compared: trimmed and case-folded. */
export function foldName(name: string): string {
  return name.trim().normalize("NFC").toLocaleLowerCase("en");
}

/** `name (id)` within `TAB_NAME_MAX` (the name shortened to make room),
 *  numbered on until `taken` says no. */
export function uniqueName(name: string, id: string, taken: (n: string) => boolean): string {
  for (let k = 1; ; k++) {
    const suffix = k === 1 ? ` (${id})` : ` (${id} ${k})`;
    const room = TAB_NAME_MAX - [...suffix].length;
    const n = room >= 1 ? `${[...name].slice(0, room).join("").trim()}${suffix}` : `${id.slice(0, TAB_NAME_MAX - 3)} ${k}`;
    if (!taken(n)) return n;
  }
}

/** A stored or imported name, repaired: control characters become
 *  spaces, trimmed, at most `TAB_NAME_MAX` characters ("" when none). */
export function cleanName(name: unknown): string {
  if (typeof name !== "string") return "";
  return [...name.replace(CONTROL_CHARS, " ").trim()].slice(0, TAB_NAME_MAX).join("").trim();
}
/** Paths that lead to a shipped tab (older pages): never another tab's id. */
export const RESERVED_TAB_IDS = ["control", "calibration"];
/** At most this many tabs, and panels on a tab (more are left out). */
export const TABS_MAX = 16;
/** The shipped tabs, always in a document (never left out for the cap). */
export const SHIPPED_TAB_IDS: readonly string[] = ["dashboard", "monitor", "calibrate"];
export const PANELS_MAX = 64;
/** The tallest a panel may be, in rows. */
export const H_MAX = 200;
/** Size `s` (cells of grid `from`) in cells of grid `to`: the same share
 *  of the width (at least 1 column), at least the same height in px (a
 *  fit-rows tab taken as `FIT_REF_PX` high). Identity when the grids are
 *  the same. */
export function scaleSize(s: Size, from: Pick<GridSpec, "columns" | "rows" | "gap">, to: Pick<GridSpec, "columns" | "rows" | "gap">): Size {
  const w = Math.max(1, Math.min(to.columns, Math.round((s.w * to.columns) / from.columns)));
  const px = s.h * rowPitch(from) - from.gap;
  const h = Math.max(1, Math.min(H_MAX, Math.ceil((px + to.gap) / rowPitch(to) - 1e-9)));
  return { w, h };
}

/** Panel `p` (its size in `tab`'s cells; its place ignored) put on `tab`
 *  as a new one: fitted first (`validPanel`: at least its type's minimum,
 *  within the columns), then in the first free place for that fitted size
 *  (`placeFree`), or at `at` (a drop), where panels it lands on go down
 *  (`settle`). The one way a panel is added (the library, Duplicate,
 *  Copy to tab): the result never overlaps. Null: not a panel. */
export function placeNew(
  tab: TabLayout,
  p: Record<string, unknown>,
  known: Known,
  at?: { x: number; y: number },
): { panels: PanelPlace[]; placed: PanelPlace } | null {
  const v = validPanel({ ...p, x: 0, y: 0 }, tab.grid, known);
  if (!v) return null;
  const place = at ?? placeFree(tab.panels, { w: v.w, h: v.h }, tab.grid.columns);
  const q = validPanel({ ...v, x: place.x, y: place.y }, tab.grid, known)!;
  const panels = settle([...tab.panels, q]);
  return { panels, placed: panels[panels.length - 1] };
}

/** The lowest row a panel may start on: a full tab of the tallest panels
 *  stacked in one column fits (`PANELS_MAX` x `H_MAX`), so every
 *  arrangement the page makes is one a reload reads back unchanged
 *  (`settle` packs the panels upwards when one would start lower). */
export const Y_MAX = PANELS_MAX * H_MAX;
/** The largest layout text read (a layout is a few kB; the biggest the
 *  caps allow is far below this). */
export const LAYOUT_MAX_CHARS = 512 * 1024;
/** Arrays and objects nested deeper than this in a layout text are refused
 *  before it is parsed (a layout needs 6 levels; a panel's options a few
 *  more): a hostile file could otherwise overflow the stack of whatever
 *  copies it. */
export const DEPTH_MAX = 64;

/** `text` nests arrays or objects deeper than `max` (strings skipped). A
 *  linear scan, run before `JSON.parse`. */
export function nestedDeeper(text: string, max: number): boolean {
  let d = 0;
  let str = false;
  let esc = false;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (str) {
      if (esc) esc = false;
      else if (c === 92) esc = true;
      else if (c === 34) str = false;
    } else if (c === 34) str = true;
    else if (c === 91 || c === 123) {
      if (++d > max) return true;
    } else if (c === 93 || c === 125) d--;
  }
  return false;
}

/** The shipped layout of tab `id` (null: not a shipped tab). */
export function shippedTab(id: string): TabLayout | null {
  return id === "dashboard"
    ? defaultDashboard()
    : id === "monitor"
      ? defaultMonitor()
      : id === "calibrate"
        ? defaultCalibrate()
        : null;
}

export function defaultLayout(): LayoutDoc {
  return {
    v: LAYOUT_VERSION,
    tabs: [defaultDashboard(), defaultMonitor(), defaultCalibrate()],
  };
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
  if (text.length > LAYOUT_MAX_CHARS)
    return { kind: "bad", why: `larger than ${LAYOUT_MAX_CHARS / 1024} kB, the most a layout may be`, text };
  if (nestedDeeper(text, DEPTH_MAX))
    return { kind: "bad", why: `nested deeper than ${DEPTH_MAX} levels`, text };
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
    if (!TAB_ID.test(tab.id) || RESERVED_TAB_IDS.includes(tab.id)) {
      problems.push(`tab ${i + 1}: id ${JSON.stringify(tab.id).slice(0, 40)} is not a tab id (lower-case letters, digits, - and _), left out`);
      return;
    }
    if (tabIds.has(tab.id)) {
      problems.push(`tab ${tab.id}: a second tab with this id was left out`);
      return;
    }
    // The shipped tabs are never left out for the cap (one the document
    // lacks is added below): it holds at most `TABS_MAX` with them.
    if (!SHIPPED_TAB_IDS.includes(tab.id) && tabs.filter((x) => !SHIPPED_TAB_IDS.includes(x.id)).length >= TABS_MAX - SHIPPED_TAB_IDS.length) {
      problems.push(`tab ${tab.id}: more than ${TABS_MAX} tabs (the shipped ${SHIPPED_TAB_IDS.length} and ${TABS_MAX - SHIPPED_TAB_IDS.length} others), left out`);
      return;
    }
    tabIds.add(tab.id);
    tabs.push(tab);
  });
  // A shipped tab the document lacks comes back (no control removes one:
  // a shipped tab is hidden, never deleted; links such as "Open
  // calibration" lead to them): the Dashboard first, the others after the
  // document's own.
  const filled: string[] = [];
  for (const id of SHIPPED_TAB_IDS) {
    if (tabIds.has(id)) continue;
    problems.push(`tab ${id}: missing, the shipped one added`);
    filled.push(id);
    if (id === "dashboard") tabs.unshift(shippedTab(id)!);
    else tabs.push(shippedTab(id)!);
  }
  // No two tabs share a name (compared trimmed and case-folded): two
  // "Monitor" tabs could not be told apart. A shipped tab keeps its name
  // (as the document has it); another tab with that name, or a later tab
  // with an earlier one's, is shown as "Name (id)".
  const shippedNames = new Map(tabs.filter((x) => SHIPPED_TAB_IDS.includes(x.id)).map((x) => [foldName(x.name), x.id]));
  const names = new Set<string>();
  for (const tab of tabs) {
    const f = foldName(tab.name);
    const owner = shippedNames.get(f);
    if (names.has(f) || (owner !== undefined && owner !== tab.id)) {
      const to = uniqueName(tab.name, tab.id, (n) => names.has(foldName(n)) || shippedNames.has(foldName(n)) || tabs.some((x) => x !== tab && foldName(x.name) === foldName(n)));
      problems.push(`tab ${tab.id}: the name ${tab.name} is taken, shown as ${to}`);
      tab.name = to;
    }
    names.add(foldName(tab.name));
  }
  // At least one tab shows (a hidden tab is a shipped one put away).
  if (tabs.every((x) => x.hidden === true)) {
    problems.push(`every tab was hidden: ${tabs[0].name} shown`);
    delete tabs[0].hidden;
  }
  return { kind: "ok", doc: { ...m, v: LAYOUT_VERSION, tabs }, problems, filled };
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
  let capped = false;
  (Array.isArray(t.panels) ? t.panels : []).forEach((p, k) => {
    if (panels.length >= PANELS_MAX) {
      if (!capped) problems.push(`tab ${t.id}: more than ${PANELS_MAX} panels, the rest left out`);
      capped = true;
      return;
    }
    const v = validPanel(p, grid, known);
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
  const out: TabLayout = {
    ...t,
    id: t.id,
    name: cleanName(t.name) || t.id,
    icon: typeof t.icon === "string" ? t.icon : "layout-grid",
    grid,
    panels: settled,
  };
  if (out.hidden !== undefined && out.hidden !== true) {
    problems.push(`tab ${t.id}: hidden ${JSON.stringify(out.hidden).slice(0, 20)} is not true, shown`);
    delete out.hidden;
  }
  return out;
}

/** The grid sizes are given in (`PanelDef.sizes`): cells of a 12-column
 *  grid of 88 px rows with 12 px gaps. */
export const REF_GRID: GridSpec = { columns: 12, rows: { mode: "fixed", px: 88 }, gap: 12 };
/** A fit-rows tab's height assumed for sizes (its rows change with the
 *  window): about a laptop window under the top bar. */
export const FIT_REF_PX = 720;

/** `s` (cells of `REF_GRID`) in cells of `grid`: the same share of the
 *  width (rounded up, at least 1, at most the columns) and at least the
 *  same height in px (rows rounded up; a fit-rows tab taken as
 *  `FIT_REF_PX` high). Identity on `REF_GRID`. */
export function cellsFor(s: Size, grid: Pick<GridSpec, "columns" | "rows"> & { gap?: number }): Size {
  const cols = grid.columns;
  const w = Math.max(1, Math.min(cols, Math.ceil((s.w * cols) / REF_GRID.columns - 1e-9)));
  const gap = grid.gap ?? REF_GRID.gap;
  const px = grid.rows.mode === "fixed" ? grid.rows.px : Math.max(ROW_PX_MIN, FIT_REF_PX / grid.rows.count);
  const need = s.h * 88 + (s.h - 1) * REF_GRID.gap;
  const h = Math.max(1, Math.ceil((need + gap) / (px + gap) - 1e-9));
  return { w, h };
}

/** A panel's place, fitted into `grid` (a column count alone means
 *  88 px rows): x, y, w, h whole numbers, the width at most the grid's, a
 *  known type at least its minimum size (scaled to the grid: `cellsFor`).
 *  An unknown type keeps every field (its size only fitted to the grid). */
export function validPanel(
  p: unknown,
  grid: number | (Pick<GridSpec, "columns" | "rows"> & { gap?: number }),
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
  const g = typeof grid === "number" ? { ...REF_GRID, columns: grid } : grid;
  const columns = g.columns;
  const k = known(p.type);
  const min = k ? cellsFor(k.min, g) : { w: 1, h: 1 };
  const w = clampInt(
    p.w,
    Math.min(min.w, columns),
    columns,
    Math.min(columns, Math.max(min.w, 4)),
  );
  const h = clampInt(p.h, min.h, H_MAX, Math.max(min.h, 3));
  const x = clampInt(p.x, 0, columns - w, 0);
  const y = clampInt(p.y, 0, Y_MAX, 0);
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

/** A row's height with its gap, px (a fit-rows tab taken as
 *  `FIT_REF_PX` high). */
export function rowPitch(g: Pick<GridSpec, "rows" | "gap">): number {
  return (g.rows.mode === "fixed" ? g.rows.px : Math.max(ROW_PX_MIN, FIT_REF_PX / g.rows.count)) + g.gap;
}

/** Refit every panel after the grid changed (`from`: the old grid, or
 *  only its column count): x and w scaled by the column ratio, y and h by
 *  the ratio of the rows' heights (so the arrangement keeps its shape:
 *  both edges scale), then fitted (at least the type's minimum, inside
 *  the grid); a panel that now overlaps one before it goes below it. */
export function refit(
  tab: TabLayout,
  known: Known,
  from: number | Pick<GridSpec, "columns" | "rows" | "gap"> = tab.grid.columns,
): TabLayout {
  return refitSaying(tab, known, from).tab;
}

/** `refit`, and whether the panels had to be packed upwards to stay
 *  within `Y_MAX` (`settlePacking`; the caller says so). */
export function refitSaying(
  tab: TabLayout,
  known: Known,
  from: number | Pick<GridSpec, "columns" | "rows" | "gap">,
): { tab: TabLayout; packed: boolean } {
  const old = typeof from === "number" ? { ...tab.grid, columns: from } : from;
  const kx = tab.grid.columns / old.columns;
  const ky = rowPitch(old) / rowPitch(tab.grid);
  const sameRows = Math.abs(ky - 1) < 1e-9;
  // A panel scaled to start below `Y_MAX`: every panel is packed upwards
  // (`validPanel` alone would stack them all on the last row).
  let over = false;
  const panels = tab.panels.map((p) => {
    // Both edges scaled: neighbours stay neighbours.
    let q = p;
    if (kx !== 1) {
      const x = Math.round(p.x * kx);
      q = { ...q, x, w: Math.max(1, Math.round((p.x + p.w) * kx) - x) };
    }
    if (!sameRows) {
      const y = Math.round(p.y * ky);
      q = { ...q, y, h: Math.max(1, Math.round((p.y + p.h) * ky) - y) };
      if (y > Y_MAX) over = true;
    }
    return validPanel(q, tab.grid, known) ?? p;
  });
  // A type's minimum width can make neighbours overlap: the later one (in
  // reading order) goes down, in the document itself, so the grid shows
  // what is stored.
  const r = settlePacking(panels, over);
  return { tab: { ...tab, panels: r.panels }, packed: r.packed };
}

const overlaps = (a: Place, b: Place) =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
type Place = { x: number; y: number; w: number; h: number };

/** The panels with none overlapping another: in reading order each keeps
 *  its place unless it overlaps one placed before it, then it goes down
 *  just below those (as gridstack would push it, but written in the
 *  document). The order of the list is kept. */
export function settle<T extends Place>(panels: readonly T[]): T[] {
  return settlePacking(panels).panels;
}

/** `settle`, and whether it packed the panels upwards: when one would
 *  start below `Y_MAX` (a row change that made tall panels taller, say),
 *  every panel goes as far up as it can, in reading order, so that what
 *  the page stores reads back unchanged. `pack`: pack in any case. */
export function settlePacking<T extends Place>(panels: readonly T[], pack = false): { panels: T[]; packed: boolean } {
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
  if (!pack && placed.every((q) => q.y <= Y_MAX)) return { panels: panels.map((p) => at.get(p)!), packed: false };
  // Packed: each panel then starts at the foot of one above it, so at
  // most the height of the others down: below `Y_MAX` (at most
  // PANELS_MAX - 1 others of at most H_MAX rows).
  const back = new Map<T, T>([...at.entries()].map(([src, q]) => [q, src]));
  const packed: T[] = [];
  for (const p of readingOrder(placed)) {
    let q = { ...p, y: 0 };
    for (;;) {
      const hit = packed.filter((o) => overlaps(o, q));
      if (!hit.length) break;
      q = { ...q, y: Math.min(...hit.map((o) => o.y + o.h)) };
    }
    packed.push(q);
    at.set(back.get(p)!, q);
  }
  return { panels: panels.map((p) => at.get(p)!), packed: true };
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

/** Where a new panel of size `s` goes: the first place it fits without
 *  covering another, in reading order (top to bottom, then left to
 *  right); below every panel when none is free. */
export function placeFree(
  panels: readonly PanelPlace[],
  s: Size,
  columns: number,
): { x: number; y: number; w: number; h: number } {
  const w = Math.min(s.w, columns);
  const end = panels.reduce((m, p) => Math.max(m, p.y + p.h), 0);
  for (let y = 0; y < end; y++)
    for (let x = 0; x + w <= columns; x++) {
      const q = { x, y, w, h: s.h };
      if (!panels.some((p) => overlaps(p, q))) return q;
    }
  return { x: 0, y: end, w, h: s.h };
}

/** The panels in reading order (top to bottom, then left to right): the
 *  order of the one column below 900 px. */
export function readingOrder<T extends { x: number; y: number }>(
  panels: readonly T[],
): T[] {
  return [...panels].sort((a, b) => a.y - b.y || a.x - b.x);
}
