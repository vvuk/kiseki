<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Console (docs/proposals/web-ui-proposal.md section 6). The shared
  // console (every client's lines, kept by the app) with the daemon's
  // events merged in by time; toggles for commands, events and the
  // events' levels (the panel's options); a monospace log that follows
  // the newest line until the user scrolls up; a line to send with the
  // typed history on up and down. During a job the allow-list note.
  // Advanced: Tab completes a macro name (`macros.list`), a line can be
  // copied, and the view can be cleared (this panel only: the console
  // itself is shared and kept by the daemon).
  import { onDestroy, tick } from 'svelte';
  import ArrowDownIcon from '@lucide/svelte/icons/arrow-down';
  import CopyIcon from '@lucide/svelte/icons/copy';
  import EraserIcon from '@lucide/svelte/icons/eraser';
  import { reasons, stateWhy } from '../../control/controls';
  import { MacrosModel } from '../../control/macros.svelte';
  import { clock, dash } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import LockLine from './LockLine.svelte';
  import { complete, readHistory, Recall, remember } from './console-history';
  import type { PanelProps } from '../types';
  import type { ConsoleRow } from '../../shell/app.svelte';
  import type { DaemonObj, Event, Summary } from '../../api/types';

  let { app, objs, view, options, setOptions }: PanelProps = $props();
  const uid = $props.id();

  // svelte-ignore state_referenced_locally
  const macros = new MacrosModel(app);
  $effect(() => {
    if (view === 'advanced') macros.start();
    else macros.stop();
  });
  onDestroy(() => macros.stop());

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const blocked = $derived(stateWhy(app));
  const inJob = $derived(summary === 'printing' || summary === 'paused');
  const why = $derived(reasons(blocked, summary));

  // ---- Filters (options).
  type Show = { commands: boolean; events: boolean; info: boolean; warn: boolean; error: boolean };
  const DEFAULT: Show = { commands: true, events: true, info: true, warn: true, error: true };
  const show = $derived.by<Show>(() => {
    const o = options.show;
    const out = { ...DEFAULT };
    if (o && typeof o === 'object') for (const k of Object.keys(DEFAULT) as (keyof Show)[]) if (typeof (o as Record<string, unknown>)[k] === 'boolean') out[k] = (o as Record<string, boolean>)[k];
    return out;
  });
  function flip(k: keyof Show) {
    setOptions({ ...options, show: { ...show, [k]: !show[k] } });
  }

  // ---- What is shown: console rows and events merged by daemon time
  // (a row refused before it ran has the newest time seen when it was
  // refused, `App.runLine`); the view's clear hides what came before it.
  type Item = { kind: 'cmd'; key: string; t: number | null; r: ConsoleRow } | { kind: 'ev'; key: string; t: number; e: Event };
  let cleared = $state<{ seq: number; ev: number } | null>(null);
  const items = $derived.by<Item[]>(() => {
    const out: Item[] = [];
    const rows = show.commands ? app.console.filter((r) => !cleared || (r.seq ?? Infinity) > cleared.seq) : [];
    const evs = show.events ? app.events.filter((e) => show[e.level] && (!cleared || e.seq > cleared.ev)) : [];
    let i = 0;
    let j = 0;
    while (i < rows.length || j < evs.length) {
      const r = rows[i];
      const e = evs[j];
      // At the same time a refused line (a fractional `seq`) comes after the event:
      // it took that event's time when it was refused.
      if (r && (!e || r.t_s == null || r.t_s < e.t_s || (r.t_s === e.t_s && Number.isInteger(r.seq)))) {
        out.push({ kind: 'cmd', key: r.key, t: r.t_s, r });
        i++;
      } else {
        out.push({ kind: 'ev', key: `e${e.seq}`, t: e.t_s, e });
        j++;
      }
    }
    return out;
  });
  /** The newest refused or failed line typed here, for a screen reader. */
  const mineError = $derived.by(() => {
    const r = [...app.console].reverse().find((x) => x.mine && x.error);
    return r ? `${r.line}: ${r.error}` : '';
  });
  function clearView() {
    const seq = app.console.reduce((m, r) => Math.max(m, r.seq ?? 0), 0);
    const ev = app.events.reduce((m, e) => Math.max(m, e.seq), 0);
    cleared = { seq, ev };
  }

  // ---- Follow the newest line unless the user scrolled up.
  let log = $state<HTMLElement | null>(null);
  let stick = $state(true);
  let unseen = $state(0);
  let lastCount = 0;
  function onScroll() {
    if (!log) return;
    stick = log.scrollHeight - log.scrollTop - log.clientHeight < 24;
    if (stick) unseen = 0;
  }
  $effect(() => {
    const n = items.length;
    const added = n - lastCount;
    lastCount = n;
    if (stick) void tick().then(() => log && (log.scrollTop = log.scrollHeight));
    else if (added > 0) unseen += added;
  });
  function toBottom() {
    stick = true;
    unseen = 0;
    if (log) log.scrollTop = log.scrollHeight;
  }

  // ---- The line to send, its history and completion.
  let line = $state('');
  let history = readHistory();
  let recall = new Recall(history);
  let candidates = $state<string[]>([]);
  /** The history line put in the field (Up or Down), while it is there
   *  unchanged: said under the field, and Esc drops it. */
  let recalled = $state<string | null>(null);
  let focused = $state(false);
  function submit(e: SubmitEvent) {
    e.preventDefault();
    const text = line.trim();
    if (!text || blocked) return;
    history = remember(history, text);
    recall = new Recall(history);
    line = '';
    candidates = [];
    recalled = null;
    toBottom();
    void app.send(text);
  }
  // Esc in the line (stage 4 review finding 2): first it drops what the
  // field is in the middle of (a history line recalled and unchanged, the
  // completion candidates), then, with nothing to drop, it leaves the
  // line (the focus goes back to the page, where keys are shortcuts
  // again and none sends anything).
  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      if (candidates.length || (recalled !== null && line === recalled)) {
        candidates = [];
        if (recalled !== null && line === recalled) line = recall.reset();
        recalled = null;
      } else {
        recall.reset();
        recalled = null;
        (e.currentTarget as HTMLInputElement).blur();
      }
    } else if (e.key === 'ArrowUp') {
      const v = recall.up(line);
      if (v !== null) {
        e.preventDefault();
        line = v;
        recalled = v;
      }
    } else if (e.key === 'ArrowDown') {
      const v = recall.down();
      if (v !== null) {
        e.preventDefault();
        line = v;
        recalled = recall.recalling ? v : null;
      }
    } else if (e.key === 'Tab' && view === 'advanced' && !e.shiftKey) {
      const c = complete(line, macros.macros.map((m) => m.name));
      if (!c) return;
      e.preventDefault();
      line = c.text;
      candidates = c.candidates.length > 1 ? c.candidates : [];
    }
  }

  // ---- Copy a line (advanced).
  let copied = $state<string | null>(null);
  async function copy(key: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = key;
      setTimeout(() => copied === key && (copied = null), 1500);
    } catch {
      copied = null;
    }
  }
  const rowText = (r: ConsoleRow) => [r.line, ...r.output, ...(r.error ? [r.error] : [])].join('\n');

  const FILTERS: [keyof Show, string][] = [
    ['commands', 'Commands'],
    ['events', 'Events'],
  ];
  const LEVELS: [keyof Show, string][] = [
    ['info', 'Info'],
    ['warn', 'Warn'],
    ['error', 'Error'],
  ];
