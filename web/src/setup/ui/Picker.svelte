<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The choices of a socket, pin or reference field as tiles under its
     input: grouped by device and kind, the current value pressed, the
     ones used elsewhere in the config marked (still pickable: the
     daemon's check says whether sharing is allowed). A field of several
     values toggles each tile. Header pins are folded away until opened. -->
<script lang="ts">
  import { grouped, joinValues, splitValues, type Picker } from '../pickers';

  let { picker, value, disabled = false, onpick }: { picker: Picker; value: string; disabled?: boolean; onpick: (v: string) => void } = $props();

  const groups = $derived(grouped(picker.options));
  const chosen = $derived(picker.multi ? splitValues(value) : [value]);

  function pick(v: string) {
    if (!picker.multi) {
      if (v !== value) onpick(v);
      return;
    }
    const cur = splitValues(value);
    onpick(joinValues(cur.includes(v) ? cur.filter((x) => x !== v) : [...cur, v]));
  }
</script>

<div class="picker" data-testid="picker">
  {#if picker.note}<p class="small dim note">{picker.note}</p>{/if}
  {#each groups as g (g.group)}
    {@const folded = (g.group.includes(': header ') || !!picker.fold?.includes(g.group)) && !g.options.some((o) => chosen.includes(o.value))}
    <details open={!folded}>
      <summary class="small muted">{g.group}{#if picker.multi}<span class="dim"> (pick one or more)</span>{/if}</summary>
      <div class="tiles" role="group" aria-label={g.group}>
        {#each g.options as o (o.value)}
          <button
            type="button"
            class="tile"
            class:used={!!o.used}
            class:fit={o.fit === 'yes'}
            class:unfit={o.fit === 'no'}
            aria-pressed={chosen.includes(o.value)}
            {disabled}
            title={`${o.value}${o.used ? `: used by ${o.used}` : ''}${o.fit === 'no' ? ' (the chip tables do not list what this field needs on it)' : ''}`}
            data-testid="pick"
            data-value={o.value}
            onclick={() => pick(o.value)}
          >
            <b class="mono">{o.label}</b>
            {#if o.detail}<span class="d">{o.detail}</span>{/if}
            {#if o.used}<span class="u">used: {o.used}</span>{/if}
            {#if o.fit === 'no'}<span class="d">not listed for this</span>{/if}
          </button>
        {/each}
      </div>
    </details>
  {/each}
</div>

<style>
  .picker {
    grid-column: 2;
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 2px;
  }
  .note {
    margin: 0;
  }
  summary {
    cursor: pointer;
    padding: 2px 0;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(104px, 1fr));
    gap: 6px;
    margin: 4px 0 6px;
  }
  .tile {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 1px;
    min-height: 40px;
    padding: 5px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--f-sm);
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  .tile:hover:not(:disabled) {
    border-color: var(--accent);
  }
  .tile:disabled {
    cursor: not-allowed;
    opacity: 0.6;
  }
  .tile[aria-pressed='true'] {
    border-color: var(--accent);
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .tile.used:not([aria-pressed='true']) {
    background: var(--surface-2, var(--surface));
    border-style: dashed;
  }
  .tile.fit:not([aria-pressed='true']) {
    border-color: color-mix(in srgb, var(--ok, var(--accent)) 60%, var(--border));
  }
  .tile.unfit:not([aria-pressed='true']) {
    opacity: 0.75;
  }
  .tile b {
    font-size: 12.5px;
    overflow-wrap: anywhere;
  }
  .d,
  .u {
    color: var(--text-3);
    font-size: 11.5px;
    overflow-wrap: anywhere;
  }
  .u {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  @media (max-width: 560px) {
    .picker {
      grid-column: 1;
    }
  }
</style>
