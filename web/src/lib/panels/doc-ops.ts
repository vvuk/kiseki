// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Operations on the layout document (stage 4): the user's own tabs (add,
// rename, icon, grid, duplicate, delete or hide, reorder, restore the
// shipped ones), a panel duplicated or copied to another tab, and an
// imported file merged in after a preview. Pure functions: each takes a
// document and gives a new one (or why not), never touching the tabs it
// was not asked to change; `store.svelte.ts` keeps the edit session's
// draft, its undo and redo, and Save.
//
// Every result is a valid document: reading its text back
// (`parseLayout`) finds nothing to repair (the property tests check it
// after random sequences of these operations).
import {
  COLUMNS_MAX,
  COLUMNS_MIN,
  CONTROL_CHARS,
  PANELS_MAX,
  RESERVED_TAB_IDS,
  SHIPPED_TAB_IDS,
  TAB_ID,
  TAB_ID_MAX,
  TAB_NAME_MAX,
  TABS_MAX,
  Y_MAX,
  cellsFor,
  cleanName,
  foldName,
  freshId,
  layoutText,
  parseLayout,
  placeNew,
  readingOrder,
  refitSaying,
  settle,
  scaleSize,
  shippedTab,
  uniqueName,
  validGrid,
  type GridSpec,
  type Known,
  type LayoutDoc,
  type TabLayout,
} from './layout';

/** What an operation gives: the new document (and `note`: what it did
 *  beyond what was asked, for the user), or why it was refused. */
export type Done = { ok: true; doc: LayoutDoc; note?: string } | { ok: false; why: string };

const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;
const fail = (why: string): Done => ({ ok: false, why });
const done = (doc: LayoutDoc): Done => ({ ok: true, doc });

/** The icons a tab may have (Lucide names; `routes.ts` maps them). */
export const TAB_ICONS = [
  'layout-grid',
  'sliders-horizontal',
  'gauge',
  'thermometer',
  'flame',
  'activity',
  'crosshair',
  'terminal',
  'folder',
  'wrench',
  'box',
  'star',
] as const;

/** Starting grids of a new tab: the examples of the original request,
 *  and the shipped tabs' grid. */
export const GRID_PRESETS: { key: string; label: string; grid: GridSpec }[] = [
  { key: '12x88', label: '12 columns × 88 px rows', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 } },
  { key: '5x100', label: '5 columns × 100 px rows', grid: { columns: 5, rows: { mode: 'fixed', px: 100 }, gap: 12 } },
  { key: '2x500', label: '2 columns × 500 px rows', grid: { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 } },
  { key: '5x5fit', label: '5 columns × 5 rows that fit the window', grid: { columns: 5, rows: { mode: 'fit', count: 5 }, gap: 12 } },
];

export const isShipped = (id: string): boolean => SHIPPED_TAB_IDS.includes(id);

/** Why `name` cannot name a tab of `doc` (`self`: the tab being renamed,
 *  whose own name does not count), or null. Trimmed, 1 to
 *  `TAB_NAME_MAX` characters, no control characters, not another tab's
 *  name (compared trimmed and case-folded; hidden tabs count). */
export function tabNameWhy(name: string, doc: LayoutDoc, self?: string): string | null {
  const t = name.trim();
  if (!t) return 'A tab needs a name.';
  if (new RegExp(CONTROL_CHARS.source).test(name)) return 'A tab name cannot hold control characters.';
  if ([...t].length > TAB_NAME_MAX) return `A tab name is at most ${TAB_NAME_MAX} characters.`;
  const other = doc.tabs.find((x) => x.id !== self && foldName(x.name) === foldName(t));
  if (other) return `Another tab is called “${other.name}”${other.hidden ? ' (hidden)' : ''}.`;
  return null;
}

/** A new tab id from its name: a slug (lower-case ASCII letters, digits
 *  and `-`), unique in `doc`, never an old path; `tab` when the name has
 *  no letters to use. It is the tab's address (`#/<id>`) and stays when
 *  the tab is renamed. */