</script>

<Aside><span>{app.console.length} lines · {app.events.length} events</span></Aside>

<div class="pp con" class:adv={view === 'advanced'}>
  <div class="row wrap filters" role="group" aria-label="Show">
    {#each FILTERS as [k, label] (k)}
      <button class="tog" aria-pressed={show[k]} onclick={() => flip(k)} data-testid={`filter-${k}`}>{label}</button>
    {/each}
    <span class="sep" aria-hidden="true"></span>
    {#each LEVELS as [k, label] (k)}
      <button class="tog lv {k}" aria-pressed={show[k]} disabled={!show.events} title={show.events ? `Events of level ${k}` : 'Events are hidden'} onclick={() => flip(k)} data-testid={`filter-${k}`}>{label}</button>
    {/each}
    <span class="grow"></span>
    {#if view === 'advanced'}
      <button class="btn sm ghost" onclick={clearView} title="Clear this view (the shared console is kept: a reload shows it again)" data-testid="console-clear"><EraserIcon aria-hidden="true" />Clear view</button>
    {/if}
  </div>

  {#if inJob}
    <p class="hint" data-testid="console-joblist">During the job: only heater, fan, factor, offset, object and LED lines (M104, M140, M106, M220, SET_FAN …); moves and waits are refused.</p>
  {/if}

  <div class="logwrap">
    <!-- Not a live region (a print's stream of events would be read out
         line by line): only this browser's refused or failed lines are
         announced, below. -->
    <!-- A scroller needs the keyboard too (Tab, then the arrows). -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <ol class="log" bind:this={log} onscroll={onScroll} aria-live="off" aria-label="Console" tabindex="0" data-testid="console-log">
      {#each items as it (it.key)}
        {#if it.kind === 'cmd'}
          {@const r = it.r}
          <li class="cmd" class:other={!r.mine} class:bad={r.error !== null} data-testid="console-row">
            <span class="t">{r.t_s == null ? dash : clock(r.t_s)}</span>
            <span class="body">
              <span class="in"><span class="gt" aria-hidden="true">›</span>{r.line}{#if !r.mine}<span class="who" title="Sent by another client">other client</span>{/if}</span>
              {#each r.output as o, i (i)}<span class="out">{o}</span>{/each}
              {#if r.error}<span class="err" data-testid="console-error">{r.error}</span>{/if}
              {#if r.truncated}<span class="cut">(cut by the daemon)</span>{/if}
            </span>
            {#if view === 'advanced'}
              <button class="cpy" title="Copy this line and its output" aria-label={`Copy ${r.line}`} onclick={() => copy(r.key, rowText(r))} data-testid="console-copy">
                {#if copied === r.key}<span class="ok">copied</span>{:else}<CopyIcon aria-hidden="true" />{/if}
              </button>
            {/if}
          </li>
        {:else}
          {@const e = it.e}
          <li class="ev {e.level}" data-testid="event-row">
            <span class="t">{clock(e.t_s)}</span>
            <span class="body"><span class="lvl">{e.level}</span>{e.message}</span>
            {#if view === 'advanced'}
              <button class="cpy" title="Copy this event" aria-label="Copy this event" onclick={() => copy(it.key, e.message)}>
                {#if copied === it.key}<span class="ok">copied</span>{:else}<CopyIcon aria-hidden="true" />{/if}
              </button>
            {/if}
          </li>
        {/if}
      {:else}
        <li class="empty">{cleared ? 'Cleared. New lines show here.' : 'Nothing yet. M114 reports the position, G28 homes; every client\'s lines show here.'}</li>
      {/each}
    </ol>
    <p class="vh" aria-live="polite" data-testid="console-announce">{mineError}</p>
    {#if !stick && unseen > 0}
      <button class="newer" onclick={toBottom} data-testid="console-newer"><ArrowDownIcon aria-hidden="true" />{unseen} new</button>
    {/if}
  </div>

  {#if candidates.length}
    <p class="hint m cands" data-testid="console-candidates">{candidates.join('  ')}</p>
  {/if}
  <LockLine reason={blocked} id={`${uid}-lock`} testid="console-lock" />
  {#if focused && blocked === null}
    <p class="hint m typing" data-testid="console-typing">
      {#if recalled !== null && line === recalled}From the history: Enter sends this line to the printer; Esc drops it.{:else}Typing to the printer: Enter sends the line; Esc leaves it.{/if}
    </p>
  {/if}
  <form class="row send" onsubmit={submit}>
    <input
      class="field grow"
      bind:value={line}
      onkeydown={keys}
      onfocus={() => {
        // What another Console panel added, or the settings cleared.
        history = readHistory();
        recall = new Recall(history);
        recalled = null;
        focused = true;
      }}
      onblur={() => (focused = false)}
      placeholder={view === 'advanced' ? 'G-code or macro · ↑ history · Tab completes' : 'G-code or macro · ↑ for history'}
      aria-label="G-code line"
      inputmode="text"
      autocomplete="off"
      autocapitalize="characters"
      enterkeyhint="send"
      spellcheck="false"
      data-testid="console-input"
    />
    <button class="btn" type="submit" disabled={blocked !== null || !line.trim()} aria-describedby={blocked ? `${uid}-lock` : undefined} title={blocked ?? (why.tuneLine && inJob ? 'Sent to the job: refused unless on its allow-list' : 'Send the line')} data-testid="console-send">Send</button>
  </form>
</div>

<style>
  .con {
    gap: var(--s2);
  }
  /* The line that sends: a focus ring nobody can miss (the field's usual
     1 px one is not enough for a field `/` can put the typing in). */
  .send .field:focus {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    box-shadow: 0 0 0 1px var(--accent);
  }
  .typing {
    color: var(--accent-text);
  }
  .filters {
    row-gap: 6px;
    gap: 6px;
  }
  .tog {
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-3);
    font: 500 var(--f-sm) var(--font);
    cursor: pointer;
  }
  /* Fingers: the filters 44 px on a coarse pointer, like every control. */
  @media (pointer: coarse) {
    .tog {
      height: 44px;
    }
  }
  .tog[aria-pressed='true'] {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent-text);
  }
  .tog.lv.warn[aria-pressed='true'] {
    background: color-mix(in srgb, var(--warn) 14%, transparent);
    border-color: color-mix(in srgb, var(--warn) 60%, transparent);
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .tog.lv.error[aria-pressed='true'] {
    background: color-mix(in srgb, var(--fault) 14%, transparent);
    border-color: color-mix(in srgb, var(--fault) 60%, transparent);
    color: color-mix(in srgb, var(--fault) var(--tone-ink), var(--text));
  }
  .tog:disabled {
    border-style: dashed;
    cursor: not-allowed;
  }
  .sep {
    width: 1px;
    height: 16px;
    background: var(--border);
    margin: 0 2px;
  }
  .logwrap {
    position: relative;
    flex: 1 1 auto;
    min-height: 60px;
    display: flex;
  }
  .log {
    list-style: none;
    margin: 0;
    padding: 8px 10px;
    flex: 1 1 auto;
    overflow: auto;
    min-height: 0;
    border-radius: var(--radius-control);
    background: var(--bg);
    border: 1px solid var(--grid);
    font: 12.5px/1.55 var(--mono);
  }
  /* One column (below 900 px) the panel takes its content's height: the
     log scrolls inside a bounded box instead of growing the page. */
  @media (max-width: 899px) {
    .log {
      max-height: 55vh;
    }
  }
  :root:not([data-theme='dark']) .log {
    background: var(--surface-2);
  }
  .log li {
    display: flex;
    gap: 10px;
    align-items: baseline;
    min-width: 0;
  }
  .t {
    flex: none;
    /* Right-aligned in a fixed column (up to h:mm:ss), so the lines start
       in one column whatever the time. */
    min-width: 7ch;
    text-align: right;
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .body {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1 1 auto;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .in {
    color: var(--accent-text);
    font-weight: 600;
  }
  .gt {
    margin-right: 6px;
    color: var(--accent);
  }
  .other .in {
    color: var(--text);
    font-weight: 500;
  }
  .other .gt {
    color: var(--text-3);
  }
  .who {
    margin-left: 8px;
    font: 500 10px var(--font);
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-3);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 6px;
  }
  .out {
    color: var(--text-2);
  }
  .err {
    color: var(--fault);
  }
  .err::before {
    content: 'refused · ';
    font-weight: 600;
  }
  .cut {
    color: var(--text-3);
    font-style: italic;
  }
  .ev .body {
    display: block;
    color: var(--text-2);
  }
  .lvl {
    display: inline-block;
    min-width: 4.2em;
    margin-right: 6px;
    font-weight: 600;
    color: color-mix(in srgb, var(--ok) var(--tone-ink), var(--text));
  }
  .ev.warn .lvl,
  .ev.warn .body {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .ev.error .lvl,
  .ev.error .body {
    color: color-mix(in srgb, var(--fault) var(--tone-ink), var(--text));
  }
  .empty {
    color: var(--text-3);
    font-family: var(--font);
  }
  .cpy {
    flex: none;
    opacity: 0;
    border: 0;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
    padding: 0 2px;
    height: 18px;
  }
  .cpy :global(svg) {
    width: 13px;
    height: 13px;
  }
  .log li:hover .cpy,
  .cpy:focus-visible {
    opacity: 1;
  }
  .ok {
    font: 500 10px var(--font);
    color: var(--state-idle);
  }
  .newer {
    position: absolute;
    right: 10px;
    bottom: 8px;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-fg);
    font: 600 var(--f-sm) var(--font);
    cursor: pointer;
  }
  .newer :global(svg) {
    width: 13px;
    height: 13px;
  }
  .send .field {
    font-size: 13px;
  }
  .cands {
    overflow-wrap: anywhere;
  }
  @container panel (max-width: 360px) {
    .sep,
    .lv {
      display: none;
    }
  }
  .vh {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
