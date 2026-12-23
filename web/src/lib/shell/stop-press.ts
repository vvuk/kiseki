// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// When the emergency stop acts (web/README.md, "The emergency stop
// and overlays").
//
// A browser may spend a tap on stopping a momentum scroll (a fling): the
// button then gets `pointerdown` and `pointerup` but no `click`. A stop
// that waits for `click` misses that first tap. So a touch or pen press
// acts on a `pointerup`:
// - Each touch or pen contact that goes down on the stop is kept by its
//   pointer id, with the stop's rectangle at that `pointerdown`.
// - Its `pointerup` is seen wherever it is delivered (listeners on the
//   window: a pen is not captured by the stop as a finger is). It sends
//   when it comes up within `SLOP_PX` of the stop's rectangle as it was
//   at that contact's `pointerdown` or as it is at the `pointerup` (a
//   finger rolls a few pixels as it lifts; the stop may move under a
//   held finger when a banner appears). Farther away it sends nothing:
//   that is how a press is taken back.
// - When one contact sends, every contact then down on the stop is
//   spent: its lift sends nothing. Two fingers or a finger and a palm on
//   the stop are one press: exactly one `estop`, sent by the first of
//   them to lift near the stop; all lifting far away sends nothing. A
//   contact that goes down after the send is a new press.
// - A pointer that goes down anywhere ends its earlier contact (an up
//   the page never saw cannot leave a press waiting).
// - Never on `pointerdown` (a finger resting on the stop, or sliding onto
//   it, sends nothing); `pointercancel` ends a contact without sending;
//   an up with no down on the stop sends nothing.
// - The one `click` that may follow a press that sent is swallowed
//   (only that one, within `SWALLOW_MS`).
// A mouse and the keyboard (Enter, Space) keep the `click`; a held key
// does not repeat. Each press is its own request, also while an earlier
// one is in flight (`App.estop`): two taps send two. Only the emergency
// stop gets this rule: a missed first tap on any other control is safe,
// a tap that fires during a scroll on one is not.

/** How long after a touch press sent the stop its own `click` may still
 *  come (it follows `pointerup` at once; a tap the browser spent on a
 *  fling has none, so the window must not swallow a later, real one). */
export const SWALLOW_MS = 800;

/** How far outside the stop's rectangle a contact may lift and still
 *  press it, in CSS px (Chromium's touch slop is about 15 px: a tap it
 *  still counts as on the stop must count here too). */
export const SLOP_PX = 16;

/** The fields of a pointer event this rule reads. */
export interface PointerLike {
  pointerType: string;
  pointerId: number;
  clientX: number;
  clientY: number;
}

/** A rectangle in client coordinates (`getBoundingClientRect`). */
export interface RectLike {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

/** The fields of a click this rule reads: `detail` 0 is a click made by
 *  the keyboard; `pointerType` is set where the click is a PointerEvent. */
export interface ClickLike {
  detail: number;
  pointerType?: string;
}

/** Whether (x, y) is within `SLOP_PX` of `r`. */
export function near(r: RectLike, x: number, y: number): boolean {
  return x >= r.left - SLOP_PX && x <= r.right + SLOP_PX && y >= r.top - SLOP_PX && y <= r.bottom + SLOP_PX;
}

interface Contact {
  /** The stop's rectangle at this contact's `pointerdown`. */
  rect: RectLike;
  /** A contact of a press that has already sent. */
  spent: boolean;
}

export class StopPress {
  /** The touch and pen contacts that went down on the stop, by id. */
  private contacts = new Map<number, Contact>();
  /** Until when a pointer's click is the press already sent. */
  private swallowUntil = -Infinity;

  constructor(
    private readonly send: () => void,
    private readonly now: () => number = () => performance.now(),
  ) {}

  /** `pointerdown` on the stop, `rect` the stop's rectangle now. */
  down(e: PointerLike, rect: RectLike): void {
    if (e.pointerType === 'mouse') {
      // A mouse press: the click that follows is the mouse's own (a
      // browser whose click is no PointerEvent cannot say so).
      this.swallowUntil = -Infinity;
      return;
    }
    this.contacts.set(e.pointerId, { rect, spent: false });
  }

  /** `pointerup` anywhere, `rect` the stop's rectangle now. True when
   *  it sent. */
  up(e: PointerLike, rect: RectLike): boolean {
    const c = this.contacts.get(e.pointerId);
    if (e.pointerType === 'mouse' || !c) return false;
    this.contacts.delete(e.pointerId);
    if (c.spent) return false;
    if (!near(c.rect, e.clientX, e.clientY) && !near(rect, e.clientX, e.clientY)) return false;
    for (const o of this.contacts.values()) o.spent = true;
    this.swallowUntil = this.now() + SWALLOW_MS;
    this.send();
    return true;
  }

  /** `pointercancel` anywhere (the browser took the pointer, e.g. for a
   *  pan): that contact ends and sends nothing. */
  cancel(e: PointerLike): void {
    this.contacts.delete(e.pointerId);
  }

  /** `click` on the stop. True when it sent. */
  click(e: ClickLike): boolean {
    const byPointer = e.detail > 0 && e.pointerType !== 'mouse';
    if (byPointer && this.now() < this.swallowUntil) {
      this.swallowUntil = -Infinity;
      return false;
    }
    this.send();
    return true;
  }
}

/** Svelte action: the stop's press rule on `node` (a button); `send`
 *  runs once per press. Also keeps a held Enter or Space from repeating. */
export function stopPress(node: HTMLButtonElement, send: () => void): { update(s: () => void): void; destroy(): void } {
  let fire = send;
  const p = new StopPress(() => {
    if (!node.disabled) fire();
  });
  const rect = () => node.getBoundingClientRect();
  const down = (e: PointerEvent) => p.down(e, rect());
  // A pointer going down anywhere has ended any earlier contact with
  // that id (a lost up); a down on the stop then starts a new one.
  const anyDown = (e: PointerEvent) => p.cancel(e);
  const up = (e: PointerEvent) => void p.up(e, rect());
  const cancel = (e: PointerEvent) => p.cancel(e);
  const click = (e: MouseEvent) => p.click(e as MouseEvent & { pointerType?: string });
  const key = (e: KeyboardEvent) => {
    if (e.repeat && (e.key === 'Enter' || e.key === ' ')) e.preventDefault();
  };
  window.addEventListener('pointerdown', anyDown, true);
  node.addEventListener('pointerdown', down);
  // On the window, capturing: a contact's up or cancel is seen wherever
  // it is delivered and whatever stops its propagation.
  window.addEventListener('pointerup', up, true);
  window.addEventListener('pointercancel', cancel, true);
  node.addEventListener('click', click);
  node.addEventListener('keydown', key);
  return {
    update(s) {
      fire = s;
    },
    destroy() {
      window.removeEventListener('pointerdown', anyDown, true);
      node.removeEventListener('pointerdown', down);
      window.removeEventListener('pointerup', up, true);
      window.removeEventListener('pointercancel', cancel, true);
      node.removeEventListener('click', click);
      node.removeEventListener('keydown', key);
    },
  };
}
