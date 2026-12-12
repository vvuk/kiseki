// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from 'svelte';
import Calibration from './routes/Calibration.svelte';
import Control from './routes/Control.svelte';
import Monitor from './routes/Monitor.svelte';

/** The app's sections. The monitor and the control page talk to
 *  `kiseki-printer` on the port that served the page; the configuration
 *  front end is added here as a further entry. */
export interface Route {
  path: string;
  label: string;
  component: Component;
}

export const routes: Route[] = [
  { path: '/monitor', label: 'Monitor', component: Monitor },
  { path: '/control', label: 'Control', component: Control },
  { path: '/calibration', label: 'Calibration', component: Calibration },
];
