<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The page's one "Step n of m": done steps are a line each, the current
     one is a card with its content, later ones are only named. `current`
     is 1-based and comes from the daemon's state in the tool.
     - A press often brings the next card, with its main button where the
       last one was. For the questions' guard time after the card changed,
       and after a tool was opened, clicks in it do nothing: the second
       click of a double click never starts or stops anything.
     - The button pressed leaves with its card: the focus goes to the new
       card's title, and one live region says the step. -->
<script lang="ts" module>
  /** What a step before the current one came to: words; null or absent,
   *  only its title; `false`, it was skipped; `failed`, it ran and gave
   *  nothing; `open`, it does not hold now (an axis is not homed). */
  export type Done = string | null | undefined | false | 'failed' | 'open';
</script>

<script lang="ts">
  import { tick, untrack, type Snippet } from 'svelte';
  import { askGuard } from '../control/AskLine.svelte';

  let {
    titles,
    current,
    done = [],
    running = false,
    children,
  }: {
    titles: readonly string[];
    current: number;
    /** What each step before the current one came to, by position. */
    done?: readonly Done[];
    /** The current step is something running now. */
    running?: boolean;
    children: Snippet;
  } = $props();
  const uid = $props.id();

  let since = 0;
  let list = $state<HTMLElement | null>(null);
  let said = $state('');
  let shown: number | null = null;
  // The focus was last in the card. A button that its own press disabled
  // no longer has it when the card changes.
  let held = false;
  // Before the card changes: afterwards the focus is already gone.
  $effect.pre(() => {
    const now = current;
    void running;
    untrack(() => {
      since = performance.now();
      if (shown === now) return;
      const first = shown === null;
      shown = now;
      if (first) return;
      said = `Step ${now} of ${titles.length}: ${titles[now - 1]}`;
      if (held && (document.activeElement === document.body || list?.contains(document.activeElement))) void tick().then(() => list?.querySelector<HTMLElement>('.card h3')?.focus({ preventScroll: true }));
    });
  });
  function guard(e: MouseEvent) {
    if (performance.now() - since >= askGuard.ms) return;
    e.preventDefault();
    e.stopPropagation();
  }
  const mark = (d: Done) => (d === 'failed' ? '✗' : d === 'open' ? '' : d === false ? '–' : '✓');
  const words = (d: Done) => (d === 'failed' ? 'gave no result' : d === 'open' ? null : d === false ? 'skipped' : d);
</script>

<svelte:window onfocusin={(e) => (held = !!list?.contains(e.target as Node))} />
<p class="sr" role="status" data-testid="step-said">{said}</p>

<ol class="steps" data-testid="steps" data-step={current} bind:this={list} onclickcapture={guard}>
  {#each titles as t, i (i)}
    {#if i + 1 === current}
      <li aria-current="step">
        <section class="card" class:running aria-labelledby={`${uid}-h`}>
          <h3 id={`${uid}-h`} tabindex="-1" data-testid="step-title">Step {i + 1} of {titles.length}: {t}</h3>
          {@render children()}
        </section>
      </li>
    {:else if i + 1 < current}
      <li class="past" class:ok={mark(done[i]) === '✓'} class:failed={done[i] === 'failed'}><span class="mark" aria-hidden="true">{mark(done[i])}</span><span>{t}{#if words(done[i])}: {words(done[i])}{/if}</span></li>
    {:else}
      <li class="later"><span class="mark" aria-hidden="true">{i + 1}</span><span>{t}</span></li>
    {/if}
  {/each}
</ol>

<style>
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .past,
  .later {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
    padding: 0 var(--s4);
    font-size: var(--f-sm);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .later {
    color: var(--text-3);
  }
  .mark {
    flex: none;
    width: 1.2em;
    text-align: center;
  }
  .past.ok .mark {
    color: var(--ok);
  }
  .past.failed .mark {
    color: var(--fault);
  }
  h3:focus {
    outline: none;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .card.running {
    border-color: var(--accent);
  }
</style>
