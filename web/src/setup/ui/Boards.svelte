<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Every board file the daemon finds: yours (writable, in the user board
     directory) and the shipped ones (read-only), and a new board. -->
<script lang="ts">
  import NewBoard from './NewBoard.svelte';
  import { hrefFor, type Nav } from '../nav.svelte';
  import type { Session } from '../session.svelte';

  let { session, nav }: { session: Session; nav: Nav } = $props();

  let filter = $state('');
  let creating = $state<{ base: string } | null>(null);
  const boards = $derived(
    session.files
      .filter((f) => f.kind === 'board')
      .filter((f) => !filter || `${f.id} ${f.title ?? ''}`.toLowerCase().includes(filter.toLowerCase()))
      .sort((a, b) => Number(b.writable) - Number(a.writable) || a.id.localeCompare(b.id)),
  );
</script>

<section class="card" data-testid="boards">
  <div class="head">
    <h2>Boards</h2>
    <input type="search" placeholder="Filter: skr, rp2040, ebb…" bind:value={filter} aria-label="Filter the boards" />
    <button class="btn primary sm" onclick={() => (creating = { base: '' })} data-testid="new-board">New board…</button>
  </div>
  <p class="small dim">
    Your boards are in <span class="mono">{session.state?.user_board_dir ?? 'boards/'}</span> beside the config; a board of yours with a shipped board's id is used in its place.
  </p>
  <ul class="list">
    {#each boards as b (b.id)}
      <li>
        <a class="mono" href={hrefFor(b.id)}>{b.id.slice(6)}</a>
        <span class="tag" class:accent={b.writable}>{b.writable ? 'yours' : 'shipped'}</span>
        {#if b.shadows}<span class="tag warn" title="A shipped board has the same id: this one is used">hides a shipped board</span>{/if}
        <span class="small muted grow">{b.title ?? ''}</span>
        {#if !b.writable}<button class="btn sm" onclick={() => (creating = { base: b.id.slice(6) })}>Make mine…</button>{/if}
      </li>
    {:else}
      <li class="dim small">No board matches.</li>
    {/each}
  </ul>
</section>
{#if creating}
  <NewBoard {session} {nav} base={creating.base} onclose={() => (creating = null)} />
{/if}

<style>
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
  }
  h2 {
    margin: 0;
    font-size: var(--f-md);
  }
  .head input {
    max-width: 320px;
    flex: 1;
  }
  a {
    color: var(--accent-text);
  }
</style>
