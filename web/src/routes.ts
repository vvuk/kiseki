// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from 'svelte';
import ActivityIcon from '@lucide/svelte/icons/activity';
import CrosshairIcon from '@lucide/svelte/icons/crosshair';
import LayoutGridIcon from '@lucide/svelte/icons/layout-grid';
import Calibration from './routes/Calibration.svelte';
import Dashboard from './routes/Dashboard.svelte';
import Monitor from './routes/Monitor.svelte';

/** The app's tabs: the Dashboard (a grid of panels from the layout
 *  document) and, fixed full-page tabs until stage 3, the monitor and
 *  the calibration page. Each talks to `ks-printer` on the port that
 *  served the page; the configuration front end is added here as a
 *  further entry. */
export interface Route {
  path: string;
  label: string;
  component: Component;
  /** A Lucide icon (imported one by one: only those used are bundled). */
  icon: Component;
  /** Its layout tab id, when the tab is a grid of panels (Edit layout). */
  layout?: string;
  /** Older paths that lead here. */
  aliases?: string[];
}

export const routes: Route[] = [
  { path: '/monitor', label: 'Monitor', component: Monitor, icon: ActivityIcon },
  { path: '/dashboard', label: 'Dashboard', component: Dashboard, icon: LayoutGridIcon, layout: 'dashboard', aliases: ['/control'] },
  { path: '/calibration', label: 'Calibration', component: Calibration, icon: CrosshairIcon },
];
