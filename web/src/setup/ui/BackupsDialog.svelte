<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The file's backups (the daemon keeps the text each save replaced, the
     last 20): look at one, take it as the draft (saved only when you save). -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { asSetupError, type SetupApi } from '../api';
  import type { Backup, FileId } from '../types';

  let { api, id, onload, onclose }: { api: SetupApi; id: FileId; onload: (text: string) => void; onclose: () => void } = $props();

  let list = $state<Backup[] | null>(null);
  let error = $state<string | null>(null);
  let picked = $state<string | null>(null);
  let text = $state<string | null>(null);

  $effect(() => {
    api.backups(id).then(
      (b) => (list = b),
      (e) => (error = asSetupError(e).message),
    );
  });

  async function pick(name: string) {
    picked = name;
    text = null;
    try {
      text = (await api.read(id, name)).text;
    } catch (e) {
      error = asSetupError(e).message;
    }
  }

  const when = (t: string) => {
    const d = new Date(t);
    return Number.isNaN(d.getTime()) ? t : d.toLocaleString();
  };
</script>

<Modal title="Backups" {onclose} wide testid="backups-dialog">
  <p class="muted small">The text each save replaced, newest first. Taking one makes it the draft; nothing is written until you save.</p>
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  <div class="two">
    <ul class="list">
      {#if list === null}
        <li class="dim small">Reading…</li>
      {:else}
        {#each list as b (b.name)}
          <li>
            <button class="pick" aria-pressed={picked === b.name} onclick={() => pick(b.name)}>
              <span>{when(b.time)}</span><span class="small dim">{b.size} bytes</span>
            </button>
          </li>
        {:else}
          <li class="dim small">No backups yet: the first save makes one.</li>
        {/each}
      {/if}
    </ul>
    <pre class="text" aria-label="Backup text">{text ?? (picked ? 'Reading…' : 'Pick a backup to see it.')}</pre>
  </div>
  <div class="row">
    <button class="btn" onclick={onclose}>Close</button>
    <button class="btn primary" disabled={text === null} onclick={() => text !== null && onload(text)} data-testid="backup-load">Take as the draft</button>
  </div>
</Modal>

<style>
  p {
    margin: 0;
  }
  .two {
    display: grid;
    grid-template-columns: 260px 1fr;
    gap: var(--s3);
    min-height: 260px;
  }
  .pick {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    width: 100%;
    border: 0;
    background: transparent;
    padding: 4px 6px;
    border-radius: var(--radius-control);
    cursor: pointer;
    text-align: left;
  }
  .pick[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .text {
    margin: 0;
    max-height: 50vh;
    overflow: auto;
    font-family: var(--mono);
    font-size: 12px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: 8px;
    white-space: pre;
  }
  .row {
    display: flex;
    gap: var(--s2);
    justify-content: flex-end;
  }
  .err {
    color: var(--danger-text);
  }
  @media (max-width: 700px) {
    .two {
      grid-template-columns: 1fr;
    }
  }
</style>
