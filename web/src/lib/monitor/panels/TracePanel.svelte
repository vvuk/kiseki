<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The toolhead's recent XY path (`XYTrace`), as large as the panel.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import XYTrace from '../XYTrace.svelte';
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    <XYTrace {view} />
  </Gate>
</div>
