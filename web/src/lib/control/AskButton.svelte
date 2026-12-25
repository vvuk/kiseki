<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The button of an action that asks (with `ask.svelte.ts`). Pressed, it
     becomes its own confirmation in place: highlighted, reading "Confirm",
     with an X beside it that backs out. Nothing opens anywhere else.
     - The two together take the width the button had, or their own when
       that is more, so a row with room does not move.
     - Confirm is where the pointer was: the X takes the other side.
     - `text` says what will happen to what: the tooltip while armed, and
       read out by a screen reader.
     - It is the same element throughout, so it keeps the focus.
     - A held Enter or Space cannot arm and confirm (its repeats are
       dropped); a double click cannot either (the guard, `Ask`).
     While armed its test ids are `${askid}` (both), `-yes`, `-no`, `-text`. -->
<script lang="ts" generics="T">
  import { untrack, type Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';
  import XIcon from '@lucide/svelte/icons/x';
  import { swallowClicks, type Ask } from './ask.svelte';

  let {
    ask,
    key,
    text,
    onyes,
    onno = () => ask?.withdraw(),
    askid,
    label = 'Confirm',
    danger = true,
    blocked = false,
    pad = false,
    onclick,
    disabled,
    title,
    class: cls = '',
    children,
    ...rest
  }: Omit<HTMLButtonAttributes, 'onclick'> & {
    /** Undefined while its owner is not mounted yet: a plain button. */
    ask: Ask<T> | undefined;
    /** This button's action. */
    key: string;
    /** What will happen, to what, in plain words. */
    text: string;
    /** The confirming press. */
    onyes: () => void;
    onno?: () => void;
    askid: string;
    label?: string;
    danger?: boolean;
    /** Armed, but it cannot be confirmed now (the owner says why). */
    blocked?: boolean;
    /** In the jog pad: the X goes to the pad's free corner. */
    pad?: boolean;
    /** The first press. */
    onclick: (e: MouseEvent) => void;
    'data-testid'?: string;
    children: Snippet;
  } = $props();

  const uid = $props.id();
  const armed = $derived(ask?.is(key) ?? false);
  let btn = $state<HTMLButtonElement | null>(null);
  let width = $state(0);
  // Where the first press was, and whether the X goes on the left.
  let pressX = 0;
  let left = $state(false);
  // The width before it changes (its content does with `armed`).
  $effect.pre(() => {
    if (!armed) return;
    const r = btn?.getBoundingClientRect();
    width = r?.width ?? 0;
    if (r && !(pressX >= r.left && pressX <= r.right)) pressX = r.left + r.width / 2;
    left = false;
  });
  // Leaving that state, by whatever way, before the page changes: the row
  // goes back to its widths, so the second click of a double click on
  // Confirm or the X would press a neighbour; and the X takes the focus
  // with it.
  // Measured at the press too: an owner's own change may come first.
  function hold() {
    for (const b of btn?.parentElement?.querySelectorAll('button') ?? []) swallowClicks(b.getBoundingClientRect());
  }
  $effect.pre(() => {
    if (!armed) return;
    return () => {
      const el = untrack(() => btn);
      const box = el?.parentElement;
      if (!el || !box) return;
      hold();
      if (document.activeElement !== el && box.contains(document.activeElement)) el.focus({ preventScroll: true });
    };
  });
  // A small button at the end of a row grows to the left: the X changes
  // sides, so the pointer is on Confirm and not on the X.
  $effect(() => {
    if (armed && !pad && btn && pressX > btn.getBoundingClientRect().right) left = true;
  });
  // Esc and Enter act here also where a click does not focus a button, or
  // when a file picker armed it; never away from where the focus is.
  $effect(() => {
    const at = document.activeElement;
    if (armed && (!at || at === document.body)) btn?.focus({ preventScroll: true });
  });
  function back() {
    hold();
    onno();
    btn?.focus({ preventScroll: true });
  }
  function keydown(e: KeyboardEvent) {
    if (e.repeat && (e.key === 'Enter' || e.key === ' ')) e.preventDefault();
    else if (armed && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      back();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<span
  class="askbtn"
  class:armed
  class:pad
  class:left
  style:min-width={armed && !pad ? `${width}px` : undefined}
  data-question={armed ? '' : undefined}
  data-testid={armed ? askid : undefined}
  onkeydown={keydown}
>
  <button
    {...rest}
    bind:this={btn}
    class={[cls, armed && 'confirm', armed && danger && 'risk', armed && !ask?.ready && 'guard']}
    disabled={disabled || (armed && blocked)}
    title={armed ? text : title}
    aria-label={armed ? undefined : rest['aria-label']}
    aria-describedby={armed ? `${uid}-text` : rest['aria-describedby']}
    data-testid={armed ? `${askid}-yes` : rest['data-testid']}
    onclick={(e) => {
      if (armed) {
        if (!ask?.ready) return;
        hold();
        onyes();
        return;
      }
      pressX = e.clientX;
      onclick(e);
    }}
  >
    {#if armed}<span class="word">{label}</span>{:else}{@render children()}{/if}
  </button>
  {#if armed}
    <button class={[cls, 'no']} type="button" title="Cancel" aria-label="Cancel" onclick={back} data-testid={`${askid}-no`}><XIcon aria-hidden="true" /></button>
    <span class="sr-only" role="alert" id={`${uid}-text`} data-testid={`${askid}-text`}>{text}</span>
  {/if}
</span>

<style>
  /* Not armed, the wrapper is not there for the layout. */
  .askbtn {
    display: contents;
  }
  .askbtn.armed:not(.pad) {
    position: relative;
    display: inline-flex;
    flex: 0 0 auto;
    align-items: stretch;
    gap: 4px;
    max-width: 100%;
  }
  .askbtn.armed > button.confirm {
    --fill: var(--accent);
    --ink: var(--accent-fg);
    flex: 1 1 auto;
    min-width: 0;
    width: auto;
    justify-content: center;
    padding-inline: 8px;
    border: 1px solid var(--fill);
    background: var(--fill);
    color: var(--ink);
    font-weight: 600;
    white-space: nowrap;
  }
  .word {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .askbtn.armed > button.risk {
    --fill: var(--warn);
    --ink: var(--bg);
  }
  .askbtn.armed > button.confirm:hover:not(:disabled) {
    background: color-mix(in srgb, var(--fill) 88%, var(--text));
  }
  .askbtn.armed > button.confirm:disabled {
    background: transparent;
    color: var(--text-3);
    border-style: dashed;
  }
  .askbtn.armed > button.guard {
    opacity: 0.75;
  }
  .askbtn.armed > button.no {
    display: inline-flex;
    flex: 0 0 auto;
    align-items: center;
    justify-content: center;
    width: 28px;
    min-width: 28px;
    padding: 0;
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
  }
  .askbtn.armed.left > button.no {
    order: -1;
  }
  .askbtn.armed > button.no :global(svg) {
    width: 15px;
    height: 15px;
    flex: none;
  }
  @media (pointer: coarse) {
    .askbtn.armed:not(.pad) > button.no {
      width: 40px;
    }
  }
  /* The jog pad: the word in the Home cell, the X in the corner over it. */
  .askbtn.pad.armed > button.confirm {
    padding: 0;
    font-size: 9px;
    letter-spacing: -0.03em;
  }
  .askbtn.pad.armed > button.no {
    grid-area: 1 / 3;
    width: 100%;
    min-width: 0;
  }
</style>
