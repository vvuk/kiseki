<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The upload of the Files and Job panels: the file picker (`pick`), the
     checks of the offered file (`offer`: larger than MAX_UPLOAD is refused
     here, nothing sent; a name already there asks before it is replaced,
     never the job's file), and the lines about it: the progress with Stop,
     the refusals. The owner has the button, which also confirms (`ask`). -->
<script lang="ts" module>
  /** Bytes in words (binary units, as the daemon's limit). */
  export function size(b: number): string {
    if (b < 1024) return `${b} B`;
    if (b < 1024 * 1024) return `${Math.round(b / 1024)} KiB`;
    if (b < 1024 * 1024 * 1024) return `${(b / 1024 / 1024).toFixed(1)} MiB`;
    return `${(b / 1024 / 1024 / 1024).toFixed(2)} GiB`;
  }
</script>

<script lang="ts">
  import { MAX_UPLOAD } from '../../api/types';
  import { Ask } from '../../control/ask.svelte';
  import type { FilesModel } from '../../control/files.svelte';

  let {
    files,
    blocked,
    testid,
    print = false,
    quiet = false,
    send = (f) => void files.upload(f, f.name),
  }: {
    files: FilesModel;
    /** Why nothing may be uploaded now (null: it may). */
    blocked: string | null;
    /** The prefix of the test ids. */
    testid: string;
    /** The file is printed once uploaded (the confirmation says so). */
    print?: boolean;
    /** Only a running upload is shown; how earlier ones ended is
     *  forgotten. */
    quiet?: boolean;
    /** Upload the file (checked, a replacement confirmed). */
    send?: (f: File) => void;
  } = $props();

  let picker = $state<HTMLInputElement | null>(null);
  /** Why the last offered file was not sent. */
  let refused = $state<string | null>(null);
  // The failure of this panel's last upload only (an older one, or
  // another file's, is superseded by it).
  const failure = $derived(files.lastUpload === null ? null : (files.app.failures.find((f) => f.method === `upload ${files.lastUpload}`) ?? null));
  const pct = $derived(files.progress && files.progress.total > 0 ? Math.min(100, Math.round((files.progress.sent / files.progress.total) * 100)) : 0);

  // Replace: the shared confirmation, on the owner's upload button (its
  // key is `replace`), about the offered file; withdrawn when its name
  // becomes the job's file or nothing may be uploaded any more.
  export const ask = new Ask<File>((_, f) => !blocked && f.name !== files.jobFile);

  $effect(() => {
    if (!quiet) return;
    refused = null;
    files.forget();
  });

  /** Open the file picker. */
  export function pick(): void {
    picker?.click();
  }

  /** Say why nothing was sent. */
  export function refuse(why: string): void {
    refused = why;
  }

  /** Upload `f`, or say why not, or ask first. */
  export function offer(f: File | undefined | null): void {
    if (!f || blocked || files.uploading) return;
    ask.withdraw();
    refused = null;
    if (f.size > MAX_UPLOAD) {
      refused = `${f.name} is ${size(f.size)}: the daemon takes at most ${size(MAX_UPLOAD)}. Nothing was sent.`;
    } else if (f.name === files.jobFile) {
      refused = `${f.name} is the file the job prints: it cannot be replaced now.`;
    } else if (files.list.some((x) => x.name === f.name)) {
      ask.arm('replace', f);
    } else {
      send(f);
    }
  }

  /** What confirming would replace, in words. */
  export function question(): string {
    return ask.target ? `Replace ${ask.target.name} in the daemon's G-code directory with this ${size(ask.target.size)} file${print ? ', and print it' : ''}?` : '';
  }

  /** The upload button's words while it confirms: they name the file. */
  export function label(): string {
    return `Confirm: replace${print ? ' and print' : ''} ${ask.target?.name ?? ''}`;
  }

  /** The confirming press of the owner's upload button. */
  export function replace(): void {
    const q = ask.take('replace');
    if (q && !blocked && !files.uploading) send(q.target);
  }

  function picked() {
    offer(picker?.files?.[0]);
    if (picker) picker.value = '';
  }
</script>

<input class="sr-only" type="file" accept=".gcode,.gco,.g" bind:this={picker} onchange={picked} tabindex="-1" aria-hidden="true" data-testid={`${testid}-picker`} />
{#if files.uploading}
  <div class="up" role="status" data-testid={`${testid}-progress`}>
    <span class="ell">Uploading {files.uploading}</span>
    <span class="bar"><span style:width={`${pct}%`}></span></span>
    <span class="m">{pct}%</span>
    <button class="btn sm ghost" onclick={() => files.stopUpload()} data-testid={`${testid}-stop`}>Stop</button>
  </div>
{/if}
{#if refused}<p class="fielderr" role="alert" data-testid={`${testid}-toobig`}>{refused}</p>{/if}
{#if failure}<p class="fielderr" data-testid={`${testid}-refused`}>{failure.method}: {failure.message}</p>{/if}
{#if files.stopped && !files.uploading}<p class="hint" data-testid={`${testid}-stopped`}>The upload of {files.stopped} was stopped; nothing was kept.</p>{/if}

<style>
  .up {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .ell {
    flex: 0 1 auto;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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
</style>
