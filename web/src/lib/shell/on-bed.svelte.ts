// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// "The nozzle may be resting on the bed": what a printer that homes on a
// load cell says when it refuses to home or probe. The daemon may refuse
// only once, and the next try presses harder, so the page keeps it until
// Z was lifted or homed.
//
// It is set by any answer, console entry or event the daemon marks
// (`nozzle_on_bed`), and cleared by the page's own lift and by Z's
// "homed" event. All of them carry the daemon's time and the newest wins,
// so the log and the console the daemon replays after a reload (in any
// order) give the same state again. An answer has no time and no replay:
// the state is kept in sessionStorage too. A refusal of another client's
// `machine.home` is in no log, so this page does not see it.
import type { ConsoleEntry, Event } from '../api/types';

const KEY = 'kiseki.on-bed';

/** The newest thing known: at `t` (the clock of daemon `instance`), the
 *  refusal's words, or null: cleared. */
interface Known {
  instance: string | null;
  t: number;
  text: string | null;
}

export class OnBed {
  #known = $state.raw<Known>(load());
  /** The newest daemon time seen: the time of what has none itself. */
  #now = -1;

  /** The daemon's words while the nozzle may rest on the bed, or null. */
  get text(): string | null {
    return this.#known.text;
  }

  /** A connection to daemon `instance`. A restarted one has a new clock:
   *  what is known is older than all it will say. */
  hello(instance: string): void {
    if (this.#known.instance === instance) return;
    this.#now = -1;
    this.#set({ instance, t: -1, text: this.#known.text });
  }

  refused(message: string): void {
    this.#set({ ...this.#known, t: Math.max(this.#now, this.#known.t), text: message });
  }

  lifted(): void {
    this.#set({ ...this.#known, t: Math.max(this.#now, this.#known.t), text: null });
  }

  console(e: ConsoleEntry): void {
    this.#at(e.t_s, e.error?.data?.nozzle_on_bed ? e.error.message : undefined);
  }

  event(e: Event): void {
    const homed = e.motors?.change === 'homed' && e.motors.axis === 'z';
    this.#at(e.t_s, e.nozzle_on_bed ? e.message : homed ? null : undefined);
  }

  /** Something the daemon said at `t`; `text` undefined: not about this. */
  #at(t: number, text: string | null | undefined): void {
    this.#now = Math.max(this.#now, t);
    if (text !== undefined && t > this.#known.t) this.#set({ ...this.#known, t, text });
  }

  #set(k: Known): void {
    this.#known = k;
    try {
      sessionStorage.setItem(KEY, JSON.stringify(k));
    } catch {
      // No storage (a private window): a reload forgets an answer.
    }
  }
}

function load(): Known {
  try {
    const k = JSON.parse(sessionStorage.getItem(KEY) ?? 'null') as Partial<Known> | null;
    if (k && typeof k.t === 'number') {
      return { instance: typeof k.instance === 'string' ? k.instance : null, t: k.t, text: typeof k.text === 'string' ? k.text : null };
    }
  } catch {
    // No storage, or not ours: nothing known.
  }
  return { instance: null, t: -1, text: null };
}
