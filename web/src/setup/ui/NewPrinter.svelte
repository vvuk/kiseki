<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Start a new printer: blank (one device on a board) or from a template
     (its text copied, or included and overridden). The result opens in the
     editor as an unsaved draft of the printer config. -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { ask } from '../ask.svelte';
  import { blankPrinter, includingTemplate } from '../start';
  import type { Session } from '../session.svelte';
  import type { Nav } from '../nav.svelte';

  let { session, nav, from = 'blank', template = '', onclose }: { session: Session; nav: Nav; from?: 'blank' | 'template'; template?: string; onclose: () => void } = $props();

  // svelte-ignore state_referenced_locally
  let mode = $state<'blank' | 'template'>(from);
  const templates = $derived(session.files.filter((f) => f.kind === 'template'));
  const boards = $derived(session.files.filter((f) => f.kind === 'board'));
  // svelte-ignore state_referenced_locally
  let tpl = $state(template);
  let how = $state<'copy' | 'include'>('copy');
  let device = $state('main');
  let board = $state('');
  let error = $state<string | null>(null);
  $effect(() => {
    if (!tpl && templates.length) tpl = templates[0].id.slice('template:'.length);
    if (!board && boards.length) board = boards.find((b) => b.id === 'board:btt-skr-mini-e3-v3.0')?.id.slice(6) ?? boards[0].id.slice(6);
  });

  async function create(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    let text: string;
    if (mode === 'blank') {
      if (!/^[A-Za-z0-9_-]+$/.test(device)) {
        error = 'A device name is letters, digits, `-` and `_`.';
        return;
      }
      text = blankPrinter(device, board);
    } else if (how === 'include') text = includingTemplate(tpl);
    else {
      try {
        text = (await session.api.read(`template:${tpl}`)).text;
      } catch (err) {
        error = err instanceof Error ? err.message : String(err);
        return;
      }
    }
    const cur = session.info('printer');
    if (cur?.exists && (cur.size ?? 0) > 0) {
      const a = await ask({
        title: 'Replace the printer config in the editor?',
        body: `${cur.path} has a config. The new one opens as a draft in its place; nothing is written until you save it.`,
        choices: [
          { label: 'Cancel', value: 'no' },
          { label: 'Open the new draft', value: 'yes', tone: 'primary' },
        ],
        cancel: 'no',
      });
      if (a !== 'yes') return;
    }
    session.seed('printer', text);
    onclose();
    nav.go('#/file/printer');
  }
</script>

<Modal title="Start a new printer" {onclose} testid="new-printer">
  <form onsubmit={create} class="form">
    <fieldset>
      <legend class="sr-only">Start from</legend>
      <label class="choice"><input type="radio" bind:group={mode} value="blank" /> <span><b>Blank</b><span class="small muted">One device on a board; add the rest from the tree.</span></span></label>
      <label class="choice"><input type="radio" bind:group={mode} value="template" /> <span><b>From a template</b><span class="small muted">A shipped printer to change.</span></span></label>
    </fieldset>
    {#if mode === 'blank'}
      <label>Device name <input bind:value={device} autocomplete="off" /></label>
      <label
        >Board
        <select bind:value={board}>
          {#each boards as b (b.id)}<option value={b.id.slice(6)}>{b.id.slice(6)}{b.title ? ` (${b.title})` : ''}</option>{/each}
        </select>
      </label>
    {:else}
      <label
        >Template
        <select bind:value={tpl}>
          {#each templates as t (t.id)}<option value={t.id.slice(9)}>{t.id.slice(9)}</option>{/each}
        </select>
      </label>
      <fieldset>
        <legend class="small muted">How</legend>
        <label class="choice"><input type="radio" bind:group={how} value="copy" /> <span><b>Copy it</b><span class="small muted">Its text becomes your file: one file you edit fully.</span></span></label>
        <label class="choice"><input type="radio" bind:group={how} value="include" /> <span><b>Include it</b><span class="small muted">Your file includes it and overrides only what differs; it follows Kiseki updates.</span></span></label>
      </fieldset>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <p class="small dim">Opens in the editor as a draft. Nothing is written until you save.</p>
    <div class="row">
      <button type="button" class="btn" onclick={onclose}>Cancel</button>
      <button type="submit" class="btn primary" data-testid="new-printer-create">Open in the editor</button>
    </div>
  </form>
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .choice {
    flex-direction: row;
    align-items: flex-start;
    gap: 8px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: 8px 10px;
    cursor: pointer;
  }
  .choice:has(input:checked) {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .choice span {
    display: flex;
    flex-direction: column;
  }
  .choice input {
    margin-top: 3px;
  }
  .row {
    display: flex;
    gap: var(--s2);
    justify-content: flex-end;
  }
  .err {
    color: var(--danger-text);
    margin: 0;
  }
  p {
    margin: 0;
  }
</style>