export function newTabId(name: string, doc: LayoutDoc): string {
  const slug =
    name
      .normalize('NFKD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/\u00df/g, 'ss')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, TAB_ID_MAX - 4)
      .replace(/-+$/, '') || 'tab';
  const taken = new Set(doc.tabs.map((t) => t.id));
  const free = (id: string) => TAB_ID.test(id) && !taken.has(id) && !RESERVED_TAB_IDS.includes(id);
  if (free(slug)) return slug;
  for (let n = 2; ; n++) if (free(`${slug}-${n}`)) return `${slug}-${n}`;
}

const at = (doc: LayoutDoc, id: string) => doc.tabs.findIndex((t) => t.id === id);

/** The tabs the strip shows (hidden ones are put away). */
export const visibleTabs = (doc: LayoutDoc): TabLayout[] => doc.tabs.filter((t) => !t.hidden);

/** Add a tab called `name` with `icon` and `grid`, after `after` (else
 *  last). Its id comes from the name (`newTabId`); the result names it. */
export function addTab(doc: LayoutDoc, o: { name: string; icon: string; grid: GridSpec; after?: string }): Done & { id?: string } {
  if (doc.tabs.length >= TABS_MAX) return fail(`At most ${TABS_MAX} tabs (hidden ones count): delete one first.`);
  const why = tabNameWhy(o.name, doc);
  if (why) return fail(why);
  const id = newTabId(o.name, doc);
  const tab: TabLayout = { id, name: cleanName(o.name), icon: iconOf(o.icon), grid: validGrid(o.grid), panels: [] };
  const tabs = [...doc.tabs];
  const i = o.after === undefined ? -1 : at(doc, o.after);
  tabs.splice(i < 0 ? tabs.length : i + 1, 0, tab);
  return { ok: true, doc: { ...doc, tabs }, id };
}

const iconOf = (icon: string): string => ((TAB_ICONS as readonly string[]).includes(icon) ? icon : 'layout-grid');

function withTab(doc: LayoutDoc, id: string, f: (t: TabLayout) => TabLayout | string): Done {
  const i = at(doc, id);
  if (i < 0) return fail(`No tab ${id}.`);
  const t = f(copy(doc.tabs[i]));
  if (typeof t === 'string') return fail(t);
  const tabs = [...doc.tabs];
  tabs[i] = t;
  return done({ ...doc, tabs });
}

export function renameTab(doc: LayoutDoc, id: string, name: string): Done {
  const why = tabNameWhy(name, doc, id);
  if (why) return fail(why);
  return withTab(doc, id, (t) => ({ ...t, name: cleanName(name) }));
}

export function setTabIcon(doc: LayoutDoc, id: string, icon: string): Done {
  return withTab(doc, id, (t) => ({ ...t, icon: iconOf(icon) }));
}

/** The tab's grid: columns, rows and gap clamped into their ranges; a new
 *  column count refits every panel (`refit`: both edges scaled, at least
 *  its type's minimum, overlaps settled downwards). */
export function setTabGrid(doc: LayoutDoc, id: string, grid: GridSpec, known: Known): Done {
  let packed = false;
  const r = withTab(doc, id, (t) => {
    const from = t.grid;
    const g = validGrid(grid);
    // Every panel fitted again: a new column count scales them; new rows
    // or a new gap change what each type's smallest size is in cells.
    const f = refitSaying({ ...t, grid: g }, known, from);
    packed = f.packed;
    return f.tab;
  });
  // Scaled, the panels would reach below the lowest row a tab has
  // (`Y_MAX`): they were packed upwards instead, and the user is told.
  if (r.ok && packed) return { ...r, note: `The panels would have reached below row ${Y_MAX} with these rows: they were moved up to fill the gaps.` };
  return r;
}

/** What a tab's grid makes of its panels' smallest sizes (each type's
 *  minimum scaled to the grid, `cellsFor`): a type that needs the whole
 *  row, and in a fit-rows tab one that needs more rows than the tab has
 *  (the tab scrolls). One line per panel type. */
export function gridWarnings(tab: TabLayout, known: Known, title: (type: string) => string): string[] {
  const out: string[] = [];
  for (const p of tab.panels) {
    const min0 = known(p.type)?.min;
    if (!min0) continue;
    const min = cellsFor(min0, tab.grid);
    if (tab.grid.columns > 1 && min.w >= tab.grid.columns) out.push(`${title(p.type)} needs the whole row at ${tab.grid.columns} columns.`);
    if (tab.grid.rows.mode === 'fit' && min.h > tab.grid.rows.count) out.push(`${title(p.type)} needs ${min.h} rows; with ${tab.grid.rows.count} the tab scrolls.`);
  }
  return [...new Set(out)];
}

/** A copy of tab `id` right after it: its grid and panels, a new id, the
 *  name "… copy" (numbered while taken), shown. */
export function duplicateTab(doc: LayoutDoc, id: string): Done & { id?: string } {
  const i = at(doc, id);
  if (i < 0) return fail(`No tab ${id}.`);
  if (doc.tabs.length >= TABS_MAX) return fail(`At most ${TABS_MAX} tabs (hidden ones count): delete one first.`);
  const src = doc.tabs[i];
  const copyName = (k: number) => {
    const suffix = k === 1 ? ' copy' : ` copy ${k}`;
    return `${[...src.name].slice(0, TAB_NAME_MAX - suffix.length).join('').trim()}${suffix}`;
  };
  let k = 1;
  while (tabNameWhy(copyName(k), doc)) k++;
  const name = copyName(k);
  const nid = newTabId(name, doc);
  const t = copy(src);
  delete t.hidden;
  const tabs = [...doc.tabs];
  tabs.splice(i + 1, 0, { ...t, id: nid, name });
  return { ok: true, doc: { ...doc, tabs }, id: nid };
}

/** Delete tab `id`; a shipped tab is hidden instead (it can be shown
 *  again, and its address keeps working). The last tab shown stays.
 *  `next` is the tab to show instead: the one after it in the strip, else
 *  the one before. */
export function deleteTab(doc: LayoutDoc, id: string): Done & { next?: string } {
  const i = at(doc, id);
  if (i < 0) return fail(`No tab ${id}.`);
  const vis = visibleTabs(doc);
  const v = vis.findIndex((t) => t.id === id);
  if (v >= 0 && vis.length <= 1) return fail('The last tab shown stays: add another first.');
  const next = v >= 0 ? (vis[v + 1] ?? vis[v - 1]).id : vis[0]?.id;
  if (isShipped(id)) {
    const r = withTab(doc, id, (t) => ({ ...t, hidden: true }));
    return r.ok ? { ...r, next } : r;
  }
  return { ok: true, doc: { ...doc, tabs: doc.tabs.filter((t) => t.id !== id) }, next };
}

/** Show a hidden tab again (where it was in the order). */
export function showTab(doc: LayoutDoc, id: string): Done {
  return withTab(doc, id, (t) => {
    delete t.hidden;
    return t;
  });
}

/** Move tab `id` one place left (-1) or right (+1) among the tabs shown
 *  (hidden tabs keep their places in between). */
export function moveTab(doc: LayoutDoc, id: string, dir: -1 | 1): Done {
  const vis = visibleTabs(doc);
  const v = vis.findIndex((t) => t.id === id);
  if (v < 0) return fail(`No tab ${id} shown.`);
  const w = v + dir;
  if (w < 0 || w >= vis.length) return fail(dir < 0 ? 'Already the first tab.' : 'Already the last tab.');
  const a = at(doc, id);
  const b = at(doc, vis[w].id);
  const tabs = [...doc.tabs];
  [tabs[a], tabs[b]] = [tabs[b], tabs[a]];
  return done({ ...doc, tabs });
}

/** Move tab `id` to just before tab `before` (null: last). A drop in the
 *  tab strip. */
export function moveTabTo(doc: LayoutDoc, id: string, before: string | null): Done {
  const i = at(doc, id);
  if (i < 0) return fail(`No tab ${id}.`);
  if (before === id) return done(doc);
  const t = doc.tabs[i];
  const rest = doc.tabs.filter((x) => x.id !== id);
  const j = before === null ? rest.length : rest.findIndex((x) => x.id === before);
  if (j < 0) return fail(`No tab ${before}.`);
  rest.splice(j, 0, t);
  return done({ ...doc, tabs: rest });
}

/** Tab `id` back to its shipped layout and shown (a shipped tab only; in
 *  its place, or added where the shipped order puts it). */
export function restoreShippedTab(doc: LayoutDoc, id: string): Done {
  const s = shippedTab(id);
  if (!s) return fail(`${id} is not a shipped tab.`);
  const i = at(doc, id);
  if (i >= 0) {
    // Its shipped name might be another tab's now: that tab keeps it, the
    // restored one says its id.
    const taken = (n: string) => doc.tabs.some((x) => x.id !== id && foldName(x.name) === foldName(n));
    const name = taken(s.name) ? uniqueName(s.name, id, taken) : s.name;
    const tabs = [...doc.tabs];
    tabs[i] = { ...s, name };
    return done({ ...doc, tabs });
  }
  const tabs = id === 'dashboard' ? [s, ...doc.tabs] : [...doc.tabs, s];
  return done({ ...doc, tabs });
}

/** Every shipped tab back to its shipped layout and shown; the user's own
 *  tabs as they are. */
export function restoreShipped(doc: LayoutDoc): Done {
  let d = doc;
  for (const id of SHIPPED_TAB_IDS) {
    const r = restoreShippedTab(d, id);
    if (!r.ok) return r;
    d = r.doc;
  }
  return done(d);
}

/** A copy of panel `pid` on its tab, in the first free place, with a
 *  new id. */
export function duplicatePanel(doc: LayoutDoc, tabId: string, pid: string, known: Known): Done & { id?: string } {
  return copyPanelTo(doc, tabId, pid, tabId, known);
}

/** A copy of panel `pid` of tab `from` on tab `to` (its view and options
 *  kept; a new id): its size scaled from that tab's grid to this one's
 *  (`scaleSize`), then placed like a panel from the library (`placeNew`:
 *  fitted first, then in the first free place for that size), so it
 *  never lands on another panel. */
export function copyPanelTo(doc: LayoutDoc, from: string, pid: string, to: string, known: Known): Done & { id?: string } {
  const srcTab = doc.tabs.find((t) => t.id === from);
  const src = srcTab?.panels.find((p) => p.id === pid);
  if (!srcTab || !src) return fail(`No panel ${pid} on ${from}.`);
  const dst = doc.tabs.find((t) => t.id === to);
  if (!dst) return fail(`No tab ${to}.`);
  if (dst.panels.length >= PANELS_MAX) return fail(`${dst.name} has ${PANELS_MAX} panels, the most a tab may hold.`);
  const id = freshId(src.type, dst.panels.map((p) => p.id));
  const { restore: _r, ...rest } = copy(src);
  void _r;
  const size = scaleSize({ w: src.w, h: src.h }, srcTab.grid, dst.grid);
  const put = placeNew(dst, { ...rest, id, ...size }, known);
  if (!put) return fail('Not a panel.');
  const r = withTab(doc, to, (t) => ({ ...t, panels: put.panels }));
  return r.ok ? { ...r, id } : r;
}

/** Phone edit mode (one column, no drag): panel `pid` one place earlier
 *  (`dir` -1) or later (+1) in the tab's reading order, the order the
 *  one column shows. It swaps places with its neighbour in that order,
 *  each keeping its size, then the tab is settled (`settle`: nothing
 *  overlaps); refused when the grid's shapes keep the order as it was
 *  (the wider screen's drag can do it). */
export function movePanelInOrder(doc: LayoutDoc, tabId: string, pid: string, dir: -1 | 1): Done {
  return withTab(doc, tabId, (t) => {
    const order = readingOrder(t.panels);
    const i = order.findIndex((p) => p.id === pid);
    if (i < 0) return `No panel ${pid} on ${t.name}.`;
    const j = i + dir;
    if (j < 0 || j >= order.length) return dir < 0 ? 'It is the first panel already.' : 'It is the last panel already.';
    // The earlier and the later of the two in the order.
    const [e, l] = dir > 0 ? [order[i], order[j]] : [order[j], order[i]];
    const cols = t.grid.columns;
    const at = new Map<string, { x: number; y: number }>(
      e.y === l.y
        ? // One row: the later one takes the earlier one's left edge, the
          // earlier one goes right after it.
          [
            [l.id, { x: e.x, y: e.y }],
            [e.id, { x: Math.min(e.x + l.w, cols - e.w), y: e.y }],
          ]
        : [
            [l.id, { x: Math.min(e.x, cols - l.w), y: e.y }],
            [e.id, { x: Math.min(l.x, cols - e.w), y: l.y }],
          ],
    );
    const swapped = t.panels.map((p) => (at.has(p.id) ? { ...p, ...at.get(p.id)! } : p));
    const panels = settle(swapped);
    const after = readingOrder(panels).findIndex((p) => p.id === pid);
    if (dir < 0 ? after >= i : after <= i) return 'These two panels cannot change places in this grid; arrange them on a wider screen.';
    return { ...t, panels };
  });
}

/** A read layout file: its document, the shipped tabs that reading it
 *  added (`filled`: not the file's), and the repairs made reading it. */
export interface ImportFile {
  doc: LayoutDoc;
  filled: readonly string[];
  problems: string[];
}

/** A tab of the file as the result would have it: hidden or shown, and
 *  how many panels. */
export interface ImportTab {
  id: string;
  name: string;
  hidden: boolean;
  panels: number;
}

/** What an imported file would change, by tab name, before anything is
 *  applied: tabs added (new ids), tabs replaced (an id this layout has;
 *  `was`/`wasHidden`/`wasPanels`: the tab as it is), tabs the same as
 *  here, tabs left out (the tab cap), and how many tabs are shown before
 *  and after. A tab of this layout that the file does not have is kept as
 *  it is; so is every shipped tab the file lacks (reading a one-tab file
 *  adds the shipped ones: those are not the file's). A result with no tab
 *  shown is `refused` (nothing to apply). The plan keeps the file:
 *  applying merges it again into the layout as it is then
 *  (`LayoutStore.applyImport`), never a result made at preview time.
 *  `doc` is the result against the layout it was planned on. */
export interface ImportPlan {
  added: ImportTab[];
  replaced: (ImportTab & { was: string; wasHidden: boolean; wasPanels: number })[];
  same: { id: string; name: string }[];
  leftOut: { id: string; name: string; why: string }[];
  shown: { before: number; after: number };
  /** Why it cannot be applied, or null. */
  refused: string | null;
  /** Repairs made reading the file. */
  problems: string[];
  file: ImportFile;
  doc: LayoutDoc;
}

/** Merge the tabs of a read file into `doc`. */
export function planImport(doc: LayoutDoc, file: ImportFile, known: Known): ImportPlan {
  const plan: ImportPlan = { added: [], replaced: [], same: [], leftOut: [], shown: { before: visibleTabs(doc).length, after: 0 }, refused: null, problems: file.problems, file, doc };
  const tabs = copy(doc.tabs);
  const mine = (id: string) => tabs.findIndex((t) => t.id === id);
  const about = (t: TabLayout): ImportTab => ({ id: t.id, name: t.name, hidden: t.hidden === true, panels: t.panels.length });
  for (const ft0 of file.doc.tabs) {
    if (file.filled.includes(ft0.id)) continue;
    const ft = copy(ft0);
    const i = mine(ft.id);
    // Its name, if another tab of the result has it: "Name (id)".
    const taken = (n: string) => tabs.some((t) => t.id !== ft.id && foldName(t.name) === foldName(n));
    if (taken(ft.name)) ft.name = uniqueName(ft.name, ft.id, taken);
    if (i >= 0) {
      if (layoutText({ v: 0, tabs: [tabs[i]] }) === layoutText({ v: 0, tabs: [ft] })) {
        plan.same.push({ id: ft.id, name: ft.name });
        continue;
      }
      plan.replaced.push({ ...about(ft), was: tabs[i].name, wasHidden: tabs[i].hidden === true, wasPanels: tabs[i].panels.length });
      tabs[i] = ft;
    } else if (tabs.length >= TABS_MAX) {
      plan.leftOut.push({ id: ft.id, name: ft.name, why: `this layout has ${TABS_MAX} tabs, the most it may hold` });
    } else {
      plan.added.push(about(ft));
      tabs.push(ft);
    }
  }
  plan.shown.after = tabs.filter((t) => !t.hidden).length;
  if (plan.shown.after === 0) {
    // Reading it back would show a tab nobody chose: refused instead.
    plan.refused = 'Applying it would leave no tab shown (the file hides every tab it replaces, and no other tab is shown). Nothing is applied.';
    return plan;
  }
  // Read back like any stored text: valid by construction, checked.
  const p = parseLayout(layoutText({ ...doc, tabs }), known);
  plan.doc = p.kind === 'ok' ? p.doc : doc;
  if (p.kind === 'ok' && p.problems.length) plan.problems = [...file.problems, ...p.problems];
  return plan;
}

/** Two plans do the same (what the preview showed is what applying
 *  does): the same tabs added, replaced (and into what), the same, left
 *  out; as many tabs more or fewer shown. A tab the user added or showed
 *  since, which the file does not touch, changes nothing here. */
export function samePlan(a: ImportPlan, b: ImportPlan): boolean {
  const said = (p: ImportPlan) => JSON.stringify([p.added, p.replaced, p.same, p.leftOut, p.shown.after - p.shown.before, p.refused]);
  return said(a) === said(b);
}

/** A document holding tab `id` only (Export of one tab). */
export function oneTabDoc(doc: LayoutDoc, id: string): LayoutDoc | null {
  const t = doc.tabs.find((x) => x.id === id);
  return t ? { ...doc, tabs: [t] } : null;
}

/** Columns allowed (the edit bar's stepper). */
export const clampColumns = (n: number): number => Math.min(COLUMNS_MAX, Math.max(COLUMNS_MIN, Math.round(n)));
