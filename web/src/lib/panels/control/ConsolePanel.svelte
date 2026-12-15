<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Console: the shared console (every client's lines, kept by the app)
  // and a line to send. Ported from the control page as it was.
  import { clock, dash } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  const summary = $derived(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  let line = $state('');
  let log = $state<HTMLOListElement | null>(null);

  $effect(() => {
    void app.console.length;
    if (log) log.scrollTop = log.scrollHeight;
  });

  function submit(e: SubmitEvent) {
    e.preventDefault();
    const text = line;
    line = '';
    void app.send(text);
  }
</script>

<Aside><span>{summary === 'printing' || summary === 'paused' ? 'given to the job: M104, M140, M105, M106, M107, M114, M220, M221, SET_FAN, SET_LED; heaters and fans at once' : 'one console for every client'}</span></Aside>

<div class="cp">
  <ol class="console fill" bind:this={log} aria-live="polite">
    {#each app.console as r (r.key)}
      <li class:other={!r.mine}>
        <span class="t num">{r.t_s == null ? dash : clock(r.t_s)}</span>
        <span class="body">
          <code class="in">{r.line}</code>
          {#each r.output as o, i (i)}<code class="out">{o}</code>{/each}
          {#if r.error}<code class="err">{r.error}</code>{/if}
          {#if r.truncated}<span class="cut">(truncated)</span>{/if}
        </span>
      </li>
    {:else}
      <li class="empty">Nothing sent yet. M17 enables the motors, G28 homes, M114 reports the position.</li>
    {/each}
  </ol>
  <form class="row" onsubmit={submit}>
    <label class="grow">
      <span class="sr-only">G-code line</span>
      <input bind:value={line} placeholder="G-code line" autocomplete="off" spellcheck="false" disabled={!open} />
    </label>
    <button class="primary" type="submit" disabled={!open || !line.trim()}>Send</button>
  </form>
</div>
