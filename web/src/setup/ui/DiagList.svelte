<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The draft's diagnostics from the daemon's check: this file's first
     (a click goes to the place), then other files' (an include, a board). -->
<script lang="ts">
  import { fileLabel } from '../api';
  import type { Diagnostic, FileId } from '../types';

  let { diagnostics, file, onpick }: { diagnostics: Diagnostic[]; file: FileId; onpick: (d: Diagnostic) => void } = $props();

  const sorted = $derived([...diagnostics].sort((a, b) => Number(b.file === file) - Number(a.file === file) || (a.severity === b.severity ? (a.line ?? 0) - (b.line ?? 0) : a.severity === 'error' ? -1 : 1)));
</script>

{#if sorted.length}
  <ul class="diags" aria-label="Diagnostics" data-testid="diag-list">
    {#each sorted as d, i (i)}
      <li class:warning={d.severity === 'warning'}>
        <button class="d" onclick={() => onpick(d)} disabled={d.file !== file || d.line === null}>
          <span class={`sev-${d.severity}`}>{d.severity}</span>
          <span class="loc">{d.file === file ? '' : `${d.file ? fileLabel(d.file) : d.path}`}{d.line ? `${d.file === file ? 'line ' : ':'}${d.line}:${d.col ?? 1}` : d.file === file ? 'whole file' : ''}</span>
          <span class="msg">{d.message}</span>
          {#if d.help}<span class="help">help: {d.help}</span>{/if}
        </button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .diags {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  li {
    border: 1px solid var(--fault);
    border-radius: var(--r);
    background: color-mix(in srgb, var(--fault) 6%, var(--surface));
  }
  li.warning {
    border-color: var(--warn);
    background: color-mix(in srgb, var(--warn) 7%, var(--surface));
  }
  .d {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 2px 8px;
    width: 100%;
    text-align: left;
    border: 0;
    background: transparent;
    padding: 7px 10px;
    font-size: 13px;
    cursor: pointer;
  }
  .d:disabled {
    cursor: default;
  }
  .loc {
    font-family: var(--mono);
    font-size: var(--f-sm);
    color: var(--text-2);
    align-self: center;
  }
  .msg,
  .help {
    grid-column: 1 / -1;
  }
  .help {
    color: var(--text-2);
  }
</style>
