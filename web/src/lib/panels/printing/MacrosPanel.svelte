<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Macros (docs/proposals/web-ui-proposal.md section 6). The config's
  // visible macros (`macros.list`) as buttons by `group` (each group in
  // its colour); one without parameters runs on a click, one with
  // parameters opens its form: a field per parameter by type (numbers
  // read by numbers.ts within the parameter's min and max, true/false,
  // text), its default as the placeholder, required ones marked; Run
  // sends the console line `macroLine` builds (one `gcode.run`). During
  // a job a macro still runs, every line it yields through the job's
  // allow-list (said in a line). Advanced: the hidden macros too, each
  // macro's and parameter's description, the call line shown before it
  // is sent.
  import { onDestroy } from 'svelte';
  import PlayIcon from '@lucide/svelte/icons/play';
  // A macro with parameters opens its form: marked with an icon, not "…"
  // (which reads as a cut name).
  import SlidersIcon from '@lucide/svelte/icons/sliders-horizontal';
  import { macroLine, reasons, stateWhy } from '../../control/controls';
  import { MacrosModel } from '../../control/macros.svelte';
  import Aside from '../Aside.svelte';
  import LockLine from './LockLine.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, MacroInfo, Summary } from '../../api/types';

  let { app, objs, view }: PanelProps = $props();
  const uid = $props.id();
  // svelte-ignore state_referenced_locally
  const model = new MacrosModel(app);
  model.start();
  onDestroy(() => model.stop());

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const blocked = $derived(stateWhy(app));
  const why = $derived(reasons(blocked, summary).macro);
  const inJob = $derived(summary === 'printing' || summary === 'paused');
  const lockId = $derived(`${uid}-lock`);

  const shown = $derived(model.macros.filter((m) => m.visible || view === 'advanced'));
  /** Groups in the order the config first names them; ungrouped last;
   *  hidden macros (advanced) in a group of their own. */
  const groups = $derived.by(() => {
    const out: { name: string; color: string; macros: MacroInfo[] }[] = [];
    const add = (name: string, m: MacroInfo) => {
      let g = out.find((x) => x.name === name);
      if (!g) out.push((g = { name, color: '', macros: [] }));
      g.macros.push(m);
    };
    for (const m of shown) if (m.visible && m.group) add(m.group, m);
    for (const m of shown) if (m.visible && !m.group) add('', m);
    for (const m of shown) if (!m.visible) add('\u0000hidden', m);
    return out.map((g, i) => ({ ...g, color: g.name === '\u0000hidden' ? 'var(--text-3)' : `var(--ser-${i % 8})` }));
  });
  const groupLabel = (n: string) => (n === '\u0000hidden' ? 'Hidden' : n || (groups.length > 1 ? 'Other' : ''));

  /** The macro whose form is open, and its typed values. */
  let open = $state<string | null>(null);
  let values = $state<Record<string, string>>({});
  const openMacro = $derived(open === null ? null : (model.macros.find((m) => m.name === open) ?? null));
  const built = $derived(openMacro ? macroLine(openMacro, values) : null);
  const builtWhy = $derived(built && 'error' in built ? built.error : null);

  function click(m: MacroInfo) {
    if (why) return;
    if (m.params.length === 0) {
      void model.run(m, {});
      return;
    }
    if (open === m.name) {
      open = null;
      return;
    }
    open = m.name;
    values = Object.fromEntries(m.params.map((p) => [p.name, '']));
  }
  function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!openMacro || why || builtWhy) return;
    void model.run(openMacro, values);
    open = null;
  }
</script>

<Aside><span>{model.macros.filter((m) => m.visible).length} macros{view === 'advanced' && model.macros.some((m) => !m.visible) ? ` · ${model.macros.filter((m) => !m.visible).length} hidden` : ''}</span></Aside>

