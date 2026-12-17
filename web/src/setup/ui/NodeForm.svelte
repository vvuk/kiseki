<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The form of one node: a typed field per schema argument, property and
     value child (default as placeholder, unit, help), the entries the
     schema does not know as raw values, and the node's diagnostics at the
     field they point at. A field is written when it is left (or Enter, or a
     choice in a list); an empty optional field is taken out of the file. -->
<script lang="ts">
  import { editFor, formFields, placeholderOf, type FormField } from '../form';
  import { Offsets } from '../text';
  import { pathKey, type Placed } from '../tree';
  import type { Edit, NodePath, OutlineNode, SchemaNode } from '../types';
  import type { Picker as PickerSpec } from '../pickers';
  import Picker from './Picker.svelte';

  let {
    node,
    path,
    schema,
    placed,
    text,
    readOnly,
    focusField = null,
    pick = null,
    hide = [],
    onedit,
  }: {
    node: OutlineNode;
    path: NodePath;
    schema: SchemaNode | null;
    /** This node's diagnostics (and its value children's). */
    placed: Placed[];
    /** The text the outline is of (for the spans). */
    text: string;
    readOnly: boolean;
    focusField?: { id: string } | null;
    /** The picker of a field (socket, pin, reference), or null. */
    pick?: ((f: FormField) => PickerSpec | null) | null;
    /** Fields not shown (`value:homing` when its part is shown apart). */
    hide?: string[];
    /** Send the edits of one field; resolves to an error message or null. */
    onedit: (e: Edit[]) => Promise<string | null>;
  } = $props();

  const fields = $derived(formFields(schema, node, path, text).filter((f) => !hide.includes(f.id)));
  const o = $derived(new Offsets(text));
  let errors = $state<Record<string, string>>({});
  let host: HTMLDivElement;
  const uid = `f${Math.random().toString(36).slice(2, 8)}`;

  /** Each diagnostic at the field whose entry holds it; the rest on the node. */
  const byField = $derived.by(() => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- built and returned in one go
    const m = new Map<string, Placed[]>();
    const rest: Placed[] = [];
    for (const p of placed) {
      const b = p.index === null ? null : o.byte(p.index);
      const f = b === null ? null : fields.find((x) => x.span && b >= x.span.start && b < Math.max(x.span.end, x.span.start + 1));
      if (f) m.set(f.id, [...(m.get(f.id) ?? []), p]);
      else rest.push(p);
    }
    return { m, rest };
  });

  $effect(() => {
    const f = focusField;
    if (!f) return;
    queueMicrotask(() => host?.querySelector<HTMLElement>(`[data-field="${f.id}"]`)?.focus());
  });

  async function commit(f: FormField, value: string) {
    const r = editFor(f, value, path);
    if ('none' in r) {
      errors = { ...errors, [f.id]: '' };
      return;
    }
    if ('error' in r) {
      errors = { ...errors, [f.id]: r.error };
      return;
    }
    const err = await onedit(r.edits);
    errors = { ...errors, [f.id]: err ?? '' };
  }

  function enumOptions(f: FormField): string[] {
    const e = f.field.enum ?? [];
    return f.text && !e.includes(f.text) ? [...e, f.text] : e;
  }
</script>

