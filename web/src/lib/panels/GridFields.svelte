<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts" module>
  import { parseNum, type NumSpec } from '../control/numbers';
  import { COLUMNS_MAX, COLUMNS_MIN, GAP_MAX, GAP_MIN, ROW_PX_MAX, ROW_PX_MIN, ROWS_FIT_MAX, ROWS_FIT_MIN } from './layout';

  export const COLUMNS: NumSpec = { label: 'Columns', unit: '', min: COLUMNS_MIN, max: COLUMNS_MAX, empty: 'required' };
  export const ROW_PX: NumSpec = { label: 'Row height', unit: 'px', min: ROW_PX_MIN, max: ROW_PX_MAX, empty: 'required' };
  export const ROW_COUNT: NumSpec = { label: 'Rows', unit: '', min: ROWS_FIT_MIN, max: ROWS_FIT_MAX, empty: 'required' };
  export const GAP: NumSpec = { label: 'Gap', unit: 'px', min: GAP_MIN, max: GAP_MAX, empty: 'required' };

  /** A grid field: `parseNum` (`control/numbers.ts`), then a whole number. */
  export function wholeNum(raw: string, s: NumSpec): { ok: true; value: number } | { ok: false; why: string } {
    const r = parseNum(raw, s);
    if (!r.ok) return r;
    if (r.value === null || !Number.isInteger(r.value)) return { ok: false, why: `${s.label}: a whole number (${s.min} to ${s.max}${s.unit ? ` ${s.unit}` : ''})` };
    return { ok: true, value: r.value };
  }
</script>

<script lang="ts">
  // A tab's grid settings (the edit bar's and a new tab's): columns with
  // a stepper, rows of a fixed height or fitted to the window (a count),
  // the gap. Typed values are read by `wholeNum` and applied on Enter or
  // when the field is left; one that does not parse is not applied and
  // says why under the fields.
  import MinusIcon from '@lucide/svelte/icons/minus';
  import PlusIcon from '@lucide/svelte/icons/plus';
  import type { GridSpec } from './layout';

  let { grid, onchange, idp = 'grid', compact = false }: { grid: GridSpec; onchange: (g: GridSpec) => void; idp?: string; /** Short words (the edit bar: one row at 1280 px, K-881). */ compact?: boolean } = $props();

  let why = $state<string | null>(null);

  function commit(raw: string, spec: NumSpec, put: (v: number) => GridSpec, el: HTMLInputElement) {
    const r = wholeNum(raw, spec);
    if (!r.ok) {
      why = r.why;
      return;
    }
    why = null;
    onchange(put(r.value));
    el.value = String(r.value);
  }
  const field = (spec: NumSpec, put: (v: number) => GridSpec) => ({
    onchange: (e: Event) => commit((e.currentTarget as HTMLInputElement).value, spec, put, e.currentTarget as HTMLInputElement),
    onkeydown: (e: KeyboardEvent) => {
      if (e.key === 'Enter') commit((e.currentTarget as HTMLInputElement).value, spec, put, e.currentTarget as HTMLInputElement);
    },
  });
  const step = (d: number) => {
    const c = Math.min(COLUMNS_MAX, Math.max(COLUMNS_MIN, grid.columns + d));
    if (c !== grid.columns) onchange({ ...grid, columns: c });
  };
</script>

