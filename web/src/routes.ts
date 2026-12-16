// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from "svelte";
import ActivityIcon from "@lucide/svelte/icons/activity";
import BoxIcon from "@lucide/svelte/icons/box";
import CrosshairIcon from "@lucide/svelte/icons/crosshair";
import FlameIcon from "@lucide/svelte/icons/flame";
import FolderIcon from "@lucide/svelte/icons/folder";
import GaugeIcon from "@lucide/svelte/icons/gauge";
import LayoutGridIcon from "@lucide/svelte/icons/layout-grid";
import SlidersHorizontalIcon from "@lucide/svelte/icons/sliders-horizontal";
import StarIcon from "@lucide/svelte/icons/star";
import TerminalIcon from "@lucide/svelte/icons/terminal";
import ThermometerIcon from "@lucide/svelte/icons/thermometer";
import WrenchIcon from "@lucide/svelte/icons/wrench";
import type { LayoutDoc } from "./lib/panels/layout";

/** A tab of the shell: every tab is a layout tab (a grid of panels from
 *  the layout document, `routes/TabPage.svelte`), in the document's order
 *  (shipped: Dashboard, Monitor, Calibrate). `#/<id>` shows it; the
 *  first tab is the default; older paths lead to their tab. */
export interface Route {
  path: string;
  label: string;
  /** A Lucide icon (imported one by one: only those used are bundled). */
  icon: Component;
  /** Its layout tab id (Edit layout). */
  layout: string;
  /** Older paths that lead here. */
  aliases?: string[];
  /** A shipped tab put away: not in the strip (unless shown now); its
   *  address still works. */
  hidden?: boolean;
}

/** The icons a tab may name (the document's `icon`); others show the grid. */
export const ICONS: Record<string, Component> = {
  "layout-grid": LayoutGridIcon,
  "sliders-horizontal": SlidersHorizontalIcon,
  gauge: GaugeIcon,
  thermometer: ThermometerIcon,
  flame: FlameIcon,
  activity: ActivityIcon,
  crosshair: CrosshairIcon,
  terminal: TerminalIcon,
  folder: FolderIcon,
  wrench: WrenchIcon,
  box: BoxIcon,
  star: StarIcon,
};

/** Paths of the pages before stage 3 and where they lead now. */
const ALIASES: Record<string, string[]> = {
  dashboard: ["/control"],
  calibrate: ["/calibration"],
};

/** The tabs of a layout document. */
export function tabRoutes(doc: LayoutDoc): Route[] {
  return doc.tabs.map((t) => ({
    path: `/${t.id}`,
    label: t.name,
    icon: ICONS[t.icon] ?? LayoutGridIcon,
    layout: t.id,
    // `#/t/<id>` is the same tab (a link that cannot clash with a page).
    aliases: [...(ALIASES[t.id] ?? []), `/t/${t.id}`],
    hidden: t.hidden === true,
  }));
}

/** The route for `path` (the first tab shown when none matches). */
export function routeFor(routes: Route[], path: string): Route {
  return (
    routes.find((r) => r.path === path || r.aliases?.includes(path)) ??
    routes.find((r) => !r.hidden) ??
    routes[0]
  );
}

/** A path that names no tab (shown with a line, never silently as the
 *  first tab): null for none, the bare page, or a tab's path. */
export function missingTab(routes: Route[], path: string): string | null {
  if (path === "" || path === "/") return null;
  return routes.some((r) => r.path === path || r.aliases?.includes(path)) ? null : path.replace(/^\//, "");
}
