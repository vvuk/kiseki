// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Setup's questions (save with errors, apply, leave a draft): one modal
// dialog at a time (`ui/AskDialog.svelte`), answered by a button or
// Escape (the `cancel` answer). The browser's own dialogs are not used.

export interface Choice<T extends string> {
  label: string;
  value: T;
  tone?: 'primary' | 'danger' | 'plain';
}

export interface Question<T extends string = string> {
  title: string;
  body?: string;
  /** Lines shown as a list under the body (diagnostics, files). */
  items?: string[];
  choices: Choice<T>[];
  /** The answer of Escape or a click outside. */
  cancel: T;
}

interface Pending {
  q: Question;
  resolve(v: string): void;
}

class Asker {
  current = $state.raw<Question | null>(null);
  private queue: Pending[] = [];
  private active: Pending | null = null;

  ask<T extends string>(q: Question<T>): Promise<T> {
    return new Promise<T>((resolve) => {
      this.queue.push({ q, resolve: resolve as (v: string) => void });
      if (!this.active) this.next();
    });
  }

  answer(v: string): void {
    const a = this.active;
    this.active = null;
    this.current = null;
    a?.resolve(v);
    this.next();
  }

  private next(): void {
    const n = this.queue.shift();
    if (!n) return;
    this.active = n;
    this.current = n.q;
  }
}

export const asker = new Asker();
export const ask = <T extends string>(q: Question<T>) => asker.ask(q);
