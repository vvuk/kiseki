// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from "svelte";
import ActivityIcon from "@lucide/svelte/icons/activity";
import CrosshairIcon from "@lucide/svelte/icons/crosshair";
import LayoutGridIcon from "@lucide/svelte/icons/layout-grid";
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
}

/** The icons a tab may name (the document's `icon`); others show the grid. */
export const ICONS: Record<string, Component> = {
  "layout-grid": LayoutGridIcon,
  activity: ActivityIcon,
  crosshair: CrosshairIcon,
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
    aliases: ALIASES[t.id],
  }));
}

/** The route for `path` (the first tab when none matches). */
export function routeFor(routes: Route[], path: string): Route {
  return (
    routes.find((r) => r.path === path || r.aliases?.includes(path)) ??
    routes[0]
  );
}

/** A path that names no tab (shown with a line, never silently as the
 *  first tab): null for none, the bare page, or a tab's path. */
export function missingTab(routes: Route[], path: string): string | null {
  if (path === "" || path === "/") return null;
  return routes.some((r) => r.path === path || r.aliases?.includes(path)) ? null : path.replace(/^\//, "");
}
