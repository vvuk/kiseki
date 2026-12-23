// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The panel contract (web/README.md, "Panels and layouts").
import type { Component } from 'svelte';
import type { Objects, Want } from '../api/objects';
import type { App } from '../shell/app.svelte';
import type { Size } from './layout';

export type PanelGroup = 'printing' | 'machine' | 'diagnostics' | 'calibration';

export interface PanelProps<Options = Record<string, unknown>> {
  /** The one connection: requests, logs, the link. */
  app: App;
  /** The objects of the panel's own want, each only once the store holds
   *  every field the want asks for (`Objects.narrow`): read these, never
   *  `app.objs`, which may hold an object with another part's fields
   *  only. Any object may be absent (before its snapshot, on another
   *  printer). */
  objs: Objects;
  view: 'basic' | 'advanced';
  options: Options;
  setOptions(o: Options): void;
  /** The panel's size in cells and its body's size in px. */
  size: { w: number; h: number; px: { w: number; h: number } };
}

export interface PanelDef<Options = Record<string, unknown>> {
  /** The type id stored in the layout (`job`). */
  type: string;
  title: string;
  group: PanelGroup;
  /** The component, or `load` it on demand (its own chunk: the monitor
   *  and calibration panels; the frame shows "Loading" meanwhile). */
  component?: Component<PanelProps<Options>>;
  load?: () => Promise<{ default: Component<PanelProps<Options>> }>;
  /** The panel reads a feed of its own, not the daemon's objects (the
   *  monitor's): the frame shows no "values not live" for it. */
  ownFeed?: boolean;
  /** Default size per view and the smallest the grid allows, in cells of
   *  a 12-column grid. */
  sizes: { basic: Size; advanced: Size; min: Size };
  hasAdvanced: boolean;
  defaults: Options;
  /** The objects the panel reads: registered with the store while the
   *  panel is mounted (the frame does it), dropped when it unmounts. */
  want: Want;
  /** Shown in the library; false hides a panel the printer cannot use.
   *  `objs` holds the objects of `probe` (the library subscribes to
   *  them while it is open). */
  available(objs: Objects): boolean;
  /** Why removing the panel now would drop something running that only
   *  this panel shows the controls of (a calibration), or null. Edit
   *  mode refuses the removal with this reason (stage 4: edit mode while
   *  printing). `objs`: the panel's `want`; `app`: the logs and the
   *  lines sent. */
  busy?(objs: Objects, app: App): string | null;
  /** What `available` reads (absent: nothing). */
  probe?: Want;
  /** One line for the library. */
  blurb: string;
  /** Below 900 px, where the grid is one column and a panel's height in
   *  rows means nothing: `fill`, a body of this many px (a panel that
   *  fills its box: charts, a plate, a stream); `cap`, as high as its
   *  content up to this many px, then it scrolls inside (a log, a list).
   *  Absent: as high as its content. */
  phone?: { fill: number } | { cap: number };
}

export const GROUPS: { id: PanelGroup; label: string }[] = [
  { id: 'printing', label: 'Printing' },
  { id: 'machine', label: 'Machine' },
  { id: 'diagnostics', label: 'Diagnostics' },
  { id: 'calibration', label: 'Calibration' },
];

const LOADED = new WeakMap<PanelDef, Promise<Component<PanelProps>>>();
const READY = new WeakMap<PanelDef, Component<PanelProps>>();

/** A type's component if it is at hand now (eager, or loaded already):
 *  shown at once, without a frame of "Loading". */
export function loadedPanel(def: PanelDef): Component<PanelProps> | null {
  return def.component ?? READY.get(def) ?? null;
}

/** A type's component, loaded once (`load`) or as it is (`component`);
 *  a failed load is forgotten, so Retry imports again. */
export function loadPanel(def: PanelDef): Promise<Component<PanelProps>> {
  let p = LOADED.get(def);
  if (!p) {
    p = def.component
      ? Promise.resolve(def.component)
      : def.load
        ? def.load().then(
            (m) => {
              READY.set(def, m.default);
              return m.default;
            },
            (e: unknown) => {
              // Not kept: the next try imports again.
              LOADED.delete(def);
              throw e;
            },
          )
        : Promise.reject(new Error(`panel type ${def.type} has no component`));
    LOADED.set(def, p);
  }
  return p;
}
