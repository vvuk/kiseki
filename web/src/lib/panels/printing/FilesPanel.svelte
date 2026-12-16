<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Files (docs/proposals/web-ui-proposal.md section 6). The daemon's
  // G-code files: name and size, the running one marked; Print (idle
  // only, the reason as a line), Download, Delete (asks first unless the
  // settings say not to; never the running file), Upload with its
  // progress, also by dropping a file onto the panel (larger than
  // MAX_UPLOAD: refused here, nothing sent; a file of that name asks
  // before it is replaced; the daemon's refusal is shown here and in the
  // banner). The list follows the `files` object when the daemon serves
  // it; otherwise Refresh reads it again. Advanced: sort and search.
  import { onDestroy } from 'svelte';
  import DownloadIcon from '@lucide/svelte/icons/download';
  import FileIcon from '@lucide/svelte/icons/file-text';
  import RefreshIcon from '@lucide/svelte/icons/refresh-cw';
  import TrashIcon from '@lucide/svelte/icons/trash-2';
  import UploadIcon from '@lucide/svelte/icons/upload';
  import { reasons, stateWhy } from '../../control/controls';
  import { FilesModel } from '../../control/files.svelte';
  import { MAX_UPLOAD, type DaemonObj, type FileInfo, type Summary } from '../../api/types';
  import { prefs } from '../../shell/prefs.svelte';
  import Aside from '../Aside.svelte';
  import AskLine from '../../control/AskLine.svelte';
  import { Ask } from '../../control/ask.svelte';
  import LockLine from './LockLine.svelte';
  import type { PanelProps } from '../types';

  let { app, objs, view, options, setOptions }: PanelProps = $props();
  const uid = $props.id();
  // svelte-ignore state_referenced_locally
  const files = new FilesModel(app);
  files.start();
  onDestroy(() => files.stop());

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const blocked = $derived(stateWhy(app));
  const why = $derived(reasons(blocked, summary));
  const printWhy = $derived(why.print);
  const ids = $derived({ lock: `${uid}-lock`, print: `${uid}-print`, run: `${uid}-run` });

  /** Bytes in words (binary units, as the daemon's limit). */
  function size(b: number): string {
    if (b < 1024) return `${b} B`;
    if (b < 1024 * 1024) return `${Math.round(b / 1024)} KiB`;
    if (b < 1024 * 1024 * 1024) return `${(b / 1024 / 1024).toFixed(1)} MiB`;
    return `${(b / 1024 / 1024 / 1024).toFixed(2)} GiB`;
  }

  // ---- Advanced: sort and search.
  type Sort = 'name' | 'size';
  const sort = $derived<Sort>(options.sort === 'size' ? 'size' : 'name');
  const desc = $derived(options.desc === true);
  let search = $state('');
  const shown = $derived.by<FileInfo[]>(() => {
    let l = [...files.list];
    if (view === 'advanced') {
      const q = search.trim().toLowerCase();
      if (q) l = l.filter((f) => f.name.toLowerCase().includes(q));
      l.sort((a, b) => (sort === 'size' ? a.size - b.size : a.name.localeCompare(b.name)) * (desc ? -1 : 1));
    }
    return l;
  });
  const total = $derived(files.list.reduce((s, f) => s + f.size, 0));
  function setSort(s: Sort) {
    setOptions({ ...options, sort: s, desc: s === sort ? !desc : false });
  }

  // ---- Delete and replace: the shared question (the button only arms
  // it). Delete's target is the file as listed when armed (name and
  // size): withdrawn when it is gone, changed, becomes the job's file or
  // the state is not live. Replace's target is the picked or dropped
  // file: withdrawn when its name becomes the job's file or the state is
  // not live.
  type Q = { name: string; size: number; file: File | null };
  const ask = new Ask<Q>((key, t) => {
    if (blocked || t.name === files.jobFile) return false;
    if (key.startsWith('delete:')) return files.list.some((f) => f.name === t.name && f.size === t.size);
    return true;
  });
  function del(f: FileInfo) {
    if (blocked || f.name === files.jobFile) return;
    if (prefs.confirm('delete')) {
      ask.arm(`delete:${f.name}`, { name: f.name, size: f.size, file: null });
      return;
    }
    void files.remove(f.name);
  }
  function confirmDelete(name: string) {
    const q = ask.take(`delete:${name}`);
    if (q) void files.remove(q.target.name);
  }

  // ---- Upload: the picker, or a file dropped on the panel.
  let picker = $state<HTMLInputElement | null>(null);
  let tooBig = $state<string | null>(null);
  // The failure of this panel's last upload only (an older one, or
  // another file's, is superseded by it).
  const uploadFailure = $derived(files.lastUpload === null ? null : (app.failures.find((f) => f.method === `upload ${files.lastUpload}`) ?? null));
  function offer(f: File | undefined | null) {
    if (!f || blocked || files.uploading) return;
    if (ask.key?.startsWith('replace:')) ask.withdraw();
    tooBig = null;
    if (f.size > MAX_UPLOAD) {
      tooBig = `${f.name} is ${size(f.size)}: the daemon takes at most ${size(MAX_UPLOAD)}. Nothing was sent.`;
      return;
    }
    if (files.list.some((x) => x.name === f.name)) {
      if (f.name === files.jobFile) {
        tooBig = `${f.name} is the file the job prints: it cannot be replaced now.`;
        return;
      }
      ask.arm(`replace:${f.name}`, { name: f.name, size: f.size, file: f });
      return;
    }
    void files.upload(f, f.name);
  }
  function confirmReplace() {
    const k = ask.key;
    const q = k?.startsWith('replace:') ? ask.take(k) : null;
    if (q?.target.file && !blocked && !files.uploading) void files.upload(q.target.file, q.target.name);
  }
  function pick() {
    offer(picker?.files?.[0]);
    if (picker) picker.value = '';
  }
  let dragging = $state(false);
  const hasFiles = (e: DragEvent) => !!e.dataTransfer && [...e.dataTransfer.types].includes('Files');
  function dragOver(e: DragEvent) {
    if (!hasFiles(e)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = blocked || files.uploading ? 'none' : 'copy';
    dragging = true;
  }
  function drop(e: DragEvent) {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragging = false;
    const dt = e.dataTransfer;
    const n = dt?.files?.length ?? 0;
    // One file at a time: several dropped are all refused, said so; a
    // folder arrives as a file the browser cannot read.
    if (n > 1) {
      tooBig = `${n} files were dropped: drop one G-code file at a time. Nothing was sent.`;
      return;
    }
    const item = dt?.items?.[0];
    const entry = item && typeof item.webkitGetAsEntry === 'function' ? item.webkitGetAsEntry() : null;
    if (entry?.isDirectory) {
      tooBig = `${entry.name} is a folder: drop a G-code file. Nothing was sent.`;
      return;
    }
    offer(dt?.files?.[0]);
  }
  const pct = $derived(files.progress && files.progress.total > 0 ? Math.min(100, Math.round((files.progress.sent / files.progress.total) * 100)) : 0);
</script>

<Aside><span>{files.list.length} {files.list.length === 1 ? 'file' : 'files'} · {size(total)}</span></Aside>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="pp files"
  class:dragging
  ondragover={dragOver}
  ondragenter={dragOver}
  ondragleave={(e) => {
    if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) dragging = false;
  }}
  ondrop={drop}
  data-testid="files-panel"
