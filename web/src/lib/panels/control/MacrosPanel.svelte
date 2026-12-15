<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Macros: the config's visible macros as buttons, run as console lines.
  import { onDestroy } from 'svelte';
  import Macros from '../../control/Macros.svelte';
  import { MacrosModel } from '../../control/macros.svelte';
  import { enabled } from '../../control/controls';
  import type { PanelProps } from '../types';
  import type { DaemonObj } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  // svelte-ignore state_referenced_locally
  const model = new MacrosModel(app);
  model.start();
  onDestroy(() => model.stop());
  const open = $derived(app.link === 'open' && !app.problem);
  const en = $derived(enabled(open ? (objs.get<DaemonObj>('daemon')?.summary ?? null) : null));
</script>

<Macros view={model} enabled={en.macros} />
