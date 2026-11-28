// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from 'svelte';
import Monitor from './routes/Monitor.svelte';

/** The app's sections. The control and configuration front ends are added
 *  here as further entries. */
export interface Route {
  path: string;
  label: string;
  component: Component;
}

export const routes: Route[] = [{ path: '/monitor', label: 'Monitor', component: Monitor }];
