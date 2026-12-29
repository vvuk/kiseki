// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The control page's enable rules and the console line of a macro call. The daemon stays the
// authority: a control enabled here may still be refused, and the refusal
// is shown.
import type { MacroInfo, Summary } from '../api/types';
import { macroSpec, parseNum } from './numbers';

/** Why a control is off while a job runs or is paused: a tooltip and the
 *  title bar's lock say it, not a line in the panel (`LockLine`). */
export const JOB_WHY = 'Unavailable while a job is running.';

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
      return JOB_WHY;
    case 'faulted':
      return 'The machine is faulted: a fault turns every heater off';
    case null:
      return 'Not connected';
    default:
      return 'Only while the printer is idle: no machine';
  }
  if (running) return `Only while the printer is idle: ${runningWhy(running)}`;
  if (eddySession) return 'Only while the printer is idle: an eddy calibration session is open';
  return null;
}

/** Why a control waits while the daemon runs `command`. */
export const runningWhy = (command: string): string => `${command} is running`;
/** Why a control waits while this page's own command is on its way. */
export const SENDING_WHY = 'A command is being sent';
/** Why a control waits while the nozzle is lifted off the bed. */
export const LIFTING_WHY = 'Z is being lifted';
/** A reason that comes and goes with every command or job: only in the
 *  control's tooltip, never as a line in the panel. */
export const passingWhy = (why: string | null): boolean => why === JOB_WHY || why === SENDING_WHY || why === LIFTING_WHY || why?.endsWith(' is running') === true;

/** What the enable rules read of the page's connection (the `App`). */
export interface StateSource {
  link: string;
  /** The daemon's API does not match this page's (null: it does). */
  problem: string | null;
  /** Every panel's values are current (this connection's snapshot is in). */
  panelsLive: boolean;
  /** Why they are not (shown in the reason). */
  staleWhy: string | null;
}

/** Why the page cannot act on the printer's state now (null: it can):
 *  the link is not open, or it is open and the values are not current
 *  yet (just after a reconnect or a daemon restart, before the snapshot:
 *  the shell says Updating or State unknown). A control that acts on the
 *  state (targets, jog, job actions, the stage 1 panels' controls too)
 *  is disabled with this reason; the emergency stop is not gated by it. */
export function stateWhy(app: StateSource): string | null {
  if (app.link !== 'open' || app.problem) return 'Not connected';
  if (!app.panelsLive) return `State not live: ${app.staleWhy ?? 'waiting for the current values'}`;
  return null;
}

/** `summary` while the state is live (`stateWhy` null), else null: what
 *  `enabled` and `allOffBlocked` take. */
export function liveSummary(app: StateSource, summary: Summary | null): Summary | null {
  return stateWhy(app) ? null : summary;
}

/** Why there is no machine to act on in `summary` (null: there is one:
 *  idle, printing or paused). `blocked`: `stateWhy`, which wins. */
function noMachine(blocked: string | null, summary: Summary | null): string | null {
  if (blocked) return blocked;
  switch (summary) {
    case 'idle':
    case 'printing':
    case 'paused':
      return null;
    case 'faulted':
      return 'The machine is faulted: Recover first (Machine panel or the banner)';
    case 'connecting':
      return 'The machine is coming up';
    case 'no-device':
      return 'No device: the machine is not up';
    case 'config-error':
      return 'The config has errors: no machine';
    case 'shutdown':
      return 'The machine is shut down';
    case null:
      return 'No state yet';
  }
}

/** Why each control of the printing panels is disabled (null: enabled),
 *  shown in the panel's lock line and the control's description. The one table of reasons; `enabled`
 *  above is its yes/no form for the older panels. The daemon still
 *  decides: an enabled control may be refused, and the refusal shows in
 *  the banner. */
export interface Reasons {
  /** Jog, home, enable and release the motors, read the endstops: idle
   *  only (moves are refused during a job, paused or not). Jog also
   *  needs the axis homed (`jogWhy`). */
  move: string | null;
  /** A heater target, a fan, a preheat preset: also during a job. */
  heat: string | null;
  /** Speed and flow factors: also during a job. */
  factors: string | null;
  /** The live G-code offset: whenever the connection is open (the daemon
   *  takes it in every state; it is kept across recover). */
  offset: string | null;
  /** A tuning line through the console (`SET_PRESSURE_ADVANCE`,
   *  `SET_VELOCITY_LIMIT`): idle only. During a job the console takes
   *  only heater, fan, factor, offset, object and LED lines. */
  tuneLine: string | null;
  /** Start a print (idle only). */
  print: string | null;
  /** Run a macro: also during a job, where every line it yields goes
   *  through the job's allow-list (a macro that moves is refused at its
   *  first move). */
  macro: string | null;
  /** Pause, resume, cancel the job. */
  pause: string | null;
  resume: string | null;
  cancel: string | null;
}

/** The reasons for `summary` and the job's state (`none` or absent: no
 *  job). `blocked`: why the state cannot be acted on now (`stateWhy`:
 *  not connected, or not live yet); it is every control's reason then. */
