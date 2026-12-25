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
  import { ACCENTS, ACCENT_NAMES, SCHEME_NAMES, type Density, type Motion, type SchemeChoice, type Theme } from '../theme.svelte';
  import type { LayoutStore } from '../panels/store.svelte';
  import Popout from './Popout.svelte';
  import LayoutFiles from '../panels/LayoutFiles.svelte';
  import { clearHistory, HISTORY_MAX, readHistory } from '../panels/printing/console-history';

  let {
    theme,
    prefs,
    layouts = null,
    layoutTab = null,
    anchor = null,
    onclose,
  }: { theme: Theme; prefs: Prefs; layouts?: LayoutStore | null; layoutTab?: string | null; anchor?: HTMLElement | null; onclose: () => void } = $props();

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
      <p class="hint">The first press turns the button into Confirm, with an X beside it to cancel; the second press acts (not within half a second, so a double click does nothing). Left alone it goes back after 10 s. The emergency stop never asks.</p>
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

    <section data-testid="appearance">
      <h3>Appearance</h3>
      <span class="sub">Colour scheme</span>
      <div class="seg" role="radiogroup" aria-label="Colour scheme">
        {#each [['system', `Follow the system (${SCHEME_NAMES[theme.system]})`], ['light', SCHEME_NAMES.light], ['dark', SCHEME_NAMES.dark]] as [v, label] (v)}
          <button role="radio" aria-checked={theme.choice === v} onclick={() => theme.set(v as SchemeChoice)} data-testid={`set-scheme-${v}`}>{label}</button>
        {/each}
      </div>
      <span class="sub" id="accent-l">Accent</span>
      <div class="swatches" role="radiogroup" aria-labelledby="accent-l">
        {#each ACCENTS as a (a)}
          <button role="radio" aria-checked={theme.accent === a} data-accent-swatch={a} onclick={() => theme.setAccent(a)} data-testid={`set-accent-${a}`}>
            <span class="sw" aria-hidden="true"></span>{ACCENT_NAMES[a]}{a === 'blue' ? ' (default)' : ''}
          </button>
        {/each}
      </div>
      <span class="sub">Density</span>
      <div class="seg" role="radiogroup" aria-label="Density">
        {#each [['comfortable', 'Comfortable'], ['compact', 'Compact']] as [v, label] (v)}
          <button role="radio" aria-checked={theme.density === v} onclick={() => theme.setDensity(v as Density)} data-testid={`set-density-${v}`}>{label}</button>
        {/each}
      </div>
      <span class="sub">Motion</span>
      <div class="seg" role="radiogroup" aria-label="Motion">
        {#each [['system', `Follow the system (${theme.systemReduce ? 'reduced' : 'full'})`], ['reduce', 'Reduce'], ['full', 'Full']] as [v, label] (v)}
          <button role="radio" aria-checked={theme.motion === v} onclick={() => theme.setMotion(v as Motion)} data-testid={`set-motion-${v}`}>{label}</button>
        {/each}
      </div>
      <div class="preview" aria-label="Preview" role="img" data-testid="appearance-preview">
        <div class="pv-bar">
          <span class="pv-pill"><i></i>Printing 42%</span>
          <span class="pv-chip"><b style:background="var(--heater-extruder)"></b>Hotend 215°</span>
          <span class="pv-chip"><b style:background="var(--heater-bed)"></b>Bed 60°</span>
          <span class="pv-stop">Stop</span>
        </div>
        <div class="pv-body">
          <span class="pv-tab">Dashboard</span>
          <span class="pv-link">Open calibration</span>
          <span class="pv-btn">Save layout</span>
          <span class="pv-track"><span></span></span>
        </div>
      </div>
      <p class="hint">Changes show at once, on every tab. Heater, state and fault colours and the emergency stop keep their colours whatever the accent. On a touch screen controls stay 40 px high in either density.</p>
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

    <section data-testid="keyboard">
      <h3>Keyboard</h3>
      <label class="tg">
        <input type="checkbox" checked={prefs.shortcuts} onchange={(e) => prefs.setShortcuts((e.currentTarget as HTMLInputElement).checked)} data-testid="set-shortcuts" />
        <span><span class="what">Keyboard shortcuts</span><span class="where">Press ? for the list</span></span>
      </label>
      <p class="hint">Keys go to tabs, edit mode, the settings and the console line; no shortcut acts on the printer (none stops, pauses, cancels, homes or heats). / only moves the typing into the console line, where Enter sends what you typed and Esc leaves. The monitor's keys work either way.</p>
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
        <LayoutFiles {layouts} tabId={layoutTab} inline />
        <div class="row">
          <button class="lb" disabled={!layoutTab || layouts.editing} title={layoutTab ? 'Arrange this tab: move, resize, add, remove panels; add and arrange tabs' : 'Open a layout tab first'} onclick={editLayout} data-testid="set-edit">Edit layout…</button>
        </div>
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
  .sub {
    font-size: var(--f-sm);
    color: var(--text-2);
    margin-top: 2px;
  }
  .swatches {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .swatches button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 10px 0 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--surface);
    color: var(--text-2);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .swatches button[aria-checked='true'] {
    border-color: var(--text-2);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--text-2);
  }
  .sw {
    width: 18px;
    height: 18px;
    border-radius: 50%;
  }
  /* Each swatch in its accent of the scheme shown. */
  [data-accent-swatch='blue'] .sw { background: #1d5fd6; }
  [data-accent-swatch='violet'] .sw { background: #6741ca; }
  [data-accent-swatch='teal'] .sw { background: #008074; }
  [data-accent-swatch='magenta'] .sw { background: #ad2f8d; }
  [data-accent-swatch='slate'] .sw { background: #546577; }
  :global([data-theme='dark']) [data-accent-swatch='blue'] .sw { background: #6aa5ff; }
  :global([data-theme='dark']) [data-accent-swatch='violet'] .sw { background: #b6a8ff; }
  :global([data-theme='dark']) [data-accent-swatch='teal'] .sw { background: #44d0c1; }
  :global([data-theme='dark']) [data-accent-swatch='magenta'] .sw { background: #ef89cf; }
  :global([data-theme='dark']) [data-accent-swatch='slate'] .sw { background: #a1b3c7; }
  .preview {
    border: 1px solid var(--border);
    border-radius: var(--panel-radius);
    overflow: hidden;
    background: var(--bg);
    font-size: var(--f-sm);
  }
  .pv-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }
  .pv-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    background: color-mix(in srgb, var(--state-printing) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--state-printing) var(--tone-ink), var(--text));
    font-weight: 600;
  }
  .pv-pill i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--state-printing);
  }
  .pv-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-2);
  }
  .pv-chip b {
    width: 8px;
    height: 8px;
    border-radius: 2px;
  }
  .pv-stop {
    margin-left: auto;
    padding: 2px 10px;
    border-radius: var(--radius-control);
    background: var(--estop);
    color: #fff;
    font-weight: 700;
  }
  .pv-body {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    padding: 10px;
  }
  .pv-tab {
    padding: 4px 10px;
    border-radius: var(--r);
    background: var(--accent-soft);
    color: var(--accent-text);
    font-weight: 600;
  }
  .pv-link {
    color: var(--accent-text);
    text-decoration: underline;
  }
  .pv-btn {
    padding: 4px 12px;
    border-radius: var(--radius-control);
    background: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  .pv-track {
    flex: 1 1 80px;
    height: 6px;
    border-radius: 3px;
    background: var(--surface-2);
    position: relative;
  }
  .pv-track span {
    position: absolute;
    inset: 0 40% 0 0;
    border-radius: 3px;
    background: var(--accent);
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
