<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The layout as a file: export this tab or the whole layout, copy it as
  // text, import a file or pasted text (a preview says which tabs it adds
  // or replaces, by name, before anything changes; applying asks through
  // the app's one question), restore the text kept before a repair, and
  // the shipped tabs. Whatever is applied goes into the edit session
  // (started if none is open): Undo takes it back and Save stores it; a
  // tab nobody chose is never touched. Layouts live in this browser only.
  // In the edit bar a non-modal box under the top bar (`Popout`); in the
  // settings, inline.
  import { tick } from 'svelte';
  import Popout from '../shell/Popout.svelte';
  import AskLine from '../control/AskLine.svelte';
  import { Ask } from '../control/ask.svelte';
  import { isShipped, restoreShipped, restoreShippedTab, type ImportPlan } from './doc-ops';
  import { BEFORE_REPAIR_KEY, type LayoutStore } from './store.svelte';

  let { layouts, tabId, anchor = null, inline = false, onclose = () => {} }: { layouts: LayoutStore; tabId: string | null; anchor?: HTMLElement | null; inline?: boolean; onclose?: () => void } = $props();

  const tabName = $derived(tabId ? layouts.tab(tabId).name : '');
  let plan = $state.raw<ImportPlan | null>(null);
  let source = $state('');
  let why = $state<string | null>(null);
  /** Apply found the layout changed since the preview: the plan shown is
   *  the new one, asked again. */
  let redone = $state<string | null>(null);
  let message = $state<string | null>(null);
  let paste = $state(false);
  let pasted = $state('');
  let copied = $state<string | null>(null);
  let picker = $state<HTMLInputElement | null>(null);
  // svelte-ignore state_referenced_locally
  let before = $state(layouts.beforeRepair());

  // The import question names the plan shown by its number (an object
  // kept in the question's state would be a proxy, never `=== plan`):
  // a new preview withdraws it.
  let planNo = $state(0);
  const ask = new Ask<number | null>((k, n) => (k === 'import' ? plan !== null && n === planNo : true));
  const changes = $derived(plan ? plan.added.length + plan.replaced.length : 0);

  function download(text: string, name: string) {
    const blob = new Blob([text], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  async function copyText() {
    const text = layouts.exportText();
    try {
      await navigator.clipboard.writeText(text);
      copied = 'Copied the whole layout as text: paste it into Import on another browser.';
    } catch {
      // No clipboard (an insecure origin): the text to copy by hand.
      paste = true;
      pasted = text;
      copied = 'The browser gave no clipboard here: the text is in the box below, select and copy it.';
    }
  }

  function preview(text: string, from: string) {
    ask.withdraw();
    message = null;
    redone = null;
    const r = layouts.previewImport(text);
    if ('why' in r) {
      why = r.why;
      plan = null;
      return;
    }
    why = null;
    plan = r.plan;
    planNo++;
    source = from;
  }

  async function pick() {
    const f = picker?.files?.[0];
    if (picker) picker.value = '';
    if (!f) return;
    if (f.size > 4 * 512 * 1024) {
      why = 'Not a layout: the file is larger than 512 kB, the most a layout may be.';
      plan = null;
      return;
    }
    preview(await f.text(), f.name);
  }

  // Merged into the layout as it is now; if that does something else
  // than this preview said, nothing is applied and the new preview is
  // shown, to be asked again.
  function apply() {
    const q = ask.take('import');
    if (!q || q.target !== planNo || !plan) return;
    const r = layouts.applyImport(plan);
    if (!r.ok) {
      plan = r.plan;
      planNo++;
      redone = r.why;
      return;
    }
    redone = null;
    message = `Applied from ${source}: ${describe(r.plan)}. In edit mode now: Save keeps it, Undo takes it back.`;
    plan = null;
    void tick();
  }

  function restore(kind: 'tab' | 'all') {
    const q = ask.take(kind === 'tab' ? 'restore-tab' : 'restore-all');
    if (!q) return;
    if (!layouts.editing) layouts.edit(tabId ?? 'dashboard');
    const t = tabId;
    message = layouts.apply((d) => (kind === 'tab' && t ? restoreShippedTab(d, t) : restoreShipped(d)));
    message ??= `${kind === 'tab' ? `${tabName} is back to its shipped layout` : 'The shipped tabs are back to their shipped layouts and shown; your own tabs are as they were'}. In edit mode now: Save keeps it, Undo takes it back.`;
  }

  const names = (xs: { name: string; hidden?: boolean }[]) => xs.map((x) => `“${x.name}”${x.hidden ? ' (hidden)' : ''}`).join(', ');
  function describe(p: ImportPlan): string {
    const parts: string[] = [];
    if (p.added.length) parts.push(`adds ${names(p.added)}`);
    if (p.replaced.length) parts.push(`replaces ${names(p.replaced.map((t) => ({ name: t.was, hidden: false })))}`);
    const said = parts.join(' and ') || 'changes nothing';
    return p.shown.after !== p.shown.before ? `${said}; ${p.shown.after} ${p.shown.after === 1 ? 'tab' : 'tabs'} shown after it, ${p.shown.before} now` : said;
  }
  const panelsN = (n: number) => `${n} ${n === 1 ? 'panel' : 'panels'}`;
</script>

{#snippet body()}
  <div class="lf" data-testid="layout-files-body">
    <p class="store" data-testid="layout-store-note">Layouts are kept in this browser only (its local storage): the printer does not store them yet. Export a file, or copy the text, to move a layout to another browser or keep a copy.</p>

    <section>
      <h3>Export</h3>
      <div class="row">
        {#if tabId}<button class="lb" onclick={() => download(layouts.exportText(tabId), `kiseki-tab-${tabId}.json`)} data-testid="export-tab">This tab ({tabName})</button>{/if}
        <button class="lb" onclick={() => download(layouts.exportText(), 'kiseki-layout.json')} data-testid="layout-export">The whole layout</button>
        <button class="lb" onclick={() => void copyText()} data-testid="layout-copy">Copy as text</button>
      </div>
      {#if copied}<p class="hint" role="status" data-testid="layout-copied">{copied}</p>{/if}
    </section>

    <section>
      <h3>Import</h3>
      <div class="row">
        <label class="lb">
          Read a file…
          <input class="sr-only" type="file" accept=".json,application/json,text/plain" bind:this={picker} onchange={() => void pick()} data-testid="layout-import" />
        </label>
        <button class="lb" aria-pressed={paste} onclick={() => (paste = !paste)} data-testid="layout-paste-toggle">Paste text…</button>
      </div>
      {#if paste}
        <textarea bind:value={pasted} rows="4" spellcheck="false" aria-label="Layout text" data-testid="layout-paste"></textarea>
        <div class="row"><button class="lb" disabled={!pasted.trim()} onclick={() => preview(pasted, 'the pasted text')} data-testid="layout-paste-preview">Preview</button></div>
      {/if}
      {#if why}<p class="bad" role="alert" data-testid="import-why">{why}</p>{/if}
      {#if plan}
        <div class="plan" data-testid="import-preview">
          <p class="ph">From {source}:</p>
          {#if redone}<p class="bad" role="alert" data-testid="import-redone">{redone}</p>{/if}
          <ul>
            {#each plan.added as t (t.id)}<li data-testid="import-added"><b class="tag add">adds</b> {t.name}: {panelsN(t.panels)}{#if t.hidden}, <b class="hid">hidden</b>{/if}</li>{/each}
            {#each plan.replaced as t (t.id)}<li data-testid="import-replaced"><b class="tag rep">replaces</b> {t.was}{#if t.was !== t.name}{` (as “${t.name}”)`}{/if}: {panelsN(t.panels)}{#if t.panels !== t.wasPanels}{` (${t.wasPanels} now)`}{/if}{#if t.hidden !== t.wasHidden}, <b class="hid">{t.hidden ? 'hidden (shown now)' : 'shown (hidden now)'}</b>{:else if t.hidden}, hidden{/if}</li>{/each}
            {#each plan.same as t (t.id)}<li class="same" data-testid="import-same"><b class="tag">same</b> {t.name}</li>{/each}
            {#each plan.leftOut as t (t.id)}<li data-testid="import-left-out"><b class="tag out">left out</b> {t.name}: {t.why}</li>{/each}
          </ul>
          {#if plan.problems.length}<p class="hint" data-testid="import-problems">Repaired on reading: {plan.problems.join('; ')}.</p>{/if}
          <p class="hint" data-testid="import-shown">Tabs shown: {plan.shown.before} now{#if plan.shown.after !== plan.shown.before}, <b>{plan.shown.after} after it</b>{:else}, the same after it{/if}. Every other tab stays as it is.</p>
          {#if plan.refused}<p class="bad" role="alert" data-testid="import-refused">{plan.refused}</p>{/if}
          {#if ask.is('import')}
            <AskLine text={`Apply this file: it ${describe(plan)}?`} yes="Apply" onyes={apply} onno={() => ask.withdraw()} danger={plan.replaced.length > 0} testid="import-ask" />
          {:else}
            <div class="row">
              <button class="lb primary" disabled={changes === 0 || plan.refused !== null} onclick={() => ask.arm('import', planNo)} data-testid="import-apply">{changes === 0 || plan.refused ? 'Nothing to apply' : `Apply (${changes} ${changes === 1 ? 'tab' : 'tabs'})…`}</button>
              <button class="lb" onclick={() => (plan = null)}>Drop it</button>
            </div>
          {/if}
        </div>
      {/if}
      {#if message}<p class="hint ok" role="status" data-testid="import-message">{message}</p>{/if}
    </section>

    <section>
      <h3>Restore</h3>
      <div class="row">
        {#if tabId && isShipped(tabId)}<button class="lb" onclick={() => ask.arm('restore-tab', null)} data-testid="restore-tab">Shipped layout of {tabName}…</button>{/if}
        <button class="lb" onclick={() => ask.arm('restore-all', null)} data-testid="restore-all">Every shipped tab…</button>
      </div>
      {#if ask.is('restore-tab')}
        <AskLine text={`Put ${tabName} back to its shipped layout (its panels and grid as shipped)?`} yes="Restore" onyes={() => restore('tab')} onno={() => ask.withdraw()} testid="restore-tab-ask" />
      {:else if ask.is('restore-all')}
        <AskLine text="Put the Dashboard, Monitor and Calibrate back to their shipped layouts and show them? Your own tabs stay as they are." yes="Restore" onyes={() => restore('all')} onno={() => ask.withdraw()} testid="restore-all-ask" />
      {/if}
      {#if before !== null}
        <p class="hint">The layout this browser stored was repaired when read; the text as it was is kept ({BEFORE_REPAIR_KEY}).</p>
        <div class="row">
          <button class="lb" onclick={() => download(before ?? '', 'kiseki-layout-before-repair.json')} data-testid="before-repair-download">Save it as a file</button>
          <button class="lb" onclick={() => preview(before ?? '', 'the text kept before the repair')} data-testid="before-repair-preview">Preview restoring it…</button>
        </div>
      {/if}
    </section>
  </div>
{/snippet}

{#if inline}
  {@render body()}
{:else}
  <Popout {anchor} label="Layout file" title="Layout file" {onclose} sticky align="end" width={480} testid="layout-files">
    {#snippet aside()}this browser only{/snippet}
    {@render body()}
  </Popout>
{/if}

<style>
  .lf {
    display: flex;
    flex-direction: column;
    gap: 14px;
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
  .store {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--radius-control);
    background: var(--accent-soft);
    color: var(--text);
    font-size: var(--f-sm);
  }
  .row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .lb {
    display: inline-flex;
    align-items: center;
    height: 30px;
    padding: 0 12px;
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .lb.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  .lb:disabled {
    color: var(--text-3);
    background: var(--surface-2);
    border-color: var(--border);
    border-style: dashed;
    cursor: not-allowed;
  }
  .lb[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  textarea {
    font: var(--f-sm) var(--mono);
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--bg);
    color: var(--text);
    resize: vertical;
  }
  .hint {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .hint.ok {
    color: var(--text-2);
  }
  .bad {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--fault);
  }
  .plan {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
  }
  .ph {
    margin: 0;
    font-weight: 600;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  li.same {
    color: var(--text-3);
  }
  .tag {
    display: inline-block;
    min-width: 64px;
    font-size: var(--f-xs);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-3);
  }
  .tag.add {
    color: color-mix(in srgb, var(--ok) var(--tone-ink), var(--text));
  }
  .tag.rep {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .tag.out {
    color: var(--fault);
  }
  .hid {
    font-weight: 600;
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
</style>
