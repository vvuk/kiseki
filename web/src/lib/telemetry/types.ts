// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Typed model of the telemetry stream (docs/monitor.md, "Stream format").
// Mirrors crates/kiseki-telemetry/src/lib.rs; schema-check.ts makes the
// type checker compare it with fixture.json, which a Rust test writes from
// the Rust types. `null` stands for a Rust `None` (or a non-finite number).

/** The stream format this page understands (`kiseki_telemetry::FORMAT`). */
export const FORMAT = 1;

type N = number | null;

export interface MotorInfo {
  name: string;
  index: number;
  usteps_per_mm: number;
}

export interface DeviceInfo {
  name: string;
  board: string;
  link: string;
  queue_depth: number;
  motion_hz: number;
  seg_rate_queue_per_s: N;
  seg_rate_link_per_s: N;
  motors: MotorInfo[];
}

export interface Hello {
  type: 'hello';
  format: number;
  source: string;
  printer: string;
  virtual_time: boolean;
  interval_s: number;
  min_queue_time_s: number;
  max_planned_ahead_s: number;
  horizon_s: number;
  devices: DeviceInfo[];
  heaters: string[];
  fans: string[];
  /** the heater each fan is linked to (null: unlinked) */
  fan_heaters: (string | null)[];
  /** load cells (`load_cell` records name them); absent from an older stream */
  load_cells?: LoadCellInfo[];
}

export interface LoadCellInfo {
  name: string;
  /** the device it is read on */
  device: string;
  rate_sps: number;
  /** trigger threshold, counts from the tare */
  threshold: number;
  /** `positive`, `negative` or `either` */
  direction: string;
}

export interface LoadCellMark {
  t_s: number;
  /** `tare` (at rest before an approach; applies until the approach's
   *  `end`), `trigger` (the device's trigger) or `end` (the approach's
   *  stream stopped) */
  kind: string;
  /** the tare, counts (`tare` only) */
  counts: N;
}

/** Load-cell readings of one cell since its previous record (while it
 *  streams: LOAD_CELL_READ, homing and probing approaches). */
export interface LoadCellRec {
  type: 'load_cell';
  /** when the tap wrote it */
  t_s: number;
  name: string;
  /** per reading: when it was converted, on the stream's time base */
  sample_t_s: number[];
  /** per reading: the device tick, unwrapped */
  ticks: number[];
  /** per reading: raw counts (null: a failed reading) */
  counts: N[];
  /** readings lost since the previous record */
  dropped: number;
  /** marks lost since the previous record (with the readings they covered) */
  marks_dropped: number;
  marks: LoadCellMark[];
}

export interface JobSnap {
  name: string;
  state: string;
  line: number;
  total_lines: N;
  layer: N;
  progress: N;
  z_mm: N;
  elapsed_s: number;
  paused_s: number;
  remaining_s: N;
  waiting: string | null;
}

export interface MotionSnap {
  idle: boolean;
  ahead_s: number;
  pending: number;
  window: number;
  toolhead_mm: N[];
  extruder_mm: N;
  speed_mm_s: N;
  moves: number;
  runs: number;
  planned_s: number;
  segments: number;
  segments_per_s: N;
  merged_share: N;
  last_fault: string | null;
  pass_max_us?: N;
  wake_late_max_us?: N;
}

export interface LinkSnap {
  tx_msgs: number;
  tx_bytes: number;
  rx_msgs: number;
  rx_bytes: number;
  tx_bytes_per_s: N;
  rx_bytes_per_s: N;
  tx_msgs_per_s: N;
  rx_msgs_per_s: N;
  prio_written: number;
  prio_failed: number;
  alive_dropped: number;
  stop_dropped: number;
  prio_max_wait_s: number;
  inbox_dropped: number;
  failed: string | null;
  send_us?: N;
  send_max_us?: N;
  tx_timeouts?: N;
  rx_gap_max_us?: N;
  prio_write_max_us?: N;
  alive_in_gap_max_us?: N;
  alive_write_gap_max_us?: N;
  alive_latency_max_us?: N;
}

/** The device's own receive counters (`kiseki/link/stats`), as last read. */
export interface DeviceLinkSnap {
  age_s: number;
  line_overrun: number;
  line_framing: number;
  line_noise: number;
  line_parity: number;
  rx_overruns: number;
  frames_dropped: number;
  rx_bad: number;
  alive_unmatched: number;
  rx_gap_max_ms: number;
}

export interface ClockSnap {
  ppm: number;
  uncertainty_us: N;
  samples: number;
  rtt_us: N;
  min_rtt_us: N;
}

export interface MotorSnap {
  outstanding: N;
  credit: N;
  waiting: N;
  usteps: number;
  steps_per_s: N;
}

export interface DeviceSnap {
  queued_s: N;
  min_queued_s: N;
  queued_min_interval_s: N;
  below_guarantee_s: number;
  segments: number;
  segments_per_s: N;
  link: LinkSnap;
  device_link?: DeviceLinkSnap | null;
  clock: ClockSnap;
  motors: MotorSnap[];
  inflight?: N;
  inflight_max_interval?: N;
}

export interface HeaterSnap {
  temp_c: N;
  target_c: number;
  duty: number;
}

export interface FanSnap {
  /** the duty the fan runs at (while forced at least its on-duty); in an older stream (no
   *  set_duty) the set duty: read it with fanRunning */
  duty: number;
  /** the duty set; absent from an older stream */
  set_duty?: number | null;
  forced: boolean;
}

export interface Snapshot {
  type: 'snap';
  seq: number;
  t_s: number;
  print_time_s: N;
  state: string;
  job: JobSnap | null;
  motion: MotionSnap;
  devices: DeviceSnap[];
  relay: { stops: number; alive_forwarded: number };
  heaters: HeaterSnap[];
  fans: FanSnap[];
  tap: { hold_us: number; hold_max_us: number; clients: number };
}

export interface Event {
  type: 'event';
  t_s: number;
  level: string;
  source: string;
  message: string;
}

export interface BacklogEnd {
  type: 'backlog_end';
}

/** Written by the feed itself (the daemon, or `ks-printer replay`): what it is. */
export interface MonitorStatus {
  type: 'monitor';
  /** `live` (the daemon's feed) or `replay` (playing a recording). */
  mode: 'live' | 'replay';
  /** The monitor's own connection state, e.g. `connected to ...`. */
  status: string;
  /** A replay has played to its end. */
  ended: boolean;
  /** Stream session: a new value means a new stream (second print,
   *  restarted host); the page clears what it holds. */
  session: number;
  /** Snapshots missing from the tap's sequence as the monitor received it
   *  at full rate (thinning is not counted). */
  dropped: number;
}

export type Record = Hello | Snapshot | Event | LoadCellRec | BacklogEnd | MonitorStatus;
