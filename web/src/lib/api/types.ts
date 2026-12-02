// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Typed model of the daemon API (docs/daemon-proposal.md, section 4).
// Mirrors crates/kiseki-api/src/lib.rs; schema-check.ts makes the type
// checker compare it with fixture.json, which a Rust test writes from the
// Rust types. `null` stands for a Rust `None`.

/** The API version this page understands (`kiseki_api::API_VERSION`). */
export const API_VERSION = 0;
/** The WebSocket's path on the daemon's port (`kiseki_api::WS_PATH`). */
export const WS_PATH = '/api/ws';
/** Upload path prefix: `PUT /api/files/NAME` (`kiseki_api::FILES_PATH`). */
export const FILES_PATH = '/api/files/';
/** Largest upload, bytes (`kiseki_api::MAX_UPLOAD`). */
export const MAX_UPLOAD = 256 * 1024 * 1024;

type N = number | null;
type S = string | null;

// The string enums as value lists (the types derive from them):
// schema.test.ts compares each list with the Rust enum's variants, which
// the fixture carries in `enums`.
export const SUMMARIES = [
  'config-error',
  'no-device',
  'connecting',
  'idle',
  'printing',
  'paused',
  'faulted',
  'shutdown',
] as const;
export type Summary = (typeof SUMMARIES)[number];
export const ERROR_CODES = [
  'bad-request',
  'unknown-method',
  'state',
  'refused',
  'fault',
  'busy',
  'cancelled',
  'not-found',
  'io',
  'too-large',
  'stale',
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];
export const TOPICS = ['state', 'event', 'console', 'job'] as const;
export type Topic = (typeof TOPICS)[number];
export const SESSIONS = ['none', 'connecting', 'up', 'closing'] as const;
export type Session = (typeof SESSIONS)[number];
export const LEVELS = ['info', 'warn', 'error'] as const;
export type Level = (typeof LEVELS)[number];
export const RELOAD_OUTCOMES = ['unchanged', 'invalid', 'reloaded'] as const;
export type ReloadOutcome = (typeof RELOAD_OUTCOMES)[number];
export const ABORT_EFFECTS = ['nothing', 'signalled', 'not-abortable'] as const;
export type AbortEffect = (typeof ABORT_EFFECTS)[number];

export interface Hello {
  type: 'hello';
  api: number;
  daemon: string;
  printer: string;
  instance: string;
  methods: string[];
}

export interface ApiError {
  code: ErrorCode;
  message: string;
  summary: Summary | null;
}

export interface Response {
  id: N;
  result?: unknown;
  error?: ApiError;
}

export interface ConfigState {
  ok: boolean;
  file: string;
  errors: string[];
}

export interface DeviceState {
  name: string;
  board: string;
  link_failed: S;
}

export interface MachineState {
  /** connected, configured (motors released), ready, faulted, shutdown */
  state: string;
  reason: S;
  homed: boolean[];
  position: N[];
  release_in_s: N;
  fault_released: boolean;
  devices: DeviceState[];
  /** longest machine-lock hold of the session, s (diagnostic) */
  lock_hold_max_s: number;
}

export interface HeaterState {
  name: string;
  temp: N;
  target: number;
  duty: number;
}

export interface FanState {
  name: string;
  duty: number;
}

export interface JobStatus {
  name: string;
  /** idle, running, pausing, paused, cancelling, done, cancelled, failed;
   *  in last_job also interrupted (the daemon stopped during the job; never resumed) */
  state: string;
  reason: S;
  line: number;
  read_line: number;
  total_lines: N;
  bytes: number;
  total_bytes: N;
  layer: N;
  progress: N;
  z_mm: N;
  elapsed_s: number;
  paused_s: number;
  remaining_s: N;
  waiting: S;
}

export interface JobReport {
  status: JobStatus;
  output: string[];
}

export interface QueueState {
  running: S;
  pending: number;
}

export interface StateDoc {
  summary: Summary;
  t_s: number;
  config: ConfigState;
  session: Session;
  last_error: S;
  machine: MachineState | null;
  /** Seconds since the daemon last looked at the machine (machine, heaters, fans). */
  machine_age_s: number;
  heaters: HeaterState[];
  fans: FanState[];
  job: JobStatus | null;
  last_job: JobReport | null;
  queue: QueueState;
  /** Reserved for extension-published state, keyed by extension name. */
  ext: { [name: string]: unknown };
  /** Eddy probe calibration state; null without an eddy probe or a machine. */
  eddy: EddyState | null;
}

export interface EddyReading {
  freq_hz: number;
  std_hz: number;
  samples: number;
  errors: number;
  far: number;
  /** height, below, above, far or uncalibrated */
  at: string;
  height_mm: N;
  text: string;
}

export interface EddyBudget {
  down: number;
  up: number;
  max_descent: number;
}

export interface EddyCalibration {
  points: number;
  range_mm: number[];
  freq_hz: number[];
  rms_mm: number;
  max_residual_mm: number;
}

export interface EddySessionState {
  /** Below 2^53 (exact as a number). Echoed by eddy.jog and eddy.accept. */
  id: number;
  /** Echoed by eddy.jog and eddy.accept; a stale value is refused `stale`. */
  jogs: number;
  started_by: number;
  /** open or sweeping */
  step: string;
}

