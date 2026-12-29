// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Kiseki telemetry tap's stream format (`docs/monitor.md`).
//!
//! The host's tap hands one JSON object per line to the daemon's feed;
//! every object has a `type`: `hello` (first, once per stream: format
//! version, printer, names and static limits), `snap` (one sample of the
//! counters, about 20 per second), `event` (a discrete record: state
//! change, fault, warning) or `load_cell` (load-cell readings while a cell
//! streams). Readers ignore fields and record types they do not know and
//! default fields that are missing, so fields and record types can be
//! added without a version change; [`FORMAT`] changes when a field changes
//! meaning or is removed.
//!
//! This is a diagnostic feed for the monitor (`ks monitor`, the web
//! Monitor page), **not** the host's
//! public API: it may change with any release.
//!
//! Units are in the field names: `_s` seconds, `_us` microseconds, `_mm`
//! millimetres, `_c` degrees Celsius, `_per_s` per second; duties and
//! shares are 0..1. A number that is not known (or not finite) is `null`.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::panic))]

use serde::{Deserialize, Serialize};

/// Stream format version (the hello's `format`).
pub const FORMAT: u32 = 1;

/// One line of the stream.
// Records are short-lived (one per line): no boxing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Record {
    /// First record of every stream.
    Hello(Hello),
    /// One sample.
    Snap(Snapshot),
    /// A discrete record.
    Event(Event),
    /// Load-cell readings since the previous one (written while a
    /// load-cell stream is on).
    #[serde(rename = "load_cell")]
    LoadCell(LoadCellRec),
    /// Written by the monitor's feed, never by the tap: the last
    /// record of the history backlog; everything after it is live.
    #[serde(rename = "backlog_end")]
    BacklogEnd,
}

impl Record {
    /// The record as one JSON line (without the newline).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parse one line.
    pub fn from_line(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }
}

/// Static description of the printer and the stream.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    /// Stream format version ([`FORMAT`]).
    pub format: u32,
    /// What wrote the stream (e.g. `ks 0.1.0`).
    pub source: String,
    /// Printer name (the config file's stem).
    pub printer: String,
    /// The host runs in virtual time (a simulation): `t_s` is virtual.
    pub virtual_time: bool,
    /// Nominal interval between snapshots, s.
    pub interval_s: f64,
    /// The queued-time guarantee (`min_queue_time`), s.
    pub min_queue_time_s: f64,
    /// Most motion the queue plans ahead, s.
    pub max_planned_ahead_s: f64,
    /// Commit horizon, s.
    pub horizon_s: f64,
    /// Devices, in device index order (snapshots use the same order).
    pub devices: Vec<DeviceInfo>,
    /// Heater names (snapshot order).
    pub heaters: Vec<String>,
    /// Fan names (snapshot order).
    pub fans: Vec<String>,
    /// The heater each fan is linked to (same order as `fans`; `null`:
    /// unlinked). Absent from an older stream.
    pub fan_heaters: Vec<Option<String>>,
    /// Load cells (`load_cell` records name them). Absent from an older
    /// stream.
    pub load_cells: Vec<LoadCellInfo>,
}

/// One load cell in the hello.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoadCellInfo {
    /// Config name.
    pub name: String,
    /// The device it is read on (config name).
    pub device: String,
    /// Conversions per second.
    pub rate_sps: u32,
    /// Trigger threshold, counts from the tare.
    pub threshold: u32,
    /// Pressing direction of the counts: `positive`, `negative` or
    /// `either`.
    pub direction: String,
}

/// Load-cell readings of one cell, as they arrived since the previous
/// record of that cell (`type` `load_cell`). Only while the cell streams
/// (`LOAD_CELL_READ`, a homing or probing approach, the sample-delay
/// calibration).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoadCellRec {
    /// When the tap wrote it, s (the time base of `t_s` everywhere).
    pub t_s: f64,
    /// Load cell (a hello `load_cells[].name`).
    pub name: String,
    /// Per reading: when it was converted, s (its device tick through the
    /// clock model, on the tap's time base), oldest first.
    pub sample_t_s: Vec<f64>,
    /// Per reading: its device tick, unwrapped (64 bits).
    pub ticks: Vec<u64>,
    /// Per reading: raw counts (`null`: a failed reading).
    pub counts: Vec<Option<i32>>,
    /// Readings lost since the previous record: dropped by the device or
    /// the host's inbox, or by the tap's own buffer.
    pub dropped: u64,
    /// Marks lost since the previous record: dropped by the tap's buffer
    /// together with the readings they covered, or refused by a full
    /// feed. A reading on the stream always comes with the tare that
    /// applied to it.
    pub marks_dropped: u64,
    /// The tares, triggers and ends of approaches since the previous
    /// record, oldest first (the tare still in force may be older than
    /// every reading of the record, when those before were dropped).
    pub marks: Vec<LoadCellMark>,
}

