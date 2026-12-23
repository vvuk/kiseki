<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A result as config text, offered when it could not be saved or cannot be
     applied. -->
<script lang="ts">
  let { text, id, what }: { text: string; /** For the test ids. */ id: string; what: string } = $props();
  const uid = $props.id();
  let area = $state<HTMLTextAreaElement | null>(null);
  // The message belongs to the text it was said about.
  let said = $state<{ text: string; ok: boolean } | null>(null);
  async function copy() {
    const t = text;
    let ok: boolean;
    try {
      if (!navigator.clipboard) throw new Error('no clipboard');
      await navigator.clipboard.writeText(t);
      ok = true;
    } catch {
      // Not a secure context (plain http on the LAN): select it and copy.
      area?.focus();
      area?.select();
      ok = !!area && typeof document.execCommand === 'function' && document.execCommand('copy');
    }
    said = { text: t, ok };
  }
</script>

<div class="stack">
  <label class="muted" for={`${uid}-t`}>{what}</label>
  <textarea id={`${uid}-t`} readonly rows="3" data-testid={`config-${id}`} bind:this={area}>{text}</textarea>
  <div class="row">
    <button class="btn" data-testid={`copy-${id}`} onclick={copy}>Copy</button>
    {#if said?.text === text}<span class="muted" role="status" data-testid={`copied-${id}`}>{said.ok ? 'Copied.' : 'Not copied: the text is selected, press Ctrl+C to copy.'}</span>{/if}
  </div>
</div>

<style>
  textarea {
    width: 100%;
    box-sizing: border-box;
    font-family: var(--mono);
    font-size: var(--f-sm);
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s2);
    resize: vertical;
  }
</style>