<div class="pp macros">
  <LockLine reason={why} id={lockId} testid="macros-lock" />
  {#if inJob && !why}<p class="hint" data-testid="macros-job" title="Each line a macro runs during the job goes through the job's allow-list: one that moves or waits is refused at that line.">During a job, a macro stops at a move or wait (allow-list).</p>{/if}

  {#if !shown.length}
    <p class="hint" data-testid="macros-none">{model.macros.length ? 'No visible macros (the advanced view shows the hidden ones).' : 'No macros in the config.'}</p>
  {/if}

  <div class="groups">
    {#each groups as g (g.name)}
      <section class="grp" style:--g={g.color} data-testid="macro-group" data-group={groupLabel(g.name)}>
        {#if groupLabel(g.name)}<h3 class="lbl gl"><i aria-hidden="true"></i>{groupLabel(g.name)}</h3>{/if}
        <div class="btns">
          {#each g.macros as m (m.name)}
            <button
              class="mbtn"
              class:hid={!m.visible}
              aria-expanded={m.params.length ? open === m.name : undefined}
              disabled={why !== null}
              aria-describedby={why ? lockId : undefined}
              title={why ?? (m.description || (m.params.length ? `${m.name}: set its parameters` : `Run ${m.name}`))}
              onclick={() => click(m)}
              data-testid={`macro-${m.name}`}
              >{m.name}{#if m.params.length}<SlidersIcon class="pmark" aria-label="has parameters" />{/if}</button
            >
          {/each}
        </div>
      </section>
    {/each}
  </div>

  {#if openMacro}
    {@const m = openMacro}
    <form class="form" onsubmit={submit} aria-label={`${m.name} parameters`} data-testid="macro-form">
      <div class="row">
        <b class="fname">{m.name}</b>
        {#if m.plugin}<span class="hint">plugin {m.plugin}</span>{/if}
      </div>
      {#if view === 'advanced' && m.description}<p class="hint">{m.description}</p>{/if}
      <div class="fields">
        {#each m.params as p (p.name)}
          <label class="fld">
            <span class="lbl">{p.name}{#if p.required}<span class="req" title="Required">*</span>{/if}{#if p.type === 'number' && (p.min != null || p.max != null)}<span class="rng">{p.min ?? '…'}–{p.max ?? '…'}</span>{/if}</span>
            {#if p.type === 'bool'}
              <div class="seg" role="radiogroup" aria-label={p.name}>
                {#each [['', `default${p.default != null ? ` (${p.default})` : ''}`], ['true', 'true'], ['false', 'false']] as [v, label] (v)}
                  <button type="button" role="radio" aria-checked={(values[p.name] ?? '') === v} onclick={() => (values[p.name] = v)} data-testid={`param-${p.name}-${v || 'default'}`}>{label}</button>
                {/each}
              </div>
            {:else}
              <input
                class="field"
                type="text"
                inputmode={p.type === 'number' ? 'decimal' : 'text'}
                placeholder={p.default ?? (p.required ? 'required' : '')}
                bind:value={values[p.name]}
                aria-invalid={builtWhy !== null && builtWhy.startsWith(`${p.name}`)}
                autocomplete="off"
                spellcheck="false"
                data-testid={`param-${p.name}`}
              />
            {/if}
            {#if view === 'advanced' && p.description}<small class="hint">{p.description}</small>{/if}
          </label>
        {/each}
      </div>
      {#if builtWhy}<p class="fielderr" id={`${uid}-err`} data-testid="macro-error">{builtWhy}</p>{/if}
      {#if view === 'advanced' && built && 'line' in built}<p class="line m" data-testid="macro-line"><span class="lbl">Sends</span> {built.line}</p>{/if}
      <div class="row">
        <button class="btn sm primary" type="submit" disabled={why !== null || builtWhy !== null} aria-describedby={why ? lockId : builtWhy ? `${uid}-err` : undefined} data-testid="macro-run"><PlayIcon aria-hidden="true" />Run {m.name}</button>
        <button class="btn sm ghost" type="button" onclick={() => (open = null)}>Close</button>
      </div>
    </form>
  {/if}
</div>

<style>
  :global(.pmark) {
    width: 12px;
    height: 12px;
    margin-left: 4px;
    flex: none;
  }
  .macros {
    gap: var(--s2);
    overflow-y: auto;
  }
  .groups {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .grp {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .gl {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .gl i {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    background: var(--g);
  }
  .btns {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .mbtn {
    height: var(--control-h);
    padding: 0 10px;
    border-radius: var(--radius-control);
    border: 1px solid color-mix(in srgb, var(--g) 40%, var(--border));
    border-left: 3px solid var(--g);
    background: var(--surface-2);
    color: var(--text);
    font: 500 12.5px var(--font);
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 0 1 auto;
    max-width: 100%;
    min-width: 0;
  }
  .mbtn:hover:not(:disabled) {
    background: color-mix(in srgb, var(--g) 14%, var(--surface-2));
  }
  .mbtn[aria-expanded='true'] {
    background: color-mix(in srgb, var(--g) 20%, var(--surface-2));
    border-color: var(--g);
  }
  .mbtn.hid {
    font-style: italic;
    color: var(--text-2);
  }
  .mbtn:disabled {
    color: var(--text-3);
    border-style: dashed;
    cursor: not-allowed;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: var(--surface-2);
  }
  .fname {
    font-family: var(--mono);
    font-size: 13px;
  }
  .fields {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(9rem, 1fr));
    gap: 8px 12px;
  }
  .fld {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .fld .field {
    height: 30px;
  }
  .req {
    color: var(--fault);
    margin-left: 2px;
  }
  .rng {
    margin-left: 6px;
    text-transform: none;
    letter-spacing: 0;
    font-family: var(--mono);
  }
  .seg button {
    height: 30px;
  }
  .line {
    font-size: 12.5px;
    overflow-wrap: anywhere;
    color: var(--accent-text);
  }
</style>