>
  <div class="row wrap top">
    <button class="btn sm" disabled={blocked !== null || files.uploading !== null} aria-describedby={blocked ? ids.lock : undefined} title={blocked ?? `Upload a G-code file (at most ${size(MAX_UPLOAD)}); or drop one on this panel`} onclick={() => picker?.click()} data-testid="files-upload">
      <UploadIcon aria-hidden="true" />Upload
    </button>
    <input class="sr-only" type="file" accept=".gcode,.gco,.g" bind:this={picker} onchange={pick} tabindex="-1" aria-hidden="true" data-testid="files-picker" />
    {#if !files.served}
      <button class="btn sm ghost" disabled={blocked !== null} aria-describedby={blocked ? ids.lock : undefined} title={blocked ?? 'Read the list again'} onclick={() => files.load()} data-testid="files-refresh"><RefreshIcon aria-hidden="true" />Refresh</button>
    {/if}
    <span class="grow"></span>
    {#if view === 'advanced'}
      <input class="field search" type="search" bind:value={search} placeholder="Search" aria-label="Search the files" data-testid="files-search" />
      <div class="seg" role="radiogroup" aria-label="Sort">
        {#each [['name', 'Name'], ['size', 'Size']] as [s, label] (s)}
          <button role="radio" aria-checked={sort === s} title={sort === s ? `Sorted by ${s}, ${desc ? 'descending' : 'ascending'}: click to reverse` : `Sort by ${s}`} onclick={() => setSort(s as Sort)} data-testid={`files-sort-${s}`}>{label}{sort === s ? (desc ? ' ↓' : ' ↑') : ''}</button>
        {/each}
      </div>
    {/if}
  </div>

  <LockLine reason={blocked} id={ids.lock} testid="files-lock" />

  {#if files.uploading}
    <div class="up" role="status" data-testid="files-progress">
      <span class="ell">Uploading {files.uploading}</span>
      <span class="bar"><span style:width={`${pct}%`}></span></span>
      <span class="m">{pct}%</span>
      <button class="btn sm ghost" onclick={() => files.stopUpload()} data-testid="files-stop">Stop</button>
    </div>
  {/if}
  {#if ask.key?.startsWith('replace:') && ask.target}
    {#key ask.key}
      <AskLine text={`Replace ${ask.target.name} in the daemon's G-code directory with this ${size(ask.target.size)} file?`} yes="Replace" onyes={confirmReplace} onno={() => ask.withdraw()} testid="files-replace" />
    {/key}
  {/if}
  {#if tooBig}<p class="fielderr" role="alert" data-testid="files-toobig">{tooBig}</p>{/if}
  {#if uploadFailure}<p class="fielderr" data-testid="files-refused">{uploadFailure.method}: {uploadFailure.message}</p>{/if}
  {#if files.stopped && !files.uploading}<p class="hint" data-testid="files-stopped">The upload of {files.stopped} was stopped; nothing was kept.</p>{/if}
  {#if printWhy && !blocked && files.list.length}<p class="pp-lockline" id={ids.print} data-testid="files-print-why">Print: {printWhy}</p>{/if}

  {#if shown.length}
    <ul class="list" aria-label="G-code files" data-testid="files-list">
      {#each shown as f (f.name)}
        {@const running = files.jobFile === f.name}
        <li class:running data-testid="file-row" data-name={f.name}>
          <span class="nm">
            {#if running}<i class="dot" aria-hidden="true"></i>{:else}<FileIcon class="fi" aria-hidden="true" />{/if}
            <span class="ell" title={f.name}>{f.name}</span>
          </span>
          <span class="m sz">{size(f.size)}</span>
          {#if running}
            <span class="pp-chip state" id={`${ids.run}-${f.name}`} style:--c={files.jobWord === 'printing' ? 'var(--state-printing)' : 'var(--state-paused)'} data-testid="file-running">{files.jobWord}</span>
          {:else}
            <button class="btn sm" disabled={printWhy !== null || app.isBusy('job.start')} aria-describedby={printWhy ? (blocked ? ids.lock : ids.print) : undefined} title={printWhy ?? `Print ${f.name}`} onclick={() => app.run('job.start', { file: f.name })} data-testid="file-print">Print</button>
          {/if}
          <a class="btn sm ghost ic" href={files.downloadUrl(f.name)} download={f.name} title={`Download ${f.name}`} aria-label={`Download ${f.name}`} data-testid="file-download"><DownloadIcon aria-hidden="true" /></a>
          <button
            class="btn sm ghost ic"
            disabled={blocked !== null || running || app.isBusy('files.delete')}
            aria-describedby={blocked ? ids.lock : running ? `${ids.run}-${f.name}` : undefined}
            title={blocked ?? (running ? 'The running job prints this file: it cannot be deleted' : `Delete ${f.name}`)}
            aria-label={`Delete ${f.name}`}
            aria-expanded={prefs.confirm('delete') ? ask.is(`delete:${f.name}`) : undefined}
            onclick={() => del(f)}
            data-testid="file-delete"><TrashIcon aria-hidden="true" /></button
          >
        </li>
        {#if ask.is(`delete:${f.name}`) && ask.target}
          <li class="asking"><AskLine text={`Delete ${ask.target.name} (${size(ask.target.size)}) from the daemon's G-code directory? It cannot be undone.`} yes="Delete" onyes={() => confirmDelete(f.name)} onno={() => ask.withdraw()} testid="files-delete-ask" /></li>
        {/if}
      {/each}
    </ul>
  {:else if files.list.length}
    <p class="hint" data-testid="files-nomatch">No file matches “{search}”.</p>
  {:else}
    <p class="hint empty" data-testid="files-empty">No G-code files yet. Upload one, or drop it on this panel.</p>
  {/if}
  {#if files.where && view === 'advanced'}<p class="hint m dir" title="The daemon's G-code directory">{files.where}</p>{/if}

  {#if dragging}
    <div class="drop" aria-hidden="true"><UploadIcon /><span>{blocked ? blocked : files.uploading ? 'An upload is running' : 'Drop to upload'}</span></div>
  {/if}
</div>

<style>
  .files {
    position: relative;
    gap: var(--s2);
  }
  .top {
    gap: 6px;
    row-gap: 6px;
  }
  .search {
    height: 28px;
    width: 9rem;
    font: 13px var(--font);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    flex: 1 1 auto;
    min-height: 0;
  }
  .list li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 2px;
    border-bottom: 1px solid var(--grid);
    min-width: 0;
  }
  .list li.asking {
    display: block;
    border-bottom: 0;
    padding: 4px 0 8px;
  }
  .list li:last-child {
    border-bottom: 0;
  }
  .nm {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1 1 auto;
    min-width: 0;
    font-size: 14px;
  }
  .nm :global(.fi) {
    width: 15px;
    height: 15px;
    color: var(--text-3);
    flex: none;
  }
  .dot {
    width: 8px;
    height: 8px;
    margin: 0 3px;
    border-radius: 50%;
    background: var(--state-printing);
    flex: none;
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--state-printing) 25%, transparent);
  }
  .running .nm {
    font-weight: 600;
  }
  .ell {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sz {
    flex: none;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .ic {
    width: 28px;
    padding: 0;
    text-decoration: none;
  }
  .ic :global(svg) {
    width: 15px;
    height: 15px;
  }
  .up {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .up .ell {
    flex: 0 1 auto;
  }
  .bar {
    flex: 1 1 auto;
    min-width: 40px;
    height: 6px;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    border-radius: 999px;
    background: var(--accent);
    transition: width 0.2s;
  }
  .dir {
    overflow-wrap: anywhere;
  }
  .drop {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    border: 2px dashed var(--accent);
    border-radius: var(--radius-control);
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
    color: var(--accent-text);
    font-weight: 600;
    pointer-events: none;
  }
  .drop :global(svg) {
    width: 26px;
    height: 26px;
  }
  @container panel (max-width: 380px) {
    .sz {
      display: none;
    }
  }
</style>
