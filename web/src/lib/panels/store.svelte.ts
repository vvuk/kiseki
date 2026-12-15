// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The layout document in this browser (`localStorage` `kiseki.layout`;
// decided 2026-12-15: the browser first) and edit mode: a draft of one
// tab that Save writes, Cancel discards and Reset replaces by the shipped
// default.
//
// Nothing stored is ever lost by reading it: a text that is not a layout
// is copied to `kiseki.layout.unreadable` and the default is shown (the
// stored text stays until a Save replaces it); a newer version is kept as
// it is and the default shown; Export gives the stored text back in both
// cases.
//
// Nothing stored is overwritten unasked either: Save compares the stored
// text with the one this page read or wrote last, and a newer version or
// a layout saved meanwhile from another browser tab is replaced only once
// the user says so (`save(true)`). A write the browser refuses (storage
// full or off) is reported and edit mode stays open.
import { getContext, setContext } from 'svelte';
import { defaultDashboard, defaultLayout, freshId, layoutText, parseLayout, placeBelow, refit, withView, type GridSpec, type Known, type LayoutDoc, type PanelPlace, type Size, type TabLayout } from './layout';

export const LAYOUT_KEY = 'kiseki.layout';
export const UNREADABLE_KEY = 'kiseki.layout.unreadable';

export type Storage = Pick<globalThis.Storage, 'getItem' | 'setItem'>;

/** What a Save did: stored, or not, and why: `newer` (the stored layout is
 *  a newer version), `changed` (another tab saved one since this page read
 *  it), `failed` (the browser refused the write); `message` says it. */
export type SaveResult = { ok: true } | { ok: false; why: 'newer' | 'changed' | 'failed'; message: string };

/** The shipped default of a tab id (only the Dashboard so far). */
function shipped(id: string): TabLayout | null {
  return id === 'dashboard' ? defaultDashboard() : null;
}

