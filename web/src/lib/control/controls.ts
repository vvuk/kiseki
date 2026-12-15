// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The control page's enable rules (docs/daemon-front-door-proposal.md
// section 5) and the console line of a macro call. The daemon stays the
// authority: a control enabled here may still be refused, and the refusal
// is shown.
import type { MacroInfo, Summary } from '../api/types';

/** Which controls the page enables in a daemon state. */
export interface Enabled {
  /** Jog and per-axis home (idle only; jog also needs homed axes). */
  move: boolean;
  /** A heater target, a fan. */
  heat: boolean;
  /** Every heater off (idle only; see `allOffBlocked`). */
  allOff: boolean;
  /** Start a print. */
  print: boolean;
  /** Run a macro (during a job the daemon refuses one off the allow-list). */
  macros: boolean;
}

const NONE: Enabled = { move: false, heat: false, allOff: false, print: false, macros: false };

/** The controls enabled for `summary` (null: no state yet, or the
 *  connection is not open). An emergency stop is always enabled and is not
 *  listed here. */
export function enabled(summary: Summary | null): Enabled {
  switch (summary) {
    case 'idle':
      return { move: true, heat: true, allOff: true, print: true, macros: true };
    case 'printing':
    case 'paused':
      return { move: false, heat: true, allOff: false, print: false, macros: true };
    default:
      return NONE;
  }
}

/** Why "All heaters off" is disabled, or null when the page enables it.
 *  It is a convenience, not a safety stop (that is the emergency stop), and
 *  the daemon takes it only while the printer is idle (user decision
 *  2026-12-07): summary idle, nothing running on the command queue, no
 *  eddy calibration session open. `summary` null: no state yet, or the
 *  connection is not open. */
export function allOffBlocked(
  summary: Summary | null,
  running: string | null | undefined,
  eddySession: boolean,
): string | null {
  switch (summary) {
    case 'idle':
      break;
    case 'printing':
    case 'paused':
      return `Only while the printer is idle: a job is ${summary} (the emergency stop is the safety stop)`;
    case 'faulted':
      return 'The machine is faulted: a fault turns every heater off';
    case null:
      return 'Not connected';
    default:
      return 'Only while the printer is idle: no machine';
  }
  if (running) return `Only while the printer is idle: ${running} is running`;
  if (eddySession) return 'Only while the printer is idle: an eddy calibration session is open';
  return null;
}

/** A fan slider's position: the duty as a whole percent (0 when
 *  unknown). The slider is not bound to the duty, so after
 *  a refused change the page puts it back here. */
export function fanPercent(duty: number | null | undefined): number {
  return Math.round((duty ?? 0) * 100);
}

/** Jog steps, mm. */
export const JOG_STEPS = [0.1, 1, 10, 50] as const;
/** Extruder steps, filament mm. */
export const E_STEPS = [1, 5, 10] as const;

/** A parameter value of a macro call as written in its G-code line, or an
 *  error message. Numbers and booleans are written bare; strings always
 *  quoted (`\"` and `\\` escaped). An empty value is left out. */
function arg(p: MacroInfo['params'][number], v: string): { text: string } | { error: string } | null {
  const t = v.trim();
  if (t === '') return null;
  switch (p.type) {
    case 'number':
      return Number.isFinite(Number(t)) ? { text: t } : { error: `${p.name}: \`${t}\` is not a number` };
    case 'bool':
      return t === 'true' || t === 'false' ? { text: t } : { error: `${p.name}: true or false` };
    case 'string':
      return { text: `"${v.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"` };
  }
}

/** The console line calling `m` with `values` (by parameter name), or an
 *  error: a required parameter left empty, a value of the wrong type. */
export function macroLine(m: MacroInfo, values: Record<string, string>): { line: string } | { error: string } {
  const parts = [m.name];
  for (const p of m.params) {
    const a = arg(p, values[p.name] ?? '');
    if (a === null) {
      if (p.required) return { error: `${p.name} is required` };
      continue;
    }
    if ('error' in a) return a;
    parts.push(`${p.name}=${a.text}`);
  }
  return { line: parts.join(' ') };
}

/** The speed and flow sliders, percent (the daemon takes 1..1000; a value
 *  set outside the slider's range by a line shows in the number). */
export const FACTOR_MIN = 10;
export const FACTOR_MAX = 300;
export const FACTOR_STEP = 5;
