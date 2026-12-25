<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Why a group of controls is disabled, as a visible line (no hover
     needed: touch screens and keyboard users read it too). The disabled
     controls point at it with `aria-describedby={id}`. Nothing is drawn
     when `reason` is null. A job is no news worth a line: its reason
     (`JOB_WHY`) is kept for screen readers only, and shown by the
     controls' tooltips and the title bar's lock (`LockMark`). -->
<script lang="ts">
  import LockIcon from '@lucide/svelte/icons/lock';
  import { JOB_WHY } from '../../control/controls';

  let { reason, id, testid = 'lock-line', prefix = 'Locked' }: { reason: string | null; id: string; testid?: string; prefix?: string } = $props();
</script>

{#if reason === JOB_WHY}
  <span class="sr-only" {id} data-testid={testid}>{reason}</span>
{:else if reason}
  <p class="pp-lockline" {id} data-testid={testid}><LockIcon aria-hidden="true" /><span>{prefix}: {reason}</span></p>
{/if}