const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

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
  /** Edit mode: the tab being edited, a copy of its layout. */
  draft = $state<TabLayout | null>(null);
  /** An imported document waiting for Save (its tabs replace all). */
  private imported: LayoutDoc | null = null;
  /** The stored text as read (what Export gives while it is not used). */
  private storedText: string | null = null;
  /** The stored text is not the document in use (unreadable or newer). */
  private storedUnused = false;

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
    if (this.draft) {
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
    if (text === null) {
      this.doc = defaultLayout();
      return;
    }
    const p = parseLayout(text, this.known);
    if (p.kind === 'ok') {
      this.doc = p.doc;
      if (p.problems.length) this.notice = `The stored layout was repaired on reading: ${p.problems.join('; ')}.`;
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

  /** The layout of tab `id` in use (the shipped default when the
   *  document has none). */
  tab(id: string): TabLayout {
    return this.doc.tabs.find((t) => t.id === id) ?? shipped(id) ?? defaultDashboard();
  }

  get editing(): boolean {
    return this.draft !== null;
  }

  /** Start editing tab `id`. */
  edit(id: string): void {
    this.imported = null;
    this.elsewhere = false;
    this.draft = copy(this.tab(id));
  }

  /** Leave edit mode without keeping anything (a layout another tab saved
   *  meanwhile is shown now). */
  cancel(): void {
    this.imported = null;
    this.draft = null;
    if (this.elsewhere || this.read() !== this.storedText) this.load();
  }

  /** The draft becomes the tab's shipped default. */
  reset(): void {
    if (!this.draft) return;
    this.draft = copy(shipped(this.draft.id) ?? defaultDashboard());
  }

  /** Write the draft (and an imported document) to the browser. A newer
   *  stored version or a layout another tab saved since this page read it
   *  is replaced only with `replace`; a refused write leaves edit mode
   *  open with the draft as it is. */
  save(replace = false): SaveResult {
    const d = this.draft;
    if (!d) return { ok: true };
    if (!replace && this.newer) return { ok: false, why: 'newer', message: 'The stored layout is from a newer version of this page.' };
    if (!replace && this.read() !== this.storedText) {
      this.elsewhere = true;
      return { ok: false, why: 'changed', message: 'The stored layout was changed in another tab or window since this page read it.' };
    }
    const base = this.imported ?? this.doc;
    const tabs = base.tabs.some((t) => t.id === d.id) ? base.tabs.map((t) => (t.id === d.id ? copy(d) : t)) : [...base.tabs, copy(d)];
    const doc: LayoutDoc = { ...base, v: defaultLayout().v, tabs };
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
    this.notice = null;
    this.imported = null;
    this.draft = null;
    return { ok: true };
  }

  setGrid(g: GridSpec): void {
    if (!this.draft) return;
    const cols = this.draft.grid.columns;
    this.draft.grid = g;
    if (g.columns !== cols) this.draft = refit(copy(this.draft), this.known, cols);
  }

  /** Add a panel of `type` (size `size`) below the others, or at `at`. */
  add(type: string, size: Size, at?: { x: number; y: number }): PanelPlace | null {
    const d = this.draft;
    if (!d) return null;
    const id = freshId(type, d.panels.map((p) => p.id));
    const place = placeBelow(d.panels, size, d.grid.columns);
    const p: PanelPlace = { id, type, ...place, ...(at ?? {}), view: 'basic', options: {} };
    d.panels.push(p);
    return p;
  }

  remove(id: string): void {
    if (!this.draft) return;
    this.draft.panels = this.draft.panels.filter((p) => p.id !== id);
  }

  /** The grid moved or resized panels (edit mode only). */
  place(moves: { id: string; x: number; y: number; w: number; h: number }[]): void {
    const d = this.draft;
    if (!d) return;
    for (const m of moves) {
      const p = d.panels.find((q) => q.id === m.id);
      if (p) Object.assign(p, { x: m.x, y: m.y, w: m.w, h: m.h });
    }
  }

  /** A panel's view or options: in the draft while editing, else
   *  written at once (they are not layout edits). Written only when that
   *  replaces nothing unasked: over a newer stored version, a layout
   *  another tab saved, or when the browser refuses the write, the change
   *  holds on this page only and `notice` says so (a Save in edit mode
   *  asks). */
  setPanel(id: string, change: Partial<Pick<PanelPlace, 'view' | 'options'>>, tabId = 'dashboard'): SaveResult {
    if (this.draft) {
      this.change(id, change);
      return { ok: true };
    }
    this.edit(tabId);
    this.change(id, change);
    const d = this.draft!;
    const r = this.save();
    if (!r.ok) {
      this.doc = { ...this.doc, tabs: this.doc.tabs.some((t) => t.id === d.id) ? this.doc.tabs.map((t) => (t.id === d.id ? d : t)) : [...this.doc.tabs, d] };
      this.draft = null;
      this.notice = `${r.message} This page's change is not stored; Save in edit mode stores it.`;
    }
    return r;
  }

  /** Apply `change` to the draft's panel `id`: options as given; a view
   *  through `withView` (advanced grows the panel, basic restores it). */
  private change(id: string, change: Partial<Pick<PanelPlace, 'view' | 'options'>>): void {
    if (!this.draft) return;
    if (change.view) this.draft = withView(copy(this.draft), id, change.view, this.known);
    const p = this.draft.panels.find((q) => q.id === id);
    if (p && change.options) p.options = change.options;
  }

  /** The text Export gives: the draft applied while editing; the stored
   *  text while it is not the one in use (unreadable or newer). */
  exportText(): string {
    if (this.draft) {
      const base = this.imported ?? this.doc;
      const d = this.draft;
      return layoutText({ ...base, tabs: base.tabs.some((t) => t.id === d.id) ? base.tabs.map((t) => (t.id === d.id ? d : t)) : [...base.tabs, d] });
    }
    if (this.storedUnused && this.storedText !== null) return this.storedText;
    return layoutText(this.doc);
  }

  /** Read an imported file into the draft (Save keeps it). Returns why
   *  it cannot be used, or null. */
  importText(text: string): string | null {
    const p = parseLayout(text, this.known);
    if (p.kind === 'bad') return `Not a layout: ${p.why}.`;
    if (p.kind === 'newer') return `The file is layout version ${p.v}; this page reads version ${defaultLayout().v}.`;
    const id = this.draft?.id ?? 'dashboard';
    this.imported = p.doc;
    this.draft = copy(p.doc.tabs.find((t) => t.id === id) ?? shipped(id) ?? defaultDashboard());
    return p.problems.length ? `Imported with repairs: ${p.problems.join('; ')}.` : null;
  }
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
