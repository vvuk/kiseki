<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // A panel that throws while rendering (the frame's error boundary test).
  import type { PanelProps } from '../types';
  let { objs }: PanelProps = $props();
  const boom = $derived.by(() => {
    if (objs.get('daemon')) throw new Error('the panel broke');
    return 'fine';
  });
</script>

<p data-testid="throws">{boom}</p>
