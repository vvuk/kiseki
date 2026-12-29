// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Calibrate page's tools: their names and order, which ones the
// printer has, and what runs now and in which tool. All read from the
// daemon's objects and logs, so a reload or another browser agrees.
import type { Objects, Want } from '../api/objects';
import { isLevelOp, LEVEL_LINE } from '../control/capabilities';
import type { DaemonObj, EddyCalibrationObj, Event, HeaterObj, ProbeObj } from '../api/types';

export type ToolId = 'heaters' | 'eddy-probe' | 'load-cell' | 'bed-mesh' | 'input-shaper';

export const TOOLS: readonly { id: ToolId; label: string }[] = [
  { id: 'heaters', label: 'Heaters' },
  { id: 'eddy-probe', label: 'Eddy probe' },
  { id: 'load-cell', label: 'Load cell' },
  { id: 'bed-mesh', label: 'Bed mesh' },
  { id: 'input-shaper', label: 'Input shaper' },
];

/** What the page itself, its load cell and its bed mesh tool read (the
 *  others follow their own objects). */
export const CALIBRATION_WANT: Want = {
  daemon: ['summary', 'queue_running'],
  machine: ['state', 'mesh_correction'],
  toolhead: ['homed'],
  mesh: null,
  // Whole: a daemon refuses a field it does not have, and an older one has
  // no `quad_gantry_level`.
  capabilities: null,
  'heaters.*': ['control'],
  'probes.*': ['kind', 'z_endstop'],
  'calibration.eddy': ['session', 'probe'],
};

/** The tool an address names (`?section=`), or null. `resonance` is the
 *  input shaper tool's older name. */
export function sectionOf(hash: string): ToolId | null {
  const q = hash.split('?')[1];
  const id = q ? new URLSearchParams(q).get('section') : null;
  if (id === 'resonance') return 'input-shaper';
  return TOOLS.find((t) => t.id === id)?.id ?? null;
}

/** The kinds of the printer's probes; null while there is no machine to
 *  say. */
function probeKinds(o: Objects): string[] | null {
  if (o.get<{ state?: string | null }>('machine')?.state == null) return null;
  return o.members<ProbeObj>('probes').map((p) => p.value.kind);
}

/** There is a machine to say what the config has. */
export const machineKnown = (o: Objects): boolean => probeKinds(o) !== null;

/** The heater being calibrated now, or null. */
export function heaterRunning(o: Objects): string | null {
  return o.members<HeaterObj>('heaters').find((h) => h.value.control === 'calibration')?.name ?? null;
}

export interface Running {
  /** Null: a G-code line, which one is not known. */
  tool: ToolId | null;
  /** What runs, in words. */
  text: string;
  /** What ends it. */
  stop: 'machine.abort' | 'eddy.abort';
  /** Its stop halts the machine: it has to be recovered and homed again.
   *  `maybe`: that depends on the line. */
  halts: boolean | 'maybe';
  /** It may leave the nozzle on the bed: homing all axes lifts it, unless the hop of Z is 0. */
  taps?: true;
}

/** What a stop button and the line beside it say, before it is pressed. */
export function stopText(r: Pick<Running, 'stop' | 'halts' | 'taps'>): { label: string; after: string | null } {
  if (r.stop === 'eddy.abort') return { label: 'Abort', after: null };
  if (r.halts === 'maybe') return { label: 'Stop (may halt the printer)', after: 'If it halts the printer: Recover, then home again.' };
  return r.halts ? { label: 'Stop (halts the printer)', after: r.taps ? 'After it: Recover, then home all axes. If the hop of Z is 0, or to home X or Y alone, raise Z first (FORCE_MOVE Z=2).' : 'After it: Recover, then home again.' } : { label: 'Stop', after: null };
}

/** What stops the eddy probe's calibration moves. */
export const SWEEP: Running = { tool: 'eddy-probe', text: 'the calibration moves', stop: 'machine.abort', halts: true };
/** The line that homes Z by touching the bed with the nozzle. */
export const TAP_HOME = 'HOME_AXIS Z METHOD=tap';
/** The progress name of `eddy.sensitivity`. */
export const SENSITIVITY_OP = 'eddy-sensitivity';
/** What stops a homing by tap and the sensitivity's measurement. */
export const TAPPING = { stop: 'machine.abort', halts: true, taps: true } as const;
/** What stops the bed mesh and Level Z; the load cell's delay is the same. */
export const HALTING = { stop: 'machine.abort', halts: true } as const;