export interface EddySweep {
  index: number;
  total: number;
  z: number;
}

export interface EddyLastResult {
  ok: boolean;
  message: string;
  calibration: EddyCalibration | null;
}

export interface EddyState {
  name: string;
  problem: S;
  calibrated: EddyCalibration | null;
  uncalibrated: S;
  session: EddySessionState | null;
  budget: EddyBudget;
  last_reading: EddyReading | null;
  last_reading_t_s: N;
  sweep: EddySweep | null;
  last_result: EddyLastResult | null;
  /** Why the last session ended without an accept, until the next start. */
  closed: S;
}

export interface Event {
  seq: number;
  t_s: number;
  level: Level;
  message: string;
}

export interface ConsoleEntry {
  seq: number;
  t_s: number;
  client: number;
  line: string;
  output: string[];
  error: ApiError | null;
}

export type Notification =
  | { topic: 'state'; data: StateDoc }
  | { topic: 'event'; data: Event }
  | { topic: 'console'; data: ConsoleEntry }
  | { topic: 'job'; data: JobStatus };

export type ServerMessage = Hello | Response | Notification;

/** An object without fields (`{}` on the wire). */
export type Empty = Record<never, never>;

// Results.
export type Ack = Empty;
export interface EstopResult {
  halted: boolean;
  pending: boolean;
  /** Queued commands the stop cancelled. */
  dropped: number;
}
export interface TopicsResult {
  topics: Topic[];
}
export interface OutputResult {
  output: string[];
  machine: string;
}
export interface FileInfo {
  name: string;
  size: number;
}
export interface FilesResult {
  dir: string;
  files: FileInfo[];
}
export interface FilesDeleteResult {
  name: string;
}
/** The answer to an upload (`PUT /api/files/NAME`), not a method. */
export interface UploadResult {
  name: string;
  size: number;
  replaced: boolean;
}
export interface ReloadResult {
  outcome: ReloadOutcome;
  /** Diagnostics when invalid, the new config's warnings when reloaded. */
  errors: string[];
  output: string[];
  machine: S;
}
export interface AbortResult {
  /** The queued command that was running; null: none. */
  running: S;
  /** Whether the abort was passed on to it; estop is the reliable stop. */
  effect: AbortEffect;
}
export interface QueueClearResult {
  dropped: number;
}
export interface LogResult {
  events: Event[];
  more: boolean;
  first_seq: number;
}
export interface EddyStatusResult {
  eddy: EddyState;
  reading_error: S;
  output: string[];
}
export interface EddyStartResult {
  session: number;
  jogs: number;
  reading: EddyReading;
  output: string[];
}
export interface EddyJogResult {
  jogs: number;
  reading: EddyReading;
  budget: EddyBudget;
}
export interface EddyAcceptResult {
  calibration: EddyCalibration;
  warnings: string[];
  file: string;
  output: string[];
}
export interface EddyAbortResult {
  was_open: boolean;
}
export interface EddyResetJogResult {
  down: number;
  up: number;
}
export interface JobStartResult {
  file: string;
  total_bytes: N;
  total_lines: N;
}

/** Every method: its parameters and its result. */
export interface Methods {
  'state.get': { params: Empty; result: StateDoc };
  subscribe: { params: { topics: Topic[] }; result: TopicsResult };
  unsubscribe: { params: { topics: Topic[] }; result: TopicsResult };
  'files.list': { params: Empty; result: FilesResult };
  'gcode.run': { params: { line: string }; result: OutputResult };
  'machine.home': { params: { axes: string[] }; result: OutputResult };
  'machine.enable': { params: Empty; result: OutputResult };
  'machine.disable': { params: Empty; result: OutputResult };
  'machine.recover': { params: Empty; result: OutputResult };
  'session.reconnect': { params: Empty; result: OutputResult };
  'job.start': { params: { file: string }; result: JobStartResult };
  'job.pause': { params: Empty; result: Ack };
  'job.resume': { params: Empty; result: Ack };
  'job.cancel': { params: Empty; result: Ack };
  estop: { params: Empty; result: EstopResult };
  'config.reload': { params: Empty; result: ReloadResult };
  'machine.abort': { params: Empty; result: AbortResult };
  'queue.clear': { params: Empty; result: QueueClearResult };
  'log.get': { params: { after: N; limit: N }; result: LogResult };
  'files.delete': { params: { name: string }; result: FilesDeleteResult };
  'eddy.status': { params: Empty; result: EddyStatusResult };
  'eddy.start': { params: Empty; result: EddyStartResult };
  /** Never retried automatically (stale-jog rule). */
  'eddy.jog': { params: { mm: number; session: number; jogs: number }; result: EddyJogResult };
  /** Never retried automatically (stale-jog rule). */
  'eddy.accept': { params: { session: number; jogs: number }; result: EddyAcceptResult };
  'eddy.abort': { params: Empty; result: EddyAbortResult };
  /** Never retried automatically (stale-jog rule): names the view it was built from. */
  'eddy.reset-jog': {
    params: { confirm: string; session: N; jogs: N; down: number; up: number };
    result: EddyResetJogResult;
  };
}
export type Method = keyof Methods;

export interface Request<M extends Method = Method> {
  id: number;
  method: M;
  params: Methods[M]['params'];
}
