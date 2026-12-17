<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The question `ask()` put, if any. -->
<script lang="ts">
  import { asker } from '../ask.svelte';
  import Modal from './Modal.svelte';
</script>

{#if asker.current}
  {@const q = asker.current}
  <Modal title={q.title} onclose={() => asker.answer(q.cancel)} testid="ask">
    {#if q.body}<p class="body">{q.body}</p>{/if}
    {#if q.items?.length}
      <ul class="items">
        {#each q.items as it, i (i)}<li>{it}</li>{/each}
      </ul>
    {/if}
    <div class="row">
      {#each q.choices as c (c.value)}
        <button
          class="btn"
          class:primary={c.tone === 'primary'}
          class:danger={c.tone === 'danger'}
          onclick={() => asker.answer(c.value)}
          data-testid={`ask-${c.value}`}>{c.label}</button
        >
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .body {
    margin: 0;
    color: var(--text-2);
  }
  .items {
    margin: 0;
    padding-left: 18px;
    max-height: 40vh;
    overflow: auto;
    font-size: var(--f-sm);
    font-family: var(--mono);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
  }
</style>
