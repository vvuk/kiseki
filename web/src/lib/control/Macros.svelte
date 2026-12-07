<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The config's visible macros as buttons; one with parameters opens a
  // small form first. A run is a console line (`gcode.run`), shown in the
  // shared console like a typed one.
  import Panel from '../monitor/Panel.svelte';
  import type { MacroInfo } from '../api/types';
  import type { ControlView } from './view.svelte';

  let { view, enabled }: { view: ControlView; enabled: boolean } = $props();

  const shown = $derived(view.macros.filter((m) => m.visible));
  /** The macro whose form is open. */
  let open = $state<string | null>(null);
  let values = $state<Record<string, string>>({});

  function click(m: MacroInfo) {
    if (m.params.length === 0) {
      void view.runMacro(m, {});
      return;
    }
    if (open === m.name) {
      open = null;
      return;
    }
    open = m.name;
    values = Object.fromEntries(m.params.map((p) => [p.name, p.default ?? '']));
  }

  function submit(e: SubmitEvent, m: MacroInfo) {
    e.preventDefault();
    void view.runMacro(m, values);
    open = null;
  }
</script>

{#if shown.length}
  <Panel title="Macros" span={12}>
    {#snippet aside()}<span>run as console lines</span>{/snippet}
    <div class="row">
      {#each shown as m (m.name)}
        <button class:on={open === m.name} disabled={!enabled} title={m.description} onclick={() => click(m)}>{m.name}{m.params.length ? '…' : ''}</button>
      {/each}
    </div>
    {#each shown as m (m.name)}
      {#if open === m.name}
        <form class="form" onsubmit={(e) => submit(e, m)} aria-label={`${m.name} parameters`}>
          {#if m.description}<p class="muted">{m.description}</p>{/if}
          {#each m.params as p (p.name)}
            <label>
              <span>{p.name}{p.required ? ' *' : ''}</span>
              {#if p.type === 'bool'}
                <select bind:value={values[p.name]}>
                  <option value="">(default)</option>
                  <option value="true">true</option>
                  <option value="false">false</option>
                </select>
              {:else}
                <input
                  type={p.type === 'number' ? 'number' : 'text'}
                  step="any"
                  min={p.min ?? undefined}
                  max={p.max ?? undefined}
                  placeholder={p.default ?? ''}
                  bind:value={values[p.name]}
                />
              {/if}
              {#if p.description}<small>{p.description}</small>{/if}
            </label>
          {/each}
          <div class="row">
            <button class="primary" type="submit" disabled={!enabled}>Run {m.name}</button>
            <button type="button" onclick={() => (open = null)}>Close</button>
          </div>
        </form>
      {/if}
    {/each}
  </Panel>
{/if}

<style>
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: center;
  }
  button,
  input,
  select {
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s3);
    min-height: 34px;
  }
  button {
    cursor: pointer;
    white-space: nowrap;
  }
  button:hover:not(:disabled),
  button.on {
    background: var(--surface-2);
  }
  button:disabled {
    color: var(--text-3);
    cursor: not-allowed;
  }
  button.primary:not(:disabled) {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  .form {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(12rem, 1fr));
    gap: var(--s2) var(--s4);
    margin-top: var(--s3);
  }
  .form > p,
  .form > .row {
    grid-column: 1 / -1;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  input {
    font-family: var(--mono);
  }
  small {
    color: var(--text-3);
  }
  .muted {
    margin: 0;
    color: var(--text-3);
    font-size: var(--f-sm);
  }
</style>
