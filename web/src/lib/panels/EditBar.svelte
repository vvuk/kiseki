<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Edit mode's bar over the grid: the grid settings (columns, rows fixed
  // or fitted to the window, gap), the panel library, import and export
  // of the layout file, Reset to default, Cancel and Save.
  import LayoutGridIcon from '@lucide/svelte/icons/layout-grid';
  import PlusIcon from '@lucide/svelte/icons/plus';
  import UploadIcon from '@lucide/svelte/icons/upload';
  import DownloadIcon from '@lucide/svelte/icons/download';
  import RotateCcwIcon from '@lucide/svelte/icons/rotate-ccw';
  import { COLUMNS_MAX, COLUMNS_MIN, GAP_MAX, GAP_MIN, ROW_PX_MAX, ROW_PX_MIN, ROWS_FIT_MAX, ROWS_FIT_MIN, validGrid, type Rows } from './layout';
  import type { LayoutStore } from './store.svelte';

  let { layouts, library = $bindable(false), narrow = false }: { layouts: LayoutStore; library?: boolean; narrow?: boolean } = $props();

  const g = $derived(layouts.draft?.grid);
  let message = $state<string | null>(null);
  let picker = $state<HTMLInputElement | null>(null);

  function set(p: { columns?: number; rows?: Rows; gap?: number }) {
    if (!g) return;
    layouts.setGrid(validGrid({ ...g, ...p }));
  }
  const num = (e: Event) => Number((e.currentTarget as HTMLInputElement).value);

  function mode(m: string) {
    if (!g) return;
    set({ rows: m === 'fit' ? { mode: 'fit', count: 6 } : { mode: 'fixed', px: 88 } });
  }

  function exportFile() {
    const blob = new Blob([layouts.exportText()], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'kiseki-layout.json';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  async function importFile() {
    const f = picker?.files?.[0];
    if (picker) picker.value = '';
    if (!f) return;
    message = layouts.importText(await f.text()) ?? `Imported ${f.name}: Save keeps it.`;
  }

  function save() {
    let r = layouts.save();
    if (!r.ok && r.why !== 'failed' && confirm(`${r.message} Replace it with this one?`)) r = layouts.save(true);
    // Not stored: edit mode stays open, the draft as it is.
    message = r.ok ? null : r.why === 'failed' ? r.message : `Not saved: ${r.message} (Save again to replace it, or Cancel to see it.)`;
  }
</script>

{#if g}
  <div class="editbar" role="toolbar" aria-label="Edit layout" data-testid="edit-bar">
    <span class="title"><LayoutGridIcon class="size-4" aria-hidden="true" />Editing {layouts.draft?.name}</span>
    <label title={`${COLUMNS_MIN} to ${COLUMNS_MAX}`}>
      Columns
      <input type="number" min={COLUMNS_MIN} max={COLUMNS_MAX} value={g.columns} onchange={(e) => set({ columns: num(e) })} data-testid="grid-columns" />
    </label>
    <label>
      Rows
      <select value={g.rows.mode} onchange={(e) => mode((e.currentTarget as HTMLSelectElement).value)} data-testid="grid-rows-mode">
        <option value="fixed">fixed height</option>
        <option value="fit">fit the window</option>
      </select>
    </label>
    {#if g.rows.mode === 'fixed'}
      <label title={`${ROW_PX_MIN} to ${ROW_PX_MAX} px; the tab scrolls`}>
        <input type="number" min={ROW_PX_MIN} max={ROW_PX_MAX} step="4" value={g.rows.px} onchange={(e) => set({ rows: { mode: 'fixed', px: num(e) } })} data-testid="grid-rows-px" />
        px
      </label>
    {:else}
      <label title="The height under the top bar in this many rows (at least 40 px each, else the tab scrolls)">
        <input type="number" min={ROWS_FIT_MIN} max={ROWS_FIT_MAX} value={g.rows.count} onchange={(e) => set({ rows: { mode: 'fit', count: num(e) } })} data-testid="grid-rows-count" />
        rows
      </label>
    {/if}
    <label title={`${GAP_MIN} to ${GAP_MAX} px`}>
      Gap
      <input type="number" min={GAP_MIN} max={GAP_MAX} value={g.gap} onchange={(e) => set({ gap: num(e) })} data-testid="grid-gap" />
      px
    </label>
    <span class="spacer"></span>
    <button class:on={library} aria-pressed={library} onclick={() => (library = !library)} data-testid="library-toggle"><PlusIcon class="size-4" aria-hidden="true" />Panels</button>
    <label class="btn" title="Read a layout file (Save keeps it)">
      <UploadIcon class="size-4" aria-hidden="true" />Import
      <input class="sr-only" type="file" accept=".json,application/json" bind:this={picker} onchange={importFile} data-testid="layout-import" />
    </label>
    <button onclick={exportFile} title="Download the layout as a JSON file" data-testid="layout-export"><DownloadIcon class="size-4" aria-hidden="true" />Export</button>
    <button onclick={() => confirm("Put this tab back to the shipped layout? (Save keeps it, Cancel doesn't.)") && layouts.reset()} data-testid="layout-reset"><RotateCcwIcon class="size-4" aria-hidden="true" />Reset to default</button>
    <button onclick={() => layouts.cancel()} data-testid="layout-cancel">Cancel</button>
    <button class="primary" onclick={save} data-testid="layout-save">Save</button>
  </div>
  {#if narrow}<p class="note">Narrower than 900 px the panels are one column: move and resize them on a wider window.</p>{/if}
  {#if message}<p class="note" role="status" data-testid="layout-message">{message}</p>
  {:else if layouts.elsewhere}<p class="note" role="status" data-testid="layout-message">The stored layout was changed in another tab or window. Save asks before replacing it; Cancel shows it.</p>{/if}
{/if}

<style>
  .editbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
    padding: 8px var(--s3);
    margin-bottom: var(--s3);
    border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border));
    background: var(--accent-soft);
    border-radius: var(--r);
    font-size: 13px;
  }
  .title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    color: var(--accent-text);
    margin-right: var(--s2);
  }
  label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
  }
  input[type='number'],
  select {
    font: inherit;
    width: 6ch;
    padding: 3px 6px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    color: var(--text);
  }
  select {
    width: auto;
  }
  .spacer {
    flex: 1;
  }
  button,
  .btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font: inherit;
    padding: 5px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
    white-space: nowrap;
  }
  button:hover,
  .btn:hover {
    background: var(--surface-2);
  }
  button.on {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent-text);
  }
  button.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg, #fff);
    font-weight: 600;
  }
  .note {
    margin: 0 0 var(--s3);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
</style>
