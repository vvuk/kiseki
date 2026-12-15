<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Files: the daemon's G-code files, print, download, delete, upload.
  // Ported from the control page as it was.
  import { onDestroy } from 'svelte';
  import { enabled, liveSummary } from '../../control/controls';
  import { FilesModel } from '../../control/files.svelte';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, Summary } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  // svelte-ignore state_referenced_locally
  const files = new FilesModel(app);
  files.start();
  onDestroy(() => files.stop());

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  const en = $derived(enabled(liveSummary(app, summary)));
  let picker = $state<HTMLInputElement | null>(null);

  function pick() {
    const f = picker?.files?.[0];
    if (!f) return;
    const exists = files.files.some((x) => x.name === f.name);
    if (!exists || confirm(`Replace ${f.name} in the daemon's G-code directory?`)) void files.upload(f, f.name);
    if (picker) picker.value = '';
  }
</script>

<Aside>{#if files.dir}<span title="The daemon's G-code directory">{files.dir}</span>{/if}</Aside>

<div class="cp">
  {#if files.files.length}
    <ul class="files fill">
      {#each files.files as f (f.name)}
        {@const running = files.jobFile === f.name}
        <li>
          <span class="name">{f.name}</span>
          <span class="num size">{(f.size / 1024).toFixed(0)} KiB</span>
          <button class="primary" disabled={!en.print || app.isBusy('job.start')} onclick={() => app.run('job.start', { file: f.name })}>Print</button>
          <a class="button" href={files.downloadUrl(f.name)} download={f.name} title="Download it from the daemon">Download</a>
          <button disabled={!open || running || app.isBusy('files.delete')} title={running ? 'The running job prints this file' : 'Remove it from the daemon'} onclick={() => confirm(`Delete ${f.name}?`) && files.remove(f.name)}>Delete</button>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted">No G-code files. Upload one, or copy it into the directory above.</p>
  {/if}
  <div class="row">
    <label class="grow">
      <span class="sr-only">Upload a G-code file</span>
      <input type="file" accept=".gcode,.gco,.g" bind:this={picker} onchange={pick} disabled={!open || files.uploading !== null} />
    </label>
    {#if files.uploading}<span class="muted">uploading {files.uploading}…</span>{/if}
    <button onclick={() => files.load()} disabled={!open}>Refresh</button>
  </div>
</div>

<style>
  @container panel (max-width: 420px) {
    .size {
      display: none;
    }
  }
</style>
