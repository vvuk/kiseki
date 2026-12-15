<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Objects: the running job's labelled objects, to exclude one.
  import { onDestroy } from 'svelte';
  import Objects from '../../control/Objects.svelte';
  import { ExcludeModel } from '../../control/exclude.svelte';
  import type { PanelProps } from '../types';

  let { app }: PanelProps = $props();
  // svelte-ignore state_referenced_locally
  const model = new ExcludeModel(app);
  model.start();
  onDestroy(() => model.stop());
</script>

<Objects view={model} />
