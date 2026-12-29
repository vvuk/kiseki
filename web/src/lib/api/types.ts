// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Typed model of the daemon API.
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
/** `GET`: an [`AuthStatus`] (`kiseki_api::AUTH_PATH`). Open without a token. */
export const AUTH_PATH = '/api/auth';
/** `POST` a [`LoginRequest`]: `204` and an `HttpOnly` cookie, or `401`
 *  (`kiseki_api::LOGIN_PATH`). */
export const LOGIN_PATH = '/api/login';
/** `POST`: `204`, the cookie cleared (`kiseki_api::LOGOUT_PATH`). */
export const LOGOUT_PATH = '/api/logout';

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
  'unauthorized',
  'unavailable',
  'timeout',
  'conflict',
  'forbidden',
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];
export const TOPICS = ['event', 'console', 'job', 'objects'] as const;
export type Topic = (typeof TOPICS)[number];
export const SESSIONS = ['none', 'connecting', 'up', 'closing'] as const;
export type Session = (typeof SESSIONS)[number];
export const LEVELS = ['info', 'warn', 'error'] as const;
export type Level = (typeof LEVELS)[number];
export const EXT_HOST_STATUSES = ['starting', 'ready', 'restarting', 'failed'] as const;
export type ExtHostStatus = (typeof EXT_HOST_STATUSES)[number];
export const RELOAD_OUTCOMES = ['unchanged', 'invalid', 'reloaded'] as const;
export type ReloadOutcome = (typeof RELOAD_OUTCOMES)[number];
export const ABORT_EFFECTS = ['nothing', 'signalled', 'not-abortable'] as const;
export type AbortEffect = (typeof ABORT_EFFECTS)[number];
/** The kinds of the object model (`objects.schema`). */
export const KINDS = [
  'daemon',
  'config',
  'capabilities',
  'machine',
  'motion',
  'toolhead',
  'shaper',
  'gcode_offset',
  'factors',
  'heater',
  'fan',
  'sensor',
  'led',
  'device',
  'stepper',
  'job',
  'job_report',
  'files',
  'mesh',
  'eddy_calibration',
  'probe',
  'accelerometer',
  'sim',
  'plugin',
] as const;
export type Kind = (typeof KINDS)[number];
/** The class of an object field. */
export const FIELD_CLASSES = ['live', 'static', 'diagnostic', 'macro-only', 'reserved'] as const;
export type FieldClass = (typeof FIELD_CLASSES)[number];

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
  /** `nozzle_on_bed`: the refusal says that the nozzle may rest on the bed.
   *  Absent for most errors; a `conflict` has other content
   *  (`ApiFailure.data` is untyped). */
  data?: { nozzle_on_bed: boolean };
}

export interface Response {
  id: N;
  result?: unknown;
  error?: ApiError;
  /** The object model's sequence number when the answer was sent. */
  seq?: number;
}

/** How the printer config stands; in the first three nothing is driven. */
export type ConfigKind = 'missing' | 'empty' | 'errors' | 'ok';
/** One problem in a config or board file (`setup.*`, `config.reload`). */
export interface ConfigDiagnostic {
  severity: 'error' | 'warning';
  /** The file id when the API knows the file, else null. */
  file: S;
  path: string;
  /** 1-based; null for a problem with the file as a whole. */
  line: N;
  col: N;
  message: string;
  help: S;
}

export interface ConfigState {
  ok: boolean;
  file: string;
  errors: string[];
  kind: ConfigKind;
  diagnostics: ConfigDiagnostic[];
}

export interface DeviceState {
  name: string;
  board: string;
  link_failed: S;
  /** faulted: driver release started, not yet confirmed */
  drivers_unreleased: boolean;
  /** the firmware image the device runs (8 hex digits); null: not known */
  image_id: S;
}

export interface MachineState {
  /** connected, configured (motors released), ready, faulted, shutdown */
  state: string;
  reason: S;
  homed: boolean[];
  position: N[];
  release_in_s: N;
  fault_released: boolean;
  /** idle-timeout, s; null: off */
  idle_timeout_s: N;
  /** s until the idle release; null: not counting */
  idle_release_in_s: N;
  devices: DeviceState[];
  /** longest machine-lock hold of the session, s (diagnostic) */
  lock_hold_max_s: number;
}

export interface HeaterState {
  name: string;
  temp: N;
  target: number;
  duty: number;
  /** control mode (bang-bang, model, pid, ...) */
  control: S;
}

export interface FanState {
  name: string;
  /** the duty the fan runs at, 0..1 of max-power (while forced at least its on-duty) */
  duty: number;
  /** the duty set (M106, a rule); differs from duty while forced */
  set_duty: number;
  /** the heater its config links it to */
  heater: S;
  /** held on by its heater (at least its on-duty) or the device's cooling backstop */
  forced: boolean;
}

/** Host-side link counters of one device since the bring-up. */
export interface LinkCounters {
  sent_messages: number;
  sent_bytes: number;
  received_messages: number;
  received_bytes: number;
}

export interface DeviceDiagnostics {
  name: string;
  clock_ppm: number;
  clock_uncertainty_us: number;
  clock_samples: number;
  link: LinkCounters;
}

export interface HeaterDiagnostics {
  name: string;
  /** °C per ADC code at the current temperature */
  c_per_code: N;
}

export interface MotorDiagnostics {
  stepper: string;
  device: string;
  index: number;
  /** null from a fault to the recover */
  usteps: N;
  mm: number;
}

/** motor_z - logical_z == mesh * fade */
export interface MeshCorrection {
  x: number;
  y: number;
  logical_z: number;
  motor_z: number;
  mesh: number;
  fade: number;
}

export interface CanBusDiagnostics {
  frames: number;
}

