<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A modal dialog (the browser's <dialog>: focus kept inside, Escape
     closes, focus back where it was). `onclose` hears every close. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    title,
    onclose,
    wide = false,
    children,
    testid = 'modal',
  }: { title: string; onclose: () => void; wide?: boolean; children: Snippet; testid?: string } = $props();

  let el: HTMLDialogElement;
  const titleId = `modal-${Math.random().toString(36).slice(2)}`;

  $effect(() => {
    const back = document.activeElement as HTMLElement | null;
    el.showModal();
    return () => {
      if (el.open) el.close();
      back?.focus?.();
    };
  });
</script>

<dialog
  bind:this={el}
  class:wide
  aria-labelledby={titleId}
  data-testid={testid}
  oncancel={(e) => {
    e.preventDefault();
    onclose();
  }}
  onclick={(e) => {
    if (e.target === el) onclose();
  }}
>
  <div class="inner">
    <h2 id={titleId}>{title}</h2>
    {@render children()}
  </div>
</dialog>

<style>
  dialog {
    border: 1px solid var(--border);
    border-radius: var(--panel-radius);
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-pop);
    padding: 0;
    width: min(520px, calc(100vw - 24px));
    max-height: calc(100vh - 48px);
  }
  dialog.wide {
    width: min(1100px, calc(100vw - 24px));
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 40%);
  }
  .inner {
    padding: var(--s4);
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  h2 {
    margin: 0;
    font-size: var(--f-lg);
  }
</style>
