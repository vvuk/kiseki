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
     - `send` answers null on a refusal: the thumb goes back to `value`.
     - `send` is taken when the user presses (pointer or key), not when
       they let go: a slider whose target changes meanwhile (the part fan
       of another toolhead) still sends to what was pressed.
     - The touch slider lock (`prefs.lockSliders`, the settings): the
       slider is disabled behind a lock button; a tap unlocks it, and it
       locks again SLIDER_RELOCK_MS after the end of its last use. The
       countdown runs from the unlock and restarts at the end of every
       interaction, whatever ended it: a release (on the slider or
       anywhere else), a cancelled touch (one that became a scroll), lost
       pointer capture, the focus leaving, a key press; never while a
       pointer is held on it. A hidden browser tab locks at once.
       Locked, the input is disabled: no key, no touch on the thumb and
       no drag that starts on the lock button moves it. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import LockIcon from '@lucide/svelte/icons/lock';
  import LockOpenIcon from '@lucide/svelte/icons/lock-open';
  import { prefs, SLIDER_RELOCK_MS } from '../shell/prefs.svelte';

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
  /** The `send` of the press being handled (null: none yet). */
  let pressed: ((v: number) => Promise<unknown>) | null = null;

  // The touch slider lock.
  const uid = $props.id();
  let unlocked = $state(false);
  let relock: ReturnType<typeof setTimeout> | undefined;
  const locked = $derived(prefs.lockSliders && !unlocked);
  /** A pointer is held on the slider: no countdown until it lets go. */
  let holding = false;
  /** (Re)start the relock countdown; `hold`: the user is on the slider,
   *  no countdown until they let go. */
  function touch(hold = false) {
    clearTimeout(relock);
    relock = undefined;
    if (!prefs.lockSliders || !unlocked || hold || holding) return;
    relock = setTimeout(() => (unlocked = false), SLIDER_RELOCK_MS);
  }
  /** The pointer held on the slider let go, wherever and however (a
   *  release, a cancelled touch, lost capture): the countdown starts. */
  function letGo() {
    if (!holding) return;
    holding = false;
    stopWatching();
    touch();
  }
  const ENDS = ['pointerup', 'pointercancel', 'lostpointercapture'] as const;
  let watching = false;
  function stopWatching() {
    if (!watching) return;
    watching = false;
    for (const t of ENDS) window.removeEventListener(t, letGo, true);
  }
  function hold() {
    holding = true;
    touch(true);
    if (watching) return;
    watching = true;
    // On the window, capture phase: the release may be anywhere.
    for (const t of ENDS) window.addEventListener(t, letGo, true);
  }
  /** A hidden tab: the user is gone; lock at once. */
  function onVisibility() {
    if (document.visibilityState !== 'hidden') return;
    holding = false;
    stopWatching();
    clearTimeout(relock);
    relock = undefined;
    unlocked = false;
  }
  function toggleLock() {
    unlocked = !unlocked;
    touch();
  }
  function press() {
    pressed ??= send;
  }

  const thumb = $derived(local ?? value ?? min);
  $effect(() => {
    const v = local;
    untrack(() => onhold?.(v));
  });

  function onInput(e: Event) {
    if (disabled || locked) return;
    local = Number((e.currentTarget as HTMLInputElement).value);
  }

  function onChange() {
    // Disabled or locked: nothing is sent, whatever reaches the input.
    if (disabled || locked) {
      local = undefined;
      return;
    }
    clearTimeout(timer);
    touch();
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
        const r = await (pressed ?? send)(v);
        // Refused: back to the value in force (the thumb follows `value`).
        if (r === null && !again) local = undefined;
      } while (again);
    } finally {
      inflight = false;
    }
    if (timer === undefined && !pointer) {
      local = undefined;
      pressed = null;
    }
  }

  function onBlur() {
    // The focus left: the end of an interaction (a held pointer still
    // holds; its release starts the countdown).
    touch();
    // Let go without a change (back at the start value): follow `value`.
    if (timer === undefined && !inflight) {
      local = undefined;
      pressed = null;
    }
  }

  onDestroy(() => {
    clearTimeout(timer);
    clearTimeout(relock);
    stopWatching();
  });
</script>

<svelte:document onvisibilitychange={onVisibility} />

<span class="rs">
  {#if prefs.lockSliders}
    <button
      type="button"
      class="lockbtn"
      class:open={unlocked}
      aria-pressed={unlocked}
      aria-label={unlocked ? `Lock ${label}` : `Unlock ${label}`}
      title={unlocked ? 'Unlocked: locks again a few seconds after its last use' : 'Locked against a stray touch: tap to unlock'}
      id={`${uid}-lock`}
      {disabled}
      onclick={toggleLock}
      data-testid={testid ? `${testid}-lock` : undefined}
    >
      {#if unlocked}<LockOpenIcon aria-hidden="true" />{:else}<LockIcon aria-hidden="true" />{/if}
    </button>
  {/if}
  <input
    type="range"
    {min}
    {max}
    {step}
    value={thumb}
    oninput={onInput}
    onchange={onChange}
    onpointerdown={() => {
      if (disabled || locked) return;
      pointer = true;
      press();
      hold();
    }}
    onkeydown={() => {
      pointer = false;
      press();
      touch();
    }}
    onblur={onBlur}
    aria-label={label}
    aria-describedby={locked && !disabled ? `${uid}-lock` : describedby}
    aria-valuetext={valuetext ? valuetext(thumb) : undefined}
    data-testid={testid}
    data-locked={locked ? 'true' : undefined}
    disabled={disabled || locked}
  />
</span>

<style>
  .rs {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-width: 0;
  }
  .rs input {
    flex: 1 1 auto;
    min-width: 0;
  }
  .lockbtn {
    flex: none;
    width: 30px;
    height: 30px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--warn);
    cursor: pointer;
    padding: 0;
  }
  .lockbtn.open {
    color: var(--accent-text);
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .lockbtn:disabled {
    color: var(--text-3);
    border-style: dashed;
    cursor: not-allowed;
  }
  .lockbtn :global(svg) {
    width: 15px;
    height: 15px;
  }
  @media (pointer: coarse) {
    .lockbtn {
      width: 44px;
      height: 44px;
    }
    /* The track's touch target: the slider's full 44 px row. Pinch zoom
       stays on; a horizontal drag is the slider's, a vertical one the
       page's scroll. */
    input[type='range'] {
      height: 44px;
      touch-action: pan-y;
    }
  }
</style>