/** Diagnostic figures: never by themselves a reason for a state notification. */
export interface Diagnostics {
  devices: DeviceDiagnostics[];
  clock_samples: number;
  heaters: HeaterDiagnostics[];
  motor_position: N[];
  mesh: MeshCorrection | null;
  motors: MotorDiagnostics[];
  sim_toolhead: [number, number, number] | null;
  can_bus: CanBusDiagnostics | null;
}

/** A heater's hold over a run (a batch or a job; only its readings count). */
export interface HeaterHold {
  name: string;
  target: N;
  min: N;
  max: N;
  samples: number;
  /** Targets that settled during the run before this one. */
  earlier: number;
  /** The target at the end settled during the run. */
  settled_now: boolean;
  temp: N;
  target_now: number;
}

/** A temperature sensor without a heater. */
export interface SensorState {
  name: string;
  temp: N;
  fault: S;
}

/** A single-colour `led` (brightness) or a `neopixel` chain (colors, [r, g, b, w] per LED). */
export interface LedState {
  name: string;
  kind: string;
  brightness: N;
  colors: [number, number, number, number][];
}

export interface JobStatus {
  name: string;
  /** idle, running, pausing, paused, cancelling, done, cancelled, failed;
   *  in last_job also interrupted (the daemon stopped during the job; never resumed) */
  state: string;
  /** New for every started job, unique across daemon restarts; null in a journal from before it existed. */
  id: S;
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
  /** The object between its start and end marker as read so far. */
  current_object: S;
  excluded_objects: string[];
  /** Objects the file has named so far (0: no labels). Fetch job.objects when it changes. */
  object_count: number;
}

export interface JobObject {
  name: string;
  center: [number, number] | null;
  polygon: [number, number][];
  excluded: boolean;
  current: boolean;
}

export interface JobObjectsResult {
  /** The job these objects belong to (its status id); pass back as job.exclude_object's job. */
  job: S;
  objects: JobObject[];
  /** The config's X and Y axis limits, for drawing. */
  bed: { x: [number, number]; y: [number, number] };
}

export interface JobReport {
  status: JobStatus;
  output: string[];
  heaters: HeaterHold[];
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
  sensors: SensorState[];
  leds: LedState[];
  job: JobStatus | null;
  last_job: JobReport | null;
  queue: QueueState;
  /** Reserved for extension-published state, keyed by extension name. */
  ext: { [name: string]: unknown };
  /** Eddy probe calibration state; null without an eddy probe or a machine. */
  eddy: EddyState | null;
  /** The live G-code offset, mm (0 at daemon start; kept for its life). */
  gcode_offset: GcodeOffsetState;
  /** Diagnostic figures while a machine is up. */
  diagnostics: Diagnostics | null;
}

