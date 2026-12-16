<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // A new tab (name, icon, a starting grid: the presets of the original
  // request or a custom one), or the shown tab's name and icon. A
  // non-modal box under the top bar (`Popout`): the emergency stop takes
  // its first click while it is open. A new tab is made in the edit
  // session (started if none is open) and opened; Save keeps it.
  import Popout from '../shell/Popout.svelte';
  import GridFields from './GridFields.svelte';
  import { GRID_PRESETS, TAB_ICONS, addTab, renameTab, setTabIcon, tabNameWhy } from './doc-ops';
  import type { GridSpec } from './layout';
  import type { LayoutStore } from './store.svelte';
  import { ICONS } from '../../routes';

  let { layouts, kind, anchor = null, tabId, onclose }: { layouts: LayoutStore; kind: 'new' | 'tab'; anchor?: HTMLElement | null; tabId: string; onclose: () => void } = $props();

  const tab = $derived(kind === 'tab' ? layouts.shown.tabs.find((t) => t.id === tabId) : undefined);
  // svelte-ignore state_referenced_locally
  let name = $state(kind === 'tab' ? (layouts.tab(tabId).name ?? '') : '');
  // svelte-ignore state_referenced_locally
  let icon = $state(kind === 'tab' ? layouts.tab(tabId).icon : 'sliders-horizontal');
  let preset = $state('12x88');
  let custom = $state<GridSpec>({ columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 });
  let touched = $state(false);
  let refused = $state<string | null>(null);

  const why = $derived(tabNameWhy(name, layouts.shown, kind === 'tab' ? tabId : undefined));
  const grid = $derived(preset === 'custom' ? custom : GRID_PRESETS.find((p) => p.key === preset)!.grid);

  function submit(e: Event) {
    e.preventDefault();
    touched = true;
    if (why) return;
    if (kind === 'new') {
      if (!layouts.editing) layouts.edit(tabId);
      let id: string | undefined;
      refused = layouts.apply((d) => {
        const r = addTab(d, { name, icon, grid, after: undefined });
        id = r.ok ? r.id : undefined;
        return r;
      });
      if (refused || !id) return;
      layouts.current = id;
      onclose();
      location.hash = `#/${id}`;
      return;
    }
    if (!layouts.editing) layouts.edit(tabId);
    refused = layouts.apply((d) => {
      const r = renameTab(d, tabId, name);
      return r.ok ? setTabIcon(r.doc, tabId, icon) : r;
    });
    if (!refused) onclose();
  }
</script>

<Popout {anchor} label={kind === 'new' ? 'New tab' : 'Tab name and icon'} title={kind === 'new' ? 'New tab' : `Tab: ${tab?.name ?? tabId}`} {onclose} sticky width={440} testid="tab-dialog">
  {#snippet aside()}{kind === 'new' ? 'Save keeps it' : `address #/${tabId}`}{/snippet}
  <form class="td" onsubmit={submit}>
    <label class="fl">
      <span class="l">Name</span>
      <input
        bind:value={name}
        oninput={() => (touched = true)}
        maxlength={64}
        aria-invalid={touched && why ? 'true' : undefined}
        aria-describedby="tab-name-why"
        data-autofocus
        placeholder="Tune"
        data-testid="tab-name"
      />
    </label>
    <p class="why" id="tab-name-why" role={touched && why ? 'alert' : undefined} data-testid="tab-name-why">{touched && why ? why : 'Up to 32 characters, not another tab’s name.'}</p>

    <div class="fl">
      <span class="l" id="tab-icon-l">Icon</span>
      <div class="icons" role="radiogroup" aria-labelledby="tab-icon-l">
        {#each TAB_ICONS as i (i)}
          {@const C = ICONS[i]}
          <button type="button" role="radio" aria-checked={icon === i} aria-label={i.replace('-', ' ')} title={i.replace('-', ' ')} onclick={() => (icon = i)} data-testid="tab-icon"><C aria-hidden="true" /></button>
        {/each}
      </div>
    </div>

    {#if kind === 'new'}
      <div class="fl">
        <span class="l" id="tab-grid-l">Starting grid</span>
        <div class="presets" role="radiogroup" aria-labelledby="tab-grid-l">
          {#each GRID_PRESETS as p (p.key)}
            <button type="button" role="radio" aria-checked={preset === p.key} onclick={() => (preset = p.key)} data-testid="tab-preset" data-preset={p.key}>
              <span class="pv" style:--c={p.grid.columns} aria-hidden="true">{#each { length: Math.min(p.grid.columns, 12) } as _, k (k)}<i></i>{/each}</span>
              {p.label}
            </button>
          {/each}
          <button type="button" role="radio" aria-checked={preset === 'custom'} onclick={() => (preset = 'custom')} data-testid="tab-preset" data-preset="custom">Custom…</button>
        </div>
        {#if preset === 'custom'}
          <div class="custom"><GridFields grid={custom} onchange={(g) => (custom = g)} idp="newtab" /></div>
        {/if}
        <p class="hint">Change it any time in edit mode.</p>
      </div>
    {/if}

    {#if refused}<p class="why" role="alert" data-testid="tab-refused">{refused}</p>{/if}
    <div class="acts">
      <button type="button" class="b" onclick={onclose}>Cancel</button>
      <button type="submit" class="b primary" disabled={touched && !!why} data-testid="tab-submit">{kind === 'new' ? 'Make the tab' : 'Apply'}</button>
    </div>
  </form>
</Popout>

<style>
  .td {
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 13px;
  }
  .fl {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .l {
    font-size: var(--f-xs);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-3);
    font-weight: 600;
  }
  input {
    height: var(--control-h);
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--bg);
    color: var(--text);
    font: 500 var(--f-md) var(--font);
  }
  input[aria-invalid='true'] {
    border-color: var(--fault);
  }
  .why {
    margin: -4px 0 0;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .why[role='alert'] {
    color: var(--fault);
  }
  .icons {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(36px, 1fr));
    gap: 4px;
  }
  .icons button {
    height: 36px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  .icons button :global(svg) {
    width: 18px;
    height: 18px;
  }
  .icons button[aria-checked='true'] {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent-text);
  }
  .presets {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .presets button {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 34px;
    padding: 4px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text);
    font: 500 var(--f-sm) var(--font);
    text-align: left;
    cursor: pointer;
  }
  .presets button[aria-checked='true'] {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .pv {
    display: grid;
    grid-template-columns: repeat(min(var(--c), 12), 1fr);
    gap: 1px;
    width: 40px;
    height: 16px;
    flex: none;
  }
  .pv i {
    background: color-mix(in srgb, var(--accent) 45%, var(--surface-2));
    border-radius: 1px;
  }
  .custom {
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
  }
  .hint {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .acts {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .b {
    height: var(--control-h);
    padding: 0 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    color: var(--text);
    font: 500 var(--f-md) var(--font);
    cursor: pointer;
  }
  .b.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  .b:disabled {
    color: var(--text-3);
    background: var(--surface-2);
    border-style: dashed;
    border-color: var(--border);
    cursor: not-allowed;
  }
</style>
