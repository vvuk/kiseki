// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The one confirmation pattern of the app (with `AskLine.svelte`, which
// shows the question). An asking action's own button only arms the
// question, with its target captured then (a file, an object, a job);
// only the question's act button sends, and it sends to that captured
// target. The question is withdrawn when `valid` says the target changed
// or is gone (or the action is no longer possible), on Esc, on the safe
// button and after ASK_MS. Each panel copy (a tab's panel, a popover)
// owns its own `Ask`: they never share an armed question.

export class Ask<T = null> {
  #q = $state<{ key: string; target: T } | null>(null);

  /** `valid(key, target)`: the armed question still applies. Read in an
   *  effect, so it must be built during a component's initialisation. */
  constructor(valid?: (key: string, target: T) => boolean) {
    if (valid) {
      $effect(() => {
        const q = this.#q;
        if (q && !valid(q.key, q.target)) this.#q = null;
      });
    }
  }

  /** The armed question's key, or null. */
  get key(): string | null {
    return this.#q?.key ?? null;
  }

  /** The armed question's target (undefined when none is armed). */
  get target(): T | undefined {
    return this.#q?.target;
  }

  is(key: string): boolean {
    return this.#q?.key === key;
  }

  /** Arm the question `key` about `target`. The arming button never
   *  sends: pressed again while its question is open, it changes nothing
   *  (the question keeps its captured target and its guard time). */
  arm(key: string, target: T): void {
    if (this.#q?.key === key) return;
    this.#q = { key, target };
  }

  withdraw(): void {
    this.#q = null;
  }

  /** For the question's act button: the armed question if it is `key`
   *  (withdrawn now), else null (nothing to send). */
  take(key: string): { key: string; target: T } | null {
    const q = this.#q;
    if (!q || q.key !== key) return null;
    this.#q = null;
    return q;
  }
}