/** The tool a console line belongs to, or null. */
export function lineTool(line: string): 'load-cell' | 'bed-mesh' | null {
  if (/^\s*LOAD_CELL_(READ|CALIBRATE_DELAY)\b/i.test(line)) return 'load-cell';
  if (/^\s*BED_MESH_CALIBRATE\b/i.test(line) || LEVEL_LINE.test(line)) return 'bed-mesh';
  return null;
}

/** What the page knows beyond the objects: the log, the console and the
 *  lines it sent that are not answered yet (`App`). */
export interface Logs {
  events: readonly Event[];
  console: readonly { t_s: number | null }[];
  lines: readonly string[];
}

/** The progress lines of operation `op` running now: those since its last
 *  end (`ended: …`, or the result's own event `endedBy`). */
export function runLines(events: readonly Event[], op: string, endedBy: RegExp): string[] {
  const out: string[] = [];
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i];
    if (e.progress === op) {
      const m = e.message.startsWith(`${op}: `) ? e.message.slice(op.length + 2) : e.message;
      if (m.startsWith('ended: ')) break;
      out.unshift(m);
    } else if (endedBy.test(e.message)) break;
  }
  return out;
}

/** The calibration running (or open) now, or null. The daemon names a
 *  running console line only as `gcode.run`: which one it is comes from
 *  the line this page sent, else from the mesh's own progress. Any other
 *  line (another client's load cell command, a mesh before its first
 *  progress) has no tool. */
export function runningTool(o: Objects, logs: Logs): Running | null {
  const queue = o.get<DaemonObj>('daemon')?.queue_running ?? null;
  const heater = heaterRunning(o);
  if (heater || queue === 'heater.calibrate') {
    return { tool: 'heaters', text: heater ? `calibrating heater "${heater}"` : 'a heater calibration', stop: 'machine.abort', halts: false };
  }
  const session = o.get<EddyCalibrationObj>('calibration.eddy')?.session;
  if (session) {
    return session.step === 'sweeping'
      ? SWEEP
      : { tool: 'eddy-probe', text: 'a calibration is open', stop: 'eddy.abort', halts: false };
  }
  if (queue === 'resonance.measure') return { tool: 'input-shaper', text: 'a resonance measurement', stop: 'machine.abort', halts: false };
  if (queue === 'eddy.sensitivity') return { tool: 'eddy-probe', text: "measuring the tap's sensitivity", ...TAPPING };
  if (queue === 'gcode.run') {
    if (logs.lines.includes(TAP_HOME)) return { tool: 'eddy-probe', text: 'homing Z by tap', ...TAPPING };
    for (const line of logs.lines) {
      const tool = lineTool(line);
      // Only a reading of the load cell moves nothing.
      if (tool) return { tool, text: line, stop: 'machine.abort', halts: !/^\s*LOAD_CELL_READ\b/i.test(line) };
    }
    const e = logs.events.filter((x) => x.progress !== null).at(-1);
    const since = logs.console.at(-1)?.t_s ?? -Infinity;
    if (e && e.t_s > since && (e.progress === 'bed-mesh' || isLevelOp(e.progress))) {
      return { tool: 'bed-mesh', text: isLevelOp(e.progress) ? 'levelling Z' : 'measuring the bed mesh', ...HALTING };
    }
    return { tool: null, text: 'A G-code command', stop: 'machine.abort', halts: 'maybe' };
  }
  return null;
}

/** The tools to show: only those the printer has the hardware for. One
 *  the daemon does not say anything about is offered (it refuses what it
 *  cannot do), except the load cell, which needs its probe object. One
 *  with something running is never hidden. */

export function toolsOf(o: Objects, running: ToolId | null): ToolId[] {
  const kinds = probeKinds(o);
  const eddy = o.get<EddyCalibrationObj>('calibration.eddy');
  const has = (id: ToolId): boolean => {
    if (id === running) return true;
    if (id === 'eddy-probe') return kinds === null || eddy?.probe != null || kinds.includes('eddy');
    if (id === 'load-cell') return kinds?.includes('load_cell') ?? false;
    return true;
  };
  return TOOLS.map((t) => t.id).filter(has);
}

/** Why a panel with these controls is not removed now (`PanelDef.busy`),
 *  or null. */
export function calibrationBusy(o: Objects, logs: Logs): string | null {
  switch (runningTool(o, logs)?.tool) {
    case 'heaters':
      return 'a heater calibration is running in it';
    case 'eddy-probe':
      return o.get<EddyCalibrationObj>('calibration.eddy')?.session ? 'an eddy probe calibration is open in it' : 'the eddy probe is tapping the bed in it';
    case 'load-cell':
      return 'a load cell command is running in it';
    case 'bed-mesh':
      return 'a bed mesh or Z levelling is running in it';
    case 'input-shaper':
      return 'a resonance measurement is running in it';
    default:
      return null;
  }
}