<div class="gf" data-testid={`${idp}-fields`}>
  <span class="grp">
    <span class="l" id={`${idp}-cols-l`}>Columns</span>
    <span class="seg">
      <button type="button" aria-label="Fewer columns" disabled={grid.columns <= COLUMNS_MIN} onclick={() => step(-1)} data-testid={`${idp}-cols-minus`}><MinusIcon class="size-3.5" aria-hidden="true" /></button>
      <input
        class="mono"
        inputmode="numeric"
        aria-labelledby={`${idp}-cols-l`}
        title={`${COLUMNS_MIN} to ${COLUMNS_MAX}`}
        value={String(grid.columns)}
        {...field(COLUMNS, (v) => ({ ...grid, columns: v }))}
        data-testid={idp === 'grid' ? 'grid-columns' : `${idp}-columns`}
      />
      <button type="button" aria-label="More columns" disabled={grid.columns >= COLUMNS_MAX} onclick={() => step(1)} data-testid={`${idp}-cols-plus`}><PlusIcon class="size-3.5" aria-hidden="true" /></button>
    </span>
  </span>
  <span class="grp">
    <span class="l">Rows</span>
    <span class="seg" role="radiogroup" aria-label="Rows">
      <button type="button" role="radio" aria-checked={grid.rows.mode === 'fixed'} onclick={() => grid.rows.mode !== 'fixed' && onchange({ ...grid, rows: { mode: 'fixed', px: 88 } })} aria-label="Fixed height" title="Rows of a fixed height: the tab scrolls" data-testid={`${idp}-rows-fixed`}>{compact ? 'Fixed' : 'Fixed height'}</button>
      <button type="button" role="radio" aria-checked={grid.rows.mode === 'fit'} onclick={() => grid.rows.mode !== 'fit' && onchange({ ...grid, rows: { mode: 'fit', count: 6 } })} aria-label="Fit to window" title="A number of rows that fill the window" data-testid={`${idp}-rows-fit`}>{compact ? 'Fit' : 'Fit to window'}</button>
    </span>
    {#if grid.rows.mode === 'fixed'}
      <span class="unit">
        <input class="mono" inputmode="numeric" aria-label="Row height in pixels" title={`${ROW_PX_MIN} to ${ROW_PX_MAX} px; the tab scrolls`} value={String(grid.rows.px)} {...field(ROW_PX, (v) => ({ ...grid, rows: { mode: 'fixed', px: v } }))} data-testid={idp === 'grid' ? 'grid-rows-px' : `${idp}-rows-px`} />px
      </span>
    {:else}
      <span class="unit">
        <input class="mono" inputmode="numeric" aria-label="Rows that fill the window" title="The window's height under the top bar in this many rows (at least 40 px each, else the tab scrolls)" value={String(grid.rows.count)} {...field(ROW_COUNT, (v) => ({ ...grid, rows: { mode: 'fit', count: v } }))} data-testid={idp === 'grid' ? 'grid-rows-count' : `${idp}-rows-count`} />rows
      </span>
    {/if}
  </span>
  <span class="grp">
    <span class="l" id={`${idp}-gap-l`}>Gap</span>
    <span class="unit"><input class="mono" inputmode="numeric" aria-labelledby={`${idp}-gap-l`} title={`${GAP_MIN} to ${GAP_MAX} px`} value={String(grid.gap)} {...field(GAP, (v) => ({ ...grid, gap: v }))} data-testid={idp === 'grid' ? 'grid-gap' : `${idp}-gap`} />px</span>
  </span>
  {#if why}<p class="why" role="alert" data-testid={`${idp}-why`}>{why}; not applied.</p>{/if}
</div>

<style>
  .gf {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
  }
  .grp {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .l {
    font-size: var(--f-xs);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    /* --text-2: AA on the edit bar's tint in every accent (theme.test). */
    color: var(--text-2);
    font-weight: 600;
  }
  .seg {
    display: inline-flex;
    align-items: stretch;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    overflow: hidden;
    background: var(--surface);
  }
  .seg button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 30px;
    height: calc(var(--control-h) - 4px);
    padding: 0 10px;
    border: 0;
    background: transparent;
    color: var(--text-2);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .seg button + button,
  .seg input + button {
    border-left: 1px solid var(--border);
  }
  .seg button:hover:not(:disabled) {
    background: var(--surface-2);
    color: var(--text);
  }
  .seg button:disabled {
    color: var(--text-3);
    cursor: not-allowed;
  }
  .seg button[aria-checked='true'] {
    background: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  .seg input {
    width: 4ch;
    border: 0;
    border-left: 1px solid var(--border);
    text-align: center;
    background: var(--surface);
    color: var(--text);
    font: 500 var(--f-md) var(--mono);
  }
  .unit {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .unit input {
    width: 6ch;
    height: calc(var(--control-h) - 4px);
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text);
    font: 500 var(--f-md) var(--mono);
  }
  .why {
    flex-basis: 100%;
    margin: 0;
    padding: 2px 6px;
    border-radius: var(--radius-control);
    /* On its own surface: the fault red is not AA on every accent's tint. */
    background: var(--surface);
    font-size: var(--f-sm);
    color: var(--fault);
  }
</style>
