// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from 'svelte';
import ActivityIcon from '@lucide/svelte/icons/activity';
import CrosshairIcon from '@lucide/svelte/icons/crosshair';
import SlidersIcon from '@lucide/svelte/icons/sliders-horizontal';
import Calibration from './routes/Calibration.svelte';
import Control from './routes/Control.svelte';
import Monitor from './routes/Monitor.svelte';

/** The app's tabs (stage 0: the three existing pages, fixed). The
 *  monitor and the control page talk to `ks-printer` on the port that
 *  served the page; the configuration front end is added here as a
 *  further entry. */
export interface Route {
  path: string;
  label: string;
  component: Component;
  /** A Lucide icon (imported one by one: only those used are bundled). */
  icon: Component;
}

export const routes: Route[] = [
  { path: '/monitor', label: 'Monitor', component: Monitor, icon: ActivityIcon },
  { path: '/control', label: 'Control', component: Control, icon: SlidersIcon },
  { path: '/calibration', label: 'Calibration', component: Calibration, icon: CrosshairIcon },
];
