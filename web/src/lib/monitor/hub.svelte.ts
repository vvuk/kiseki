// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Who uses the monitor feed. One `MonitorHub` per app (`hubFor(app)`):
// every monitor panel `use`s it with its tab's id while mounted. The
// first user opens the one feed (`MonitorSource`); after the last one
// leaves, the feed is closed and its store dropped (memory back). Each
// tab has one time view (`MonitorView`: window, pause, zoom, hidden
// devices) shared by the monitor panels on it; its redraw loop runs
// while the tab has a monitor panel. A tab's window and hidden devices
// are kept (this page only) when its last monitor panel goes.
//
// The keyboard (as the old Monitor page): 1-4 the window, space or p
// pause, Esc back to the live window, - zoom out. A key acts on the view
// of the tab whose panel has the focus, or, with nothing focused, on the
// one tab shown; never while typing in a field, on a button for space or
// Enter (they press it), in a menu, dialog or question (AskLine), or with
// a modifier. Space and p pause only a tab with a "Monitor controls"
// panel (they always resume). Every other monitor panel shows a paused,
// zoomed or filtered view in a chip with its undo (`ViewChip`).
import { SvelteMap } from "svelte/reactivity";
import { MonitorSource } from "./source.svelte";
import { MonitorView, WINDOWS, type ViewPrefs } from "./view.svelte";
import type { MonitorStatus } from "../telemetry/types";
import { FeedStatus, feedStatusFor } from "./feed-status.svelte";

/** A tab id for panels rendered outside any tab (a popover, a test). */
export const NO_TAB = "";

/** The attribute the monitor panels' frames carry (`data-type`). */
export const MONITOR_TYPE_PREFIX = "monitor-";

export class MonitorHub {
  /** The open feed, while anyone uses it. */
  source = $state.raw<MonitorSource | null>(null);
  /** The feed's last `monitor` record, kept after the feed closes: whether
   *  this server plays a recording (`mode` `replay`). */
  get status(): MonitorStatus | null {
    return this.feedStatus.status;
  }
  set status(m: MonitorStatus | null) {
    this.feedStatus.said(m);
  }

  private views = new SvelteMap<string, { view: MonitorView; users: number; controls: number }>();
  private prefs = new SvelteMap<string, ViewPrefs>();
  private users = 0;
  private keys: ((e: KeyboardEvent) => void) | null = null;

  constructor(
    private open: () => MonitorSource = () => new MonitorSource(),
    private win: Pick<
      Window,
      "addEventListener" | "removeEventListener"
    > | null = typeof window === "undefined" ? null : window,
    private feedStatus: FeedStatus = new FeedStatus(),
  ) {}

  /** The number of mounted monitor panels (all tabs). */
  get count(): number {
    return this.users;
  }

  /** The view of tab `tab` for one panel; call the returned function when
   *  the panel unmounts. */
  use(tab: string, controls = false): { view: MonitorView; release: () => void } {
    if (!this.source) {
      this.source = this.open();
      this.source.store.onMonitor = (m) => (this.status = m);
      this.source.start();
    }
    const source = this.source;
    this.users++;
    let v = this.views.get(tab);
    if (!v) {
      v = { view: new MonitorView(source, this.prefs.get(tab)), users: 0, controls: 0 };
      this.views.set(tab, v);
    }
    v.users++;
    if (controls) v.controls++;
    if (v.users === 1) v.view.start();
    if (this.users === 1) this.listen();
    const entry = v;
    let done = false;
    return {
      view: entry.view,
      release: () => {
        if (done) return;
        done = true;
        entry.users--;
        if (controls) entry.controls--;
        if (entry.users === 0) {
          entry.view.stop();
          this.prefs.set(tab, entry.view.prefs);
          this.views.delete(tab);
        }
        this.users--;
        if (this.users === 0) {
          this.unlisten();
          source.stop();
          if (this.source === source) this.source = null;
        }
      },
    };
  }

  /** Whether a "Monitor controls" panel shows `view` (its tab's). */
  hasControls(view: MonitorView): boolean {
    for (const e of this.views.values()) if (e.view === view) return e.controls > 0;
    return false;
  }

  /** The view a key acts on: the focused panel's tab, else the only tab
   *  with monitor panels (`null`: none, or the key is not for us). */
  viewFor(target: EventTarget | null): MonitorView | null {
    const el = target instanceof Element ? target : null;
    const panel = el?.closest<HTMLElement>("[data-monitor-tab]");
    if (panel)
      return this.views.get(panel.dataset.monitorTab ?? NO_TAB)?.view ?? null;
    const nothing =
      !el || el === document.body || el === document.documentElement;
    if (nothing && this.views.size === 1)
      return [...this.views.values()][0].view;
    return null;
  }

  private listen(): void {
    if (!this.win || this.keys) return;
    this.keys = (e) => onKey(e, this);
    this.win.addEventListener("keydown", this.keys as EventListener);
  }

  private unlisten(): void {
    if (this.win && this.keys)
      this.win.removeEventListener("keydown", this.keys as EventListener);
    this.keys = null;
  }
}

/** An overlay or a question: while one is open anywhere in the page, no
 *  monitor key acts (also when the focus has left it for the body). */
const OVERLAY =
  '[role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"], [data-question]';

/** Whether a key press may act on the monitor (not typing, not pressing
 *  a button, no menu, dialog or question open, no modifier). */
export function keyIsFree(e: KeyboardEvent): boolean {
  if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return false;
  const t = e.target instanceof Element ? e.target : null;
  const doc = t?.ownerDocument ?? (typeof document === "undefined" ? null : document);
  if (doc?.querySelector(OVERLAY)) return false;
  if (t) {
    if (
      /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) ||
      (t as HTMLElement).isContentEditable
    )
      return false;
    if (t.closest(OVERLAY))
      return false;
    // On a button, space and Enter press it; the other keys still work.
    if (
      (t.tagName === "BUTTON" ||
        t.getAttribute("role") === "button" ||
        t.tagName === "A") &&
      (e.key === " " || e.key === "Enter")
    )
      return false;
  }
  return true;
}

function onKey(e: KeyboardEvent, hub: MonitorHub): void {
  if (!keyIsFree(e)) return;
  const k = e.key;
  if (!(
    k === " " ||
    k === "p" ||
    k === "Escape" ||
    k === "-" ||
    /^[1-4]$/.test(k)
  ))
    return;
  const view = hub.viewFor(e.target);
  if (!view) return;
  if (k === " " || k === "p") {
    // Pausing only where the tab shows the controls (each panel's chip
    // can resume, but a stray space must not freeze a tab without them);
    // resuming always.
    if (!view.paused && !hub.hasControls(view)) return;
    e.preventDefault();
    view.togglePause();
  } else if (k === "Escape") view.resetZoom();
  else if (k === "-") view.zoomOut();
  else view.setWindow(WINDOWS[+k - 1].s);
}

const HUBS = new WeakMap<object, MonitorHub>();

/** The hub of an app (one per `App`). */
export function hubFor(app: object): MonitorHub {
  let h = HUBS.get(app);
  if (!h) {
    h = new MonitorHub(undefined, undefined, feedStatusFor(app));
    HUBS.set(app, h);
  }
  return h;
}
