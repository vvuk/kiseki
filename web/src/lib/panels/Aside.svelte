<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Puts its content in the panel frame's header (outside a frame, in
  // place).
  import { onDestroy, type Snippet } from 'svelte';
  import { useAside } from './aside-slot.svelte';

  let { children }: { children: Snippet } = $props();
  const slot = useAside();
  $effect(() => {
    if (slot) slot.snippet = children;
  });
  onDestroy(() => {
    if (slot && slot.snippet === children) slot.snippet = null;
  });
</script>

{#if !slot}<div class="aside">{@render children()}</div>{/if}
