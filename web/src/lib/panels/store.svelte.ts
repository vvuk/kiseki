// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The layout document in this browser (`localStorage` `kiseki.layout`;
// decided 2026-12-15: the browser first) and edit mode: a draft of the
// whole document that the session's steps change (`doc-ops.ts`), with
// undo and redo, that Save writes and Cancel discards. The session stays
// open across tab switches.
//
// Nothing stored is ever lost by reading it: a text that is not a layout
// is copied to `kiseki.layout.unreadable` and the default is shown (the
// stored text stays until a Save replaces it); a newer version is kept as
// it is and the default shown; Export gives the stored text back in both
// cases. A stored document that needed repairs (a tab or panels left
// out, values clamped) is copied as it was to `kiseki.layout.before-repair`
// when read, before anything can save the repaired one over it, and the
// notice says so.
//
// Nothing stored is overwritten unasked either: Save compares the stored
// text with the one this page read or wrote last, and a newer version or
// a layout saved meanwhile from another browser tab is replaced only once
// the user says so (`save(true)`). A write the browser refuses (storage
// full or off) is reported and edit mode stays open.
import { stripCameraSecrets, stripSecretsText } from './camera/camera';
import { getContext, setContext } from 'svelte';
import { LAYOUT_MAX_CHARS, PANELS_MAX, cellsFor, settle, validPanel, defaultLayout, emptyTab, shippedTab, freshId, layoutText, parseLayout, placeNew, withView, type GridSpec, type Known, type LayoutDoc, type PanelPlace, type Size, type TabLayout } from './layout';
import { oneTabDoc, planImport, restoreShippedTab, samePlan, setTabGrid, type Done, type ImportPlan } from './doc-ops';

export const LAYOUT_KEY = 'kiseki.layout';
export const UNREADABLE_KEY = 'kiseki.layout.unreadable';
/** The stored text as it was before a repair on reading (delta review
 *  finding 7: a tab dropped by a repair was lost at the next save). */
export const BEFORE_REPAIR_KEY = 'kiseki.layout.before-repair';

export type Storage = Pick<globalThis.Storage, 'getItem' | 'setItem'>;

/** What a Save did: stored, or not, and why: `newer` (the stored layout is
 *  a newer version), `changed` (another tab saved one since this page read
 *  it), `failed` (the browser refused the write); `message` says it. */
export type SaveResult = { ok: true } | { ok: false; why: 'newer' | 'changed' | 'failed'; message: string };

/** The shipped default of a tab id (Dashboard, Monitor, Calibrate). */
const shipped = shippedTab;

/** The largest layout file Import reads (a layout is a few kB). */
export const IMPORT_MAX_CHARS = LAYOUT_MAX_CHARS;

const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

/** At most this many steps are kept for undo in one edit session. */
export const UNDO_MAX = 100;

export class LayoutStore {
  /** The document in use (the default when nothing usable is stored). */
  doc = $state.raw<LayoutDoc>(defaultLayout());
  /** Why the stored document is not the one in use, or a repair made
   *  while reading it; null when it was read as it is. */
  notice = $state<string | null>(null);
  /** The stored text is a newer version (kept; Save asks first). */
  newer = $state(false);
  /** Another browser tab saved a layout while this one was being edited
   *  (Save asks first). */
  elsewhere = $state(false);
  /** Edit mode: a copy of the whole document (every tab), changed by the
   *  edit session's operations and stored by Save. It stays across tab
   *  switches within the session. */
  draftDoc = $state<LayoutDoc | null>(null);
  /** The tab shown (the one the edit bar works on). */
  current = $state('dashboard');
  /** The tab dialog open (a new tab, or the shown tab's name and icon),
   *  with the element it opened from. */
  dialog = $state<{ kind: 'new' | 'tab'; anchor: HTMLElement | null } | null>(null);
  /** Undo and redo: snapshots of the draft before each step. */
  private undos = $state.raw<LayoutDoc[]>([]);
  private redos = $state.raw<LayoutDoc[]>([]);
  /** The draft's text when the session started (unsaved changes). */
  private startText = '';
  /** The stored text as read (what Export gives while it is not used). */
  private storedText: string | null = null;
  /** The stored text is not the document in use (unreadable or newer). */
  private storedUnused = false;
  /** The document in use is a repair of the stored text, which is kept
   *  under `BEFORE_REPAIR_KEY` (true) or could not be (false); null: not
   *  repaired. */
  private repaired: boolean | null = null;

