<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The settings (from the top bar's menu, "All settings…"): which
  // actions ask first (each on by default; the emergency stop never asks
  // and has no setting), the touch slider lock, the colour scheme, where
  // the tabs are, and the layout's export, import and reset (the last two
  // through edit mode, where Save keeps them). Every choice is kept in
  // this browser only (`prefs.svelte.ts`, `theme.svelte.ts`). A non-modal
  // box under the top bar and the banners (`Popout`): the page and the
  // emergency stop stay usable while it is open.
  import { CONFIRM_LABELS, SLIDER_RELOCK_MS, type Prefs, type SliderLock, type TabsAt } from './prefs.svelte';
  import { SCHEME_NAMES, type SchemeChoice, type Theme } from '../theme.svelte';
  import type { LayoutStore } from '../panels/store.svelte';
  import Popout from './Popout.svelte';
  import { clearHistory, HISTORY_MAX, readHistory } from '../panels/printing/console-history';

  let {
    theme,
    prefs,
    layouts = null,
    layoutTab = null,
    anchor = null,
    onclose,
  }: { theme: Theme; prefs: Prefs; layouts?: LayoutStore | null; layoutTab?: string | null; anchor?: HTMLElement | null; onclose: () => void } = $props();

  function exportLayout() {
    if (!layouts) return;
    const blob = new Blob([layouts.exportText()], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'kiseki-layout.json';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
  function editLayout() {
    if (!layouts || !layoutTab) return;
    layouts.edit(layoutTab);
    onclose();
  }
  const LOCKS: [SliderLock, string][] = $derived([
    ['auto', `On a touch screen${prefs.coarse ? ' (this one is)' : ' (this one is not)'}`],
    ['on', 'Always'],
    ['off', 'Never'],
  ]);
  // The Console's typed lines (read when the settings open).
  let histCount = $state(readHistory().length);
  function clearHist() {
    clearHistory();
    histCount = 0;
  }
</script>

<Popout {anchor} label="Settings" title="Settings" {onclose} sticky align="end" width={460} testid="settings">
  {#snippet aside()}kept in this browser{/snippet}
  <div class="set">
    <section>
      <h3>Ask before</h3>
      <p class="hint">Each asks a question in its panel first, naming what it acts on; only the question's own button acts (its buttons wait half a second, and a question left alone goes away after 10 s). The emergency stop never asks.</p>
      {#each CONFIRM_LABELS as [k, label, where] (k)}
        <label class="tg">
          <input type="checkbox" checked={prefs.confirm(k)} onchange={(e) => prefs.setConfirm(k, (e.currentTarget as HTMLInputElement).checked)} data-testid={`confirm-${k}`} />
          <span><span class="what">{label}</span><span class="where">{where}</span></span>
        </label>
      {/each}
    </section>

    <section>
      <h3>Touch slider lock</h3>
      <p class="hint">A locked slider needs a tap on its lock first, so a stray touch does not change a fan or the speed; it locks again {SLIDER_RELOCK_MS / 1000} s after its last use.</p>
      <div class="seg" role="radiogroup" aria-label="Touch slider lock">
        {#each LOCKS as [v, label] (v)}
          <button role="radio" aria-checked={prefs.sliderLock === v} onclick={() => prefs.setSliderLock(v)} data-testid={`lock-${v}`}>{label}</button>
        {/each}
      </div>
      <p class="hint now" data-testid="lock-now">Sliders are {prefs.lockSliders ? 'locked' : 'not locked'} here.</p>
    </section>

    <section>
      <h3>Colour scheme</h3>
      <div class="seg" role="radiogroup" aria-label="Colour scheme">
        {#each [['system', `Follow the system (${SCHEME_NAMES[theme.system]})`], ['light', SCHEME_NAMES.light], ['dark', SCHEME_NAMES.dark]] as [v, label] (v)}
          <button role="radio" aria-checked={theme.choice === v} onclick={() => theme.set(v as SchemeChoice)} data-testid={`set-scheme-${v}`}>{label}</button>
        {/each}
      </div>
    </section>

    <section>
      <h3>Tabs</h3>
      <div class="seg" role="radiogroup" aria-label="Tabs">
        {#each [['left', 'On the left'], ['top', 'Along the top']] as [v, label] (v)}
          <button role="radio" aria-checked={prefs.tabs === v} onclick={() => prefs.setTabs(v as TabsAt)} data-testid={`set-tabs-${v}`}>{label}</button>
        {/each}
      </div>
      <p class="hint">Below 900 px the tabs are a bar at the bottom.</p>
    </section>

    <section>
      <h3>Console history</h3>
      <div class="row">
        <button class="lb" disabled={histCount === 0} onclick={clearHist} data-testid="set-clear-history">Clear the typed lines</button>
        <span class="hint" data-testid="history-count">{histCount === 0 ? 'None kept.' : `${histCount} kept in this browser.`}</span>
      </div>
      <p class="hint">The Console keeps the last {HISTORY_MAX} lines typed here (up and down recall them), for every Console panel of this browser.</p>
    </section>

    {#if layouts}
      <section>
        <h3>Layout</h3>
        <div class="row">
          <button class="lb" onclick={exportLayout} data-testid="set-export">Export as a file</button>
          <button class="lb" disabled={!layoutTab || layouts.editing} title={layoutTab ? 'Import, reset and arrange in edit mode (Save keeps the change)' : 'Open a layout tab first'} onclick={editLayout} data-testid="set-edit">Import or reset…</button>
        </div>
        <p class="hint">Import and Reset to default are in Edit layout; nothing is stored before its Save.</p>
      </section>
    {/if}
  </div>
</Popout>

<style>
  .set {
    display: flex;
    flex-direction: column;
    gap: 16px;
    font-size: 13px;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  h3 {
    margin: 0;
    font-size: var(--f-xs);
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-3);
  }
  .hint {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .now {
    color: var(--text-2);
  }
  .tg {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 4px 0;
    cursor: pointer;
  }
  .tg input {
    margin-top: 2px;
    accent-color: var(--accent);
    width: 16px;
    height: 16px;
  }
  .tg > span {
    display: flex;
    flex-direction: column;
  }
  .what {
    color: var(--text);
  }
  .where {
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .seg {
    display: inline-flex;
    flex-wrap: wrap;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    overflow: hidden;
    align-self: flex-start;
  }
  .seg button {
    border: 0;
    background: transparent;
    color: var(--text-2);
    font: 500 var(--f-sm) var(--font);
    padding: 0 12px;
    height: 30px;
    cursor: pointer;
  }
  .seg button + button {
    border-left: 1px solid var(--border);
  }
  .seg button[aria-checked='true'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .lb {
    height: 30px;
    padding: 0 12px;
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .lb:disabled {
    color: var(--text-3);
    border-style: dashed;
    cursor: not-allowed;
  }
</style>