/** The speed and flow factors, percent (`factors.set`). */
export interface FactorsState {
  speed: number;
  flow: number;
}
/** The live G-code offset, mm. */
export interface GcodeOffsetState {
  x: number;
  y: number;
  z: number;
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

export interface EddyCalibration {
  points: number;
  range_mm: number[];
  freq_hz: number[];
  rms_mm: number;
  max_residual_mm: number;
}

/** A reading h means at_mm + offset_mm + scale * (h - at_mm). */
export interface EddyCorrection {
  at_mm: number;
  offset_mm: number;
  scale: number;
}

/** The tap of the last homing of Z. */
export interface EddyTapHomed {
  x: number;
  y: number;
  /** Height of the bed there against the Z 0 before, mm. */
  z: number;
  spread: number;
  samples: number;
  taps: number;
  pressed: number;
}

/** What eddy.sensitivity found. */
export interface EddySensitivity {
  lowest_hz: number;
  highest_hz: number;
  recommended_hz: number;
  press_mm: number;
  press_max_mm: number;
  touches: number;
  above_bed: number;
}

export interface EddyTap {
  sensitivity_hz: number;
  adjust_mm: number;
  /** null: Z was last homed another way. */
  homed: EddyTapHomed | null;
  measured: EddySensitivity | null;
}

export interface EddySensitivityResult {
  measured: EddySensitivity;
  output: string[];
}

export interface EddySavedResult {
  value: number;
  file: string;
  output: string[];
}

export interface EddySessionState {
  /** Below 2^53 (exact as a number). Named by eddy.accept. */
  id: number;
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
  /** Since a homing tap; null: none. */
  correction: EddyCorrection | null;
  /** null: the probe has no tap block. */
  tap: EddyTap | null;
  session: EddySessionState | null;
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
  /** A progress line of a long operation (`z-tilt`, `quad-gantry-level`, `bed-mesh`, `heater-calibrate`); null otherwise. */
  progress: S;
  /** Motors whose position reference changed; null for any other event. */
  motors: MotorsEvent | null;
  /** An error that says that the nozzle may rest on the bed (a job's end). */
  nozzle_on_bed: boolean;
}
export interface MotorsEvent {
  change: 'enabled' | 'disabled' | 'homed' | 'unhomed' | 'faulted' | 'recovered' | 'driver-setup';
  /** Of `homed` and `unhomed`. */
  axis: S;
  /** `usteps` is null from a fault to the recover, and at the session's end. */
  motors: { name: string; usteps: N; reference_epoch: number }[];
}

export interface ConsoleEntry {
  seq: number;
  t_s: number;
  client: number;
  line: string;
  output: string[];
  error: ApiError | null;
  /** A copy whose line, output or error was cut to fit a bound. */
  truncated: boolean;
}

export type Notification =
  | { topic: 'event'; data: Event }
  | { topic: 'console'; data: ConsoleEntry }
  | { topic: 'job'; data: JobStatus }
  | { topic: 'objects'; data: ObjectsDelta };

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
/** One output line of a `gcode.batch`, with the batch line (from 1) it came from. */
export interface BatchOutput {
  line: number;
  text: string;
}
/** The line a `gcode.batch` stopped on. */
export interface BatchFailure {
  line: number;
  text: string;
  error: ApiError;
}
export interface BatchDeviceStats {
  name: string;
  segments: number;
  bytes: number;
  can_frames: number;
  least_queued_s: number;
  below_guarantee_s: number;
}
/** Motion statistics of a batch (`stats: true`). */
export interface BatchStats {
  machine_s: number;
  moves: number;
  queued_moves: number;
  dwells: number;
  runs: number;
  stops: number;
  distance_mm: number;
  planned_s: number;
  junction_mean: number;
  junction_max: number;
  unknown_skipped: number;
  min_queue_time_s: number;
  devices: BatchDeviceStats[];
  heaters: HeaterHold[];
  links: BatchLinkStats[];
  can_bus: BatchCanBus | null;
}
export interface BatchLinkStats {
  name: string;
  link: LinkCounters;
}
export interface BatchCanBus {
  frames: number;
  bit_rate: number;
  load: N;
}
export interface BatchResult {
  lines: number;
  output: BatchOutput[];
  failed: BatchFailure | null;
  stats: BatchStats | null;
  machine: string;
}
export interface FileInfo {
  name: string;
  size: number;
}
export interface MacroParamInfo {
  name: string;
  type: 'number' | 'bool' | 'string';
  default: string | null;
  min: string | null;
  max: string | null;
  /** A call must give it (it has no default). */
  required: boolean;
  /** Front-end hint: what it does. */
  description: string | null;
}
export interface MacroInfo {
  name: string;
  description: string;
  /** Front-end hint: false asks a macro list to hide it; still callable. */
  visible: boolean;
  group: string | null;
  params: MacroParamInfo[];
  /** The plugin declaring this command; absent for a `gcode-macro`. */
  plugin?: string;
  /** A plugin's command that also runs while a job prints or is paused. */
  during_job?: boolean;
}
export interface MacrosResult {
  macros: MacroInfo[];
}
export interface FilesResult {
  dir: string;
  files: FileInfo[];
}
export interface FilesDeleteResult {
  name: string;
}
/** The answer of `GET /api/auth` (`kiseki_api::AuthStatus`), not a method. */
export interface AuthStatus {
  /** This port needs a token on every `/api/` request. */
  required: boolean;
  /** The request may use the API (a valid token, or none needed). */
  ok: boolean;
  /** The name of the valid token it carried. */
  name: string | null;
}

/** The body of `POST /api/login` (`kiseki_api::LoginRequest`). */
export interface LoginRequest {
  token: string;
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
  diagnostics: ConfigDiagnostic[];
}
export interface SkipDwellResult {
  /** A dwell (G4) being waited out was ended; false: none was. */
  skipped: boolean;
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
  /** The device's poll timing since the previous `eddy.status`; null when the probe is not working. */
  polls: EddyPolls | null;
  polls_error: S;
}
/** The eddy probe task's poll timing on the device, µs (all zero on the simulator). */
export interface EddyPolls {
  polls: number;
  poll_min_us: number;
  poll_typical_us: number;
  poll_max_us: number;
  interval_max_us: number;
}
export interface EddyStartResult {
  session: number;
  reading: EddyReading;
  output: string[];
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
export interface EndstopState {
  axis: string;
  device: string;
  input: string;
  pull: string;
  pull_from_config: boolean;
  external_pull: string;
  floating: boolean;
  level_high: boolean;
  triggered: boolean;
}
export interface EndstopsResult {
  endstops: EndstopState[];
  output: string[];
}
export interface HeaterModel {
  gain: number;
  time_constant: number;
  dead_time: number;
  fan_loss: number;
  /** A PTC heater: 100 °C above ambient its power is 1 / (1 + this) of that when cold. Absent from an older daemon. */
  power_fall?: number;
  ambient: number;
}
/** Gains for a duty of 0..1. */
export interface HeaterPidGains {
  kp: number;
  ki: number;
  kd: number;
}
export interface HeaterPid {
  gains: HeaterPidGains;
  ziegler_nichols: HeaterPidGains;
  period: number;
  swing: number;
}
/** `resonance.check` / `resonance.measure` parameters, used instead of the config's `resonance-test`: the range within 5 to 150 Hz, the acceleration only lower. */
export interface ResonanceParams {
  axis: string;
  accel?: string;
  f_min?: number;
  f_max?: number;
  max_accel?: number;
  accel_per_hz?: number;
  /** How far the axis glides back and forth while it shakes, mm; 0: not at all. */
  glide_distance?: number;
  glide_accel?: number;
}

/** The pre-flight's figures (nothing moved). */
export interface ResonanceCheckResult {
  axis: string;
  accel: string;
  device: string;
  sample_rate: number;
  band: [number, number];
  max_accel: number;
  /** Absent from an older daemon. */
  accel_per_hz?: number;
  /** Absent from an older daemon, which has no glide; 0: this run has none. */
  glide_distance?: number;
  glide_accel?: number;
  peak_velocity: number;
  travel: [number, number];
  start: number;
  duration_s: number;
  segment_rate: number;
  segment_capacity: number;
  min_lobe_usteps: number;
  stream_s: number;
  chip_id?: number;
}

export interface ResonanceMode {
  frequency: number;
  damping: number;
  peak_gain: number;
  damping_unresolved: boolean;
  /** Its frequency is not clear. */
  poorly_resolved: boolean;
}

export interface ResonanceCandidate {
  shaper: string;
  frequency: number;
  damping: number;
  remaining: number;
  worst: number;
  passes: boolean;
  length_ms: number;
  corner_cut_mm: number;
  config_line: string;
}

export interface ResonancePlot {
  frequency: number[];
  gain: number[];
  coherence: number[];
  used: boolean[];
  shaped: number[][];
}

export interface ResonanceResult {
  axis: string;
  t_s: number;
  check: ResonanceCheckResult;
  modes: ResonanceMode[];
  candidates: ResonanceCandidate[];
  suggested: number;
  flagged: boolean;
  /** The frequency is not clear: the daemon applies only a shaper named in the call. */
  unresolved: boolean;
  /** The frequency is clear, but the figures are estimates: what to say, here
   *  and before applying it. Show only `worst` of it, as a bound: `remaining`
   *  is for an ideal resonance. Absent for a good result and from an older
   *  daemon. */
  warning?: string;
  tolerance: number;
  config_text: string;
  direction: [number, number, number];
  gain: number;
  scale: number;
  samples: number;
  lost: number;
  overflows: number;
  alignment_ms: number;
  /** Fitted to the height of the response alone; absent from an older daemon. */
  by_magnitude?: boolean;
  /** Why the result is not trusted and what to do instead (the frequency is not clear, or a slow glide). */
  advice?: string;
  plot: ResonancePlot;
  output: string[];
}

/** The measured response of a sweep that gave no result. */
export interface ResonanceResponse {
  band: [number, number];
  plot: ResonancePlot;
  output: string[];
}

export interface ResonanceDataParams {
  axis: string;
  from: number;
  /** At most 4096. */
  count: number;
}

/** Samples of an axis's latest sweep, one value per column. */
export interface ResonanceDataResult {
  axis: string;
  /** Names the sweep: rows of another do not belong with these. */
  t_s: number;
  notes: string[];
  columns: string[];
  total: number;
  from: number;
  rows: number[][];
}

export interface ResonanceAxisLast {
  result: ResonanceResult | null;
  error: string | null;
  /** What the latest run measured when it gave no result. */
  response?: ResonanceResponse;
  /** Samples of the latest run that `resonance.data` gives; absent from an older daemon. */
  samples?: number;
  /** Measured, then cleared by a config reload or reconnect. */
  cleared: boolean;
}

/** The last measurement per axis on the machine now up. */
export interface ResonanceLastResult {
  x: ResonanceAxisLast;
  y: ResonanceAxisLast;
}

export interface ResonanceApplyResult {
  axis: string;
  shaper: ResonanceCandidate;
  /** The saved data file that holds it; absent from an older daemon (lost at a restart). */
  saved?: string;
  output: string[];
}

/** `accel.record` parameters: a named accelerometer at rest. */
export interface AccelRecordParams {
  accel: string;
  rate: number;
  range: number;
  seconds: number;
}
/** A sample-timing fit (device ticks per sample, the real rate). */
export interface AccelFitInfo {
  period_ticks: number;
  rate_hz: number;
  reads: number;
  late: number;
  spread_ticks: number;
  error_ticks: number;
  error_ms: number;
}
export interface AccelStretchInfo {
  from: number;
  to?: number;
  samples: number;
  fit?: AccelFitInfo;
}
export interface AccelClockInfo {
  device: string;
  accel: boolean;
  start_us: number;
  end_us: number;
  max_us: number;
  max_at_s?: number;
}
export interface AccelStatusCount {
  status: string;
  batches: number;
}
export interface AccelRecordResult {
  id: number;
  accel: string;
  device: string;
  chip: string;
  chip_id: number;
  rate_hz: number;
  range_g: number;
  seconds_asked: number;
  seconds: number;
  tick_rate_hz: number;
  end: string;
  samples: number;
  reads: number;
  batches: number;
  statuses: AccelStatusCount[];
  refused: number;
  gaps: number;
  lost: number;
  device_dropped: number;
  overflows: number;
  mean_g: [number, number, number];
  rms_g: [number, number, number];
  low_zero_bits: [number, number, number];
  raw_min: [number, number, number];
  raw_max: [number, number, number];
  fit?: AccelFitInfo;
  stretches: AccelStretchInfo[];
  clocks: AccelClockInfo[];
  align?: AccelAlignInfo;
}
export interface AccelAlignInfo {
  bound_ms: number;
  fit_ms: number;
  clock_ms: number;
  motion_ms: number;
  motion_device?: string;
  stretch_from?: number;
  limit_ms: number;
}
export interface AccelDataParams {
  id: number;
  part: string;
  from: number;
  count: number;
}
export interface AccelSampleRow {
  i: number;
  t?: number;
  x: number;
  y: number;
  z: number;
}
export interface AccelReadRow {
  i: number;
  t: number;
  r?: number;
  late: boolean;
}
export interface AccelDataResult {
  id: number;
  part: string;
  total: number;
  from: number;
  samples: AccelSampleRow[];
  reads: AccelReadRow[];
}

export interface SessionCallParams {
  session: number;
  gcode?: string;
  /** Absolute, machine coordinates; feed mm/s. */
  move?: { x?: number; y?: number; z?: number; e?: number; feed: number };
  pa?: { advance?: number; smooth_time?: number };
  idle?: Empty;
  home?: { axes: string[] };
}
export interface SessionCallResult {
  /** The line's output; empty for the other operations. */
  output: string[];
  machine: string;
  /** For `motion.moves`; absent when no move was queued. */
  moves?: number;
}
/** Print times: seconds on the daemon's clock. */
export interface MoveTimes {
  start: N;
  end: N;
  /** The longest part at constant speed (mm/s), with where the motors have
   * the toolhead and each motor at its start: microsteps, per second. */
  cruise: {
    start: number;
    end: number;
    speed: number;
    position: [number, number, number, number];
    motors: Record<string, { usteps: number; speed: number; reference_epoch: number }>;
  } | null;
  cut_short: boolean;
}
/** `motion.history`: where the motors had the toolhead (mm, null: not homed),
 * and each of `steppers`; `pending`: ask again later. */
export type Past =
  | { position: [N, N, N]; usteps: number[]; reference_epochs: number[]; missing?: undefined }
  | {
      missing: 'old' | 'pending' | 'gap';
      position?: undefined;
      usteps?: undefined;
      reference_epochs?: undefined;
    };
export interface StreamOpenResult {
  stream: number;
  columns: string[];
  units: string[];
  rate: number;
  range: number;
  seconds: number;
  align_ms: number;
}
export interface StreamCloseResult {
  ended: string | null;
  samples: number;
  batches: number;
  dropped_batches: number;
  dropped_samples: number;
  gaps: number;
  lost: number;
  overflows: number;
  align_ms: number;
}
export interface MotionPositionResult {
  /** Where the queue ends. */
  queued: { x: N; y: N; z: N; e: number };
  /** Where the toolhead is. */
  live: { x: N; y: N; z: N };
}
export interface DriverRegResult {
  value: number;
  /** Where the motor stands, from the same moment. */
  usteps: number;
  reference_epoch: number;
}

export interface HeaterCalibrateResult {
  heater: string;
  /** method `model` */
  model?: HeaterModel;
  rms?: number;
  samples?: number;
  /** method `pid` */
  pid?: HeaterPid;
  seconds: number;
  config_text: string;
  /** The saved data file that holds the result; it is in force. */
  saved?: string;
  /** Why it is neither saved nor in force. Neither field: an older daemon, which saves nothing. */
  not_saved?: string;
  output: string[];
}
/** The gains of a PID calibration: Tyreus-Luyben (saved by the run) or Ziegler-Nichols. */
export type HeaterGains = 'standard' | 'aggressive';
export interface HeaterLast {
  heater: string;
  result: HeaterCalibrateResult | null;
  /** Why the latest run gave no result. */
  error: string | null;
  /** The gains of `result` saved and in force (method `pid`). */
  gains: HeaterGains | null;
  /** Calibrated, then cleared by a config reload or reconnect; what was saved stays saved. */
  cleared: boolean;
}
/** The last calibration per heater on the machine now up. */
export interface HeaterLastResult {
  heaters: HeaterLast[];
}
export interface HeaterApplyResult {
  heater: string;
  gains: HeaterGains;
  pid: HeaterPidGains;
  config_text: string;
  saved: string;
  output: string[];
}
export interface ProbeAtResult {
  nozzle: [number, number];
  probe: [number, number];
  z: number;
  samples: number[];
  spread: number;
  kind: 'switch' | 'eddy' | 'load-cell';
  output: string[];
  machine: string;
}
export interface MeshStatsState {
  min: number;
  max: number;
  range: number;
  rms_from_plane: number;
  mean: number;
}
export interface MeshState {
  min: [number, number];
  max: [number, number];
  count: [number, number];
  /** One row per Y. */
  z: number[][];
  reference: [number, number];
  shift: number;
  fade: [number, number];
  stats: MeshStatsState;
  active: boolean;
  text: string[];
}
export interface MeshGetResult {
  mesh: MeshState | null;
  age_s: number;
}
export interface JobStartResult {
  file: string;
  total_bytes: N;
  total_lines: N;
}

// The object model (docs/dev/09-host.md, "The object model"). Per-kind types,
// checked against one full instance of each kind in fixture.json.

export interface Axes3 {
  x: number;
  y: number;
  z: number;
}
export interface Axes3Opt {
  x: N;
  y: N;
  z: N;
}
export interface Axes4Opt extends Axes3Opt {
  e: N;
}
export interface AxesBool {
  x: boolean;
  y: boolean;
  z: boolean;
}
export interface DaemonObj {
  summary: Summary;
  session: Session;
  last_error: S;
  queue_running: S;
  queue_pending: number;
  estop_latched: boolean;
  instance: string;
  version: string;
  started_wall: N;
  ext_hosts: ExtHostState[];
}
/** A plugin's extension host; also in the state document's `ext.hosts`. */
export interface ExtHostState {
  plugin: string;
  state: ExtHostStatus;
  pid: N;
  restarts: number;
  last_error: S;
}
export interface AxisRange {
  min: N;
  max: N;
  /** What the axis homes against (`switch`, `sensorless`, `eddy`, `load_cell`); null: no homing. */
  homing: S;
}
export interface ConfigObj {
  ok: boolean;
  file: string;
  errors: string[];
  kind: ConfigKind;
  diagnostics: ConfigDiagnostic[];
  axes: { x: AxisRange; y: AxisRange; z: AxisRange };
  kinematics: { max_velocity: N; max_accel: N; square_corner_velocity: N };
}
/** Whether the config allows a procedure; `reason` is the daemon's refusal text when not. */
export interface Capability {
  available: boolean;
  reason: S;
}
/** The machine-wide procedures the loaded config allows; every field null while it does not load. */
export interface CapabilitiesObj {
  probe: Capability | null;
  bed_mesh: Capability | null;
  z_tilt: Capability | null;
  quad_gantry_level: Capability | null;
  eddy_calibration: Capability | null;
  resonance_x: Capability | null;
  resonance_y: Capability | null;
}
export interface MachineObj {
  state: S;
  reason: S;
  release_in_s: N;
  fault_released: boolean | null;
  idle_timeout_s: N;
  idle_release_in_s: N;
  age_s: number;
  lock_hold_max_s: N;
  clock_samples: N;
  motor_position: Axes3Opt;
  mesh_correction: MeshCorrection | null;
}
export interface MotionObj {
  velocity: N;
  accel: N;
  square_corner_velocity: N;
  /** Macros only: `null` here. */
  last_move: { cruise: N };
}
export interface ToolheadObj {
  id: S;
  /** The config's name (`toolhead "<name>"`); null for an undeclared toolhead 0. */
  name: S;
  /** Its tool number (`T<n>`). */
  tool: N;
  active: boolean;
  /** Macros only: `null` here. */
  position: Axes4Opt;
  live_position: Axes3Opt;
  homed: AxesBool;
  filament_diameter: N;
  nozzle_diameter: N;
  heater: S;
  part_fan: S;
  /** The extruder's steppers by id; null without an extruder. */
  extruder_steppers: string[] | null;
  offset: Axes3;
  /** Its extruder has firmware retraction (G10, G11). */
  firmware_retraction: boolean;
}
export interface ShaperAxis {
  type: S;
  frequency: N;
  damping: N;
}
export interface ShaperObj {
  x: ShaperAxis;
  y: ShaperAxis;
}
export type GcodeOffsetObj = Axes3;
/** Speed and flow factors, percent. */
export interface FactorsObj {
  speed: number;
  flow: number;
}
export interface HeaterObj {
  temp: N;
  target: N;
  duty: N;
  control: S;
  max_target: N;
  /** The extruder's `min-extrude-temp`, also with cold extrusion allowed; null: no extruder uses this heater. */
  min_extrude_temp: N;
  /** What it heats: `bed`, `hotend`, `chamber`, `other`. */
  kind: S;
  c_per_code: N;
}
export interface FanObj {
  /** The duty the fan runs at, 0..1 of max-power (while forced at least its on-duty). */
  duty: N;
  /** The duty set; differs from duty while forced. */
  set_duty: N;
  /** The heater its config links it to; null: unlinked. */
  heater: S;
  /** Held on by its heater (at least its on-duty) or the cooling backstop. */
  forced: boolean | null;
  /** The config rule that sets it (`with-motors`, `cool`); null: set by hand. */
  rule: S;
}
export interface SensorObj {
  temp: N;
  fault: S;
}
export interface LedObj {
  kind: string;
  brightness: N;
  colors: [number, number, number, number][] | null;
}
export interface DeviceObj {
  board: string;
  link_failed: S;
  drivers_unreleased: boolean | null;
  image_id: S;
  clock_ppm: N;
  clock_uncertainty_us: N;
  clock_samples: N;
  link: LinkCounters | null;
}
export interface StepperObj {
  device: S;
  index: N;
  /** Its register-bus driver (`tmc2209`, `tmc5160`); null: none. */
  driver: S;
  microsteps: N;
  /** Microsteps per mm of the motor's travel. */
  steps_per_mm: N;
  /** 1, or -1 with `invert-direction`. */
  direction: N;
  /** What one microstep up in `usteps` adds to the driver's MSCNT, modulo 1024. */
  mscnt_step: N;
  interpolate: boolean | null;
  /** `stealthchop`, `spreadcycle`. */
  chopper: S;
  run_current: N;
  sense_ohm: N;
  /** Another number after every loss of the motor's position reference. */
  reference_epoch: N;
  /** null from a fault to the recover. */
  usteps: N;
  mm: N;
  /** Segments/s that the ripple of a motion stage may need here. */
  stage_segment_rate: N;
  /** The highest speed and acceleration that a move may ask of it, usteps/s and usteps/s^2; null: an extruder's. */
  max_velocity: N;
  max_accel: N;
  /** The largest `max_rate` that a motion stage may declare here; null: it takes none. */
  stage_max_rate: N;
}
/** `ext.<plugin>`: a plugin with motion stages; also in the state document's `ext`. */
export interface PluginObj {
  stages: StageState[];
  // Beside it, by name, the fields of the manifest's `object`.
}
export interface StageState {
  name: string;
  kind: string;
  /** Why its library is not loaded; null: it is. */
  error: S;
  motors: StageMotorState[];
  /** Motors it was on; in neither list: it has not been there since the daemon started. */
  gone: StageGone[];
}
export interface StageGone {
  motor: string;
  by: 'plugin' | 'client' | 'machine';
}
export interface StageMotorState {
  motor: string;
  /** What the plugin called the instance; empty: nothing. */
  tag: string;
  /** False: a change of the motor's position reference does not mute it. */
  uses_position: boolean;
  /** Why it is not applied until it is configured again; null: applied. */
  muted: S;
  controls: { [name: string]: number };
  /** Share of the motion in which it was held back, 0 to 1. */
  held_back: N;
  violations: number;
  last_violation: S;
}
/** `state` is `none` without a job; every other field is then `null`. */
export interface JobObj {
  state: string;
  name: S;
  id: S;
  reason: S;
  line: N;
  read_line: N;
  total_lines: N;
  bytes: N;
  total_bytes: N;
  layer: N;
  progress: N;
  z_mm: N;
  elapsed_s: N;
  paused_s: N;
  remaining_s: N;
  waiting: S;
  current_object: S;
  excluded_objects: string[] | null;
  object_count: N;
}
export interface JobReportObj {
  status: JobStatus | null;
  output: string[] | null;
  heaters: HeaterHold[] | null;
}
export interface FilesObj {
  dir: string;
  files: FileInfo[] | null;
}
export interface MeshObj {
  mesh: MeshState | null;
  age_s: number;
}
export interface EddyCalibrationObj {
  probe: S;
  problem: S;
  calibrated: EddyCalibration | null;
  uncalibrated: S;
  /** Since a homing tap; null: none. */
  correction: EddyCorrection | null;
  /** null: the probe has no tap block. */
  tap: EddyTap | null;
  session: EddySessionState | null;
  last_reading: EddyReading | null;
  last_reading_t_s: N;
  sweep: EddySweep | null;
  last_result: EddyLastResult | null;
  closed: S;
}
export interface ProbeObj {
  /** `eddy`, `switch` or `load_cell`. */
  kind: string;
  /** Probe minus nozzle, mm. */
  offset: { x: number; y: number };
  /** Z homes against it. */
  z_endstop: boolean;
  /** The last result of `PROBE` or `probe.at`; null before the first, after
   *  one that failed, and once Z's reference is lost or replaced. One that
   *  never ran (a line that cannot be read, a `probe.at` refused during a
   *  print) changes nothing. */
  last: ProbeLast | null;
}
/** One measurement of the bed, mm. */
export interface ProbeLast {
  /** The measured point of the bed. */
  x: number;
  y: number;
  /** The height of the bed there: 0 where Z homing measured it. */
  z: number;
  /** The largest difference between the readings used. */
  spread: number;
  samples: number;
  /** `scan` (eddy probe), `tap` (the nozzle, seen by an eddy probe) or
   *  `touch` (switch, load cell). */
  method: string;
}
export interface AccelerometerObj {
  /** Its device by id (`devices.toolhead`). */
  device: string;
  /** `adxl345` or `lis2dw12`. */
  chip: string;
  /** The axes `resonance-test` measures with it (`x`, `y`). */
  axes: string[];
}
export interface SimObj {
  toolhead: Axes3 | null;
  can_bus_frames: N;
}
/** The fields of each kind. */
export interface ObjectKinds {
  daemon: DaemonObj;
  config: ConfigObj;
  capabilities: CapabilitiesObj;
  machine: MachineObj;
  motion: MotionObj;
  toolhead: ToolheadObj;
  shaper: ShaperObj;
  gcode_offset: GcodeOffsetObj;
  factors: FactorsObj;
  heater: HeaterObj;
  fan: FanObj;
  sensor: SensorObj;
  led: LedObj;
  device: DeviceObj;
  stepper: StepperObj;
  job: JobObj;
  job_report: JobReportObj;
  files: FilesObj;
  mesh: MeshObj;
  eddy_calibration: EddyCalibrationObj;
  probe: ProbeObj;
  accelerometer: AccelerometerObj;
  sim: SimObj;
  plugin: PluginObj;
}
/** One field or member of a kind (`objects.schema`). */
export interface FieldSchema {
  path: string;
  type: string;
  nullable: boolean;
  items: S;
  enum: string[] | null;
  unit: string;
  class: FieldClass;
  doc: string;
}
export interface KindSchema {
  fields: FieldSchema[];
  methods: { method: string; param: S }[];
}
/** `{id: null | [field path]}`; the id `*` is every object. */
export type Selection = Record<string, string[] | null>;
/** An object's selected fields as JSON (see `ObjectKinds` for each kind). */
export type ObjectValue = Record<string, unknown>;
export interface ObjectsListResult {
  generation: number;
  objects: { id: string; kind: Kind }[];
}
export interface ObjectsGetResult {
  seq: number;
  generation: number;
  objects: Record<string, ObjectValue>;
}
export interface ObjectsDelta {
  seq: number;
  generation: number;
  /** By id, the changed fields (a structured field: its changed members). */
  changed: Record<string, ObjectValue>;
  added: string[];
  removed: string[];
}

/** Every method: its parameters and its result. */
export interface Methods {
  'state.get': { params: Empty; result: StateDoc };
  subscribe: { params: { topics: Topic[] }; result: TopicsResult };
  unsubscribe: { params: { topics: Topic[] }; result: TopicsResult };
  'files.list': { params: Empty; result: FilesResult };
  'gcode.run': { params: { line: string }; result: OutputResult };
  /** Console lines as one queued command with lookahead across them; stops at the first failing line (in the result). */
  'gcode.batch': { params: { lines: string[]; stats: boolean }; result: BatchResult };
  'machine.home': { params: { axes: string[] }; result: OutputResult };
  /** Relative distances in mm (absent: that axis stays), or one `stepper` alone by `distance`; homed or not, no limit check; moved axes unhomed. */
  'machine.force_move': { params: { x?: number; y?: number; z?: number; speed?: number; stepper?: string; distance?: number }; result: OutputResult };
  'machine.enable': { params: Empty; result: OutputResult };
  'machine.disable': { params: Empty; result: OutputResult };
  'machine.recover': { params: Empty; result: OutputResult };
  'session.reconnect': { params: Empty; result: OutputResult };
  'job.start': { params: { file?: string; run?: string }; result: JobStartResult };
  'job.pause': { params: Empty; result: Ack };
  'job.resume': { params: Empty; result: Ack };
  'job.cancel': { params: Empty; result: Ack };
  /** The running job's labelled objects; refused without a job. */
  'job.objects': { params: Empty; result: JobObjectsResult };
  /** Exclude one object (exact name); the rules of the G-code EXCLUDE_OBJECT. */
  'job.exclude_object': { params: { name: string; job?: string }; result: Ack };
  estop: { params: Empty; result: EstopResult };
  'config.reload': { params: Empty; result: ReloadResult };
  'machine.abort': { params: Empty; result: AbortResult };
  'machine.skip_dwell': { params: Empty; result: SkipDwellResult };
  'queue.clear': { params: Empty; result: QueueClearResult };
  'log.get': { params: { after: N; limit: N }; result: LogResult };
  'files.delete': { params: { name: string }; result: FilesDeleteResult };
  'eddy.status': { params: Empty; result: EddyStatusResult };
  'eddy.start': { params: Empty; result: EddyStartResult };
  /** Names the open session; another is refused `state`. */
  'eddy.accept': { params: { session: number }; result: EddyAcceptResult };
  'eddy.abort': { params: Empty; result: EddyAbortResult };
  'eddy.sensitivity': { params: Empty; result: EddySensitivityResult };
  'eddy.sensitivity_apply': { params: Empty; result: EddySavedResult };
  'eddy.offset_apply': { params: Empty; result: EddySavedResult };
  'machine.endstops': { params: Empty; result: EndstopsResult };
  /** Several minutes with the heater energised; progress as `progress` events; machine.abort ends it, heater off. The result is saved and in force. */
  'heater.calibrate': { params: { heater: string; target: number; fan?: string; method?: 'model' | 'pid' }; result: HeaterCalibrateResult };
  'heater.last': { params: Empty; result: HeaterLastResult };
  /** Save and use a set of gains of the heater's last PID calibration; the heater off; refused during a job. */
  'heater.apply': { params: { heater: string; gains: HeaterGains }; result: HeaterApplyResult };
  'probe.at': { params: { x: number; y: number; method?: 'scan' | 'tap' }; result: ProbeAtResult };
  'mesh.get': { params: Empty; result: MeshGetResult };
  'macros.list': { params: Empty; result: MacrosResult };
  /** Set the live G-code offset of the given axes (mm); applies at the next planned move, also while printing. */
  'gcode_offset.set': { params: { x?: number; y?: number; z?: number }; result: GcodeOffsetState };
  /** Add to the live G-code offset (mm per axis, at most max-change each). */
  'gcode_offset.adjust': { params: { x?: number; y?: number; z?: number }; result: GcodeOffsetState };
  /** Set the speed and/or flow factor (percent, 1..1000); applies from the next planned move; 100 at every job's start and end. */
  'factors.set': { params: { speed?: number; flow?: number }; result: FactorsState };
  'objects.list': { params: Empty; result: ObjectsListResult };
  'objects.schema': { params: { kinds?: Kind[] }; result: { kinds: Partial<Record<Kind, KindSchema>> } };
  'objects.get': { params: { select: Selection }; result: ObjectsGetResult };
  /** Replaces this connection's selection; deltas follow on topic `objects`. */
  'objects.subscribe': { params: { select: Selection; min_interval_s?: number }; result: ObjectsGetResult };
  'objects.unsubscribe': { params: Empty; result: Ack };
  /** Pre-flight of a resonance measurement: moves nothing. */
  'resonance.check': { params: ResonanceParams; result: ResonanceCheckResult };
  /** About a minute; progress as `progress` events; machine.abort stops it at rest; refused during a job. */
  'resonance.measure': { params: ResonanceParams; result: ResonanceResult };
  'resonance.last': { params: Empty; result: ResonanceLastResult };
  'resonance.data': { params: ResonanceDataParams; result: ResonanceDataResult };
  /** Use a shaper of the axis's last result from now on and save it; refused during a job. */
  'resonance.apply': { params: { axis: string; shaper?: string }; result: ResonanceApplyResult };
  /** Relative move in machine coordinates (mm; E filament mm), homed axes only, inside the limits; refused during a job. */
  'machine.jog': { params: { x?: number; y?: number; z?: number; e?: number; speed?: number }; result: OutputResult };
  /** One heater's target, °C (0: off; at most its max_target); during a job given to it like a console line. */
  'heater.set_target': { params: { heater: string; target: number }; result: OutputResult };
  /** Every heater's target 0 now; also faulted and latched; during a job given to it (refused while printing below an extrusion minimum). */
  'heater.off_all': { params: Empty; result: OutputResult };
  /** One fan's duty 0..1 (not a fan set by a rule); during a job given to it. */
  'fan.set': { params: { fan: string; duty: number }; result: OutputResult };
  /** Record an accelerometer at rest (moves nothing); progress as `progress` events; refused during a job. */
  'accel.record': { params: AccelRecordParams; result: AccelRecordResult };
  /** Rows of the last recording, at most 4096 per call. */
  'accel.data': { params: AccelDataParams; result: AccelDataResult };
  /** Hold the command queue for a series of `session.call`s; machine.abort ends it. */
  'session.open': { params: Empty; result: { session: number } };
  /** Exactly one operation; answered when accepted (a move: queued), `idle` and `home` when finished. */
  'session.call': { params: SessionCallParams; result: SessionCallResult };
  /** After the calls before it; answered when the motion has finished. */
  'session.close': { params: { session: number }; result: OutputResult };
  /** Machine coordinates, null for an axis not homed. */
  'motion.position': { params: Empty; result: MotionPositionResult };
  /** Start a plugin's extension host again; refused while it holds a session. */
  'ext.restart': { params: { plugin: string }; result: Empty };
  /** A register of a stepper's TMC2209 or TMC5160; nothing may move, refused during a job. */
  'driver.reg.read': { params: { motor: string; reg: number }; result: DriverRegResult };
  /** Only a TMC5160's microstep table (0x60 to 0x69), with the motors released. */
  'driver.reg.write': {
    params: { motor: string; reg: number; value: number };
    result: DriverRegResult;
  };
  /** `stage.configure` and `stage.set`: from the plugin whose stage it is only. */
  'stage.configure': {
    params: {
      stage: string;
      motor: string;
      params_len: number;
      controls: { [name: string]: number };
      reference_epoch: N;
      /** At most 64 bytes. */
      tag: string;
    };
    result: Empty;
  };
  /** From a client that is no plugin: `plugin` says whose stage it is. */
  'stage.clear': { params: { stage: string; motor: string; plugin: S }; result: Empty };
  /** When the moves of `session.call`s run; null: not known yet. */
  'motion.moves': { params: { moves: number[] }; result: { moves: (MoveTimes | null)[] } };
  /** Where everything was at past times on the daemon's clock. */
  'motion.history': {
    params: { times: number[] };
    result: { steppers: string[]; positions: Past[] };
  };
  /** `stream.*`, `ext.data_dir` and `ext.state.set`: from a plugin only. */
  'stream.open': {
    params: { source: string; rate?: N; range?: N; seconds?: N };
    result: StreamOpenResult;
  };
  'stream.close': { params: { stream: number }; result: StreamCloseResult };
  'ext.data_dir': { params: Empty; result: { dir: string } };
  'ext.state.set': {
    params: { values: Record<string, string | number | boolean | null> };
    result: Empty;
  };
  'stage.set': {
    params: { stage: string; motor: S; controls: { [name: string]: number } };
    result: Empty;
  };
}
export type Method = keyof Methods;

export interface Request<M extends Method = Method> {
  id: number;
  method: M;
  params: Methods[M]['params'];
}
