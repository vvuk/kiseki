<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Edit mode's bar over the grid (mockup "Editing a layout"): the shown
  // tab's name and icon, its grid (columns, rows fixed or fitted to the
  // window, gap: previewed at once, Cancel restores), where the tabs are,
  // undo and redo of the session, the panel library, the tab's menu
  // (duplicate, move left or right, restore or empty, delete or hide,
  // hidden tabs), the layout file, Cancel and Save. The session spans
  // every tab: switching tabs keeps it; Save stores all of it, Cancel
  // drops all of it (asking first when something changed).
  import PencilIcon from '@lucide/svelte/icons/pencil';
  import PlusIcon from '@lucide/svelte/icons/plus';
  import Undo2Icon from '@lucide/svelte/icons/undo-2';
  import Redo2Icon from '@lucide/svelte/icons/redo-2';
  import ChevronDownIcon from '@lucide/svelte/icons/chevron-down';
  import FileJsonIcon from '@lucide/svelte/icons/file-json';
  import LayoutGridIcon from '@lucide/svelte/icons/layout-grid';
  import * as Menu from '$lib/ui/dropdown-menu';
  import AskLine from '../control/AskLine.svelte';
  import { Ask } from '../control/ask.svelte';
  import GridFields from './GridFields.svelte';
  import { deleteTab, duplicateTab, gridWarnings, isShipped, moveTab, renameTab, showTab, tabNameWhy, visibleTabs } from './doc-ops';
  import { known, panelDef } from './registry';
  import { prefs as globalPrefs, type Prefs, type TabsAt } from '../shell/prefs.svelte';
  import type { LayoutStore } from './store.svelte';
  import { ICONS } from '../../routes';

  let {
    layouts,
    library = $bindable(false),
    narrow = false,
    prefs = globalPrefs,
    onfiles,
  }: { layouts: LayoutStore; library?: boolean; narrow?: boolean; prefs?: Prefs; onfiles?: (anchor: HTMLElement | null) => void } = $props();

  const tab = $derived(layouts.draft);
  const g = $derived(tab?.grid);
  const Icon = $derived(ICONS[tab?.icon ?? ''] ?? LayoutGridIcon);
  const vis = $derived(layouts.draftDoc ? visibleTabs(layouts.draftDoc) : []);
  const pos = $derived(vis.findIndex((t) => t.id === tab?.id));
  const hidden = $derived(layouts.draftDoc?.tabs.filter((t) => t.hidden) ?? []);
  const warnings = $derived(tab ? gridWarnings(tab, known, (t) => panelDef(t)?.title ?? t) : []);
  let message = $state<string | null>(null);
  let nameDraft = $state<string | null>(null);
  let iconBtn = $state<HTMLElement | null>(null);
  let filesBtn = $state<HTMLElement | null>(null);

  // Delete (or hide) the shown tab, and Cancel with changes: asked first,
  // through the app's one question pattern. The tab is captured when
  // asked; the question goes when it does.
  const ask = new Ask<string>((k, id) => (k === 'delete' ? !!layouts.draftDoc?.tabs.some((t) => t.id === id) : layouts.editing));
  const askTab = $derived(ask.key === 'delete' ? layouts.draftDoc?.tabs.find((t) => t.id === ask.target) : undefined);

  const nameWhy = $derived(nameDraft === null || !tab || !layouts.draftDoc ? null : tabNameWhy(nameDraft, layouts.draftDoc, tab.id));
  function commitName() {
    const t = tab;
    if (nameDraft === null || !t) return;
    if (nameWhy) return;
    const n = nameDraft;
    message = layouts.apply((d) => renameTab(d, t.id, n));
    nameDraft = null;
  }

  function step(f: Parameters<LayoutStore['apply']>[0]) {
    message = layouts.apply(f);
  }

  function dup() {
    const t = tab;
    if (!t) return;
    let id: string | undefined;
    message = layouts.apply((d) => {
      const r = duplicateTab(d, t.id);
      id = r.ok ? r.id : undefined;
      return r;
    });
    if (id) location.hash = `#/${id}`;
  }

  function del() {
    const q = ask.take('delete');
    if (!q) return;
    let next: string | undefined;
    // Read before the delete: the tab shown goes with it.
    const shown = q.target === layouts.current;
    message = layouts.apply((d) => {
      const r = deleteTab(d, q.target);
      next = r.ok ? r.next : undefined;
      return r;
    });
    if (next && shown) location.hash = `#/${next}`;
  }

  // Save over a layout another browser tab saved, or over a newer stored
  // version: asked through the app's one question (never the browser's
  // modal `confirm`, which would also block the stop), with the honest
  // choices: keep mine (it replaces theirs), take theirs (this session's
  // changes dropped), or export mine first. Not stored: edit mode stays
  // open, the draft as it is.
  function save() {
    const r = layouts.save();
    if (r.ok) message = null;
    else if (r.why === 'failed') message = r.message;
    else {
      message = null;
      ask.arm('replace', r.why);
    }
  }

  function keepMine() {
    if (!ask.take('replace')) return;
    const r = layouts.save(true);
    message = r.ok ? null : r.message;
  }

  function takeTheirs() {
    if (!ask.take('theirs')) return;
    layouts.cancel();
  }

  function exportMine() {
    const blob = new Blob([layouts.exportText()], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'kiseki-layout-mine.json';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    exported = true;
  }
  let exported = $state(false);

  function cancel() {
    if (layouts.dirty) ask.arm('cancel', '');
    else layouts.cancel();
  }

  // Undo and redo from the keyboard while editing (Ctrl+Z, Ctrl+Shift+Z or
  // Ctrl+Y; Cmd on macOS); not in a text field (the field's own undo),
  // not while a menu or question is open.
  function key(e: KeyboardEvent) {
    if (!layouts.editing || !(e.ctrlKey || e.metaKey) || e.altKey) return;
    const t = e.target instanceof Element ? e.target : null;
    if (t && (/^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) || (t as HTMLElement).isContentEditable)) return;
    if (document.querySelector('[role="menu"], [data-question]')) return;
    const k = e.key.toLowerCase();
    if (k === 'z' && !e.shiftKey) {
      e.preventDefault();
      layouts.undo();
    } else if ((k === 'z' && e.shiftKey) || k === 'y') {
      e.preventDefault();
      layouts.redo();
    }
  }

  // Leaving the page with unsaved changes: the browser asks.
  $effect(() => {
    if (!layouts.dirty) return;
    const f = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', f);
    return () => window.removeEventListener('beforeunload', f);
  });