/// A moment of an approach.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoadCellMark {
    /// When, s.
    pub t_s: f64,
    /// `tare` (taken at rest before the approach; it applies to the
    /// readings after it until the approach's `end`), `trigger` (the
    /// device's trigger) or `end` (the approach's stream stopped, whatever
    /// its outcome).
    pub kind: String,
    /// The tare, counts (`tare` only).
    pub counts: Option<i32>,
}

/// One device in the hello.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceInfo {
    /// Config name.
    pub name: String,
    /// Board id.
    pub board: String,
    /// Link kind (`usb`, `can`, `uart`, `sim`).
    pub link: String,
    /// Segment queue depth per motor (segments).
    pub queue_depth: u32,
    /// Motion tick rate, Hz.
    pub motion_hz: f64,
    /// Sustained segment rate per motor of the queue-time budget (its
    /// refill once the burst is spent; it depends on `queue_depth`),
    /// segments/s.
    pub seg_rate_queue_per_s: Option<f64>,
    /// Segment-rate limit of the device's link (all its motors together),
    /// segments/s.
    pub seg_rate_link_per_s: Option<f64>,
    /// Motors on this device, in snapshot order.
    pub motors: Vec<MotorInfo>,
}

/// One motor in the hello.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotorInfo {
    /// Stepper name.
    pub name: String,
    /// Device motor index.
    pub index: u8,
    /// Microsteps per mm of the stepper's own travel.
    pub usteps_per_mm: f64,
}

/// One sample.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// Sequence number (1, 2, ... per tap; a gap is a dropped snapshot).
    pub seq: u64,
    /// Host monotonic time since the tap started, s.
    pub t_s: f64,
    /// Print time of the run streaming now as the planner counts it, s
    /// (`null`: no run). With shaping the devices run the common delay
    /// behind it (`docs/monitor.md`).
    pub print_time_s: Option<f64>,
    /// Machine state as the host prints it (`ready (motors enabled)`,
    /// `faulted (reason)`, `shut down`, ...).
    pub state: String,
    /// The print job, if one runs.
    pub job: Option<JobSnap>,
    /// Motion and planning.
    pub motion: MotionSnap,
    /// Per device (hello order).
    pub devices: Vec<DeviceSnap>,
    /// Stop relay.
    pub relay: RelaySnap,
    /// Heaters (hello order).
    pub heaters: Vec<HeaterSnap>,
    /// Fans (hello order).
    pub fans: Vec<FanSnap>,
    /// The tap itself.
    pub tap: TapSnap,
}

/// The tap's own cost, for judging what it takes from the machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TapSnap {
    /// Time the machine lock was held for this snapshot's counter copy
    /// (real time, µs).
    pub hold_us: f64,
    /// Longest such hold since the tap started, µs.
    pub hold_max_us: f64,
    /// Clients connected to the tap.
    pub clients: u32,
}

/// The print job.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JobSnap {
    /// File name.
    pub name: String,
    /// Job state (`printing`, `paused`, `done`, `failed: ...`).
    pub state: String,
    /// Executed lines.
    pub line: u64,
    /// Lines in the file.
    pub total_lines: Option<u64>,
    /// Layer of the executed line (1 = first).
    pub layer: Option<u32>,
    /// Executed share of the file's bytes, 0..1.
    pub progress: Option<f64>,
    /// Toolhead Z, mm.
    pub z_mm: Option<f64>,
    /// Since the job started, s.
    pub elapsed_s: f64,
    /// Spent paused, s.
    pub paused_s: f64,
    /// Estimated time left, s.
    pub remaining_s: Option<f64>,
    /// What the job waits for, as display text (`heating hotend`,
    /// `waiting for sensor chamber`).
    pub waiting: Option<String>,
}

