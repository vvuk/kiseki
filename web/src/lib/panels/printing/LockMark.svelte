<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The lock in a panel's title bar while its controls are off (inside an
     `Aside`); the reason on hover. Nothing when `reason` is null. -->
<script lang="ts">
  import LockIcon from '@lucide/svelte/icons/lock';

  let { reason, testid }: { reason: string | null; testid: string } = $props();
</script>

{#if reason}
  <span class="pp-lock" title={reason} data-testid={testid}><LockIcon aria-hidden="true" />locked</span>
{/if}