</script>

<svelte:window onkeydown={key} />

{#if tab && g}
  <div class="editbar" role="toolbar" aria-label="Edit layout" data-testid="edit-bar">
    <span class="grp">
      <span class="l acc vh">Editing tab</span>
      <button class="iconbtn" bind:this={iconBtn} onclick={() => (layouts.dialog = { kind: 'tab', anchor: iconBtn })} title="Name and icon" aria-label={`Icon of ${tab.name}: change`} data-testid="tab-icon-btn"><Icon class="size-4" aria-hidden="true" /></button>
      <input
        class="name"
        aria-label="Tab name"
        value={nameDraft ?? tab.name}
        aria-invalid={nameWhy ? 'true' : undefined}
        oninput={(e) => (nameDraft = (e.currentTarget as HTMLInputElement).value)}
        onchange={commitName}
        onkeydown={(e) => {
          if (e.key === 'Enter') commitName();
          if (e.key === 'Escape') nameDraft = null;
        }}
        data-testid="edit-tab-name"
      />
    </span>
    {#if !narrow}<GridFields compact grid={g} onchange={(ng) => (message = layouts.setGrid(ng))} />{/if}
    <span class="acts">
    <span class="grp tight">
      <button class="iconbtn" disabled={!layouts.canUndo} onclick={() => layouts.undo()} title="Undo (Ctrl+Z)" aria-label="Undo" data-testid="layout-undo"><Undo2Icon class="size-4" aria-hidden="true" /></button>
      <button class="iconbtn" disabled={!layouts.canRedo} onclick={() => layouts.redo()} title="Redo (Ctrl+Shift+Z)" aria-label="Redo" data-testid="layout-redo"><Redo2Icon class="size-4" aria-hidden="true" /></button>
    </span>
    <button class="b" class:on={library} aria-pressed={library} onclick={() => (library = !library)} data-testid="library-toggle"><PlusIcon class="size-4" aria-hidden="true" />Panels</button>
    <Menu.Root>
      <Menu.Trigger class="b" data-testid="tab-menu">Tab<ChevronDownIcon class="size-4" aria-hidden="true" /></Menu.Trigger>
      <Menu.Content align="end" class="w-64" data-testid="tab-menu-content">
        <Menu.Item onSelect={() => (layouts.dialog = { kind: 'tab', anchor: iconBtn })} data-testid="tab-rename"><PencilIcon aria-hidden="true" />Name and icon…</Menu.Item>
        <Menu.Item onSelect={dup} data-testid="tab-duplicate">Duplicate this tab</Menu.Item>
        <Menu.Item disabled={pos <= 0} onSelect={() => step((d) => moveTab(d, tab.id, -1))} data-testid="tab-left">Move left (up)</Menu.Item>
        <Menu.Item disabled={pos < 0 || pos >= vis.length - 1} onSelect={() => step((d) => moveTab(d, tab.id, 1))} data-testid="tab-right">Move right (down)</Menu.Item>
        <Menu.Separator />
        <Menu.Item onSelect={() => layouts.reset()} data-testid="layout-reset">{isShipped(tab.id) ? 'Restore the shipped layout' : 'Empty this tab'}</Menu.Item>
        <Menu.Item disabled={vis.length <= 1 && !tab.hidden} onSelect={() => ask.arm('delete', tab.id)} data-testid="tab-delete">{isShipped(tab.id) ? 'Hide this tab…' : 'Delete this tab…'}</Menu.Item>
        <Menu.Separator />
        <Menu.Label class="text-xs font-normal text-text-3">Tabs of this browser (wider than 900 px)</Menu.Label>
        {#each [['left', 'Tabs on the left'], ['top', 'Tabs along the top']] as [v, label] (v)}
          <Menu.CheckboxItem checked={prefs.tabs === v} onCheckedChange={() => prefs.setTabs(v as TabsAt)} data-testid={`edit-tabs-${v}`}>{label}</Menu.CheckboxItem>
        {/each}
        {#if hidden.length}
          <Menu.Separator />
          <Menu.Label class="text-xs font-normal text-text-3">Hidden tabs</Menu.Label>
          {#each hidden as h (h.id)}
            <Menu.Item onSelect={() => step((d) => showTab(d, h.id))} data-testid="tab-show">Show {h.name}</Menu.Item>
          {/each}
        {/if}
      </Menu.Content>
    </Menu.Root>
    <button class="b" bind:this={filesBtn} onclick={() => onfiles?.(filesBtn)} title="Layout file: export, import, restore and share the layout" aria-label="Layout file" data-testid="layout-files-open"><FileJsonIcon class="size-4" aria-hidden="true" /><span class="ftext">File</span></button>
    <button class="b" onclick={cancel} data-testid="layout-cancel">Cancel</button>
    <button class="b primary" onclick={save} title="Save the layout (every tab of this edit)" data-testid="layout-save">Save</button>
    </span>
  </div>
  {#if ask.key === 'delete' && askTab}
    <div class="askwrap">
      <AskLine
        text={isShipped(askTab.id)
          ? `Hide the tab “${askTab.name}” (${askTab.panels.length} ${askTab.panels.length === 1 ? 'panel' : 'panels'})? It stays in the layout: Tab ▸ Hidden tabs shows it again.`
          : `Delete the tab “${askTab.name}” and its ${askTab.panels.length} ${askTab.panels.length === 1 ? 'panel' : 'panels'}? Undo or Cancel brings it back until Save.`}
        yes={isShipped(askTab.id) ? 'Hide the tab' : 'Delete the tab'}
        onyes={del}
        onno={() => ask.withdraw()}
        testid="tab-delete-ask"
      />
    </div>
  {:else if ask.key === 'cancel'}
    <div class="askwrap">
      <AskLine text="Leave edit mode and drop every change of this session (on every tab)?" yes="Drop the changes" no="Keep editing" onyes={() => ask.take('cancel') && layouts.cancel()} onno={() => ask.withdraw()} testid="layout-cancel-ask" />
    </div>
  {:else if ask.key === 'replace'}
    <div class="askwrap">
      <AskLine
        text={ask.target === 'newer'
          ? 'The stored layout is from a newer version of this page. Keep yours (it replaces the stored one), or export yours to a file first?'
          : 'The stored layout was changed in another tab or window since this page read it. Keep yours (it replaces theirs), take theirs (every change of this session is dropped), or export yours to a file first?'}
        yes="Keep mine"
        no="Keep editing"
        onyes={keepMine}
        onno={() => ask.withdraw()}
        testid="layout-replace-ask"
      >
        <div class="askmore">
          <button class="b" onclick={exportMine} data-testid="layout-replace-export">Export mine first</button>
          {#if ask.target === 'changed'}<button class="b" onclick={() => ask.arm('theirs', '')} data-testid="layout-replace-theirs">Take theirs…</button>{/if}
          {#if exported}<span class="note" role="status" data-testid="layout-replace-exported">Exported as kiseki-layout-mine.json.</span>{/if}
        </div>
      </AskLine>
    </div>
  {:else if ask.key === 'theirs'}
    <div class="askwrap">
      <AskLine text="Drop every change of this session (on every tab) and show the layout saved in the other tab or window?" yes="Take theirs" no="Keep editing" onyes={takeTheirs} onno={() => ask.withdraw()} testid="layout-theirs-ask" />
    </div>
  {/if}
  {#if nameWhy}<p class="note bad" role="alert" data-testid="edit-name-why">{nameWhy} Not renamed.</p>{/if}
  {#each warnings as w (w)}<p class="note warn" data-testid="grid-warning">{w}</p>{/each}
  {#if narrow}<p class="note">Narrower than 900 px the panels are one column in reading order: move them up or down with their arrows here; their place and size on the grid are arranged on a wider screen.</p>{/if}
  {#if message}<p class="note" role="status" data-testid="layout-message">{message}</p>{/if}
  {#if layouts.elsewhere}<p class="note warn" role="status" data-testid="layout-elsewhere">The stored layout was changed in another tab or window during this edit. Save asks what to keep (yours, theirs, or yours exported first); Cancel shows theirs.</p>{/if}
{/if}

<style>
  .editbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px 12px;
    padding: 10px var(--s3);
    margin-bottom: var(--s3);
    border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border));
    background: var(--accent-soft);
    border-radius: var(--r);
    font-size: 13px;
  }
  .grp {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .grp.tight {
    gap: 2px;
  }
  .l {
    font-size: var(--f-xs);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    /* --text-2: AA on the tint in every accent (theme.test). */
    color: var(--text-2);
    font-weight: 600;
  }
  .l.acc {
    color: var(--accent-text);
  }
  .name {
    height: calc(var(--control-h) - 2px);
    width: 120px;
    padding: 0 10px;
    border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border));
    border-radius: var(--radius-control);
    background: var(--bg);
    color: var(--text);
    font: 500 var(--f-md) var(--font);
  }
  .name[aria-invalid='true'] {
    border-color: var(--fault);
  }
  .seg {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    overflow: hidden;
    background: var(--surface);
  }
  .seg button {
    height: calc(var(--control-h) - 4px);
    padding: 0 11px;
    border: 0;
    background: transparent;
    color: var(--text-2);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .seg button + button {
    border-left: 1px solid var(--border);
  }
  .seg button[aria-checked='true'] {
    background: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  /* The actions wrap as one group, at the right. */
  .acts {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    margin-left: auto;
  }
  .iconbtn {
    width: calc(var(--control-h) - 2px);
    height: calc(var(--control-h) - 2px);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  .iconbtn:disabled {
    color: var(--text-3);
    border-style: dashed;
    cursor: not-allowed;
  }
  .b,
  .editbar :global(.b) {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: var(--control-h);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text);
    font: 500 var(--f-md) var(--font);
    cursor: pointer;
    white-space: nowrap;
  }
  .b:hover,
  .editbar :global(.b:hover) {
    background: var(--surface-2);
  }
  .b.on {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent-text);
  }
  .b.primary,
  .editbar .b.primary:hover {
    /* The hover of `.b` must not take the fill (its text is --accent-fg). */
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }
  .askwrap {
    margin: 0 0 var(--s3);
    max-width: 640px;
  }
  .askmore {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .askmore .note {
    margin: 0;
  }
  .note {
    margin: 0 0 var(--s2);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .note.warn {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .note.bad {
    color: var(--fault);
  }
  /* Read out, not shown: the tab's icon and name say it. */
  .vh {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  /* Under 1440 px the layout file's button is its icon (K-881). */
  @media (max-width: 1439px) {
    .ftext {
      display: none;
    }
  }
</style>
