<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A range slider that sends on release only (user rule: never while
     dragging; docs/proposals/explicit-actions-proposal.md section 10). Used by the
     speed and flow factors and the fan sliders.
     - While the user holds the slider, and until the request it made is
       answered (or the slider loses focus untouched), the thumb shows the
       user's value and ignores `value` updates from the object.
     - A pointer release sends at once; a keyboard change sends once,
       KEY_SETTLE_MS after the last press.
     - One request at a time: a change made while one is pending is sent
       when it answers. Never disabled for a pending request (that would
       drop the keyboard focus).
     - `send` answers null on a refusal: the thumb goes back to `value`. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';

  let {
    value,
    min,
    max,
    step,
    send,
    disabled = false,
    label,
    valuetext,
    testid,
    onhold,
    describedby,
  }: {
    /** The value in force (from the object); undefined: not known yet. */
    value: number | undefined;
    min: number;
    max: number;
    step: number;
    /** Send the user's value; resolves null when refused. */
    send: (v: number) => Promise<unknown>;
    disabled?: boolean;
    label: string;
    /** Text for a screen reader, given the thumb's value. */
    valuetext?: (thumb: number) => string;
    testid?: string;
    /** The user's value while they hold the slider or its request is
     *  not answered; undefined when the thumb follows `value` again. */
    onhold?: (v: number | undefined) => void;
    /** The id of the line saying why it is disabled. */
    describedby?: string;
  } = $props();

  /** A run of arrow presses sends once, this long after the last. */
  const KEY_SETTLE_MS = 400;

  // What the user dragged or typed to, while they hold the slider or the
  // request is not answered; the thumb follows `value` only when unset.
  let local = $state<number | undefined>(undefined);
  let pointer = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inflight = false;
  let again = false;

  const thumb = $derived(local ?? value ?? min);
  $effect(() => {
    const v = local;
    untrack(() => onhold?.(v));
  });

  function onInput(e: Event) {
    local = Number((e.currentTarget as HTMLInputElement).value);
  }

  function onChange() {
    clearTimeout(timer);
    if (pointer) {
      pointer = false;
      void flush();
    } else {
      timer = setTimeout(() => void flush(), KEY_SETTLE_MS);
    }
  }

  async function flush() {
    timer = undefined;
    if (inflight) {
      again = true;
      return;
    }
    inflight = true;
    try {
      do {
        again = false;
        const v = local;
        if (v === undefined) break;
        const r = await send(v);
        // Refused: back to the value in force (the thumb follows `value`).
        if (r === null && !again) local = undefined;
      } while (again);
    } finally {
      inflight = false;
    }
    if (timer === undefined && !pointer) local = undefined;
  }

  function onBlur() {
    // Let go without a change (back at the start value): follow `value`.
    if (timer === undefined && !inflight) local = undefined;
  }

  onDestroy(() => clearTimeout(timer));
</script>

<input
  type="range"
  {min}
  {max}
  {step}
  value={thumb}
  oninput={onInput}
  onchange={onChange}
  onpointerdown={() => (pointer = true)}
  onkeydown={() => (pointer = false)}
  onblur={onBlur}
  aria-label={label}
  aria-describedby={describedby}
  aria-valuetext={valuetext ? valuetext(thumb) : undefined}
  data-testid={testid}
  {disabled}
/>
