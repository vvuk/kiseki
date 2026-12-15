<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // A panel whose model throws in a connection callback (an objects
  // change), not while rendering (the frame's fault test).
  import { onDestroy } from 'svelte';
  import type { PanelProps } from '../types';
  let { app }: PanelProps = $props();
  let armed = false;
  // svelte-ignore state_referenced_locally
  const detach = app.attach({
    objects: () => {
      if (armed) throw new Error('the model broke');
      armed = true;
    },
  });
  onDestroy(detach);
</script>

<p data-testid="port-throws">fine</p>
