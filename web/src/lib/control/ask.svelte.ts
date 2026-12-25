// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The one confirmation pattern of the app (with `AskButton.svelte`, the
// button that shows it). The first press of an asking action's button
// only arms it, with its target captured then (a file, an object, a job);
// the button then says "Confirm", and a second press sends, to that
// captured target. For ASK_GUARD_MS after arming nothing is taken, so a
// double click never confirms. It is withdrawn when `valid` says the
// target changed or is gone (or the action is no longer possible), on
// Esc, on the button's X and after ASK_MS. Each panel copy (a tab's
// panel, a popover) owns its own `Ask`: they never share an armed action.

/** An armed action left alone is withdrawn after this long. */
export const ASK_MS = 10_000;
/** A press is ignored this long after the action was armed. */
export const ASK_GUARD_MS = 500;
/** The guard in force: ASK_GUARD_MS; the unit tests of what an action
 *  sends set it to 0 (the guard has tests of its own). */
export const askGuard = { ms: ASK_GUARD_MS };

/** For the guard time, a pointer's click inside `r` does nothing: the
 *  button there has just gone or moved. The emergency stop always gets
 *  its click, and so does the keyboard (`detail` 0). */
export function swallowClicks(r: DOMRect): void {
  if (askGuard.ms <= 0) return;
  const f = (e: MouseEvent) => {
    if (e.detail === 0 || e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) return;
    if (e.target instanceof Element && e.target.closest('[data-testid="estop"]')) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  window.addEventListener('click', f, true);
  setTimeout(() => window.removeEventListener('click', f, true), askGuard.ms);
}

export class Ask<T = null> {
  #q = $state<{ key: string; target: T } | null>(null);
  #ready = $state(false);

  /** `valid(key, target)`: the armed action still applies. Read in an
   *  effect, so it must be built during a component's initialisation.
   *  `onexpire`: called when ASK_MS withdrew it. */
  constructor(valid?: (key: string, target: T) => boolean, onexpire?: () => void) {
    if (valid) {
      $effect(() => {
        const q = this.#q;
        if (q && !valid(q.key, q.target)) this.#q = null;
      });
    }
    $effect(() => {
      if (!this.#q) return;
      const g = setTimeout(() => (this.#ready = true), askGuard.ms);
      const t = setTimeout(() => {
        this.#q = null;
        onexpire?.();
      }, ASK_MS);
      return () => {
        clearTimeout(g);
        clearTimeout(t);
      };
    });
  }

  /** The armed action's key, or null. */
  get key(): string | null {
    return this.#q?.key ?? null;
  }

  /** The armed action's target (undefined when none is armed). */
  get target(): T | undefined {
    return this.#q?.target;
  }

  /** The guard time is over: a press confirms. */
  get ready(): boolean {
    return this.#q !== null && this.#ready;
  }

  is(key: string): boolean {
    return this.#q?.key === key;
  }

  /** Arm the action `key` on `target`. Armed already, it changes nothing
   *  (it keeps its captured target and its guard time). */
  arm(key: string, target: T): void {
    if (this.#q?.key === key) return;
    this.#ready = askGuard.ms <= 0;
    this.#q = { key, target };
  }

  withdraw(): void {
    this.#q = null;
  }

  /** For the confirming press: the armed action if it is `key` and its
   *  guard time is over (withdrawn now), else null (nothing to send). */
  take(key: string): { key: string; target: T } | null {
    const q = this.#q;
    if (!q || q.key !== key || !this.#ready) return null;
    this.#q = null;
    return q;
  }
}
