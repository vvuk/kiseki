<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The editor of one file (printer config, include, board, template):
     tree, form of the selected node and raw KDL, three views of one draft
     (`Draft`). The toolbar: the file, its state and the daemon's verdict,
     the view, Backups, Revert, Save, Save and apply. Wide screens show the
     raw text beside the tree and form; narrower ones switch between them.
     A printer config also has the Components view (the printer builder,
     its default): the same draft as components, a checklist and a
     catalogue. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import ArrowUp from '@lucide/svelte/icons/arrow-up';
  import ArrowDown from '@lucide/svelte/icons/arrow-down';
  import CopyIcon from '@lucide/svelte/icons/copy';
  import TrashIcon from '@lucide/svelte/icons/trash-2';
  import { Draft } from '../draft.svelte';
  import { asSetupError, fileLabel, kindOf, schemaKindOf } from '../api';
  import { ask } from '../ask.svelte';
  import type { Nav } from '../nav.svelte';
  import { addable, appendedPath, chainOf, duplicateText, isValueChild, marksOf, nodeAt, parentKeys, pathKey, rows as treeRows, samePath, schemaNodeFor, type Addable, type Row } from '../tree';
  import { saveFlow, outcomeText, type SaveOutcome } from '../save';
  import { count } from '../words';
  import { Offsets } from '../text';
  import type { Session } from '../session.svelte';
  import type { Diagnostic, Edit, NodePath, OutlineNode, Schema } from '../types';
  import Tree from './Tree.svelte';
  import NodeForm from './NodeForm.svelte';
  import RawEditor from './RawEditor.svelte';
  import DiagList from './DiagList.svelte';
  import AddMenu from './AddMenu.svelte';
  import ConflictDialog from './ConflictDialog.svelte';
  import BackupsDialog from './BackupsDialog.svelte';
  import Components from './Components.svelte';
  import ComponentPage from './ComponentPage.svelte';
  import DocDialog from './DocDialog.svelte';
  import { componentKey, components, devicesOf, GUIDED, mergeLayers, newComponentText, propOf, str, type CatalogueEntry, type Component } from '../builder';
  import { BuilderData, layersOf } from '../builder.svelte';
  import { checklist, type Action, type Marks as CheckMarks } from '../checklist';
  import { pickerFor, socketFacts, type PickContext } from '../pickers';
  import type { FormField } from '../form';
  import type { BoardResources, BoardSummary, ChipInfo, ChipPins } from '../types';
  import { chipOf, chipPicker, draftPinUses, isBasedOn, pinPicker, pinUses } from '../boardpins';
  import ChipFacts from './ChipFacts.svelte';

  let { session, nav, id }: { session: Session; nav: Nav; id: string } = $props();

  // svelte-ignore state_referenced_locally
  const draft = new Draft(session.api, id);
  // svelte-ignore state_referenced_locally
  void draft.open(session.takeSeed(id));
  let schema = $state.raw<Schema | null>(null);
  let schemaError = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  session.schema(schemaKindOf(id)).then(
    (s) => (schema = s),
    (e) => (schemaError = asSetupError(e).message),
  );

  // svelte-ignore state_referenced_locally
  const builderOn = kindOf(id) === 'printer';
  let view = $state<'components' | 'tree' | 'raw'>(builderOn ? 'components' : 'tree');
  /** The component whose page is open in the Components view. */
  let compKey = $state<string | null>(null);
  let docRef = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  const bdata = builderOn ? new BuilderData(session) : null;
  let selected = $state<NodePath | null>(null);
  let expanded = $state(new Set<string>());
  let focusField = $state<{ id: string } | null>(null);
  let reveal = $state<{ line: number; col: number } | null>(null);
  let message = $state<{ text: string; tone: 'ok' | 'warn' | 'fault' } | null>(null);
  let actionError = $state<string | null>(null);
  let conflict = $state<{ mine: string; theirs: string; resolve: (c: 'mine' | 'theirs' | 'cancel') => void } | null>(null);
  let backups = $state(false);
  let saving = $state(false);

  const info = $derived(draft.info ?? session.info(id));
  const kind = $derived(kindOf(id));
  const readOnly = $derived(info ? !info.writable : kind === 'template');
  const exists = $derived(draft.baseHash !== null);
  const placed = $derived(draft.placed);
  const marks = $derived(marksOf(placed));
  const rowList = $derived(treeRows(draft.nodes, schema, expanded, marks));
  const selNode = $derived(selected ? nodeAt(draft.nodes, selected) : null);
  const selChain = $derived(selected ? chainOf(draft.nodes, selected) : []);
  const selSchema = $derived(schemaNodeFor(schema, selChain));
  const selPlaced = $derived(selected ? placed.filter((p) => p.path && p.path.length >= selected!.length && samePath(p.path.slice(0, selected!.length), selected) && (p.path.length === selected!.length || isValueChild(schema, chainOf(draft.nodes, p.path)))) : []);
  const topAdd = $derived(addable(schema, draft.nodes, []));
  const childAdd = $derived(selected && selNode ? addable(schema, draft.nodes, selected) : []);
  const siblings = $derived(selected ? (selected.length > 1 ? (nodeAt(draft.nodes, selected.slice(0, -1))?.children ?? []) : (draft.nodes ?? [])) : []);
  const treeOff = $derived(!draft.nodes || readOnly);
  // The raw view follows the node picked in the tree (wide screens).
  const show = $derived.by(() => {
    if (!selNode || view !== 'tree' || !draft.current) return null;
    return { index: new Offsets(draft.outlineText).index(selNode.span.start) };
  });
  // The printer builder: the config merged with its includes, its
  // components, the boards of its devices, the checklist.
  const includeNames = $derived((draft.nodes ?? []).filter((n) => n.name === 'include' && typeof n.args[0]?.value === 'string').map((n) => n.args[0].value as string));
  const merged = $derived(bdata && draft.nodes ? mergeLayers(schema, layersOf(draft.nodes, bdata.includes)) : []);
  const deviceBoards = $derived.by(() => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- built and returned in one go
    const m = new Map<string, BoardResources | null>();
    for (const d of devicesOf(merged)) m.set(d.name, d.board ? (bdata?.boards.get(d.board) ?? null) : null);
    return m;
  });
  $effect(() => {
    if (!bdata) return;
    bdata.sync(
      includeNames,
      devicesOf(merged)
        .map((d) => d.board)
        .filter((b): b is string => !!b),
    );
  });
  const topMarks = $derived.by(() => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- built and returned in one go
    const m = new Map<number, CheckMarks>();
    for (const p of placed) {
      if (!p.path) continue;
      const cur = m.get(p.path[0]) ?? { errors: 0, warnings: 0, message: null };
      if (p.diag.severity === 'error') {
        if (!cur.errors) cur.message = p.diag.message;
        cur.errors++;
      } else {
        cur.warnings++;
        cur.message ??= p.diag.message;
      }
      m.set(p.path[0], cur);
    }
    return m;
  });
  const comps = $derived(components(merged, topMarks));
  const bctx = $derived({ merged, boards: deviceBoards });
  const items = $derived(bdata ? checklist(bctx, topMarks, { formatVersion: merged.some((m) => m.name === 'format-version'), text: draft.outlineText, nodes: draft.nodes }) : []);
  const includeErrors = $derived(bdata ? [...bdata.includes].filter(([, v]) => 'error' in v).map(([k, v]) => `${k}: ${'error' in v ? v.error : ''}`) : []);
  const boardFiles = $derived(session.files.filter((f) => f.kind === 'board').map((f) => ({ id: f.id.slice('board:'.length), title: f.title ?? null })));
  function pickIn(self: string | null) {
    const ctx: PickContext = { merged, boards: deviceBoards, boardFiles, self };
    return (chain: string[]) => (f: FormField) => pickerFor(f.field, chain, ctx);
  }
  // The board editor: the chip's facts (`setup.chips`, `setup.chip_pins`),
  // the pins' users (the daemon's summary when it is of the current text,
  // else the draft's own, with a based-on file's base users from the last
  // summary that loaded), the pin and chip pickers.
  // svelte-ignore state_referenced_locally
  const boardOn = kindOf(id) === 'board';
  let chipList = $state.raw<ChipInfo[]>([]);
  let chipTable = $state.raw<ChipPins | null>(null);
  // svelte-ignore state_referenced_locally
  if (boardOn) session.chips().then((c) => (chipList = c), () => {});
  const boardSum = $derived(boardOn ? (draft.summary?.board ?? null) : null);
  const freshSum = $derived(draft.loads && draft.validatedText === draft.text ? boardSum : null);
  const chipName = $derived(boardOn ? (chipOf(draft.nodes) ?? boardSum?.chip ?? null) : null);
  const chipInfo = $derived(chipName ? (chipList.find((c) => c.chip.toUpperCase() === chipName.toUpperCase()) ?? chipTable?.info ?? null) : null);
  $effect(() => {
    const c = chipName;
    if (!c) {
      chipTable = null;
      return;
    }
    let live = true;
    session.chipPins(c).then(
      (p) => live && (chipTable = p),
      () => live && (chipTable = null),
    );
    return () => {
      live = false;
    };
  });
  // The last summary of a text that loaded: a based-on file's base users
  // while the draft does not load.
  let lastSum = $state.raw<BoardSummary | null>(null);
  $effect(() => {
    if (freshSum) lastSum = freshSum;
  });
  const pinUseView = $derived(boardOn ? pinUses(draftPinUses(draft.nodes, schema), freshSum, { basedOn: isBasedOn(draft.nodes), last: lastSum }) : null);
  function boardPick(path: NodePath) {
    const chain: OutlineNode[] = [];
    for (let i = 1; i <= path.length; i++) {
      const n = nodeAt(draft.nodes, path.slice(0, i));
      if (n) chain.push(n);
    }
    return (f: FormField) => {
      if (!chain.length || !pinUseView) return null;
      if (f.field.type.split('|').includes('pin')) return pinPicker({ chain, field: f.field.name, value: f.text, chip: chipTable, uses: pinUseView.uses, partial: pinUseView.partial });
      if (chain.length === 1 && chain[0].name === 'mcu' && f.where === 'arg' && f.index === 0) return chipPicker(chipList);
      return null;
    };
  }
  const openComp = $derived(compKey ? (comps.find((c) => componentKey(c.name, c.arg) === compKey) ?? null) : null);
  const openEntry = $derived(openComp ? (merged.find((m) => componentKey(m.name, m.arg) === compKey) ?? null) : null);
  const openFacts = $derived.by(() => {
    if (!openEntry) return [];
    const n = openEntry.node;
    const vals = [...['motor', 'output', 'sensor', 'from'].map((k) => str(propOf(n, k))), str(n.children?.find((c) => c.name === 'endstop')?.args[0]?.value)];
    return vals.filter((v): v is string => !!v).map((v) => socketFacts({ merged, boards: deviceBoards }, v)).filter((f): f is { title: string; lines: string[] } => !!f);
  });
  // A component that went away (removed, renamed) closes its page.
  $effect(() => {
    if (compKey && draft.nodes && !openComp && !draft.busy) compKey = null;
  });

  function openComponent(c: Component) {
    if (c.guided || (c.from && !c.path)) {
      compKey = componentKey(c.name, c.arg);
      scrollTo({ top: 0 });
    } else if (c.path) {
      view = 'tree';
      selected = c.path;
    }
  }

  async function runAction(a: Action) {
    if (a.kind === 'open') {
      const c = comps.find((x) => componentKey(x.name, x.arg) === a.key);
      if (c) openComponent(c);
      return;
    }
    if (a.kind === 'text') {
      draft.setText(a.text);
      return;
    }
    const err = await run(a.edits);
    if (!err && a.open) {
      const c = comps.find((x) => componentKey(x.name, x.arg) === a.open);
      if (c) openComponent(c);
    }
  }

  async function addComponent(e: CatalogueEntry) {
    const at = (draft.nodes ?? []).length;
    const err = await run([{ op: 'add-node', parent: [], index: null, text: newComponentText(schema, e, bctx) }]);
    if (err) return;
    const n = draft.nodes?.[at];
    if (!n) return;
    const key = componentKey(n.name, typeof n.args[0]?.value === 'string' ? n.args[0].value : null);
    if (GUIDED.has(n.name)) {
      compKey = key;
      scrollTo({ top: 0 });
    } else {
      view = 'tree';
      selected = [at];
    }
  }

  async function removeComponent() {
    if (!openComp?.path) return;
    const a = await ask({
      title: `Remove ${openComp.title}?`,
      body: 'It goes from the draft with its parts. Revert brings it back until you save.',
      choices: [
        { label: 'Cancel', value: 'no' },
        { label: 'Remove', value: 'yes', tone: 'danger' },
      ],
      cancel: 'no',
    });
    if (a !== 'yes') return;
    const p = openComp.path;
    compKey = null;
    void run([{ op: 'remove-node', node: p }]);
  }

  const otherFileErrors = $derived(draft.diagnostics.filter((d) => d.file !== id && d.severity === 'error').length);

  // Keep a selection that no longer exists from pointing at nothing.
  $effect(() => {
    if (selected && draft.nodes && !nodeAt(draft.nodes, selected)) selected = null;
  });

  // Unsaved draft: asked before leaving the file and before the page goes.
  $effect(() => {
    if (!draft.dirty) {
      nav.setGuard(null);
      return;
    }
    nav.setGuard(async () => {
      const a = await ask({
        title: `Leave ${fileLabel(id, info)} with unsaved changes?`,
        body: 'The draft stays in this browser tab and comes back when you open the file again; it is not written to the daemon until you save.',
        choices: [
          { label: 'Stay', value: 'stay', tone: 'primary' },
          { label: 'Discard the draft', value: 'discard', tone: 'danger' },
          { label: 'Leave, keep the draft', value: 'leave' },
        ],
        cancel: 'stay',
      });
      if (a === 'discard') draft.revert();
      return a !== 'stay';
    });
    const unload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
    };
    addEventListener('beforeunload', unload);
    return () => removeEventListener('beforeunload', unload);
  });
  onDestroy(() => {
    nav.setGuard(null);
    draft.stop();
  });

  function select(r: Row) {
    if (r.value) {
      selected = r.path.slice(0, -1);
      focusField = { id: `value:${r.node.name}` };
    } else {
      selected = r.path;
      focusField = null;
    }
  }

  function toggle(r: Row, open?: boolean) {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- replaced whole, never mutated in place
    const s = new Set(expanded);
    const want = open ?? !s.has(r.key);
    if (want) s.add(r.key);
    else s.delete(r.key);
    expanded = s;
  }

  function expandTo(path: NodePath) {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- replaced whole, never mutated in place
    const s = new Set(expanded);
    for (let i = 1; i < path.length; i++) s.add(pathKey(path.slice(0, i)));
    expanded = s;
  }

  async function run(edits: Edit[], then?: () => NodePath | null): Promise<string | null> {
    actionError = null;
    try {
      await draft.edit(edits);
      if (then) {
        const p = then();
        selected = p;
        if (p) expandTo(p);
      }
      return null;
    } catch (e) {
      actionError = asSetupError(e).message;
      return actionError;
    }
  }

  function add(parent: NodePath, a: Addable) {
    const at = appendedPath(draft.nodes, parent);
    const isValue = a.kind === 'value';
    void run([{ op: 'add-node', parent, index: null, text: a.text }], () => {
      if (isValue) {
        focusField = { id: `value:${a.name}` };
        return parent;
      }
      if (parent.length) expandTo([...parent, 0]);
      return at;
    });
  }

  function duplicate() {
    if (!selected) return;
    const t = duplicateText(draft.outlineText, draft.nodes, selected);
    if (!t) return;
    const p = selected;
    const idx = p[p.length - 1] + 1;
    void run([{ op: 'add-node', parent: p.slice(0, -1), index: idx, text: t }], () => [...p.slice(0, -1), idx]);
  }

  async function remove() {
    if (!selected || !selNode) return;
    const p = selected;
    const label = `${selNode.name}${selNode.args[0] ? ` ${JSON.stringify(selNode.args[0].value)}` : ''}`;
    const a = await ask({
      title: `Remove ${label}?`,
      body: 'It goes from the draft (with its children). Revert or the raw view’s undo bring it back until you save.',
      choices: [
        { label: 'Cancel', value: 'no' },
        { label: 'Remove', value: 'yes', tone: 'danger' },
      ],
      cancel: 'no',
    });
    if (a !== 'yes') return;
    void run([{ op: 'remove-node', node: p }], () => (p[p.length - 1] > 0 ? [...p.slice(0, -1), p[p.length - 1] - 1] : p.length > 1 ? p.slice(0, -1) : null));
  }

  function move(d: -1 | 1) {
    if (!selected) return;
    const p = selected;
    const i = p[p.length - 1];
    const to = i + d;
    if (to < 0 || to >= siblings.length) return;
    void run([{ op: 'move-node', node: p, to_parent: p.slice(0, -1), index: to }], () => [...p.slice(0, -1), to]);
  }

  function pickDiag(d: Diagnostic) {
    if (d.line === null) return;
    const p = placed.find((x) => x.diag === d);
    if (view === 'tree' && p?.path && draft.nodes) {
      const chain = chainOf(draft.nodes, p.path);
      if (isValueChild(schema, chain)) {
        selected = p.path.slice(0, -1);
        focusField = { id: `value:${chain[chain.length - 1]}` };
      } else selected = p.path;
      expandTo(p.path);
    }
    reveal = { line: d.line, col: d.col ?? 1 };
  }

  async function save(apply: boolean) {
    message = null;
    saving = true;
    let o: SaveOutcome;
    try {
      o = await saveFlow(
        {
          draft,
          summary: session.state?.summary,
          ask,
          conflict: (mine, theirs) => new Promise((resolve) => (conflict = { mine, theirs, resolve })),
          reload: () => session.api.reload(),
        },
        apply,
      );
    } finally {
      saving = false;
    }
    message = outcomeText(o);
    if (o.kind !== 'cancelled') void session.refresh();
  }

  async function revert() {
    const a = await ask({
      title: 'Revert the draft?',
      body: `Your changes since ${exists ? 'the file was read' : 'the draft was started'} are dropped.`,
      choices: [
        { label: 'Cancel', value: 'no' },
        { label: 'Revert', value: 'yes', tone: 'danger' },
      ],
      cancel: 'no',
    });
    if (a === 'yes') {
      draft.revert();
      message = null;
    }
  }

  function expandAll() {
    expanded = new Set(parentKeys(draft.nodes));
  }