/// Motion and planning.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionSnap {
    /// Nothing queued, nothing moving.
    pub idle: bool,
    /// Motion queued ahead of the devices (committed plus planned), s.
    pub ahead_s: f64,
    /// Items waiting for the motion thread (not in the lookahead yet).
    pub pending: u64,
    /// Moves in the lookahead window.
    pub window: u64,
    /// Toolhead X, Y, Z now, mm (`null` per axis: not homed).
    pub toolhead_mm: [Option<f64>; 3],
    /// Extruder position now (machine frame), mm.
    pub extruder_mm: Option<f64>,
    /// Toolhead XYZ speed over the last interval, mm/s.
    pub speed_mm_s: Option<f64>,
    /// Moves committed since machine bring-up (homing included).
    pub moves: u64,
    /// Runs since machine bring-up.
    pub runs: u64,
    /// Planned motion committed since machine bring-up, s.
    pub planned_s: f64,
    /// Segments sent, all devices, since machine bring-up.
    pub segments: u64,
    /// Segments sent per second over the last interval, all devices.
    pub segments_per_s: Option<f64>,
    /// Share of pieces merging absorbed (since machine bring-up), 0..1.
    pub merged_share: Option<f64>,
    /// The last fault or abort while a run streamed.
    pub last_fault: Option<String>,
    /// Longest single motion-thread pass since the previous snapshot, µs
    /// (`null`: absent from an older stream).
    pub pass_max_us: Option<f64>,
    /// Largest lateness of a motion-thread pass since the previous
    /// snapshot, µs: its start minus the instant the pass before asked to
    /// wake at (`null`: absent from an older stream).
    pub wake_late_max_us: Option<f64>,
}

/// One device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSnap {
    /// Queued motion (least over its motors) at the last measurement, s
    /// (`null`: no run streams).
    pub queued_s: Option<f64>,
    /// Least queued motion seen since machine bring-up, s (compare with
    /// the hello's `min_queue_time_s`). Never reset.
    pub min_queued_s: Option<f64>,
    /// Least queued motion measured since the previous snapshot (every
    /// feed counts, not only the sampled instants), s (`null`: no run
    /// measured in the interval).
    pub queued_min_interval_s: Option<f64>,
    /// Time spent below the guarantee since machine bring-up, s.
    pub below_guarantee_s: f64,
    /// Segments sent since machine bring-up.
    pub segments: u64,
    /// Segments sent per second over the last interval.
    pub segments_per_s: Option<f64>,
    /// Link counters.
    pub link: LinkSnap,
    /// The device's own receive counters, as last read from it (absent:
    /// not read yet, or an older stream).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_link: Option<DeviceLinkSnap>,
    /// Clock model.
    pub clock: ClockSnap,
    /// Motors (hello order).
    pub motors: Vec<MotorSnap>,
    /// Requests in flight (sent, reply not seen) at the snapshot (`null`:
    /// no run streams, or an older stream).
    pub inflight: Option<u64>,
    /// Most requests in flight after a send since the previous snapshot.
    pub inflight_max_interval: Option<u64>,
}

