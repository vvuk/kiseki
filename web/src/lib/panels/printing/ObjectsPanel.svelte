<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Objects (docs/proposals/web-ui-proposal.md section 6): the running
  // job's labelled objects on the plate (`control/Objects.svelte`, the
  // model `control/exclude.svelte.ts`): the one printing now in the
  // extruder's colour with a thick outline, excluded ones dashed and
  // crossed; hover or focus names one, a click (or Enter) picks it and
  // the exclusion asks first, naming it (unless the settings say not
  // to). Basic: the plate, with a short list beside it where the panel
  // is wide; advanced: the full list with each object's state.
  import { onDestroy } from 'svelte';
  import Objects from '../../control/Objects.svelte';
  import { ExcludeModel } from '../../control/exclude.svelte';
  import type { PanelProps } from '../types';

  let { app, view }: PanelProps = $props();
  // svelte-ignore state_referenced_locally
  const model = new ExcludeModel(app);
  model.start();
  onDestroy(() => model.stop());
</script>

<div class="pp objs">
  <Objects view={model} mode={view} />
</div>

<style>
  .objs {
    gap: var(--s2);
  }
</style>
