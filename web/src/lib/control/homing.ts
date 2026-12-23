// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What a question about homing, probing or moving says about the nozzle
// and the bed: the same words in every panel.
import type { App } from '../shell/app.svelte';
import { fmt } from '../monitor/format';

/** `text`, after a refusal that the nozzle may rest on the bed with that
 *  warning in front. */
export function bedText(app: App, text: string): string {
  return app.onBed.text === null ? text : `The nozzle may be resting on the bed: lift Z first. The daemon may refuse only once, and the next try presses the nozzle harder on the bed. ${text}`;
}

/** Homing these axes (none: all) brings Z down. */
export const homesZ = (axes: readonly string[]) => axes.length === 0 || axes.includes('z');

/** A homing whose question is `text`; `yes` is its button. */
export function homeAsk(app: App, axes: readonly string[]): { text: string; yes: string } {
  const what = axes.length === 0 ? 'Home all axes' : `Home ${axes.map((a) => a.toUpperCase()).join(' and ')}`;
  return { text: bedText(app, `${what} without lifting it?`), yes: `${axes.length === 0 ? 'Home all' : what} without lifting` };
}

/** What a move of X and Y at this height has to be looked at for. */
export function sidewaysText(zHomed: boolean, z: number | null | undefined): string {
  const at = zHomed && z != null ? `The nozzle is at Z ${fmt(z, 2)} mm and stays at that height.` : 'Z is not homed, so the height of the nozzle is not known; it stays where it is.';
  return `${at} Check that nothing is in the way: clips, a print, the bed itself.`;
}

/** Below this height a sideways move is offered a raise first, mm. */
export const LOW_Z = 5;
/** The height that raise goes to, mm. */
export const RAISED_Z = 10;
