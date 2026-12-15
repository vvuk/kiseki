// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Macros panel's state: the config's macros (`macros.list`, read on
// every hello), run as console lines on the app's connection.
import type { MacroInfo } from '../api/types';
import type { App } from '../shell/app.svelte';
import { macroLine } from './controls';

export class MacrosModel {
  /** The config's macros, hidden ones included. */
  macros = $state.raw<MacroInfo[]>([]);
  private detach: (() => void) | null = null;

  constructor(readonly app: App) {}

  start(): void {
    if (this.detach) return;
    this.detach = this.app.attach({ hello: () => void this.load() });
  }

  stop(): void {
    this.detach?.();
    this.detach = null;
  }

  async load(): Promise<void> {
    try {
      this.macros = (await this.app.client.call('macros.list', {})).macros;
    } catch {
      // Shown as no macros; the next hello loads again.
    }
  }

  /** Run macro `m` with the form's `values` as a console line (it shows in
   *  the shared console like a typed line). */
  run(m: MacroInfo, values: Record<string, string>): Promise<void> {
    const r = macroLine(m, values);
    if ('error' in r) {
      this.app.refuse(m.name, r.error);
      return Promise.resolve();
    }
    this.app.clearFailure(m.name);
    return this.app.send(r.line);
  }
}
