<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The app's one confirmation question (with `ask.svelte.ts`): inline in
     its panel, never a modal (the emergency stop keeps its first click).
     It says what will happen to what (the owner names the target it
     captured when the question was armed) and puts the focus on the safe
     choice without scrolling anything. Its act button is the only thing
     that sends; the arming button never does.
     - The question text comes first and the buttons under it, so the
       point where the arming button was pressed is never the act button
       (owners place the question in or beside the arming row; the
       browser check `confirm-check.mjs` verifies every one).
     - For ASK_GUARD_MS after it appears both its buttons ignore clicks:
       the second click of a double click, or a quick second tap, does
       nothing.
     - A held Enter or Space repeats nothing inside it: a key held on the
       arming button cannot also answer.
     - It backs out on Esc, on the safe button and after ASK_MS. -->
<script lang="ts" module>
  /** A question left unanswered is withdrawn after this long. */
  export const ASK_MS = 10_000;
  /** Clicks on a question's buttons are ignored this long after it appears. */
  export const ASK_GUARD_MS = 500;
  /** The guard in force: ASK_GUARD_MS; the unit tests of what a
   *  question sends set it to 0 (the guard has tests of its own). */
  export const askGuard = { ms: ASK_GUARD_MS };
</script>

<script lang="ts">
  import { onMount, untrack, type Snippet } from 'svelte';

  let {
    text,
    yes,
    no = 'Keep',
    onyes,
    onno,
    testid = 'ask',
    danger = true,
    disabled = false,
    wide = false,
    children,
  }: {
    /** What will happen, to what, in plain words. */
    text: string;
    /** The act button's label. */
    yes: string;
    /** The safe button's label. */
    no?: string;
    onyes: () => void;
    onno: () => void;
    testid?: string;
    danger?: boolean;
    /** The act button is disabled (the owner says why in `children`). */
    disabled?: boolean;
    /** The two buttons share the row's width (the safe one on the right). */
    wide?: boolean;
    /** Lines under the buttons (why the act is disabled). */
    children?: Snippet;
  } = $props();

  const uid = $props.id();
  let keep = $state<HTMLButtonElement | null>(null);
  let ready = $state(false);
  onMount(() => {
    keep?.focus({ preventScroll: true });
    let g: ReturnType<typeof setTimeout> | undefined;
    if (askGuard.ms <= 0) ready = true;
    else g = setTimeout(() => (ready = true), askGuard.ms);
    const t = setTimeout(() => untrack(onno), ASK_MS);
    return () => {
      clearTimeout(g);
      clearTimeout(t);
    };
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  class="askbox"
  role="group"
  data-question
  aria-labelledby={`${uid}-q`}
  data-testid={testid}
  data-ready={ready ? 'true' : undefined}
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onno();
    } else if (e.repeat && (e.key === 'Enter' || e.key === ' ')) {
      // A held key: no button here acts on its repeats.
      e.preventDefault();
    }
  }}
>
  <p class="askq" id={`${uid}-q`} role="alert" data-testid={`${testid}-text`}>{text}</p>
  <div class="askrow" class:wide>
    <button
      class="btn sm"
      class:danger
      class:primary={!danger}
      class:guard={!ready}
      {disabled}
      aria-describedby={`${uid}-q`}
      title={yes}
      onclick={() => ready && !disabled && onyes()}
      data-testid={`${testid}-yes`}>{yes}</button
    >
    <button class="btn sm" bind:this={keep} onclick={() => ready && onno()} data-testid={`${testid}-no`}>{no}</button>
  </div>
  {@render children?.()}
</div>

<style>
  .askbox {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border-radius: var(--radius-control);
    border: 1px solid color-mix(in srgb, var(--warn) 55%, var(--border));
    background: color-mix(in srgb, var(--warn) 9%, var(--surface));
    min-width: 0;
  }
  .askq {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text);
    overflow-wrap: anywhere;
  }
  .askrow {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .askrow.wide > :global(*) {
    flex: 1 1 0;
  }
  .askrow :global(.btn) {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .guard {
    opacity: 0.6;
  }
</style>
