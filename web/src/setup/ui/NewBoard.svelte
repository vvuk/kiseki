<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A new board file in the user board directory: a copy of a shipped
     board under a new id, a file `based-on` one, or blank with a chip.
     Opens in the editor as an unsaved draft. -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { basedOnBoard, blankBoard, boardIdProblem, CHIPS, copiedBoard } from '../start';
  import { blankBoardText } from '../boardpins';
  import type { ChipInfo } from '../types';
  import { hrefFor } from '../nav.svelte';
  import type { Session } from '../session.svelte';
  import type { Nav } from '../nav.svelte';

  let { session, nav, base = '', onclose }: { session: Session; nav: Nav; base?: string; onclose: () => void } = $props();

  const boards = $derived(session.files.filter((f) => f.kind === 'board'));
  let mode = $state<'copy' | 'based-on' | 'blank'>('copy');
  // svelte-ignore state_referenced_locally
  let from = $state(base);
  let id = $state('');
  let chip = $state('STM32G0B1RE');
  let error = $state<string | null>(null);
  let touched = $state(false);
  $effect(() => {
    if (!from && boards.length) from = boards[0].id.slice(6);
  });
  // The chips a firmware is built for (the daemon's build table; the
  // shipped boards' chips when it does not answer).
  let chips = $state.raw<ChipInfo[] | null>(null);
  // svelte-ignore state_referenced_locally
  session.chips().then((c) => (chips = c), () => {});
  const chipNames = $derived(chips ? chips.map((c) => c.chip) : CHIPS);
  const chipInfo = $derived(chips?.find((c) => c.chip.toUpperCase() === chip.trim().toUpperCase()) ?? null);
  const problem = $derived(boardIdProblem(id, session.files));
  const shadows = $derived(!problem && session.files.some((f) => f.id === `board:${id}` && !f.writable));

  async function create(e: SubmitEvent) {
    e.preventDefault();
    touched = true;
    if (problem) return;
    error = null;
    let text: string;
    if (mode === 'blank') {
      // The schema's required nodes; the fixed text when it is not there.
      const sch = await session.schema('board').catch(() => null);
      text = sch ? blankBoardText(sch, id, chip.trim()) : blankBoard(id, chip.trim());
    }
    else if (mode === 'based-on') text = basedOnBoard(from);
    else {
      try {
        text = copiedBoard(from, (await session.api.read(`board:${from}`)).text);
      } catch (err) {
        error = err instanceof Error ? err.message : String(err);
        return;
      }
    }
    session.seed(`board:${id}`, text);
    onclose();
    nav.go(hrefFor(`board:${id}`));
  }
</script>

<Modal title="New board" {onclose} testid="new-board">
  <form onsubmit={create} class="form" novalidate>
    <label
      >Board id <span class="small dim">(the file is <span class="mono">{session.state?.user_board_dir ?? 'boards'}/{id || '<id>'}.board.kdl</span>)</span>
      <input bind:value={id} oninput={() => (touched = true)} autocomplete="off" spellcheck="false" aria-invalid={touched && !!problem} aria-describedby="board-id-help" data-testid="new-board-id" />
      <span id="board-id-help" class="small" class:err={touched && !!problem}>
        {#if touched && problem}{problem}{:else if shadows}A shipped board has this id: yours will be used in its place.{:else}Lower-case, like <span class="mono">my-skr-mini-e3</span>.{/if}
      </span>
    </label>
    <fieldset>
      <legend class="sr-only">Start from</legend>
      <label class="choice"><input type="radio" bind:group={mode} value="copy" /> <span><b>Copy of a shipped board</b><span class="small muted">Its whole text, to change freely.</span></span></label>
      <!-- The daemon looks up a board's base only beside the board file, so
           a board in the user board directory cannot be based on a shipped
           one yet: the choice stays off until that search rule changes. -->
      <label class="choice disabled"><input type="radio" bind:group={mode} value="based-on" disabled /> <span><b>Based on a shipped board</b><span class="small muted">Not available yet: a board of yours cannot build on a shipped one. Copy it instead.</span></span></label>
      <label class="choice"><input type="radio" bind:group={mode} value="blank" /> <span><b>Blank</b><span class="small muted">A chip and nothing else.</span></span></label>
    </fieldset>
    {#if mode === 'blank'}
      <label
        >Chip
        <input bind:value={chip} list="setup-chips" autocomplete="off" spellcheck="false" data-testid="new-board-chip" aria-describedby="chip-help" />
        <datalist id="setup-chips">{#each chipNames as c (c)}<option value={c}></option>{/each}</datalist>
        <span id="chip-help" class="small dim" data-testid="new-board-chip-help">
          {#if chipInfo}Built as <span class="mono">{chipInfo.rust_target}</span> by <span class="mono">{chipInfo.crate_name}</span>. The draft gets the nodes every board needs; the check then names what is missing.
          {:else if chips}Kiseki builds no firmware for this chip: the file can be written, but no image built.
          {:else}The chips of the shipped boards.{/if}
        </span>
      </label>
    {:else}
      <label
        >Shipped board
        <select bind:value={from}>
          {#each boards.filter((b) => !b.writable) as b (b.id)}<option value={b.id.slice(6)}>{b.id.slice(6)}{b.title ? ` (${b.title})` : ''}</option>{/each}
        </select>
      </label>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <div class="row">
      <button type="button" class="btn" onclick={onclose}>Cancel</button>
      <button type="submit" class="btn primary" data-testid="new-board-create">Open in the editor</button>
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
  .choice.disabled {
    cursor: default;
    opacity: 0.6;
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
</style>
