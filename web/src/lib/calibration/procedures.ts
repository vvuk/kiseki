// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Component } from 'svelte';
import EddyProbe from './EddyProbe.svelte';
import Resonance from './Resonance.svelte';

/** The calibration page's procedures, in order. A further procedure
 *  (heater, pressure advance) is one more entry; each owns
 *  its connection to the daemon and its steps. */
export interface Procedure {
  id: string;
  label: string;
  component: Component;
}

export const procedures: Procedure[] = [
  { id: 'eddy-probe', label: 'Eddy probe', component: EddyProbe },
  { id: 'resonance', label: 'Resonance', component: Resonance },
];