/// Host-side link counters of one device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkSnap {
    /// Datagrams written (client messages).
    pub tx_msgs: u64,
    /// Bytes of those.
    pub tx_bytes: u64,
    /// Datagrams received.
    pub rx_msgs: u64,
    /// Bytes of those.
    pub rx_bytes: u64,
    /// Bytes written per second over the last interval.
    pub tx_bytes_per_s: Option<f64>,
    /// Bytes received per second over the last interval.
    pub rx_bytes_per_s: Option<f64>,
    /// Datagrams written per second over the last interval.
    pub tx_msgs_per_s: Option<f64>,
    /// Datagrams received per second over the last interval.
    pub rx_msgs_per_s: Option<f64>,
    /// Priority (stop, keepalive) messages written.
    pub prio_written: u64,
    /// Priority writes that failed.
    pub prio_failed: u64,
    /// Keepalives dropped.
    pub alive_dropped: u64,
    /// Stops dropped.
    pub stop_dropped: u64,
    /// Longest wait of a priority message, s.
    pub prio_max_wait_s: f64,
    /// Received datagrams dropped because the client did not read them.
    pub inbox_dropped: u64,
    /// The link failed: why.
    pub failed: Option<String>,
    /// Time spent inside the link's `send` calls since the previous
    /// snapshot, µs (`null`: absent from an older stream).
    pub send_us: Option<f64>,
    /// Longest single `send` since the previous snapshot, µs.
    pub send_max_us: Option<f64>,
    /// Serial writes that timed out since the link opened (`null`: the link
    /// does not count them).
    pub tx_timeouts: Option<u64>,
    /// Host relay timing since the previous snapshot, µs (absent: an older
    /// stream, or no relay timing; each field below likewise). The longest the link's reader went between
    /// two reads that returned data (an idle device counts too).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_gap_max_us: Option<f64>,
    /// Longest single priority (stop, keepalive) write, inside the write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prio_write_max_us: Option<f64>,
    /// As a trigger's device: longest gap between two `trigger/alive` of
    /// one arming.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alive_in_gap_max_us: Option<f64>,
    /// As a motor device: longest gap between two writes of one arming's
    /// `group/alive`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alive_write_gap_max_us: Option<f64>,
    /// As a motor device: longest time from a `trigger/alive` read to the
    /// end of the `group/alive` write it caused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alive_latency_max_us: Option<f64>,
}

/// The device side of one device's link (`kiseki/link/stats`): counters
/// since the device booted; one that its link does not count is 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceLinkSnap {
    /// Seconds since the counters were read.
    pub age_s: f64,
    /// UART line errors: overrun. RP2040 on CAN: late receive interrupts.
    pub line_overrun: u64,
    /// UART line errors: framing. RP2040 on CAN: frames received in error.
    pub line_framing: u64,
    /// UART line errors: noise.
    pub line_noise: u64,
    /// UART line errors: parity.
    pub line_parity: u64,
    /// UART receive ring overruns and receive restarts; CAN receive overruns.
    pub rx_overruns: u64,
    /// Frames the framing dropped (COBS or CRC, a CAN message with a frame
    /// missing).
    pub frames_dropped: u64,
    /// Frames refused after the framing (no message, undecodable body, no
    /// room for the motion core).
    pub rx_bad: u64,
    /// `group/alive` messages for an arming the device does not hold.
    pub alive_unmatched: u64,
    /// UART: longest time the receive task did not read its ring in the
    /// read's window (about 10 s), a quiet line not counted, ms.
    pub rx_gap_max_ms: f64,
}

/// Clock model of one device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockSnap {
    /// Rate error vs nominal, ppm.
    pub ppm: f64,
    /// Model uncertainty now, µs (`null` until the model has enough
    /// samples to have one).
    pub uncertainty_us: Option<f64>,
    /// Samples in the model.
    pub samples: u64,
    /// Round trip of the newest sample, µs.
    pub rtt_us: Option<f64>,
    /// Least round trip in the model's window, µs.
    pub min_rtt_us: Option<f64>,
}

/// One motor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotorSnap {
    /// Segments sent but not reported completed (`null`: no run).
    pub outstanding: Option<u64>,
    /// Stream credit left: queue depth minus outstanding.
    pub credit: Option<u64>,
    /// Segments generated but not sent yet (waiting for credit).
    pub waiting: Option<u64>,
    /// Position now, whole microsteps.
    pub usteps: i64,
    /// Step rate over the last interval, microsteps/s (signed: the sign
    /// is the direction).
    pub steps_per_s: Option<f64>,
}

/// Stop relay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RelaySnap {
    /// Stops forwarded since machine bring-up.
    pub stops: u64,
    /// Keepalives forwarded since machine bring-up.
    pub alive_forwarded: u64,
}

/// One heater.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeaterSnap {
    /// Temperature, °C (`null`: no valid reading).
    pub temp_c: Option<f64>,
    /// Target, °C (0: off).
    pub target_c: f64,
    /// Duty applied, 0..1.
    pub duty: f64,
}

/// One fan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanSnap {
    /// The duty the fan runs at, 0..1 of its `max-power` (while `forced`,
    /// at least its `on-duty`, 1 by default). In an older stream (no
    /// `set_duty`) this is the set duty: read the running duty as
    /// [`FanSnap::running`] does.
    pub duty: f64,
    /// The duty set (M106, a rule), 0..1 of `max-power`; differs from
    /// `duty` while `forced`. `None`: an older stream.
    pub set_duty: Option<f64>,
    /// Held on by its heater link (or the device's cooling backstop)
    /// whatever was set.
    pub forced: bool,
}