export function reasons(blocked: string | null, summary: Summary | null, jobState: string | null = null): Reasons {
  const none = noMachine(blocked, summary);
  const inJob = summary === 'printing' || summary === 'paused';
  const job = jobState && jobState !== 'none' ? jobState : null;
  const notConnected = blocked;
  return {
    move: none ?? (inJob ? JOB_WHY : null),
    heat: none,
    factors: none,
    offset: notConnected,
    tuneLine: none ?? (inJob ? JOB_WHY : null),
    print: none ?? (inJob ? JOB_WHY : null),
    macro: none,
    pause: notConnected ?? (job === 'running' ? null : job ? `The job is ${job}` : 'No job is printing'),
    resume: notConnected ?? (job === 'paused' || job === 'pausing' ? null : job ? `The job is ${job}, not paused` : 'No job'),
    cancel: notConnected ?? (job && !['cancelling', 'done', 'cancelled', 'failed'].includes(job) ? null : job ? `The job is ${job}` : 'No job'),
  };
}

/** Why a jog of `axis` is disabled (null: enabled): the move rule, then
 *  the axis must be homed (E: no homing; the daemon refuses it while the
 *  hotend is below its min-extrude-temp). */
export function jogWhy(r: Reasons, axis: 'x' | 'y' | 'z' | 'e', homed: { x: boolean; y: boolean; z: boolean } | null): string | null {
  if (r.move) return r.move;
  if (axis === 'e') return null;
  if (!homed) return 'No toolhead: the printer serves none';
  if (!homed[axis]) return `${axis.toUpperCase()} is not homed: home it first`;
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
 *  error message. Numbers (read by `numbers.ts`: plain decimal within
 *  the parameter's min and max, written as typed) and booleans are
 *  written bare; strings always quoted (`\"` and `\\` escaped). An empty
 *  value is left out. */
function arg(p: MacroInfo['params'][number], v: string): { text: string } | { error: string } | null {
  const t = v.trim();
  if (t === '') return null;
  switch (p.type) {
    case 'number': {
      const r = parseNum(t, macroSpec(p.name, p.min, p.max));
      return r.ok ? { text: t } : { error: r.why };
    }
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

/** Why each action of the Machine panel (and its popover, and the fault
 *  banner's Recover) is disabled (null: enabled). The daemon still
 *  decides; a refusal shows in the banner. */
export interface MachineReasons {
  /** `machine.recover`: faulted (or idle: a no-op the daemon takes). */
  recover: string | null;
  /** `session.reconnect`: end the session and bring it up again. */
  reconnect: string | null;
  /** `config.reload`. */
  reload: string | null;
  /** `machine.abort`: the running console or typed command; not during
   *  a job (cancel it, or the emergency stop). */
  abort: string | null;
  /** `queue.clear`: commands waiting behind the running one. */
  clear: string | null;
  /** `machine.skip_dwell`: a dwell (G4) being waited out. */
  skip: string | null;
}

/** The Machine actions' reasons for `summary` and the queue
 *  (`running`: the command running, `pending`: how many wait). */
export function machineReasons(blocked: string | null, summary: Summary | null, running: string | null | undefined, pending: number | null | undefined): MachineReasons {
  if (blocked) return { recover: blocked, reconnect: blocked, reload: blocked, abort: blocked, clear: blocked, skip: blocked };
  const s = summary ?? 'no state';
  const inJob = summary === 'printing' || summary === 'paused';
  const machine = summary === 'idle' || inJob;
  return {
    recover: summary === 'faulted' || summary === 'idle' ? null : `Nothing to recover: the printer is ${s}`,
    reconnect: ['no-device', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') ? null : inJob ? `Not during a job (${s}): cancel it first` : `Not while ${s}`,
    // While connecting too: the reload waits for the bring-up, then runs.
    reload: ['config-error', 'no-device', 'connecting', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') ? null : inJob ? `Not during a job (${s}): cancel it first` : `Not while ${s}`,
    abort: inJob ? `Not during a job (${s}): cancel the job, or the emergency stop` : !running ? 'No command is running' : null,
    clear: !machine ? `No machine (${s})` : !pending ? 'No command is waiting' : null,
    skip: !machine ? `No machine (${s})` : null,
  };
}

/** Every reason the Objects panel's Exclude is disabled, each said, the
 *  state's first (`stateWhy`: not connected, or the state not live, as
 *  every other control): the job's state, a request in flight, the last
 *  object left. Empty: it can be sent. */
export function excludeReasons(blocked: string | null, jobState: string | null, excluding: boolean, live: number): string[] {
  const out: string[] = [];
  if (blocked) out.push(`${blocked}.`);
  if (jobState !== null && !['running', 'pausing', 'paused'].includes(jobState)) out.push(`The job is ${jobState}: only a running, pausing or paused job takes exclusions.`);
  if (excluding) out.push('A request is in flight.');
  if (live <= 1) out.push('It is the last object left: it cannot be excluded.');
  return out;
}