  constructor(
    private known: Known,
    private storage: Storage | null = typeof localStorage === 'undefined' ? null : localStorage,
    events: Pick<Window, 'addEventListener'> | null = typeof window === 'undefined' ? null : window,
  ) {
    this.load();
    events?.addEventListener('storage', (e) => {
      if ((e as StorageEvent).key === LAYOUT_KEY || (e as StorageEvent).key === null) this.changedElsewhere();
    });
  }

  /** The stored layout was written by another tab (a `storage` event):
   *  shown at once outside edit mode; while editing, the draft stays and
   *  Save asks before replacing it. */
  changedElsewhere(): void {
    if (this.draftDoc) {
      this.elsewhere = this.read() !== this.storedText;
      return;
    }
    this.load();
  }

  private read(): string | null {
    try {
      return this.storage?.getItem(LAYOUT_KEY) ?? null;
    } catch {
      return null;
    }
  }

  load(): void {
    const text = this.read();
    this.storedText = text;
    this.storedUnused = false;
    this.newer = false;
    this.elsewhere = false;
    this.notice = null;
    this.repaired = null;
    if (text === null) {
      this.doc = defaultLayout();
      return;
    }
    const p = parseLayout(text, this.known);
    if (p.kind === 'ok') {
      this.doc = p.doc;
      if (p.problems.length) {
        // Kept before any save can replace it.
        let kept = true;
        try {
          if (!this.storage) throw new Error('no storage');
          this.storage.setItem(BEFORE_REPAIR_KEY, text);
        } catch {
          kept = false;
        }
        this.repaired = kept;
        this.notice = `The stored layout was repaired on reading: ${p.problems.join('; ')}. ${
          kept
            ? `The text as it was stored is kept as ${BEFORE_REPAIR_KEY} in this browser's storage; the next change saves the repaired layout.`
            : 'The browser could not keep a copy of the text as it was stored: Export now keeps the repaired layout only, and the next change saves it.'
        }`;
      }
      return;
    }
    this.doc = defaultLayout();
    this.storedUnused = true;
    if (p.kind === 'newer') {
      this.newer = true;
      this.notice = `The stored layout is version ${p.v}, newer than this page reads (${defaultLayout().v}). It is kept unchanged and the default is shown; Export gives it back, and Save replaces it.`;
      return;
    }
    try {
      this.storage?.setItem(UNREADABLE_KEY, text);
    } catch {
      // No room: the text is still under its own key until a Save.
    }
    this.notice = `The stored layout cannot be read (${p.why}). The default is shown; the stored text is kept (also as ${UNREADABLE_KEY}) until a Save replaces it.`;
  }

  /** The document shown: the draft while editing, else the one in use. */
  get shown(): LayoutDoc {
    return this.draftDoc ?? this.doc;
  }

  /** The layout of tab `id` shown (the draft's while editing; the
   *  shipped default when the document has none). */
  tab(id: string): TabLayout {
    return this.shown.tabs.find((t) => t.id === id) ?? shipped(id) ?? emptyTab(id);
  }

  /** The draft of the tab shown (null outside edit mode). */
  get draft(): TabLayout | null {
    return this.draftDoc?.tabs.find((t) => t.id === this.current) ?? null;
  }

  get editing(): boolean {
    return this.draftDoc !== null;
  }

  /** The session changed something Save would store. */
  get dirty(): boolean {
    return this.draftDoc !== null && layoutText($state.snapshot(this.draftDoc) as LayoutDoc) !== this.startText;
  }

  get canUndo(): boolean {
    return this.undos.length > 0;
  }

  get canRedo(): boolean {
    return this.redos.length > 0;
  }

  /** Start editing (on tab `id`); within a session, only the tab shown
   *  changes. */
  edit(id: string): void {
    this.current = id;
    if (this.draftDoc) return;
    this.elsewhere = false;
    const d = copy(this.doc);
    this.draftDoc = d;
    this.startText = layoutText(d);
    this.undos = [];
    this.redos = [];
  }

  /** Leave edit mode without keeping anything (a layout another tab saved
   *  meanwhile is shown now). */
  cancel(): void {
    this.draftDoc = null;
    this.undos = [];
    this.redos = [];
    if (this.elsewhere || this.read() !== this.storedText) this.load();
  }

  /** One step of the session: `f` gets a copy of the draft and gives the
   *  next one (or why not); the draft before it goes on the undo stack.
   *  A step that changes nothing is not kept. Returns why it was refused,
   *  or what it did beyond what was asked (`Done.note`), or null. */
  apply(f: (d: LayoutDoc) => Done): string | null {
    if (!this.draftDoc) return 'Not editing.';
    const before = $state.snapshot(this.draftDoc) as LayoutDoc;
    const r = f(copy(before));
    if (!r.ok) return r.why;
    if (layoutText(r.doc) === layoutText(before)) return null;
    this.undos = [...this.undos, before].slice(-UNDO_MAX);
    this.redos = [];
    this.draftDoc = r.doc;
    return r.note ?? null;
  }

  /** Undo the session's last step (the draft as it was before it). */
  undo(): boolean {
    const u = this.undos;
    if (!this.draftDoc || !u.length) return false;
    this.redos = [...this.redos, $state.snapshot(this.draftDoc) as LayoutDoc];
    this.undos = u.slice(0, -1);
    this.draftDoc = copy(u[u.length - 1]);
    return true;
  }

  redo(): boolean {
    const r = this.redos;
    if (!this.draftDoc || !r.length) return false;
    this.undos = [...this.undos, $state.snapshot(this.draftDoc) as LayoutDoc];
    this.redos = r.slice(0, -1);
    this.draftDoc = copy(r[r.length - 1]);
    return true;
  }

  /** The tab shown (`tabId`, default the current one) becomes its shipped
   *  default; a tab that is not shipped becomes empty, keeping its id,
   *  name, icon and grid. Never another tab. */
  reset(tabId = this.current): void {
    this.apply((d) => {
      const t = d.tabs.find((x) => x.id === tabId);
      if (!t) return { ok: false, why: `No tab ${tabId}.` };
      if (shipped(tabId)) return restoreShippedTab(d, tabId);
      return { ok: true, doc: { ...d, tabs: d.tabs.map((x) => (x.id === tabId ? { ...emptyTab(tabId), name: t.name, icon: t.icon, grid: t.grid } : x)) } };
    });
  }

  /** Write `doc` unless that replaces something unasked (a newer stored
   *  version, a layout another tab saved since this page read it), or the
   *  browser refuses. */
  private write(doc: LayoutDoc, replace: boolean): SaveResult {
    if (!replace && this.newer) return { ok: false, why: 'newer', message: 'The stored layout is from a newer version of this page.' };
    if (!replace && this.read() !== this.storedText) {
      this.elsewhere = true;
      return { ok: false, why: 'changed', message: 'The stored layout was changed in another tab or window since this page read it.' };
    }
    const text = layoutText(doc);
    try {
      if (!this.storage) throw new Error('this browser keeps no local storage here');
      this.storage.setItem(LAYOUT_KEY, text);
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      return { ok: false, why: 'failed', message: `Not saved: the browser did not store the layout (its storage is full or turned off: ${why}). The edit is kept; Export saves it as a file.` };
    }
    this.storedText = text;
    this.elsewhere = false;
    this.storedUnused = false;
    this.doc = doc;
    this.newer = false;
    // The first save over a repaired document: still said where the text
    // before the repair is.
    this.notice = this.repaired ? `The repaired layout is now stored; the text as it was before the repair is kept as ${BEFORE_REPAIR_KEY} in this browser's storage.` : null;
    this.repaired = null;
    return { ok: true };
  }

  /** Store the draft (every tab of it) and leave edit mode. A newer
   *  stored version or a layout another tab saved since this page read it
   *  is replaced only with `replace`; a refused write leaves edit mode
   *  open with the draft as it is. */
  save(replace = false): SaveResult {
    const d = this.draftDoc;
    if (!d) return { ok: true };
    const doc = { ...(copy($state.snapshot(d)) as LayoutDoc), v: defaultLayout().v };
    const r = this.write(doc, replace);
    if (!r.ok) return r;
    this.draftDoc = null;
    this.undos = [];
    this.redos = [];
    return r;
  }

  /** The tab's grid; returns why not, or what else changed (panels
   *  packed upwards to stay within the tab's rows), or null. */
  setGrid(g: GridSpec, tabId = this.current): string | null {
    return this.apply((d) => setTabGrid(d, tabId, g, this.known));
  }

  /** Add a panel of `type` (size `size`) in the first free place (below
   *  the others when none is), or at `at`. */
  add(type: string, size: Size, at?: { x: number; y: number }, tabId = this.current): PanelPlace | null {
    let p: PanelPlace | null = null;
    this.apply((d) => {
      const t = d.tabs.find((x) => x.id === tabId);
      if (!t) return { ok: false, why: `No tab ${tabId}.` };
      if (t.panels.length >= PANELS_MAX) return { ok: false, why: `A tab holds at most ${PANELS_MAX} panels.` };
      const id = freshId(type, t.panels.map((q) => q.id));
      // `size` is in cells of a 12-column grid of 88 px rows: this grid's.
      // Fitted first (its type's minimum, the columns), then in the first
      // free place for that size; dropped at `at`, the panels it lands on
      // move down.
      const put = placeNew(t, { id, type, ...cellsFor(size, t.grid), view: 'basic', options: {} }, this.known, at);
      if (!put) return { ok: false, why: 'Not a panel.' };
      p = put.placed;
      return { ok: true, doc: { ...d, tabs: d.tabs.map((x) => (x === t ? { ...t, panels: put.panels } : x)) } };
    });
    return p;
  }

  remove(id: string, tabId = this.current): void {
    this.apply((d) => ({ ok: true, doc: { ...d, tabs: d.tabs.map((t) => (t.id === tabId ? { ...t, panels: t.panels.filter((p) => p.id !== id) } : t)) } }));
  }

  /** The grid moved or resized panels (edit mode only). Fitted and
   *  settled like any stored panel, so the document never holds an
   *  overlap or a place a reload would repair (gridstack gives none: then
   *  this changes nothing). */
  place(moves: { id: string; x: number; y: number; w: number; h: number }[], tabId = this.current): void {
    this.apply((d) => {
      const t = d.tabs.find((x) => x.id === tabId);
      if (!t) return { ok: false, why: `No tab ${tabId}.` };
      for (const m of moves) {
        const i = t.panels.findIndex((q) => q.id === m.id);
        if (i >= 0) t.panels[i] = validPanel({ ...t.panels[i], x: m.x, y: m.y, w: m.w, h: m.h }, t.grid, this.known) ?? t.panels[i];
      }
      t.panels = settle(t.panels);
      return { ok: true, doc: d };
    });
  }

  /** A panel's view or options: in the draft while editing, else
   *  written at once (they are not layout edits). Written only when that
   *  replaces nothing unasked: over a newer stored version, a layout
   *  another tab saved, or when the browser refuses the write, the change
   *  holds on this page only and `notice` says so (a Save in edit mode
   *  asks). */
  setPanel(id: string, change: Partial<Pick<PanelPlace, 'view' | 'options'>>, tabId = 'dashboard'): SaveResult {
    if (this.draftDoc) {
      this.apply((d) => ({ ok: true, doc: changePanel(d, tabId, id, change, this.known) }));
      return { ok: true };
    }
    const next = changePanel(copy(this.doc), tabId, id, change, this.known);
    const r = this.write(next, false);
    if (!r.ok) {
      this.doc = next;
      this.notice = `${r.message} This page's change is not stored; Save in edit mode stores it.`;
    }
    return r;
  }

  /** The text Export gives: the draft while editing; the stored text
   *  while it is not the one in use (unreadable or newer). With `tabId`,
   *  that tab alone. */
  exportText(tabId?: string): string {
    // A camera's user name and password stay in this browser
    // (`stripCameraSecrets`): an export may be shared.
    const out = (d: LayoutDoc) => layoutText(stripCameraSecrets(d).doc);
    if (tabId) {
      const one = oneTabDoc(this.shown, tabId);
      return out(one ?? this.shown);
    }
    if (this.draftDoc) return out($state.snapshot(this.draftDoc) as LayoutDoc);
    if (this.storedUnused && this.storedText !== null) return stripSecretsText(this.storedText);
    return out(this.doc);
  }

  /** Read an imported text: why it cannot be used, or what merging it
   *  would change (`planImport`; nothing is applied: `applyImport`). */
  previewImport(text: string): { why: string } | { plan: ImportPlan } {
    if (text.length > IMPORT_MAX_CHARS) return { why: `Not a layout: the file is larger than ${IMPORT_MAX_CHARS / 1024} kB, the most a layout may be.` };
    try {
      const p = parseLayout(text, this.known);
      if (p.kind === 'bad') return { why: `Not a layout: ${p.why}.` };
      if (p.kind === 'newer') return { why: `The file is layout version ${p.v}; this page reads version ${defaultLayout().v}.` };
      const filled = p.filled ?? [];
      return { plan: planImport(this.shownNow(), { doc: p.doc, filled, problems: p.problems.filter((q) => !filled.some((id) => q.startsWith(`tab ${id}: missing`))) }, this.known) };
    } catch (e) {
      // `parseLayout` refuses what could throw (size, depth): a last net.
      return { why: `Not a layout: ${e instanceof Error ? e.message : String(e)}.` };
    }
  }

  /** The document shown, as plain data. */
  private shownNow(): LayoutDoc {
    return $state.snapshot(this.shown) as LayoutDoc;
  }

  /** Apply an imported file: merged again into the layout as it is now
   *  (the draft, or the document in use), never the result the preview
   *  was made on. When that says something else than the preview did
   *  (the user edited since, another browser tab saved), nothing is
   *  applied and the new plan comes back to be shown and asked again; so
   *  does a refused one. Applied: into the edit session (started on the
   *  tab shown if none is open), one undoable step; Save stores it. */
  applyImport(plan: ImportPlan): { ok: true; plan: ImportPlan } | { ok: false; plan: ImportPlan; why: string } {
    const now = planImport(this.shownNow(), plan.file, this.known);
    if (now.refused) return { ok: false, plan: now, why: now.refused };
    if (!samePlan(now, plan)) return { ok: false, plan: now, why: 'The layout changed since this preview: below is what the file does now. Nothing is applied yet.' };
    if (!this.draftDoc) this.edit(this.current);
    this.apply(() => ({ ok: true, doc: copy(now.doc) }));
    return { ok: true, plan: now };
  }

  /** Read an imported file into the draft at once (no preview; kept for
   *  callers of stage 3). Returns why it cannot be used, or the repairs. */
  importText(text: string): string | null {
    const r = this.previewImport(text);
    if ('why' in r) return r.why;
    const a = this.applyImport(r.plan);
    if (!a.ok) return a.why;
    return a.plan.problems.length ? `Imported with repairs: ${a.plan.problems.join('; ')}.` : null;
  }

  /** The text kept before a repair on reading, if any. */
  beforeRepair(): string | null {
    try {
      return this.storage?.getItem(BEFORE_REPAIR_KEY) ?? null;
    } catch {
      return null;
    }
  }
}

/** `doc` with panel `id` of tab `tabId` changed: options as given; a view
 *  through `withView` (advanced grows the panel, basic restores it). */
function changePanel(doc: LayoutDoc, tabId: string, id: string, change: Partial<Pick<PanelPlace, 'view' | 'options'>>, known: Known): LayoutDoc {
  const i = doc.tabs.findIndex((t) => t.id === tabId);
  if (i < 0) return doc;
  let t = doc.tabs[i];
  if (change.view) t = withView(t, id, change.view, known);
  if (change.options) t = { ...t, panels: t.panels.map((p) => (p.id === id ? { ...p, options: change.options! } : p)) };
  const tabs = [...doc.tabs];
  tabs[i] = t;
  return { ...doc, tabs };
}

const KEY = Symbol('kiseki.layouts');

/** Give the components below the layouts (`App.svelte`). */
export function provideLayouts(l: LayoutStore): void {
  setContext(KEY, l);
}

export function useLayouts(): LayoutStore {
  const l = getContext<LayoutStore | undefined>(KEY);
  if (!l) throw new Error('no LayoutStore in context');
  return l;
}

export function layoutsContext(l: LayoutStore): [symbol, LayoutStore] {
  return [KEY, l];
}