</script>

<div class="editor" data-testid="editor" data-file={id}>
  <div class="toolbar">
    <div class="title">
      <b class="mono">{fileLabel(id, info)}</b>
      {#if readOnly}<span class="tag" title="Shipped with Kiseki">read-only</span>{:else if kind === 'board'}<span class="tag accent">yours</span>{/if}
      {#if !exists && !readOnly}<span class="tag warn">new file</span>{/if}
      {#if draft.dirty}<span class="tag warn" data-testid="dirty">draft, not saved</span>{/if}
      {#if draft.validating}<span class="tag" data-testid="checking">checking…</span>
      {:else if draft.validateError}<span class="tag fault" title={draft.validateError}>not checked</span>
      {:else}
        {#if draft.errors}<span class="tag fault" data-testid="error-count">{count(draft.errors, 'error')}</span>{/if}
        {#if draft.warnings}<span class="tag warn">{count(draft.warnings, 'warning')}</span>{/if}
        {#if !draft.errors && draft.loads}<span class="tag ok" data-testid="valid">{kind === 'board' ? 'valid' : 'loads'}</span>{/if}
      {/if}
    </div>
    <span class="sp"></span>
    <div class="seg" role="group" aria-label="View">
      {#if builderOn}<button aria-pressed={view === 'components'} onclick={() => (view = 'components')} data-testid="view-components">Components</button>{/if}
      <button aria-pressed={view === 'tree'} onclick={() => (view = 'tree')} data-testid="view-tree">Tree</button>
      <button aria-pressed={view === 'raw'} onclick={() => (view = 'raw')} data-testid="view-raw">Raw KDL</button>
    </div>
    {#if !readOnly}
      <button class="btn sm" onclick={() => (backups = true)} disabled={!exists} data-testid="backups">Backups</button>
      <button class="btn sm" onclick={revert} disabled={!draft.dirty || saving} data-testid="revert">Revert</button>
      <button class="btn sm" onclick={() => save(false)} disabled={!draft.loaded || saving || draft.busy || (!draft.dirty && exists)} data-testid="save">Save</button>
      <button class="btn sm primary" onclick={() => save(true)} disabled={!draft.loaded || saving || draft.busy} data-testid="save-apply">Save and apply</button>
    {:else if kind === 'template'}
      <a class="btn sm" href="#/">Use from Home</a>
    {/if}
  </div>
  {#if info?.path}<p class="path small dim">{info.path}{#if kind === 'board' && info.shadows}: hides the shipped board of the same id{/if}</p>{/if}
  {#if boardOn && draft.loaded}
    <p class="board-sum small" data-testid="board-summary">
      <span class="mono">{chipName ?? 'no chip yet'}</span>
      {#if chipInfo}<span>target <span class="mono">{chipInfo.rust_target}</span></span>{:else if chipName}<span class="warn-text">no firmware is built for this chip</span>{/if}
      {#if freshSum}<span>board hash <span class="mono" title={freshSum.hash} data-testid="board-hash">{freshSum.hash.slice(0, 4)}…{freshSum.hash.slice(-2)}</span></span>{:else}<span class="dim">board hash once it loads</span>{/if}
      {#each freshSum?.bases ?? [] as b (b.path)}<span data-testid="board-base" title={b.path}>based on <span class="mono">{b.id}</span> <span class="dim">({b.path})</span>{#if b.shadows.length}<span class="warn-text"> in place of {b.shadows.join(', ')}</span>{/if}</span>{/each}
      {#if draft.validating}<span class="dim">checking…</span>{:else if draft.errors}<span class="err-text">{count(draft.errors, 'error')}</span>{:else if draft.loads}<span class="ok-text">valid</span>{/if}
    </p>
  {/if}

  {#if message}<p class={`banner ${message.tone === 'ok' ? 'ok' : message.tone === 'fault' ? 'fault' : ''}`} role="status" data-testid="save-message">{message.text}</p>{/if}
  {#if draft.restored}
    <p class="banner" role="status">
      Your unsaved draft from earlier in this tab is back.
      <button class="btn link sm" onclick={revert}>Revert to the file</button>
    </p>
  {/if}
  {#if draft.loadError}<p class="banner fault" role="alert">Cannot read the file: {draft.loadError}</p>{/if}
  {#if actionError}<p class="banner fault" role="alert">{actionError}</p>{/if}
  {#if schemaError}<p class="banner" role="status">No schema from the daemon ({schemaError}): the forms show the entries as written.</p>{/if}
  {#if otherFileErrors}<p class="banner fault" role="status">{count(otherFileErrors, 'error')} in other files the config reads: listed below.</p>{/if}

  {#if !draft.loaded && !draft.loadError}
    <p class="dim">Reading…</p>
  {:else if draft.loaded && view === 'components'}
    {#if draft.parseError}
      <div class="diag" role="alert" data-testid="parse-error">
        <b>The draft is not valid KDL</b>
        {#if draft.parseError.line}<span class="loc"> line {draft.parseError.line}:{draft.parseError.col ?? 1}</span>{/if}
        <div>{draft.parseError.message}</div>
        <div class="help">The components are off until it parses. Fix it in the raw view.</div>
        <button class="btn sm" onclick={() => {
          view = 'raw';
          if (draft.parseError?.line) reveal = { line: draft.parseError.line, col: draft.parseError.col ?? 1 };
        }}>Go to the raw view</button>
      </div>
    {:else if !draft.nodes}
      <p class="dim">Reading…</p>
    {:else if openComp && openEntry}
      <ComponentPage
        comp={openComp}
        entry={openEntry}
        own={openComp.path ? nodeAt(draft.nodes, openComp.path) : null}
        nodes={draft.nodes}
        text={draft.outlineText}
        includeText={openComp.from ? (() => {
          const v = bdata?.includes.get(openComp.from);
          return v && 'text' in v ? v.text : null;
        })() : null}
        {schema}
        {placed}
        facts={openFacts}
        readOnly={readOnly || draft.busy || !draft.current}
        pick={pickIn(`${openComp.name}${openComp.arg !== null ? ` ${openComp.arg}` : ''}`)}
        onedit={(e) => run(e)}
        onback={() => (compKey = null)}
        onremove={removeComponent}
        ondoc={(r) => (docRef = r)}
        ontree={(p) => {
          compKey = null;
          view = 'tree';
          selected = p;
          expandTo(p);
        }}
      />
    {:else}
      <Components {comps} {items} {schema} {merged} {readOnly} busy={draft.busy || !draft.current} {includeErrors} onopen={openComponent} onaction={runAction} onadd={addComponent} />
    {/if}
    {#if draft.diagnostics.length}
      <section class="card">
        <h3 class="dh">From the daemon's check</h3>
        <DiagList diagnostics={draft.diagnostics} file={id} onpick={(d) => {
          view = 'tree';
          pickDiag(d);
        }} />
      </section>
    {/if}
  {:else if draft.loaded}
    <div class="panes" class:raw-only={view === 'raw'}>
      {#if view === 'tree'}
        <section class="card tree-pane" aria-label="Tree">
          {#if draft.parseError}
            <div class="diag" role="alert" data-testid="parse-error">
              <b>The draft is not valid KDL</b>
              {#if draft.parseError.line}<span class="loc"> line {draft.parseError.line}:{draft.parseError.col ?? 1}</span>{/if}
              <div>{draft.parseError.message}</div>
              <div class="help">The tree and the forms are off until it parses. Fix it in the raw view.</div>
              <button class="btn sm" onclick={() => {
                view = 'raw';
                if (draft.parseError?.line) reveal = { line: draft.parseError.line, col: draft.parseError.col ?? 1 };
              }}>Go to the raw view</button>
            </div>
          {:else if draft.nodes && !draft.nodes.length}
            <p class="dim small">The file has no nodes yet. Add the first below, or type in the raw view.</p>
          {/if}
          {#if draft.nodes}
            <div class="tree-tools">
              <button class="btn link sm" onclick={expandAll}>Expand all</button>
              <button class="btn link sm" onclick={() => (expanded = new Set())}>Collapse all</button>
            </div>
            <Tree rows={rowList} selected={selected ? pathKey(selected) : null} onselect={select} ontoggle={toggle} />
          {/if}
          {#if !readOnly}
            <div class="add-top">
              <AddMenu label="Add top-level node" items={topAdd} disabled={treeOff || draft.busy} onpick={(a) => add([], a)} testid="add-top" />
            </div>
          {/if}
        </section>

        <section class="card form-pane" aria-label="Form">
          {#if draft.parseError}
            <p class="dim">The form is off while the draft does not parse.</p>
          {:else if selected && selNode}
            <div class="node-head">
              <h3 class="mono">{selNode.name}{#if selNode.args[0] && typeof selNode.args[0].value === 'string'}&nbsp;"{selNode.args[0].value}"{/if}</h3>
              {#if selSchema?.doc}<button class="btn link sm" onclick={() => (docRef = selSchema!.doc)} data-testid="doc-link">docs: {selSchema.doc}</button>{/if}
            </div>
            {#if !readOnly}
              <div class="node-tools">
                <AddMenu label="Add child" items={childAdd} disabled={treeOff || draft.busy} onpick={(a) => add(selected!, a)} testid="add-child" />
                <button class="btn sm" onclick={duplicate} disabled={treeOff || draft.busy} title="Duplicate" data-testid="duplicate"><CopyIcon class="size-3.5" aria-hidden="true" />Duplicate</button>
                <button class="btn sm" onclick={() => move(-1)} disabled={treeOff || draft.busy || selected[selected.length - 1] === 0} aria-label="Move up" title="Move up" data-testid="move-up"><ArrowUp class="size-3.5" aria-hidden="true" /></button>
                <button class="btn sm" onclick={() => move(1)} disabled={treeOff || draft.busy || selected[selected.length - 1] >= siblings.length - 1} aria-label="Move down" title="Move down" data-testid="move-down"><ArrowDown class="size-3.5" aria-hidden="true" /></button>
                <button class="btn sm danger" onclick={remove} disabled={treeOff || draft.busy} data-testid="remove"><TrashIcon class="size-3.5" aria-hidden="true" />Remove</button>
              </div>
            {/if}
            {#if boardOn && selected.length === 1 && selNode.name === 'mcu'}
              <ChipFacts chip={chipName ?? ''} info={chipInfo} pins={chipTable} summary={freshSum} />
            {/if}
            {#key pathKey(selected)}
              <NodeForm node={selNode} path={selected} schema={selSchema} placed={selPlaced} text={draft.outlineText} readOnly={readOnly || draft.busy || !draft.current} {focusField} pick={boardOn ? boardPick(selected) : builderOn ? pickIn(selected.length && draft.nodes?.[selected[0]] ? `${draft.nodes[selected[0]].name}${typeof draft.nodes[selected[0]].args[0]?.value === 'string' ? ` ${draft.nodes[selected[0]].args[0].value}` : ''}` : null)(selChain) : null} onedit={(e) => run(e)} />
            {/key}
          {:else}
            <p class="dim">Pick a node in the tree to see its form.</p>
          {/if}
          {#if draft.diagnostics.length}
            <h3 class="dh">From the daemon's check</h3>
            <DiagList diagnostics={draft.diagnostics} file={id} onpick={pickDiag} />
          {/if}
        </section>
      {/if}

      <section class="raw-pane" class:hidden-narrow={view === 'tree'} aria-label="Raw KDL">
        <RawEditor {show} text={draft.text} diagnostics={draft.validatedText === draft.text ? draft.diagnostics : []} file={id} {readOnly} onchange={(t) => draft.setText(t)} {reveal} label={`Raw KDL of ${fileLabel(id, info)}`} />
        {#if view === 'raw'}
          {#if draft.parseError}
            <div class="diag" role="alert">
              <span class="sev-error">error</span> <span class="loc">{draft.parseError.line ? `line ${draft.parseError.line}:${draft.parseError.col ?? 1}` : ''}</span>
              <div>{draft.parseError.message}</div>
            </div>
          {/if}
          <DiagList diagnostics={draft.diagnostics} file={id} onpick={pickDiag} />
        {/if}
      </section>
    </div>
  {/if}
</div>

{#if conflict}
  <ConflictDialog
    mine={conflict.mine}
    theirs={conflict.theirs}
    path={info?.path ?? id}
    onchoose={(c) => {
      const r = conflict!.resolve;
      conflict = null;
      r(c);
    }}
  />
{/if}
{#if docRef}
  <DocDialog ref={docRef} onclose={() => (docRef = null)} />
{/if}
{#if backups}
  <BackupsDialog
    api={session.api}
    {id}
    onclose={() => (backups = false)}
    onload={(t) => {
      backups = false;
      draft.replace(t);
      message = { text: 'A backup is the draft now: save to write it.', tone: 'warn' };
    }}
  />
{/if}

<style>
  .editor {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }
  .title {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    min-width: 0;
  }
  .title b {
    font-size: var(--f-md);
    overflow-wrap: anywhere;
  }
  .sp {
    flex: 1;
  }
  .path {
    margin: -4px 0 0;
    overflow-wrap: anywhere;
  }
  .board-sum {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    margin: 0;
    color: var(--text-2);
  }
  .err-text {
    color: var(--danger-text);
  }
  .ok-text {
    color: color-mix(in srgb, var(--ok) var(--tone-ink), var(--text));
  }
  .warn-text {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .banner {
    margin: 0;
  }
  .panes {
    display: grid;
    grid-template-columns: minmax(240px, 300px) minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--s3);
    align-items: start;
  }
  .panes.raw-only {
    grid-template-columns: minmax(0, 1fr);
  }
  .tree-pane {
    padding: var(--s2);
    max-height: calc(100vh - 170px);
    overflow: auto;
    position: sticky;
    top: calc(var(--bar-h) + 12px);
  }
  .tree-tools {
    display: flex;
    gap: 2px;
    justify-content: flex-end;
    margin-bottom: 2px;
  }
  .add-top {
    margin-top: var(--s2);
  }
  .form-pane {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .node-head {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 10px;
    align-items: baseline;
  }
  .node-head h3 {
    margin: 0;
    font-size: var(--f-md);
  }
  .node-tools {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .dh {
    margin: var(--s3) 0 0;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .raw-pane {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    position: sticky;
    top: calc(var(--bar-h) + 12px);
    height: calc(100vh - 170px);
    min-height: 320px;
  }
  .panes.raw-only .raw-pane {
    position: static;
    height: auto;
  }
  .panes.raw-only .raw-pane > :global(.raw) {
    height: calc(100vh - 260px);
  }
  .diag .help {
    margin: 4px 0 6px;
  }
  @media (max-width: 1279px) {
    .panes {
      grid-template-columns: minmax(220px, 280px) minmax(0, 1fr);
    }
    .hidden-narrow {
      display: none;
    }
  }
  @media (max-width: 760px) {
    .panes {
      grid-template-columns: minmax(0, 1fr);
    }
    .tree-pane {
      position: static;
      max-height: 45vh;
    }
  }
</style>