impl FanSnap {
    /// The duty the fan runs at, for this and older streams: an older
    /// stream (no `set_duty`) carries the set duty in `duty`, and a forced
    /// fan ran at full.
    pub fn running(&self) -> f64 {
        if self.set_duty.is_none() && self.forced {
            1.0
        } else {
            self.duty
        }
    }

    /// The duty set, for this and older streams.
    pub fn set(&self) -> f64 {
        self.set_duty.unwrap_or(self.duty)
    }
}

/// A discrete record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Host monotonic time since the tap started, s.
    pub t_s: f64,
    /// `info`, `warn` or `fault`.
    pub level: String,
    /// What it is about (`machine`, `job`, `queue`, a device name).
    pub source: String,
    /// Text.
    pub message: String,
}

/// `Some(x)` when finite (JSON has no infinities).
pub fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot written before the stall diagnostics (K-698) still
    /// parses; the new fields are `None`.
    #[test]
    fn a_snapshot_without_the_stall_fields_parses() {
        let old = r#"{"type":"snap","seq":2,"t_s":0.1,"motion":{"idle":true},
            "devices":[{"link":{"tx_msgs":4},"queued_s":0.2}]}"#;
        let Ok(Record::Snap(s)) = Record::from_line(old) else {
            panic!("old snapshot did not parse");
        };
        assert_eq!(s.motion.pass_max_us, None);
        assert_eq!(s.motion.wake_late_max_us, None);
        assert_eq!(s.devices[0].link.tx_msgs, 4);
        assert_eq!(s.devices[0].link.send_max_us, None);
        assert_eq!(s.devices[0].link.tx_timeouts, None);
        assert_eq!(s.devices[0].inflight, None);
    }

    #[test]
    fn round_trip_and_tolerance() {
        let r = Record::Snap(Snapshot {
            seq: 3,
            t_s: 1.5,
            ..Snapshot::default()
        });
        let l = r.to_line();
        assert!(l.starts_with("{\"type\":\"snap\""));
        assert_eq!(Record::from_line(&l).ok(), Some(r));
        // Unknown fields ignored, missing ones defaulted.
        let x = Record::from_line(r#"{"type":"snap","seq":9,"new_field":[1,2]}"#);
        assert!(matches!(x, Ok(Record::Snap(s)) if s.seq == 9));
        assert_eq!(finite(f64::INFINITY), None);
    }

    #[test]
    fn a_load_cell_record_round_trips_and_an_old_hello_has_no_cells() {
        let r = Record::LoadCell(LoadCellRec {
            t_s: 2.0,
            name: "cell".into(),
            sample_t_s: vec![1.9, 1.9125],
            ticks: vec![5, 6],
            counts: vec![Some(-12), None],
            dropped: 1,
            marks_dropped: 2,
            marks: vec![LoadCellMark {
                t_s: 1.95,
                kind: "tare".into(),
                counts: Some(-10),
            }],
        });
        let l = r.to_line();
        assert!(l.starts_with("{\"type\":\"load_cell\""), "{l}");
        assert_eq!(Record::from_line(&l).ok(), Some(r));
        let Ok(Record::Hello(h)) = Record::from_line(r#"{"type":"hello","format":1}"#) else {
            panic!("old hello did not parse");
        };
        assert!(h.load_cells.is_empty());
    }

    #[test]
    fn fan_duty_reads_old_and_new_streams() {
        let f = |l: &str| serde_json::from_str::<FanSnap>(l).unwrap_or_default();
        // Older stream: `duty` is the set duty; a forced fan ran at full.
        let old = f(r#"{"duty":0.25,"forced":true}"#);
        assert_eq!((old.running(), old.set()), (1.0, 0.25));
        let old = f(r#"{"duty":0.25,"forced":false}"#);
        assert_eq!((old.running(), old.set()), (0.25, 0.25));
        // This stream: `duty` is what it runs at.
        let new = f(r#"{"duty":0.6,"set_duty":0.25,"forced":true}"#);
        assert_eq!((new.running(), new.set()), (0.6, 0.25));
    }
}