<div class="form" bind:this={host} data-testid="node-form" data-path={pathKey(path)}>
  {#if schema?.help}<p class="help">{schema.help}</p>{/if}
  {#if !schema}
    <p class="help">Not in the schema: the fields below are the node's entries as written. The daemon's check says whether the node is allowed here.</p>
  {/if}
  {#each byField.rest as p, i (i)}
    <div class="diag" class:warning={p.diag.severity === 'warning'} role="note">
      <span class={`sev-${p.diag.severity}`}>{p.diag.severity}</span>
      {#if p.diag.line}<span class="loc">line {p.diag.line}{p.diag.col ? `:${p.diag.col}` : ''}</span>{/if}
      <div>{p.diag.message}</div>
      {#if p.diag.help}<div class="help">help: {p.diag.help}</div>{/if}
    </div>
  {/each}
  {#each fields as f (f.id)}
    {@const fid = `${uid}-${f.id}`}
    {@const diags = byField.m.get(f.id) ?? []}
    {@const bad = !!errors[f.id] || diags.some((d) => d.diag.severity === 'error')}
    <div class="field" class:unknown={f.unknown}>
      <label for={fid}>{f.label}{#if f.field.required}<span class="req" title="Required"> *</span>{/if}</label>
      <div class="input">
        {#if f.input === 'bool'}
          <select id={fid} data-field={f.id} disabled={readOnly} aria-invalid={bad} onchange={(e) => commit(f, e.currentTarget.value)} value={f.present ? f.text : ''}>
            <option value="">{f.field.default !== undefined ? `(default: ${f.field.default ? 'true' : 'false'})` : '(not set)'}</option>
            <option value="true">#true</option>
            <option value="false">#false</option>
          </select>
        {:else if f.input === 'enum'}
          <select id={fid} data-field={f.id} disabled={readOnly} aria-invalid={bad} onchange={(e) => commit(f, e.currentTarget.value)} value={f.present ? f.text : ''}>
            <option value="">{f.field.default !== undefined && f.field.default !== null ? `(default: ${f.field.default})` : '(not set)'}</option>
            {#each enumOptions(f) as v (v)}<option value={v}>{v}</option>{/each}
          </select>
        {:else if f.input === 'multiline'}
          <textarea id={fid} data-field={f.id} rows="8" readonly={readOnly} aria-invalid={bad} onchange={(e) => commit(f, e.currentTarget.value)} value={f.text} spellcheck="false"></textarea>
        {:else}
          <input
            id={fid}
            data-field={f.id}
            class:mono={f.input === 'raw' || f.field.type === 'socket' || f.field.type === 'pin'}
            list={f.input === 'union' && f.field.enum?.length ? `${fid}-list` : undefined}
            inputmode={f.input === 'number' ? 'decimal' : undefined}
            readonly={readOnly}
            aria-invalid={bad}
            placeholder={placeholderOf(f.field)}
            value={f.text}
            autocomplete="off"
            spellcheck="false"
            onchange={(e) => commit(f, e.currentTarget.value)}
            onkeydown={(e) => {
              if (e.key === 'Enter') e.currentTarget.blur();
            }}
          />
          {#if f.input === 'union' && f.field.enum?.length}
            <datalist id={`${fid}-list`}>{#each f.field.enum as v (v)}<option value={v}></option>{/each}</datalist>
          {/if}
          {#if f.field.unit}<span class="unit">{f.field.unit}</span>{/if}
        {/if}
      </div>
      {#if pick && f.input !== 'multiline'}
        {@const p = pick(f)}
        {#if p}<Picker picker={p} value={f.text} disabled={readOnly} onpick={(v) => commit(f, v)} />{/if}
      {/if}
      {#if errors[f.id]}<div class="h err" role="alert">{errors[f.id]}</div>{/if}
      {#each diags as p, i (i)}
        <div class={`h ${p.diag.severity === 'error' ? 'err' : 'warn'}`}>{p.diag.message}{p.diag.help ? ` (help: ${p.diag.help})` : ''}</div>
      {/each}
      {#if f.field.help}<div class="h">{f.field.help}</div>{/if}
    </div>
  {:else}
    <p class="help">This node has no fields: its children are in the tree.</p>
  {/each}
</div>

<style>
  .form {
    display: flex;
    flex-direction: column;
  }
  .help {
    margin: 0 0 var(--s2);
    color: var(--text-2);
    font-size: 13px;
  }
  .diag {
    margin-bottom: var(--s2);
  }
  .field {
    display: grid;
    grid-template-columns: 170px minmax(0, 1fr);
    gap: 4px 12px;
    align-items: center;
    padding: 7px 0;
    border-top: 1px solid var(--border);
  }
  .field:first-of-type {
    border-top: 0;
  }
  .field label {
    font-family: var(--mono);
    font-size: 12.5px;
    overflow-wrap: anywhere;
  }
  .field.unknown label {
    color: var(--text-3);
  }
  .req {
    color: var(--danger-text);
  }
  .input {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .unit {
    color: var(--text-3);
    font-size: var(--f-sm);
    min-width: 30px;
  }
  .h {
    grid-column: 2;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .h.err {
    color: var(--danger-text);
  }
  .h.warn {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  @media (max-width: 560px) {
    .field {
      grid-template-columns: 1fr;
    }
    .h {
      grid-column: 1;
    }
  }
</style>
