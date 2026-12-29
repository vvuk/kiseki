// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The print-time queue: moves queued by the command thread (G-code, API)
//! are planned with lookahead and streamed continuously, one stream per
//! motor per *run* (from rest to rest), by the machine's motion thread.
//! See `docs/host-architecture.md`, "Print-time queue".
//!
//! ```text
//! command thread                     motion thread (print time)
//!  queue_move / queue_dwell  ──▶ pending ──▶ window (lookahead, uncommitted)
//!  queue_action                              │ commit moves starting before now + horizon
//!  wait_idle (M400)                          ▼
//!                                  pieces ─▶ per-device sample grid ─▶ per-motor segments
//!                                            ▼
//!                                  streams under credit (fire and forget, acks as events)
//! ```
//!
//! Invariant (no underrun from a healthy host): the window always ends at
//! rest, a committed prefix stays feasible when moves are appended (the
//! backward pass only rises), and the last committed move of a run is
//! committed only together with its stop, which then carries the end flag.
//! So the devices always hold, or are about to receive, motion up to a
//! point from which the remaining committed segments end at rest; the host
//! only has to keep each device queue fed (it refills as soon as credit
//! returns).

use crate::lookahead::{self, Cornering, Kind, MoveSpec, Speeds, Trapezoid};
use crate::machine::{Inner, Lost, secs, step_cap};
use crate::resend::{self, Delivery, Sent};
use crate::trajectory::{DeviceGen, FitOptions, MotorGen, SampleGrid};
use kiseki_host::relay::HubLink;
use kiseki_host::trigger::Device;
use kiseki_host::{Event, HostError};
use kiseki_motion_eval::{RawPosition, Segment, end_state, state_after};
use kiseki_proto::*;
use kiseki_time::Monitor;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Named parameters of the segment-rate limits (PROPOSED values;
/// `Inner::link_limit`).
pub mod model {
    /// Bits on the wire per classic CAN frame with 8 data bytes (44 + 64
    /// plus stuffing, interframe space).
    pub const CAN_BITS_PER_FRAME: f64 = 125.0;
    /// CAN frames per segment: 2 for the message, 1 for its ack, 0.5 for
    /// credit, clock samples and probes.
    pub const CAN_FRAMES_PER_SEGMENT: f64 = 3.5;
    /// Usable host-to-device bytes/s of a full-speed USB CDC-ACM link
    /// (12 Mbit/s bulk; a conservative third of the ~1.2 MB/s maximum).
    pub const USB_USABLE_BYTES_PER_S: f64 = 400_000.0;
    /// UART baud for a UART device without one (a config always gives
    /// one: `baud=`, default 250 000).
    pub const UART_DEFAULT_BAUD: f64 = 250_000.0;
    /// Bytes per segment on a stream link: 9..11 B message, COBS, CRC and
    /// delimiter, plus the share of other traffic.
    pub const SERIAL_BYTES_PER_SEGMENT: f64 = 20.0;
    /// Share of a device queue the host keeps filled (credit every quarter
    /// of the queue, one segment running).
    pub const QUEUE_FILL: f64 = 0.6;
    /// Share of the kept queue (`QUEUE_FILL x depth`) a motor may spend at
    /// once at full depth (the segment budget's burst, 19 segments); the
    /// rest refills over `min_queue_time`, so the sustained rate stays at
    /// three quarters of what the queue holds over the guarantee (572
    /// segments/s per motor at 100 ms).
    pub const BURST_SHARE: f64 = 0.25;
    /// Queue depth from which a device counts as full depth for the segment
    /// budget: the most the wire allows (`MAX_QUEUE_DEPTH`, 127). There the
    /// budget spends a quarter of the kept queue at once and charges the
    /// learned counts; predictions are made up to 2 s before the moves are
    /// committed, so a stretch unlike the last can briefly exceed them,
    /// which the deep queue absorbs. A shallower device (an older image, a
    /// chip without the RAM) is charged so it stays safe rather than fast
    /// (`SHALLOW_BURST`, `SHALLOW_CORNER_SEGMENTS`).
    pub const FULL_QUEUE_DEPTH: u16 = kiseki_proto::MAX_QUEUE_DEPTH;
    /// Burst of a device below `FULL_QUEUE_DEPTH`, segments: one isolated
    /// short move from rest (2 to 4 segments per motor, plus the stop
    /// before it); the rest of the kept queue goes to the rate (334/s at
    /// depth 64).
    pub const SHALLOW_BURST: f64 = 5.0;
    /// Least cost of a cornered move on a device below `FULL_QUEUE_DEPTH`:
    /// kink, acceleration, cruise, deceleration and one of margin, the
    /// worst case of a short move that reaches cruise (an empirical floor
    /// that held the guarantee on every example print).
    pub const SHALLOW_CORNER_SEGMENTS: f64 = 5.0;
    /// Segments per move assumed for a motor before any was measured, per
    /// class (from rest, cornered, smooth; `seg_budget::SegClass`) and over
    /// all moves (`seg_budget::ALL_MOVES`): a move from rest has an
    /// acceleration, maybe a cruise and the deceleration of the move before
    /// it; a corner a kink segment and the stretch after it; a smooth
    /// junction usually merges into one stretch.
    pub const DENSITY_PRIORS: [f64; crate::seg_budget::N_CLASSES + 1] = [3.0, 2.0, 1.0, 1.0];
    /// Weight of one committed move in its class's density average.
    pub const DENSITY_WEIGHT: f64 = 0.05;
    /// A dwell's segments per motor: a standing segment per committed
    /// part (parts are at least `DWELL_PIECE`, 250 ms) and one more.
    pub const DWELL_PART_S: f64 = 0.25;
    /// Speed limits are quantised down to steps of this ratio.
    pub const LIMIT_QUANTUM: f64 = 1.05;
}

/// Something to run when print time reaches a point of the queue. An
/// `Err` faults the machine (halt all, queue dropped). Must not block on a
/// device (see [`PeriodicTask`] for the rule).
pub type PrintAction = Box<dyn FnOnce(&mut ActionContext<'_>) -> Result<(), String> + Send>;

/// The host-side no-progress watchdog's limit ([`Inner::watchdog`]).
/// PROPOSED.
pub const STALL_LIMIT: Duration = Duration::from_secs(10);

/// What a [`PrintAction`] gets.
pub struct ActionContext<'a> {
    /// The instant print time reaches the action's point (the end of the
    /// move queued before it). An action called early (its `lead`) can
    /// schedule device work for exactly this instant (`ClockModel::tick_at`).
    pub at: Instant,
    /// Now.
    pub now: Instant,
    /// The devices (requests are allowed; keep them short: the motion
    /// thread waits for the action).
    pub devices: &'a mut [Device<HubLink>],
    /// The machine's peripherals (print-time heater targets and fan
    /// speeds); `None` for periodic tasks.
    pub(crate) peripherals: Option<&'a mut crate::peripherals::Peripherals>,
}

/// A periodic host task ([`Machine::add_periodic`](crate::Machine::add_periodic)).
/// Thermal control (every sensor report, 250 ms, 2 s heater deadline) runs
/// first in the same places by the same rules. Contract:
///
/// * **Runs in every state that can last longer than its period**, from
///   one place per state: idle and Connected/Configured (background service
///   pass), queued runs (motion thread, inside its service pass after the
///   devices were fed), single moves and their wait for the end, enable
///   settle and driver setup between steppers (the same service pass),
///   homing (every stage: moves through the service pass, triggered
///   approaches through `trigger::run_with_idle`), recover and Faulted (the
///   liveness pass).
/// * **`Err` faults the machine** (halt every device, homing lost, queue
///   dropped); in Faulted the error is only logged. Turning heaters off on
///   errors is the task's (thermal's) job.
/// * **Non-blocking**: fire-and-forget sends only (`Client::send_request`,
///   `send_topic`); collect replies later (they arrive as `Event::Response`
///   on the clients, with their receive instant). A blocking request would
///   stall feeding every other device for a round trip. The scheduler runs
///   tasks after segment feeding, never before it.
pub type PeriodicTask = Box<dyn FnMut(&mut ActionContext<'_>) -> Result<(), String> + Send>;

pub(crate) struct Periodic {
    pub interval: Duration,
    pub last: Option<Instant>,
    pub f: PeriodicTask,
}

/// Run the due tasks of `tasks` with `devs` at `now`.
pub(crate) fn run_tasks(
    tasks: &mut [Periodic],
    devs: &mut [Device<HubLink>],
    now: Instant,
) -> Result<(), String> {
    for t in tasks.iter_mut() {
        if t.last
            .is_none_or(|l| now.saturating_duration_since(l) >= t.interval)
        {
            t.last = Some(now);
            let mut ctx = ActionContext {
                at: now,
                now,
                devices: devs,
                peripherals: None,
            };
            crate::health::catch(|| (t.f)(&mut ctx)).map_err(|p| format!("task {p}"))??;
        }
    }
    Ok(())
}

/// The host's periodic work as one hook, for waits that hold the devices
/// borrowed (triggered approaches): pump every device (thermal reports
/// arrive on each client's own queue), thermal control (`control`: false
/// in Faulted, duty 0 only), then the due tasks. A thermal alarm is the
/// error (only when controlling). Never blocks: thermal sends are
/// fire-and-forget topics.
pub(crate) fn host_tasks(
    peripherals: &mut crate::peripherals::Peripherals,
    tasks: &mut [Periodic],
    devs: &mut [Device<HubLink>],
    now: Instant,
    control: bool,
) -> Result<(), String> {
    for d in devs.iter_mut() {
        let _ = d.client.pump(Duration::ZERO);
    }
    if let Some(a) = peripherals.process(devs, control)
        && control
    {
        return Err(a);
    }
    run_tasks(tasks, devs, now)
}

impl Inner {
    /// Faulted (and recover, still Faulted): liveness-side host work:
    /// thermal readings and monitoring with every heater at duty 0, and
    /// the periodic tasks; errors are only logged.
    pub(crate) fn faulted_tasks(&mut self) {
        self.peripherals.process(&mut self.devs, false);
        if let Err(l) = self.run_periodic() {
            note!("machine: Faulted: {}", l.reason);
        }
    }

    /// Run the periodic tasks that are due; an error is a fault.
    pub(crate) fn run_periodic(&mut self) -> Result<(), Lost> {
        if self.periodic.is_empty() {
            return Ok(());
        }
        let now = self.clock().now();
        let mut tasks = std::mem::take(&mut self.periodic);
        let r = run_tasks(&mut tasks, &mut self.devs, now);
        tasks.append(&mut self.periodic);
        self.periodic = tasks;
        r.map_err(|e| Lost {
            device: None,
            reason: format!("periodic task: {e}"),
        })
    }
}

/// "May the extruder move now?" (the cold-extrusion guard). The machine's
/// own guard is thermal (the extruder's heater at or above its
/// `min-extrude-temp`); [`Machine::set_extrusion_guard`](crate::Machine::set_extrusion_guard)
/// installs an override.
pub trait ExtrusionGuard: Send + Sync {
    /// `Err(reason)` refuses the move (before anything is queued).
    fn may_extrude(&self) -> Result<(), String>;
}

/// A guard that always allows (the simulator; tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct AllowExtrusion;

impl ExtrusionGuard for AllowExtrusion {
    fn may_extrude(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Most planned (uncommitted) motion the lookahead window holds: the
/// default [`QueueOptions::window_time`]. A pause (which lets queued motion
/// run out) ends within about this plus the commit horizon, [`PENDING_AHEAD`]
/// and the move under way. PROPOSED 2 s: deceleration from any configured
/// speed needs far less, so lookahead quality is unaffected.
pub const MAX_PLANNED_AHEAD: Duration = Duration::from_secs(2);

/// Most motion (at its shortest possible duration) waiting between the
/// command thread and the window: `queue_move` blocks beyond it (and beyond
/// [`QueueOptions::pending`] items). PROPOSED 250 ms (at 100 ms the CAN
/// toolhead test print fell below the 100 ms device queued-time guarantee;
/// cause not traced, bean ksk-bx56).
pub const PENDING_AHEAD: Duration = Duration::from_millis(250);

/// Shortest possible duration of a queued move or dwell, s.
pub(crate) fn min_duration(m: &MoveSpec) -> f64 {
    match m.kind {
        Kind::Move if m.v_max > 0.0 => m.length / m.v_max,
        Kind::Move => 0.0,
        Kind::Dwell(d) => d,
    }
}

/// Planner and streaming options (part of
/// [`MachineOptions`](crate::MachineOptions)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueueOptions {
    /// Commit horizon: a move is committed (turned into segments and sent)
    /// once it starts less than this far ahead of the devices. Moves further
    /// out stay replannable. PROPOSED 250 ms.
    pub horizon: Duration,
    /// Lookahead window: at most this many uncommitted moves.
    pub window_moves: usize,
    /// ... and at most this much planned (uncommitted) motion
    /// ([`MAX_PLANNED_AHEAD`]).
    pub window_time: Duration,
    /// Queued items the command thread may be ahead of the window
    /// (backpressure: `queue_move` blocks beyond).
    pub pending: usize,
    /// A run starts once its window holds `horizon` of motion before its
    /// last move (K-386), the window is full, a flush (M400, homing) asks,
    /// or the input has been quiet this long. PROPOSED 20 ms.
    pub gather: Duration,
    /// Motion-thread period while a run streams. PROPOSED 1 ms.
    pub period: Duration,
    /// Per-motor merge tolerance override, microsteps; `None`: each
    /// device's config `merge-tolerance` (0.25 on CAN, 0.1 otherwise).
    pub merge_tolerance: Option<f64>,
    /// How segments are fitted: corner tolerance tied to the merge
    /// tolerance and the cubic fit of dense stretches (both on by default,
    /// user decision 2026-11-30); [`FitOptions::LEGACY`] is the generator
    /// before them (comparisons and tests).
    pub fit: FitOptions,
    /// Guaranteed queued time per motor on every device: the planner keeps
    /// at least this much sent motion on each device (merging, then a path
    /// speed limit where the device queue cannot hold it at the segment
    /// density). PROPOSED 100 ms.
    pub min_queue_time: Duration,
    /// Link throughput as a velocity limit: the planner keeps the
    /// estimated segment traffic of each CAN device below this fraction of
    /// its bus capacity (0 turns it off). PROPOSED 0.6.
    pub link_fraction: f64,
    /// Stop at every junction (milestone-1 behaviour; reference plans).
    pub stop_at_corners: bool,
    /// TEST HOOK: keep every segment sent in runs (machine motor index,
    /// segment) for `Machine::take_captured_segments`.
    #[doc(hidden)]
    pub capture: bool,
    /// TEST HOOK: once per machine, this long after a run's start the
    /// motion thread stalls (sleeps holding the machine lock) for the
    /// second duration: a host too slow to feed the devices.
    #[doc(hidden)]
    pub test_stall: Option<(Duration, Duration)>,
    /// TEST HOOK: most segments of a motor sent and not reported as
    /// completed, below its device's queue depth, which the planner still
    /// goes by: little motion queued when a completion is late.
    #[doc(hidden)]
    pub test_window: Option<u64>,
}

impl Default for QueueOptions {
    fn default() -> Self {
        Self {
            horizon: Duration::from_millis(250),
            window_moves: 1024,
            window_time: MAX_PLANNED_AHEAD,
            pending: 64,
            gather: Duration::from_millis(20),
            period: Duration::from_millis(1),
            merge_tolerance: None,
            fit: FitOptions::DEFAULT,
            link_fraction: 0.6,
            min_queue_time: Duration::from_millis(100),
            stop_at_corners: false,
            capture: false,
            test_stall: None,
            test_window: None,
        }
    }
}

/// Planning and streaming statistics since connect
/// ([`Machine::motion_stats`](crate::Machine::motion_stats)).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MotionStats {
    /// Runs (rest to rest stream sets) started.
    pub runs: u64,
    /// Moves committed (dwells excluded).
    pub moves: u64,
    /// Dwells committed.
    pub dwells: u64,
    /// Moves that started from rest inside a run (a full stop). A run that
    /// ends and a new one that starts are not counted here: a stop between
    /// runs shows in `runs`.
    pub stops: u64,
    /// Planned motion time committed, s.
    pub planned_s: f64,
    /// Path length committed, mm.
    pub distance: f64,
    /// Largest junction (entry) speed, mm/s.
    pub max_junction: f64,
    /// Sum of entry speeds (for the mean), mm/s.
    pub sum_junction: f64,
    /// Per device: (segments sent, bytes of those messages incl. header,
    /// classic CAN frames they need).
    pub per_device: Vec<(u64, u64, u64)>,
    /// Largest |device position - ideal| at a segment end, µsteps.
    pub worst_end_error: f64,
    /// Synchronisation checkpoints: (device, wire tick of a sample, the
    /// host instant that sample was planned for). Tests compare them with
    /// the simulated clocks (cross-device skew).
    pub sync: Vec<(usize, Tick, Instant)>,
    /// Device fault or abort while a run streamed (the last one).
    pub last_fault: Option<String>,
    /// Actions fired.
    pub actions: u64,
    /// Segments found lost on a link.
    pub lost_segments: u64,
    /// Segments sent again after a loss.
    pub resent_segments: u64,
    /// Per device: the least sent-but-not-run motion seen on any of its
    /// motors while a run streamed (end of runs excluded), s. After a lost
    /// segment only what the device has taken counts, until the stream has
    /// caught up.
    pub min_buffered: Vec<f64>,
    /// Per device: time spent below `min_queue_time`, s.
    pub below_guarantee: Vec<f64>,
    /// Per device: the least queued motion measured since the telemetry tap
    /// last took (and reset) it, s; infinity when none. Written on every
    /// feed measurement, read and reset only by the tap.
    pub min_buffered_interval: Vec<f64>,
    /// Longest single motion-thread pass since the telemetry tap last took
    /// (and reset) it: from the wake (before the wait for the `inner` lock)
    /// to the end of `step`.
    pub pass_max_interval: Duration,
    /// Largest lateness of a wake since the tap last took it: the instant
    /// the thread came out of its wait (before the `inner` lock) minus the
    /// wake the previous pass returned, the watchdog cap included (zero
    /// when something kicked it earlier; not measured when it waited for a
    /// kick only).
    pub wake_late_max_interval: Duration,
    /// Per device: most requests in flight seen right after the sends of a pass since the tap
    /// last took it.
    pub inflight_max_interval: Vec<usize>,
    /// Per device: queued motion at the last measurement, s (while a run
    /// streams; see [`Engine::health`]).
    pub buffered: Vec<f64>,
    /// Segments generated for moves (all motors; dwells and run ends
    /// excluded), counted as moves commit.
    pub generated: u64,
    /// Pieces merging absorbed over the same moves: the share merged is
    /// `merged / (merged + generated)`.
    pub merged: u64,
}

impl MotionStats {
    /// Mean junction speed, mm/s.
    pub fn mean_junction(&self) -> f64 {
        if self.moves == 0 {
            0.0
        } else {
            self.sum_junction / self.moves as f64
        }
    }
}

/// An item between the command thread and the motion thread.
pub(crate) enum Item {
    Move(MoveSpec),
    Action(Duration, PrintAction),
    /// Controls of motor-offset stages, for the moves queued after it.
    Controls(Vec<ControlsAt>),
}

/// Controls that a motor's stage gets at a place in the queue.
pub(crate) struct ControlsAt {
    pub motor: usize,
    /// [`crate::offset::OffsetSlot::ask`].
    pub number: u64,
    pub values: Vec<Option<f64>>,
}

/// Shared between the command thread and the motion thread.
pub(crate) struct QueueState {
    pub pending: VecDeque<Item>,
    /// Where the toolhead will be once everything queued has run (machine
    /// frame, x y z e); `None`: where the motors stand.
    pub tail: Option<[f64; 4]>,
    /// The previous queued move (junction with the next one).
    pub last: Option<MoveSpec>,
    pub kicked: bool,
    pub stop: bool,
    pub flush: bool,
    pub last_push: Option<Instant>,
    /// [`crate::Machine::begin_motion_with`].
    pub start_with: Duration,
    /// No run, nothing in the window or pending.
    pub idle: bool,
    /// Bumped on every fault that dropped queued motion.
    pub fault_gen: u64,
    pub fault: Option<String>,
    /// The motion thread stopped the queue without a fault (cold-extrusion
    /// stop, [`crate::Machine::stop_motion`]): reported once, to the next or the
    /// waiting queue call.
    pub stopped: Option<String>,
    /// A stop requested by the command thread ([`crate::Machine::stop_motion`]):
    /// handled by the motion thread like a cold-extrusion stop.
    pub stop_req: Option<String>,
    /// An idle dwell (G4 with nothing running, `Engine::idle_until`) is
    /// being waited out: set and cleared by the motion thread only.
    pub dwelling: bool,
    /// [`crate::Machine::skip_dwell`] asked to end the idle dwell in
    /// progress (taken by the motion thread; never outlives that dwell).
    pub skip_dwell: bool,
    /// A dwell inside a run is under way from this instant (its rest not
    /// yet committed, so it can still be ended): set by the motion thread.
    pub dwell_from: Option<Instant>,
    /// With pressure advance: the extruder's junction speed step and the
    /// advance window, `(e_jump, e_window)` of the cornering parameters
    /// (`Inner::advance_limits`); `None` without (the config's
    /// `instantaneous-velocity` as it is).
    pub e_jump: Option<(f64, f64)>,
    /// Pressure advance `(K, smooth time)` in force: every move queued is
    /// tagged with it (`MoveSpec::advance`), so a change applies to the
    /// moves queued after it, in order.
    pub advance: (f64, f64),
    /// After a change of pressure advance inside a run, until the next
    /// move is queued: the `(K, smooth time)` of the moves queued before
    /// the change (the old side of the epoch boundary, kept through
    /// further changes before that move) and the filament speed, mm/s,
    /// allowed on either side of the junction into that move (`None`: no
    /// limit; `Machine::set_pressure_advance`). Taken by the next move
    /// queued, whatever its kind.
    pub advance_change: Option<((f64, f64), Option<f64>)>,
    /// Counts changes of the shaping settings: a move planned under older
    /// settings is planned again instead of being queued.
    pub shaping_gen: u64,
    /// Moves queued since start (each one counted once, when it enters
    /// `pending`): tells a reader of `last` whether it is a move queued
    /// after a given point (`Machine::last_queued_move`).
    pub moves_queued: u64,
    /// The handle of the moves being queued ([`crate::move_log`]; 0: none).
    pub tag: u64,
}

impl QueueState {
    /// The error for a caller that saw the fault generation change: a queue
    /// stop (taken: reported once) or the fault.
    pub(crate) fn gen_error(&mut self) -> crate::MachineError {
        match self.stopped.take() {
            Some(m) => crate::MachineError::Stopped(m),
            None => crate::MachineError::Faulted(self.fault.clone().unwrap_or_default()),
        }
    }

    pub(crate) fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            tail: None,
            last: None,
            kicked: false,
            stop: false,
            flush: false,
            last_push: None,
            start_with: Duration::ZERO,
            idle: true,
            fault_gen: 0,
            fault: None,
            stopped: None,
            stop_req: None,
            dwelling: false,
            skip_dwell: false,
            dwell_from: None,
            e_jump: None,
            advance: (0.0, 0.0),
            advance_change: None,
            shaping_gen: 0,
            moves_queued: 0,
            tag: 0,
        }
    }
}

pub(crate) type Queue = Arc<Monitor<QueueState>>;

struct WinItem {
    /// Part of a cold-extrusion stop: committed without the guard.
    exempt: bool,
    spec: MoveSpec,
    after: Vec<(Duration, PrintAction)>,
    /// For the moves behind it.
    controls: Vec<ControlsAt>,
    /// The rest of a dwell inside a run whose first part is committed:
    /// the print time the dwell started at (`machine.skip_dwell` may end
    /// it; [`DWELL_PIECE`]).
    dwell_start: Option<f64>,
}

/// A dwell inside a run longer than this past the commit horizon is
/// committed in parts of at least this length as print time reaches it,
/// so `Machine::skip_dwell` can end it (the committed part still runs:
/// at most this plus the horizon). impl.
const DWELL_PIECE: Duration = Duration::from_millis(250);

/// An unanswered clock sample of a streaming device is lost after this
/// long, and after three round trips of the link.
const SAMPLE_ANSWER: Duration = Duration::from_millis(40);

/// One motor's stream log: the segments not known to be completed, for
/// probes and the final check (bit-exact, like `Mirror`).
#[derive(Debug, Default)]
struct StreamLog {
    /// (stream tick at segment start, position at segment start, segment)
    segs: VecDeque<(u64, RawPosition, Segment)>,
    tail_ticks: u64,
    tail: RawPosition,
    /// Segments dropped from the front.
    dropped: u64,
}

impl StreamLog {
    fn new(p: RawPosition) -> Self {
        Self {
            tail: p,
            ..Self::default()
        }
    }
    fn push(&mut self, w: &WireSegment) -> Result<(), String> {
        let s = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        let e = end_state(self.tail, &s).map_err(|e| format!("{e:?}"))?;
        self.segs.push_back((self.tail_ticks, self.tail, s));
        self.tail_ticks += u64::from(s.duration);
        self.tail = e.position;
        Ok(())
    }
    /// Segments completed after `ticks` samples (absolute count).
    fn completed_at(&self, ticks: u64) -> u64 {
        let n = self
            .segs
            .iter()
            .take_while(|(t, _, s)| t + u64::from(s.duration) <= ticks)
            .count();
        self.dropped + n as u64
    }
    /// Segment `k` (absolute index) as it goes on the wire.
    fn wire(&self, k: u64) -> Option<WireSegment> {
        let i = usize::try_from(k.checked_sub(self.dropped)?).ok()?;
        self.segs.get(i).map(|(_, _, s)| WireSegment {
            duration: s.duration,
            d1: s.d1,
            d2: s.d2,
            d3: s.d3,
        })
    }
    fn position_at(&self, ticks: u64) -> Option<RawPosition> {
        if ticks >= self.tail_ticks {
            return (ticks == self.tail_ticks).then_some(self.tail);
        }
        let (t0, p0, s) = self
            .segs
            .iter()
            .find(|(t, _, s)| ticks < t + u64::from(s.duration))?;
        if ticks < *t0 {
            return None;
        }
        state_after(*p0, s, (ticks - t0) as u32)
            .ok()
            .map(|x| x.position)
    }
    /// Stream ticks at which segment `k` (absolute index) has completed.
    fn ticks_after(&self, k: u64) -> u64 {
        let i = k.saturating_sub(self.dropped) as usize;
        match self.segs.get(i) {
            Some((t, _, s)) => t + u64::from(s.duration),
            None => self.tail_ticks,
        }
    }
    /// Forget segments completed before `k`.
    fn trim(&mut self, k: u64) {
        while self.dropped < k.saturating_sub(1) && self.segs.len() > 1 {
            self.segs.pop_front();
            self.dropped += 1;
        }
    }
}

/// Extends the device's wrapping 8-bit completion count (as the host
/// `Streamer`).
#[derive(Debug, Clone, Copy, Default)]
struct Completions {
    last: u8,
    total: u64,
    /// `last` is the device's count. It is not when the answer to the
    /// stream's start was lost and came too late to learn it: completions
    /// then come from position reads only.
    known: bool,
}

impl Completions {
    /// The device's count before the stream's first segment completes.
    fn base(c: u8) -> Self {
        Self {
            last: c,
            total: 0,
            known: true,
        }
    }
    fn observe(&mut self, c: u8) -> bool {
        if !self.known {
            return false;
        }
        let d = c.wrapping_sub(self.last) as i8;
        if d > 0 {
            self.total += d as u64;
            self.last = c;
        }
        d > 0
    }
    fn raise_to(&mut self, total: u64) {
        if total > self.total {
            let d = total - self.total;
            self.last = self.last.wrapping_add(d as u8);
            self.total = total;
        }
    }
}

struct RunStream {
    motor: usize,
    index: u8,
    log: StreamLog,
    sent: u64,
    completions: Completions,
    based: bool,
    depth: u64,
    last_progress: Instant,
    last_probe: Instant,
    end_sent: bool,
    /// What of `sent` the device has.
    dl: Delivery,
}

impl Engine {
    /// Per device, the tick up to which it has run for sure: the end of the
    /// last segment that it reported as completed.
    pub(crate) fn completed_ticks(&self, devices: usize) -> Vec<u64> {
        let mut ran = vec![0; devices];
        for rd in self.run.iter().flat_map(|r| &r.devs) {
            for st in &rd.streams {
                let done = match st.completions.total {
                    0 => 0,
                    n => st.log.ticks_after(n - 1),
                };
                let at = rd.start_tick + done * rd.mt as u64;
                ran[rd.dev] = ran[rd.dev].max(at);
            }
        }
        ran
    }
}

impl RunStream {
    /// Stream ticks of the motion the device holds: what was sent, but
    /// after a loss only what it is known to have taken.
    fn held_ticks(&self) -> u64 {
        if self.dl.paced() {
            self.accepted_ticks()
        } else {
            self.log.tail_ticks
        }
    }

    /// Stream ticks at the end of the last segment the device has.
    fn accepted_ticks(&self) -> u64 {
        match self.dl.accepted {
            0 => 0,
            n => self.log.ticks_after(n - 1),
        }
    }

    /// `seg` went out, on a stream whose first sample is at `start`.
    fn push(
        &mut self,
        seg: &WireSegment,
        start: u64,
        history: Option<&crate::history::SharedHistory>,
    ) -> Result<(), String> {
        self.log.push(seg)?;
        if let (Some(h), Some(&(at, raw, s))) = (history, self.log.segs.back()) {
            crate::history::sent(h, self.motor, (start, at), raw, s);
        }
        Ok(())
    }
}

struct RunDev {
    dev: usize,
    tg: DeviceGen,
    streams: Vec<RunStream>,
    /// Extended device tick of sample 1.
    start_tick: u64,
    mt: f64,
    /// Outstanding fire-and-forget segment requests.
    inflight: kiseki_host::inflight::InFlight<Sent>,
    /// When the device last answered one.
    heard: Instant,
    done: bool,
    /// Asynchronous clock sample in flight: (seq, sent at).
    sample: Option<(u8, Instant)>,
    /// How much earlier than the lifeline interval the next asynchronous
    /// sample goes out: random, up to one USB frame, drawn anew after each
    /// (ksk-23tv: a fixed period meets one phase of the link's poll frame).
    /// The engine wakes at that instant ([`Inner::sample_due`]), so the
    /// request leaves then and not at the next pass of its 1 ms grid.
    dither: Duration,
    /// Per motor slot: segments emitted when last counted (statistics).
    emitted_seen: Vec<u64>,
    /// Per motor slot: moving segments (`MotorGen::moving`) when last
    /// learned (density; only moves that turn the motor learn, and a
    /// standing motor's segments are not counted).
    learn_seen: Vec<u64>,
    /// Per motor slot: pieces merged when last counted (statistics).
    merged_seen: Vec<u64>,
}

struct Run {
    epoch: Instant,
    devs: Vec<RunDev>,
    /// Print time at the end of the committed motion.
    committed_end: f64,
    /// Speed there.
    committed_exit: f64,
    /// The last committed move.
    last_spec: Option<MoveSpec>,
    /// The final stop is committed (streams carry the end flag).
    finished_planning: bool,
    /// When the actions bound to the run's end fire (once planned).
    last_action: Option<f64>,
    started: bool,
    actions: Vec<(f64, Duration, PrintAction)>,
    end_check_since: Option<Instant>,
    /// Input shaping / pressure advance in force for this run (`None`:
    /// off, the pieces go to the generators untouched).
    shape: Option<crate::shaping::Stage>,
    /// `shape` was set up (at the first commit, from the shapers in force
    /// and the advance the first move was queued with).
    shape_init: bool,
    /// The time the motor-offset stages take.
    stage_time: crate::offset::EvalTime,
    /// What the first of them to break its promise did: the queue was
    /// stopped for it.
    violation: Option<String>,
}

impl Run {
    /// Print time at which the devices reach the end of the committed
    /// motion: with shaping they run the common delay behind the plan
    /// (the final stop's tail is already in `committed_end`).
    fn action_time(&self) -> f64 {
        match &self.shape {
            Some(s) if !self.finished_planning => self.committed_end + s.taps().delay,
            _ => self.committed_end,
        }
    }
}

/// TEST HOOK (`QueueOptions::capture`): one move as it was committed:
/// the limits it was queued with and the profile it runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapturedMove {
    /// End pose (machine frame, x y z e).
    pub end: [f64; 4],
    /// Cruise speed limit the move was queued with, mm/s.
    pub v_max: f64,
    /// Acceleration the move was queued with, mm/s^2.
    pub accel: f64,
    /// Entry junction limit the move was queued with, mm/s.
    pub v_junction: f64,
    /// The committed profile's acceleration, mm/s^2.
    pub run_accel: f64,
    /// The committed profile's entry and peak speed, mm/s.
    pub run_entry: f64,
    /// See `run_entry`.
    pub run_peak: f64,
    /// The committed profile's duration, s.
    pub run_duration: f64,
}

/// Motion-thread state (inside the machine lock).
#[derive(Default)]
pub(crate) struct Engine {
    window: VecDeque<WinItem>,
    plan: VecDeque<(Speeds, Trapezoid)>,
    dirty: bool,
    run: Option<Run>,
    /// A dwell queued while idle: nothing runs before this.
    idle_until: Option<Instant>,
    stalled: bool,
    last_step: Option<Instant>,
    /// The instant the previous pass asked to run again at (`None`: when
    /// kicked), for the lateness statistic.
    planned_wake: Option<Instant>,
    /// No-progress watchdog: since when work is queued but nothing runs.
    stuck_since: Option<Instant>,
    /// A cold-extrusion stop found while committing (reason).
    cold: Option<String>,
    /// A cold-extrusion fault under way: the toolhead decelerates to rest
    /// along the path, then the machine faults with this reason.
    cold_fault: Option<String>,
    /// A requested stop under way (full message), reported after commit.
    req_stop: Option<String>,
    pub stats: MotionStats,
    /// `QueueOptions::capture`: every segment sent, in order per motor.
    pub captured: Vec<(usize, WireSegment)>,
    /// `QueueOptions::capture`: every move committed, in order.
    pub captured_moves: Vec<CapturedMove>,
    /// Per device: the queued-time guarantee miss was already reported.
    warned: Vec<bool>,
    /// The resonance excitation while it is the queue's exclusive source
    /// (`crate::excite`; `Machine::resonance_measure`).
    pub(crate) excite: Option<ExciteSource>,
    /// How the last excitation ended (taken by the measurement).
    pub(crate) excite_end: Option<ExciteEnd>,
    /// A motor-offset stage broke its promise while a move was committed
    /// (the message): the queue stops as for a requested stop.
    offset_violation: Option<String>,
}

/// The resonance excitation as the print-time queue's second source of
/// committed motion, beside the lookahead window (and exclusive of it):
/// its knot intervals go straight to the per-motor generators, no
/// lookahead, no shaping (`docs/host-architecture.md`, "Resonance
/// excitation"). Streaming, credit, the mirror, halt and the queue stop
/// are the run's as for any motion.
pub(crate) struct ExciteSource {
    /// The measurement's id (its `ExciteEnd` carries it).
    pub id: u64,
    /// The schedule (replaced by its stop tail once a stop is applied).
    pub sched: crate::excite::Schedule,
    /// Per machine motor: microsteps per mm of the measured axis.
    pub c: Vec<f64>,
    /// Per machine motor: its position at the start.
    pub start: Vec<RawPosition>,
    /// A stop requested (the reason): applied at the next commit, from the
    /// first knot not yet committed.
    pub stop: Option<String>,
    /// Next knot interval to commit.
    next: usize,
    applied: bool,
    started: bool,
}

impl ExciteSource {
    /// The source for schedule `sched` (motors as in `c`, `start`).
    pub(crate) fn new(
        id: u64,
        sched: crate::excite::Schedule,
        c: Vec<f64>,
        start: Vec<RawPosition>,
    ) -> Self {
        Self {
            id,
            sched,
            c,
            start,
            stop: None,
            next: 0,
            applied: false,
            started: false,
        }
    }

    /// Ask the excitation to stop (the first reason is kept).
    pub(crate) fn request_stop(&mut self, why: &str) {
        if self.stop.is_none() {
            self.stop = Some(why.to_string());
        }
    }
}

/// How an excitation ended (at rest, its run done).
#[derive(Debug, Clone)]
pub(crate) struct ExciteEnd {
    /// The measurement's id.
    pub id: u64,
    /// The stop's reason, if it was stopped.
    pub stop: Option<String>,
    /// The schedule as it ran (with its stop tail).
    pub sched: crate::excite::Schedule,
    /// The run's epoch: print time 0, where the schedule starts.
    pub epoch: Instant,
}

impl Engine {
    pub(crate) fn active(&self) -> bool {
        self.run.is_some() || !self.window.is_empty() || self.excite.is_some()
    }
    pub(crate) fn running(&self) -> bool {
        self.run.is_some()
    }

    /// Queue health now: motion ahead of the devices (committed and
    /// planned), and per device the queued motion at the last measurement
    /// (`None` while no run streams).
    pub(crate) fn health(&self, now: Instant, q: &QueueState, horizon: Duration) -> QueueHealth {
        let pending = q.pending.len();
        let planned: f64 = self.plan.iter().map(|p| p.1.duration()).sum();
        let (committed, streaming) = match &self.run {
            Some(r) if r.started && now >= r.epoch => {
                ((r.committed_end - pt(r.epoch, now)).max(0.0), true)
            }
            Some(r) => (r.committed_end, false),
            None => (0.0, false),
        };
        let waiting = q.pending.iter().map(|i| match i {
            Item::Move(m) => min_duration(m),
            Item::Action(..) | Item::Controls(_) => 0.0,
        });
        let end = (final_stop(self.plan.iter().map(|p| &p.1)) - waiting.sum::<f64>()).max(0.0);
        let spare = committed + planned - end - horizon.as_secs_f64();
        QueueHealth {
            spare: Duration::from_secs_f64(spare.clamp(0.0, 1e6)),
            gathering: self.run.is_none() && !(self.window.is_empty() && q.pending.is_empty()),
            idle: !self.active() && pending == 0,
            ahead: Duration::from_secs_f64((committed + planned).clamp(0.0, 1e6)),
            pending,
            buffered: self
                .stats
                .buffered
                .iter()
                .map(|b| streaming.then_some(*b))
                .collect(),
        }
    }
}

/// The time of the moves at the end of `plan` that would be faster, or not end
/// at rest, if another move followed: back to the one in which the slowing down
/// to the end begins. A move is handed out as a whole.
fn final_stop<'a>(plan: impl DoubleEndedIterator<Item = &'a Trapezoid>) -> f64 {
    let mut t = 0.0;
    for p in plan.rev() {
        if t > 0.0 && p.t3 <= 0.0 {
            break;
        }
        t += p.duration();
        if p.t1 + p.tc > 1e-9 {
            break;
        }
    }
    t
}

impl Engine {
    /// Telemetry: moves in the lookahead window.
    pub(crate) fn window_len(&self) -> usize {
        self.window.len()
    }

    /// Telemetry: print time of the streaming run at `now` (`None`: no
    /// run, or not started).
    pub(crate) fn print_time(&self, now: Instant) -> Option<f64> {
        self.run
            .as_ref()
            .filter(|r| r.started)
            .map(|r| pt(r.epoch, now))
    }

    /// Telemetry: requests in flight to device `dev` now (`None`: no run
    /// streams to it).
    pub(crate) fn inflight_now(&self, dev: usize) -> Option<usize> {
        let r = self.run.as_ref()?;
        r.devs
            .iter()
            .find(|d| d.dev == dev)
            .map(|d| d.inflight.len())
    }

    /// Telemetry: per machine motor in a streaming run, (segments sent
    /// but not completed, queue depth, generated but not sent).
    pub(crate) fn stream_fill(&self, motors: usize) -> Vec<Option<(u64, u64, u64)>> {
        let mut v = vec![None; motors];
        if let Some(r) = &self.run {
            for rd in &r.devs {
                for (slot, st) in rd.streams.iter().enumerate() {
                    let waiting = rd.tg.motors.get(slot).map_or(0, |m| m.1.out.len() as u64);
                    if let Some(x) = v.get_mut(st.motor) {
                        *x = Some((
                            st.sent.saturating_sub(st.completions.total),
                            st.depth,
                            waiting,
                        ));
                    }
                }
            }
        }
        v
    }
}

/// Queue health ([`crate::Machine::queue_health`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueueHealth {
    /// Nothing queued, nothing moving.
    pub idle: bool,
    /// Motion queued ahead of the devices: committed (sent or about to
    /// be) plus planned in the lookahead window.
    pub ahead: Duration,
    /// How long the next move may be waited for before the motion slows down
    /// for the lack of it: until the first move that belongs to the stop at the
    /// end of the plan is within the commit horizon (somewhat longer when
    /// moves are pending). 0 when idle.
    pub spare: Duration,
    /// Motion is queued and has not begun
    /// ([`Machine::motion_follows`](crate::Machine::motion_follows)).
    pub gathering: bool,
    /// Items the motion thread has not pulled into its window yet.
    pub pending: usize,
    /// Per device: the queued motion it held at the last measurement, s
    /// (`None` while no run streams).
    pub buffered: Vec<Option<f64>>,
}

fn can_frames(n: usize) -> u64 {
    if n <= 6 {
        1
    } else {
        1 + (n - 5).div_ceil(7) as u64
    }
}

pub(crate) fn pt(epoch: Instant, t: Instant) -> f64 {
    if t >= epoch {
        (t - epoch).as_secs_f64()
    } else {
        -(epoch - t).as_secs_f64()
    }
}

pub(crate) fn at_pt(epoch: Instant, s: f64) -> Instant {
    if s >= 0.0 {
        epoch + secs(s)
    } else {
        epoch.checked_sub(secs(-s)).unwrap_or(epoch)
    }
}

impl Inner {
    /// Motor `i` as an affine function of the pose, from the kinematics'
    /// linear map (`Inner::lin`, taken from `linear()` at bring-up).
    pub(crate) fn motor_map(&self, i: usize) -> crate::trajectory::MotorMap {
        let m = &self.motors[i];
        let r = self.lin.row(i);
        let k = m.spm * m.sign;
        crate::trajectory::MotorMap {
            c: [r[0] * k, r[1] * k, r[2] * k, m.e * k],
            base: -m.offset_mm * k + 0.5,
        }
    }

    /// One pass of the motion thread. Returns when it wants to run again
    /// (`None`: when kicked). `woke` is the instant the thread came out of
    /// its wait, before it took the `inner` lock: the lateness of the wake
    /// and the pass time (`pass_max_interval`) include the wait for the
    /// lock.
    pub(crate) fn engine_step(&mut self, q: &Queue, woke: Instant) -> Option<Instant> {
        let mut eng = std::mem::take(&mut self.engine);
        let clk = self.clock();
        if let Some(w) = eng.planned_wake.take() {
            let late = woke.saturating_duration_since(w);
            eng.stats.wake_late_max_interval = eng.stats.wake_late_max_interval.max(late);
        }
        let r = self.step(&mut eng, q).map_err(|mut l| {
            // A stage that was stopped in this run may be why it was late.
            if let Some(v) = eng.run.as_ref().and_then(|r| r.violation.as_ref()) {
                l.reason = format!("{}; in this run: {v}", l.reason);
            }
            l
        });
        let end = clk.now();
        eng.stats.pass_max_interval = eng
            .stats
            .pass_max_interval
            .max(end.saturating_duration_since(woke));
        let active = eng.active();
        let wake = match r {
            // With motion queued, pass at least every second (the
            // no-progress watchdog runs in the pass).
            Ok(w) if active => {
                let cap = end + Duration::from_secs(1);
                Some(w.map_or(cap, |w| w.min(cap)))
            }
            Ok(w) => w,
            Err(_) => None,
        };
        // The wake the thread really waits for (`None`: a kick).
        eng.planned_wake = wake;
        self.engine = eng;
        if r.is_ok() && active {
            self.note_history();
        }
        if let Err(mut l) = r {
            self.name_lost_segments(&mut l);
            let reason = l.reason.clone();
            self.fault_lost(l);
            self.drop_queue(q, &reason);
        }
        wake
    }

    /// What ended a run on a device that a segment did not reach says so.
    fn name_lost_segments(&self, l: &mut Lost) {
        let now = self.clock().now();
        let devs = self.engine.run.iter().flat_map(|r| &r.devs);
        for st in devs
            .filter(|rd| Some(rd.dev) == l.device)
            .flat_map(|rd| &rd.streams)
        {
            if let Some(t) = st.dl.lost_for(now) {
                l.reason += &format!(
                    "; segment {} of stepper `{}` was lost on the link and sending it again for {:.0} ms did not bring it across",
                    st.dl.accepted,
                    self.motors[st.motor].stepper,
                    t.as_secs_f64() * 1e3
                );
            }
        }
    }

    /// Drop everything queued after a fault (the fault path halted the
    /// devices).
    pub(crate) fn drop_queue(&mut self, q: &Queue, reason: &str) {
        let had = self.engine.active();
        self.engine.window.clear();
        self.engine.plan.clear();
        self.engine.run = None;
        self.engine.idle_until = None;
        self.engine.stuck_since = None;
        self.engine.cold = None;
        self.engine.cold_fault = None;
        self.engine.req_stop = None;
        self.engine.offset_violation = None;
        self.engine.excite = None;
        self.engine.stats.last_fault = Some(reason.to_string());
        self.settle_offset_controls();
        if had {
            crate::move_log::halted(&self.moves, self.clock().now());
        }
        let mut s = q.lock();
        let had = had || !s.pending.is_empty();
        s.pending.clear();
        s.stopped = None;
        s.stop_req = None;
        s.dwelling = false;
        s.skip_dwell = false;
        s.dwell_from = None;
        s.tail = None;
        s.last = None;
        s.idle = true;
        s.flush = false;
        if had {
            s.fault_gen += 1;
            s.fault = Some(reason.to_string());
        }
        drop(s);
        q.notify_all();
    }

    /// Host-side no-progress watchdog (`docs/host-architecture.md`,
    /// "Print-time queue"): motion is in the window but no run streams it
    /// (and no dwell waits), or a run's print time is far past its
    /// committed end, for [`STALL_LIMIT`]: a fault. Legitimate waits are
    /// not work in the window: M109/M190 wait on the command thread with
    /// the queue idle, an idle G4 is `idle_until`, a G4 inside a run is
    /// committed motion.
    fn watchdog(&self, eng: &mut Engine, now: Instant) -> Result<(), Lost> {
        let waiting = eng.run.is_none() && !eng.window.is_empty() && eng.idle_until.is_none();
        let overdue = eng.run.as_ref().is_some_and(|r| {
            r.started && pt(r.epoch, now) > r.committed_end + STALL_LIMIT.as_secs_f64()
        });
        if !(waiting || overdue) {
            eng.stuck_since = None;
            return Ok(());
        }
        let since = *eng.stuck_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= STALL_LIMIT {
            return Err(Lost {
                device: None,
                reason: format!(
                    "no motion progress for {} s with motion queued (host watchdog)",
                    STALL_LIMIT.as_secs()
                ),
            });
        }
        Ok(())
    }

    /// The cold-extrusion guard at commit time (`docs/thermal.md`,
    /// "Cold extrusion"): a move that feeds filament (E increases) needs
    /// the active toolhead's heater at or above its extruder's
    /// `min-extrude-temp`, reading and target. Retractions and moves
    /// without E pass (the queue-time guard checked them). The active
    /// toolhead at commit is the one the move was queued for: it is fixed
    /// (`crate::toolhead`).
    pub(crate) fn commit_guard(&self, m: &MoveSpec) -> Result<(), String> {
        if m.kind != Kind::Move || m.end[3] - m.start[3] <= 1e-12 {
            return Ok(());
        }
        let Some(x) = self.active_extruder() else {
            return Ok(());
        };
        if x.allow_cold {
            Ok(())
        } else if let Some(g) = &self.guard {
            g.may_extrude()
        } else {
            self.peripherals.may_keep_extruding(x, self.active_heater())
        }
    }

    /// Replace the window by the shortest stop along it: from the committed
    /// exit speed, decelerate at each move's acceleration; the move where
    /// the speed reaches 0 is cut there (its actions dropped), everything
    /// after it dropped. The kept moves are committed without the guard
    /// (they feed at most the stopping distance's filament).
    fn stop_window(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        self.settle_offset_controls();
        let v0 = eng.run.as_ref().map_or(0.0, |r| r.committed_exit);
        let mut v2 = v0 * v0;
        let mut kept = VecDeque::new();
        while v2 > 1e-12 {
            let Some(mut w) = eng.window.pop_front() else {
                break;
            };
            if !matches!(w.spec.kind, Kind::Move) {
                // The plan is at rest before a dwell.
                break;
            }
            w.exempt = true;
            let cap = 2.0 * w.spec.accel * w.spec.length;
            if v2 >= cap {
                v2 -= cap;
                kept.push_back(w);
                continue;
            }
            let l = (v2 / (2.0 * w.spec.accel) * 1.0001 + 1e-6).min(w.spec.length);
            if l < w.spec.length {
                if let Some(mut t) = MoveSpec::line(w.spec.start, w.spec.pose_at(l), 1.0, 1.0) {
                    t.v_max = w.spec.v_max;
                    t.accel = w.spec.accel;
                    t.v_junction = w.spec.v_junction;
                    t.advance = w.spec.advance;
                    t.tag = w.spec.tag;
                    crate::move_log::shortened(&self.moves, t.tag);
                    w.spec = t;
                    w.after.clear();
                    kept.push_back(w);
                }
            } else {
                kept.push_back(w);
            }
            break;
        }
        if kept.is_empty() {
            // At rest already: end the run's streams with a zero dwell.
            let last = eng.run.as_ref().and_then(|r| r.last_spec);
            let pose = match last {
                Some(m) => m.end,
                // Nothing committed yet: at rest where the motors stand.
                // Without a toolhead position for them the stop cannot be
                // planned: the machine faults (devices halted).
                None => self.pose().map_err(|e| Lost {
                    device: None,
                    reason: format!("motion stop: {e}"),
                })?,
            };
            let mut spec = MoveSpec::dwell(pose, 0.0);
            if let Some(l) = last {
                spec.advance = l.advance;
            }
            kept.push_back(WinItem {
                exempt: true,
                spec,
                after: Vec::new(),
                controls: Vec::new(),
                dwell_start: None,
            });
        }
        eng.window = kept;
        eng.plan.clear();
        eng.dirty = true;
        Ok(())
    }

    /// A cold-extrusion stop at commit time is a machine fault (user
    /// decision 2026-11-27): heaters off, devices halted, recover needed.
    /// Raised once the toolhead has decelerated to rest along the path
    /// (PROPOSED), not at speed.
    fn cold_fault(reason: &str) -> Lost {
        Lost {
            device: None,
            reason: format!("cold extrusion while printing: {reason}"),
        }
    }

    /// An abort during an idle dwell: end the dwell and drop what is
    /// queued behind it (see [`Self::step`]). Whether it did.
    fn end_idle_dwell_on_abort(&mut self, q: &Queue, eng: &mut Engine) -> bool {
        if eng.active() || eng.idle_until.is_none() || !self.abort.load(Ordering::SeqCst) {
            return false;
        }
        eng.idle_until = None;
        {
            let mut s = q.lock();
            s.dwelling = false;
            s.skip_dwell = false;
        }
        let reason = self.abort_reason("aborted");
        self.queue_stop(
            q,
            eng,
            format!("dwell ended: {reason}; the rest of the queue was dropped"),
        );
        self.set_idle(q, eng);
        true
    }

    /// The queue part of any clean stop: `msg` is reported once.
    fn queue_stop(&mut self, q: &Queue, eng: &Engine, msg: String) {
        note!("machine: {msg}");
        let end = eng
            .window
            .back()
            .map(|w| w.spec)
            .or_else(|| eng.run.as_ref().and_then(|r| r.last_spec));
        self.settle_offset_controls();
        let mut s = q.lock();
        s.pending.clear();
        s.tail = end.map(|m| m.end);
        s.last = end;
        s.stopped = Some(msg.clone());
        s.fault = Some(msg);
        s.fault_gen += 1;
        drop(s);
        q.notify_all();
    }

    fn step(&mut self, eng: &mut Engine, q: &Queue) -> Result<Option<Instant>, Lost> {
        let clk = self.clock();
        let now = clk.now();
        if !matches!(self.state, crate::State::Ready) {
            if eng.active() || !q.lock().pending.is_empty() {
                let reason = match &self.state {
                    crate::State::Faulted(r) => r.clone(),
                    s => format!("machine {s}"),
                };
                self.engine = std::mem::take(eng);
                self.drop_queue(q, &reason);
                *eng = std::mem::take(&mut self.engine);
            }
            return Ok(None);
        }
        if let (Some((after, d)), Some(r)) = (self.opts.queue.test_stall, &eng.run)
            && !eng.stalled
            && r.started
            && now >= r.epoch + after
        {
            eng.stalled = true;
            clk.sleep(d);
        }
        // An abort during an idle dwell (nothing moves, nothing runs): the
        // dwell ends and what is queued behind it is dropped as for a stop
        // request, without a fault (user decision 2026-12-03, ksk-gkco).
        if self.end_idle_dwell_on_abort(q, eng) {
            return Ok(None);
        }
        if eng.active() && self.abort.load(Ordering::SeqCst) {
            // A resonance excitation ends on an abort with its own stop
            // (at rest, no fault: proposal section 4); a halt faults as
            // for any motion.
            match &mut eng.excite {
                Some(x) if self.halt_gate.pending().is_none() => x.request_stop("aborted"),
                _ => {
                    return Err(Lost {
                        device: None,
                        reason: self.abort_reason("aborted"),
                    });
                }
            }
        }
        // A stop requested by the command thread: nothing pending runs; the
        // uncommitted window is replaced by the shortest stop along it.
        let req = {
            let mut s = q.lock();
            let r = s.stop_req.take();
            if r.is_some() {
                s.pending.clear();
            }
            r
        };
        if let Some(reason) = req {
            let msg = format!(
                "motion stopped: {reason}; the toolhead was brought to rest and the rest of the \
                 queue was dropped"
            );
            eng.idle_until = None;
            {
                let mut s = q.lock();
                s.dwelling = false;
                s.skip_dwell = false;
            }
            if eng.run.is_some() && !eng.window.is_empty() {
                self.stop_window(eng)?;
                eng.req_stop = Some(msg);
            } else if eng.active() {
                // Not streaming yet (or everything committed): drop the
                // uncommitted rest.
                if eng.run.is_none() {
                    eng.window.clear();
                    eng.plan.clear();
                }
                self.queue_stop(q, eng, msg);
                if eng.run.is_none() {
                    self.set_idle(q, eng);
                    return Ok(None);
                }
            } else {
                self.queue_stop(q, eng, msg);
                self.set_idle(q, eng);
                return Ok(None);
            }
        }
        // Pull queued items into the window.
        let (flush, quiet, more, start_with) = {
            let mut s = q.lock();
            let mut pulled = false;
            let mut planned: Option<f64> = None;
            let mut pulled_time = 0.0;
            loop {
                if s.skip_dwell && eng.idle_until.is_some() {
                    // `Machine::skip_dwell`: the idle dwell ends now.
                    s.skip_dwell = false;
                    eng.idle_until = None;
                }
                if eng.idle_until.is_some_and(|t| now < t) && eng.run.is_none()
                    || eng.cold_fault.is_some()
                {
                    break;
                }
                eng.idle_until = None;
                s.dwelling = false;
                // The plan is stale for items pulled in this pass: count
                // them at their shortest possible duration until replanned.
                // At least two moves are always taken: the front one is not
                // committed as the last (planned to rest) while more waits.
                if eng.window.len() >= self.opts.queue.window_moves {
                    break;
                }
                if eng.window.len() >= 2 {
                    // The sum is only needed when the window is neither full
                    // nor empty; in the steady dense loop the window is full
                    // and this O(n) scan is skipped entirely.
                    let sum = *planned
                        .get_or_insert_with(|| eng.plan.iter().map(|p| p.1.duration()).sum());
                    if sum + pulled_time >= self.opts.queue.window_time.as_secs_f64() {
                        break;
                    }
                }
                let Some(it) = s.pending.pop_front() else {
                    break;
                };
                pulled = true;
                match it {
                    Item::Move(spec) => {
                        pulled_time += min_duration(&spec);
                        if eng.run.is_none()
                            && eng.window.is_empty()
                            && let Kind::Dwell(d) = spec.kind
                        {
                            // Nothing moves: just wait.
                            eng.idle_until = Some(now + secs(d));
                            s.dwelling = true;
                            s.skip_dwell = false;
                            continue;
                        }
                        eng.window.push_back(WinItem {
                            exempt: false,
                            spec,
                            after: Vec::new(),
                            controls: Vec::new(),
                            dwell_start: None,
                        });
                        eng.dirty = true;
                    }
                    // Behind the window's last move; without one, all that
                    // is left to commit comes after it.
                    Item::Controls(c) => match eng.window.back_mut() {
                        Some(w) => w.controls.extend(c),
                        None => self.offset_controls_due(&c),
                    },
                    Item::Action(lead, f) => {
                        if let Some(w) = eng.window.back_mut() {
                            w.after.push((lead, f));
                        } else if let Some(r) = &mut eng.run {
                            r.actions.push((r.action_time(), lead, f));
                        } else {
                            drop(s);
                            self.fire(f, now, &mut eng.stats)?;
                            s = q.lock();
                        }
                    }
                }
            }
            let quiet = s
                .last_push
                .is_none_or(|t| clk.elapsed(t) >= self.opts.queue.gather);
            let flush = s.flush;
            let more = !s.pending.is_empty();
            let start_with = s.start_with;
            if pulled {
                drop(s);
                q.notify_all();
            }
            (flush, quiet, more, start_with)
        };
        // An abort raised before the dwell was taken just above (its kick
        // already consumed): the dwell ends now, not after its whole time
        // (review finding 6).
        if self.end_idle_dwell_on_abort(q, eng) {
            return Ok(None);
        }
        if eng.excite.is_some() {
            return self.step_excite(eng, q);
        }
        if eng.dirty {
            self.replan(eng);
        }
        self.watchdog(eng, now)?;
        if eng.run.is_none()
            && let Some(w) = eng.window.front()
            && !w.exempt
            && let Err(r) = self.commit_guard(&w.spec)
        {
            return Err(Self::cold_fault(&r));
        }
        if eng.run.is_none() {
            if eng.window.is_empty() {
                self.set_idle(q, eng);
                return Ok(eng.idle_until);
            }
            // Motion before the window's last move: the first commit takes
            // moves up to the horizon (less the start lead), and a commit
            // that reaches the last move ends the run with its stop. While
            // more input may come, the run waits until the horizon is
            // covered without the last move, so the first commit does not
            // reach it (K-386). A quiet input or a flush starts it at once:
            // any burst with less than the horizon before its last move (a
            // lone move included) waits the `gather`. "Quiet" is also true
            // while the command thread is blocked on `PENDING_AHEAD` behind
            // a window capped by `window_time`; `commit` then holds the
            // window's last move back while `pending` is not empty.
            let n = eng.plan.len().saturating_sub(1);
            let planned: f64 = eng.plan.iter().take(n).map(|p| p.1.duration()).sum();
            let full = eng.window.len() >= self.opts.queue.window_moves
                || planned >= (self.opts.queue.horizon + start_with).as_secs_f64();
            if !(full || flush || quiet) {
                let s = q.lock();
                let at = s.last_push.map(|t| t + self.opts.queue.gather);
                return Ok(at.or(Some(now + self.opts.queue.gather)));
            }
            self.start_run(eng)?;
        }
        self.skip_run_dwell(q, eng);
        self.commit(eng, more)?;
        self.run_stages(eng)?;
        {
            // The dwell under way inside the run, for `Machine::skip_dwell`.
            let from = match (&eng.run, eng.window.front()) {
                (Some(r), Some(w)) => w.dwell_start.map(|t| at_pt(r.epoch, t)),
                _ => None,
            };
            q.lock().dwell_from = from;
        }
        if let Some(r) = eng.cold.take() {
            // Nothing more runs: drop what is pending and pull no more.
            note!("machine: cold extrusion while printing: {r}; decelerating, then faulting");
            q.lock().pending.clear();
            eng.cold_fault = Some(r);
        }
        self.stop_for_violation(eng, q)?;
        if let Some(m) = eng.req_stop.take() {
            self.queue_stop(q, eng, m);
        }
        self.close_due(eng)?;
        self.send_all(eng)?;
        self.measure_buffer(eng);
        self.pump_run(eng)?;
        self.fire_due(eng)?;
        let skip: Vec<usize> = eng
            .run
            .as_ref()
            .map(|r| r.devs.iter().map(|d| d.dev).collect())
            .unwrap_or_default();
        self.sample_async(eng);
        self.service(&skip)?;
        if self.run_done(eng)? {
            if let Some(r) = eng.run.take() {
                self.note_held_back(&r);
            }
            if let Some(r) = eng.cold_fault.take() {
                return Err(Self::cold_fault(&r));
            }
            if eng.window.is_empty() {
                self.set_idle(q, eng);
                return Ok(None);
            }
            // Moves queued after the final stop: the next run.
            return Ok(Some(clk.now()));
        }
        Ok(Some(self.run_wake(eng)))
    }

    /// When the motion thread should pass again while a run streams: a
    /// quarter of the shortest buffered time (at least 50 us, at most the
    /// period), or exactly when an asynchronous clock sample is due.
    fn run_wake(&self, eng: &Engine) -> Instant {
        let clk = self.clock();
        // Wake sooner when a device holds little sent motion: a quarter of
        // the shortest buffered time (at least 50 us, at most the period).
        let mut wake = self.opts.queue.period;
        if let Some(r) = &eng.run
            && r.started
        {
            let now = clk.now();
            let npt = pt(r.epoch, now);
            for rd in &r.devs {
                let g = self.grid1(r.epoch, rd);
                for st in &rd.streams {
                    if st.dl.paced() {
                        wake = wake.min(resend::CATCH_UP_WAKE);
                    }
                    if st.end_sent {
                        continue;
                    }
                    let left = g.t(st.log.tail_ticks) - npt;
                    wake = wake.min(secs(left / 4.0).max(Duration::from_micros(50)));
                }
            }
        }
        let now = clk.now();
        let mut at = now + wake;
        // Wake exactly when an asynchronous clock sample is due: sent at the
        // next pass instead, every request would meet the pass grid's phase
        // of a USB link's 1 ms poll frame, whatever the dither (ksk-23tv).
        if let Some(r) = &eng.run {
            for rd in r.devs.iter().filter(|rd| rd.sample.is_none()) {
                let due = self.sample_due(rd);
                if due > now {
                    at = at.min(due);
                }
            }
        }
        at
    }

    /// One pass while the resonance excitation is the queue's source: the
    /// same streaming as a run of moves ([`Self::step`]), the commit from
    /// the excitation's schedule ([`Self::commit_excite`]). Nothing else is
    /// in the window: the machine refuses every motion command meanwhile
    /// (`Inner::require_ready`), so a move here is a bug and faults.
    fn step_excite(&mut self, eng: &mut Engine, q: &Queue) -> Result<Option<Instant>, Lost> {
        let now = self.clock().now();
        if !eng.window.is_empty() {
            return Err(Lost {
                device: None,
                reason: "a move was queued during the resonance excitation (a bug: such moves are refused)".into(),
            });
        }
        self.watchdog(eng, now)?;
        if eng.run.is_none() {
            if eng.excite.as_ref().is_some_and(|x| x.started) {
                return Err(Lost {
                    device: None,
                    reason: "the resonance excitation's run ended before its schedule".into(),
                });
            }
            self.start_run(eng)?;
            if let Some(x) = &mut eng.excite {
                x.started = true;
            }
        }
        self.commit_excite(eng)?;
        self.close_due(eng)?;
        self.send_all(eng)?;
        self.measure_buffer(eng);
        self.pump_run(eng)?;
        self.fire_due(eng)?;
        let skip: Vec<usize> = eng
            .run
            .as_ref()
            .map(|r| r.devs.iter().map(|d| d.dev).collect())
            .unwrap_or_default();
        self.sample_async(eng);
        self.service(&skip)?;
        let epoch = eng.run.as_ref().map(|r| r.epoch);
        if self.run_done(eng)? {
            eng.run = None;
            {
                // The planner starts from the motors (where the excitation
                // left them), never from the last move before it.
                let mut s = q.lock();
                s.tail = None;
                s.last = None;
            }
            if let (Some(x), Some(epoch)) = (eng.excite.take(), epoch) {
                eng.excite_end = Some(ExciteEnd {
                    id: x.id,
                    stop: x.stop,
                    sched: x.sched,
                    epoch,
                });
            }
            self.set_idle(q, eng);
            q.notify_all();
            return Ok(None);
        }
        Ok(Some(self.run_wake(eng)))
    }

    /// Commit the excitation's knot intervals that start within the commit
    /// horizon (each whole: a stop then starts from a knot, at most half a
    /// period after the committed motion). A stop requested is applied
    /// first: the schedule after the first uncommitted knot becomes its
    /// stop tail ([`crate::excite::Schedule::stop_after`]). The last
    /// interval ends every motor at rest: on its start position (the sweep
    /// returns there exactly), or after a stop the whole microsteps nearest
    /// where the tail ends.
    fn commit_excite(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let now = self.clock().now();
        let (Some(run), Some(x)) = (&mut eng.run, &mut eng.excite) else {
            return Ok(());
        };
        if run.finished_planning {
            return Ok(());
        }
        if x.stop.is_some() && !x.applied {
            x.sched = x.sched.stop_after(x.next);
            x.applied = true;
        }
        let npt = pt(run.epoch, now).max(0.0);
        let horizon = self.opts.queue.horizon.as_secs_f64();
        let n = x.sched.knots.len().saturating_sub(1);
        let epoch = run.epoch;
        while x.next < n && x.sched.knots[x.next].t < npt + horizon {
            let i = x.next;
            let last = i + 1 == n;
            let end_p = x.sched.knots[n].p;
            for rd in run.devs.iter_mut() {
                let grid = self.grid(epoch, rd);
                let motors: Vec<usize> = rd.tg.motors.iter().map(|(m, _)| *m).collect();
                let c: Vec<f64> = motors.iter().map(|&m| x.c[m]).collect();
                let p0: Vec<f64> = motors
                    .iter()
                    .map(|&m| crate::trajectory::raw_f64(x.start[m]))
                    .collect();
                let targets: Option<Vec<RawPosition>> = last.then(|| {
                    motors
                        .iter()
                        .map(|&m| {
                            let whole = (x.c[m] * end_p).round() as i128;
                            x.start[m] + whole * i128::from(kiseki_motion_eval::ONE)
                        })
                        .collect()
                });
                crate::excite::emit_interval(
                    &x.sched,
                    i,
                    0.0,
                    &mut rd.tg,
                    &c,
                    &p0,
                    &grid,
                    targets.as_deref(),
                )
                .map_err(|e| Lost {
                    device: Some(rd.dev),
                    reason: format!("resonance excitation: segment generation: {}", e.0),
                })?;
            }
            x.next += 1;
            run.committed_end = x.sched.knots[x.next].t;
            if last {
                run.finished_planning = true;
            }
        }
        Ok(())
    }

    /// The sample grid of a run device referenced at sample 1.
    fn grid1(&self, epoch: Instant, rd: &RunDev) -> SampleGrid {
        let c = &self.devs[rd.dev].clock;
        SampleGrid {
            t_ref: pt(epoch, c.instant_at(rd.start_tick as f64)),
            k_ref: 1,
            period: rd.mt / c.rate.max(1.0),
        }
    }

    /// When run device `rd`'s next asynchronous clock sample is due: the
    /// lifeline interval after the last sample, less its random dither.
    fn sample_due(&self, rd: &RunDev) -> Instant {
        self.last_sample[rd.dev] + self.lifeline_interval().saturating_sub(rd.dither)
    }

    /// Clock samples of the run's devices without waiting for the answer
    /// (a synchronous sample would leave the other devices unfed for a
    /// round trip): the request goes out now, the reply is matched in
    /// [`Inner::pump_run`] with the instant the reader got it.
    fn sample_async(&mut self, eng: &mut Engine) {
        let Some(r) = &mut eng.run else { return };
        let clk = self.clock();
        for rd in &mut r.devs {
            let d = rd.dev;
            // An unanswered one is lost: the next goes out at once, still
            // without a wait, and as part of the same try: `last_sample`
            // stays, so `Inner::service` asks a silent device with a wait
            // when it always would.
            let rtt = self.devs[d].clock.recent_rtt().unwrap_or_default();
            let limit = SAMPLE_ANSWER.max(rtt * 3);
            let lost = rd.sample.is_some_and(|(_, t)| clk.elapsed(t) > limit);
            if !lost && (rd.sample.is_some() || clk.now() < self.sample_due(rd)) {
                continue;
            }
            let t0 = clk.now();
            if let Ok(seq) = self.devs[d].client.send_clock() {
                rd.sample = Some((seq, t0));
                rd.dither = kiseki_host::clock::sample_dither(&clk);
                // The background pass does not sample this device meanwhile.
                if !lost {
                    self.last_sample[d] = t0;
                }
            }
        }
    }

    fn set_idle(&mut self, q: &Queue, eng: &Engine) {
        let mut s = q.lock();
        let idle = s.pending.is_empty() && !eng.active() && eng.idle_until.is_none();
        if idle && !s.idle {
            s.idle = true;
            s.flush = false;
            self.settle_offset_controls();
            // The queued view stays the commanded pose (the motors stand
            // within half a microstep of it).
            drop(s);
            q.notify_all();
        }
    }

    fn fire(&mut self, f: PrintAction, at: Instant, stats: &mut MotionStats) -> Result<(), Lost> {
        let now = self.clock().now();
        let mut ctx = ActionContext {
            at,
            now,
            devices: &mut self.devs,
            peripherals: Some(&mut self.peripherals),
        };
        stats.actions += 1;
        let r = crate::health::catch(|| f(&mut ctx)).unwrap_or_else(Err);
        r.map_err(|e| Lost {
            device: None,
            reason: format!("print-time action: {e}"),
        })
    }

    fn fire_due(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let Some(r) = &mut eng.run else { return Ok(()) };
        let now = self.clock().now();
        let npt = pt(r.epoch, now);
        let mut due = Vec::new();
        let mut keep = Vec::with_capacity(r.actions.len());
        for (t, lead, f) in r.actions.drain(..) {
            if npt >= t - lead.as_secs_f64() {
                due.push((t, lead, f));
            } else {
                keep.push((t, lead, f));
            }
        }
        r.actions = keep;
        let epoch = r.epoch;
        for (t, _, f) in due {
            self.fire(f, at_pt(epoch, t), &mut eng.stats)?;
        }
        Ok(())
    }

    /// `Machine::skip_dwell` for a dwell inside a run: the uncommitted rest
    /// of the dwell under way (the window's front, its first part
    /// committed) becomes a zero dwell, so the moves after it follow the
    /// committed part. A request with no such dwell is dropped.
    ///
    /// The run dwell's start (`dwell_from`, which `Machine::skip_dwell`
    /// answers from) is cleared under the same lock as the request is
    /// taken and set again only after this step's commit: a request that
    /// comes while the commit may take the dwell's last piece is answered
    /// `false` (nothing to skip) instead of `true` and then dropped
    /// (review finding 7).
    fn skip_run_dwell(&mut self, q: &Queue, eng: &mut Engine) {
        let asked = {
            let mut s = q.lock();
            s.dwell_from = None;
            std::mem::take(&mut s.skip_dwell)
        };
        if !asked {
            return;
        }
        if let Some(w) = eng.window.front_mut()
            && w.dwell_start.is_some()
            && let Kind::Dwell(_) = w.spec.kind
        {
            w.spec.kind = Kind::Dwell(0.0);
            w.dwell_start = None;
            eng.dirty = true;
        }
    }

    /// Lookahead over the window from the committed exit speed.
    fn replan(&mut self, eng: &mut Engine) {
        eng.dirty = false;
        let entry = eng.run.as_ref().map_or(0.0, |r| r.committed_exit);
        let specs: Vec<MoveSpec> = eng.window.iter().map(|w| w.spec).collect();
        let sp = lookahead::plan(&specs, entry);
        eng.plan = specs
            .iter()
            .zip(sp)
            .map(|(m, s)| {
                let tr = match m.kind {
                    Kind::Move => Trapezoid::new(m.length, s.entry, s.exit, m.v_max, m.accel),
                    Kind::Dwell(d) => Trapezoid {
                        v0: 0.0,
                        vp: 0.0,
                        v1: 0.0,
                        accel: 1.0,
                        t1: 0.0,
                        tc: d,
                        t3: 0.0,
                        length: 0.0,
                    },
                };
                (s, tr)
            })
            .collect();
    }

    fn start_run(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let mut devs: Vec<usize> = self.motors.iter().map(|m| m.device).collect();
        devs.sort_unstable();
        devs.dedup();
        for &d in &devs {
            match self.ensure_clock(d) {
                Ok(()) => {}
                Err(Ok(l)) => return Err(l),
                Err(Err(msg)) => {
                    return Err(Lost {
                        device: Some(d),
                        reason: msg,
                    });
                }
            }
        }
        for i in 0..self.motors.len() {
            let p = self.read_position(i)?;
            if p.moving || p.position != self.motors[i].raw {
                return Err(Lost {
                    device: Some(self.motors[i].device),
                    reason: format!(
                        "stepper `{}`: device position {} (moving {}) differs from the host's {}",
                        self.motors[i].stepper, p.position, p.moving, self.motors[i].raw
                    ),
                });
            }
        }
        // A motor whose axis lost its homing may have lost its place too.
        self.note_unhomed();
        let staged = eng.excite.is_none();
        let clk = self.clock();
        // One start request per motor before the epoch. The round-trip
        // floor in `start_lead` is defensive here: after enable has measured
        // `req_cost` no test fails without it (review of ksk-6kxy, note 9:
        // 40 and 60 ms up-links on the Ender and the CoreXY).
        let need = self.start_lead(self.motors.iter().map(|m| (m.device, 1)));
        let lead = self
            .opts
            .lead
            .max(need + self.offset_lead(self.stage_horizon()));
        let opened = clk.now();
        let epoch = opened + lead;
        let stage_time = crate::offset::EvalTime::new(crate::offset::Pace {
            opened,
            start_by: opened + lead.saturating_sub(need),
            epoch,
            horizon: self.stage_horizon(),
            close: self.close_horizon(),
        });
        let mut rdevs = Vec::new();
        for &d in &devs {
            let dv = &self.devs[d];
            let mt = f64::from(dv.info.caps.motion_tick_ticks.max(1));
            let start_tick = dv.clock.tick_at_f64(epoch).round().max(0.0) as u64;
            let cap = step_cap(self.step_limit(d));
            let depth = u64::from(dv.info.caps.queue_depth);
            let mut motors = Vec::new();
            let mut streams = Vec::new();
            // A joined group is one stream, its leader's (followers take
            // their derived positions at the run's end).
            for (i, m) in self
                .motors
                .iter()
                .enumerate()
                .filter(|&(i, m)| m.device == d && !self.is_follower(i))
            {
                let mut g = MotorGen::new(
                    self.motor_map(i),
                    m.raw,
                    self.opts
                        .queue
                        .merge_tolerance
                        .unwrap_or(self.cfg.devices[d].merge_tolerance),
                    self.opts.max_segment_ticks,
                    cap,
                );
                g.fit = self.opts.queue.fit;
                if staged && let Some(inst) = self.offsets.get(i).and_then(|s| s.applied()) {
                    let og = crate::offset::OffsetGen::new(
                        inst,
                        i as u32,
                        self.offset_budget(d),
                        clk.clone(),
                    );
                    g.set_stage(og);
                }
                motors.push((i, g));
                streams.push(RunStream {
                    motor: i,
                    index: m.index,
                    log: StreamLog::new(m.raw),
                    sent: 0,
                    completions: Completions::default(),
                    based: false,
                    depth: self.opts.queue.test_window.unwrap_or(depth).min(depth),
                    last_progress: epoch,
                    last_probe: epoch,
                    end_sent: false,
                    dl: Delivery::new(epoch),
                });
            }
            let n_slots = streams.len();
            rdevs.push(RunDev {
                dev: d,
                tg: DeviceGen::new(motors),
                streams,
                start_tick,
                mt,
                inflight: kiseki_host::inflight::InFlight::new(),
                heard: clk.now(),
                done: false,
                sample: None,
                dither: kiseki_host::clock::sample_dither(&self.clock()),
                emitted_seen: vec![0; n_slots],
                learn_seen: vec![0; n_slots],
                merged_seen: vec![0; n_slots],
            });
        }
        while eng.stats.per_device.len() < self.devs.len() {
            eng.stats.per_device.push((0, 0, 0));
        }
        eng.stats.runs += 1;
        eng.run = Some(Run {
            epoch,
            devs: rdevs,
            committed_end: 0.0,
            committed_exit: 0.0,
            last_spec: None,
            finished_planning: false,
            last_action: None,
            started: false,
            actions: Vec::new(),
            end_check_since: None,
            shape: None,
            shape_init: false,
            stage_time,
            violation: None,
        });
        Ok(())
    }

    /// The sample grid of run device `rd` now (current clock model).
    fn grid(&self, epoch: Instant, rd: &RunDev) -> SampleGrid {
        let c = &self.devs[rd.dev].clock;
        let k_ref = rd.tg.next_k;
        let tick = rd.start_tick as f64 + (k_ref as f64 - 1.0) * rd.mt;
        SampleGrid {
            t_ref: pt(epoch, c.instant_at(tick)),
            k_ref,
            period: rd.mt / c.rate.max(1.0),
        }
    }

    /// Instrumentation: the least motion each device holds.
    fn measure_buffer(&mut self, eng: &mut Engine) {
        let now = self.clock().now();
        let dt = eng
            .last_step
            .map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64());
        eng.last_step = Some(now);
        let Some(r) = &eng.run else { return };
        let planned = r.finished_planning && r.devs.iter().all(|rd| rd.tg.closed());
        if !r.started || planned || now < r.epoch {
            return;
        }
        let npt = pt(r.epoch, now);
        let g = self.opts.queue.min_queue_time.as_secs_f64();
        let st = &mut eng.stats;
        while st.min_buffered.len() < self.devs.len() {
            st.min_buffered.push(f64::INFINITY);
            st.below_guarantee.push(0.0);
        }
        while st.min_buffered_interval.len() < self.devs.len() {
            st.min_buffered_interval.push(f64::INFINITY);
        }
        st.buffered.resize(self.devs.len(), 0.0);
        for rd in &r.devs {
            let c = &self.devs[rd.dev].clock;
            let grid = SampleGrid {
                t_ref: pt(r.epoch, c.instant_at(rd.start_tick as f64)),
                k_ref: 1,
                period: rd.mt / c.rate.max(1.0),
            };
            let left = rd
                .streams
                .iter()
                .map(|s| grid.t(s.held_ticks()) - npt)
                .fold(f64::INFINITY, f64::min);
            st.min_buffered[rd.dev] = st.min_buffered[rd.dev].min(left);
            st.min_buffered_interval[rd.dev] = st.min_buffered_interval[rd.dev].min(left);
            st.buffered[rd.dev] = left;
            if left < g {
                st.below_guarantee[rd.dev] += dt;
                if eng.warned.len() <= rd.dev {
                    eng.warned.resize(self.devs.len(), false);
                }
                if !eng.warned[rd.dev] {
                    eng.warned[rd.dev] = true;
                    note!(
                        "warning: device {}: queued motion fell to {:.1} ms, below the {:.0} ms guarantee (a host stall now could underrun the device; {})",
                        self.cfg.devices[rd.dev].name,
                        left * 1e3,
                        g * 1e3,
                        if rd.streams.iter().any(|s| s.dl.paced()) {
                            "segments lost on the link are being sent again"
                        } else {
                            "the segment rate is too high for this path"
                        }
                    );
                }
            }
        }
    }

    /// Emit open (still merging) segments whose first sample is less than
    /// half the horizon ahead: merging may span many commit batches, but a
    /// device gets every segment at least half a horizon before it runs it.
    fn close_due(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let Some(r) = &mut eng.run else { return Ok(()) };
        let npt = pt(r.epoch, self.clock().now());
        let limit = npt + self.close_horizon().as_secs_f64();
        for rd in &mut r.devs {
            let g = {
                let c = &self.devs[rd.dev].clock;
                SampleGrid {
                    t_ref: pt(r.epoch, c.instant_at(rd.start_tick as f64)),
                    k_ref: 1,
                    period: rd.mt / c.rate.max(1.0),
                }
            };
            rd.tg.close_due(|k| g.t(k) < limit).map_err(|e| Lost {
                device: Some(rd.dev),
                reason: format!("segment generation: {}", e.0),
            })?;
        }
        Ok(())
    }

    /// How far ahead of print time open segments are emitted.
    fn close_horizon(&self) -> Duration {
        (self.opts.queue.horizon / 2).max(self.opts.queue.min_queue_time * 3 / 2)
    }

    /// How far ahead of print time motor-offset stages are evaluated: as
    /// far as moves are committed, and well before segments are due: by the
    /// difference an evaluation may be delayed
    /// ([`crate::offset::EvalTime`]).
    fn stage_horizon(&self) -> Duration {
        let ahead = self.close_horizon() + Duration::from_millis(100);
        self.opts.queue.horizon.max(ahead)
    }

    /// Evaluate the motor-offset stages for the committed motion up to
    /// [`Self::stage_horizon`]: a long move is committed whole, but its
    /// samples cost time, and this thread holds the machine lock.
    fn run_stages(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let horizon = self.stage_horizon().as_secs_f64();
        let now = self.clock().now();
        let Some(run) = &mut eng.run else {
            return Ok(());
        };
        let (epoch, limit) = (run.epoch, pt(run.epoch, now) + horizon);
        let mut end = run.committed_end;
        let mut ended = false;
        let mut failed = None;
        run.stage_time.pass(run.started);
        for rd in &mut run.devs {
            for (i, g) in rd.tg.motors.iter_mut() {
                if let (Some(st), Some(slot)) = (g.stage.as_mut(), self.offsets.get(*i)) {
                    slot.prepare(&mut st.og);
                }
            }
            let g = {
                let c = &self.devs[rd.dev].clock;
                SampleGrid {
                    t_ref: pt(epoch, c.instant_at(rd.start_tick as f64)),
                    k_ref: 1,
                    period: rd.mt / c.rate.max(1.0),
                }
            };
            let settle = match rd.tg.advance(|k| g.t(k) < limit, &mut run.stage_time) {
                Ok(n) => n,
                Err(e) => {
                    // After the look at the stages below: one that broke its
                    // promise is muted for good, also when this faults.
                    failed = Some(Lost {
                        device: Some(rd.dev),
                        reason: format!("segment generation: {}", e.0),
                    });
                    break;
                }
            };
            if let Some(n) = settle.filter(|n| *n > 0) {
                end = end.max(run.committed_end + n as f64 * g.period);
                ended = true;
            }
        }
        let mut violated = Vec::new();
        for rd in &mut run.devs {
            for (i, m) in rd.tg.motors.iter_mut() {
                // The slowest stage may not be the one that ran last.
                if let (Some(st), Some((motor, why))) = (m.stage.as_mut(), run.stage_time.slow())
                    && motor as usize == *i
                {
                    st.og.violate(why.to_string());
                }
                if let (Some(st), Some(slot)) = (m.stage.as_mut(), self.offsets.get_mut(*i))
                    && let Some(why) = slot.harvest(&mut st.og, epoch, &self.motors[*i].stepper)
                {
                    eng.offset_violation.get_or_insert(why);
                    violated.push(*i);
                }
            }
        }
        if ended {
            // The motors stand a little longer for an offset to go to zero:
            // what waits for the run's end waits for that too.
            let from = run.last_action.unwrap_or(f64::INFINITY);
            for a in run.actions.iter_mut().filter(|a| a.0 >= from) {
                a.0 = end;
            }
            run.committed_end = end;
        }
        if failed.is_some() && run.violation.is_none() {
            // The fault names it.
            run.violation.clone_from(&eng.offset_violation);
        }
        for i in violated {
            self.offset_violated(i);
        }
        failed.map_or(Ok(()), Err)
    }

    /// The queue stop for a stage that broke its promise. The offset is on
    /// its way to zero in what is committed; the rest of the queue becomes
    /// the shortest stop.
    fn stop_for_violation(&mut self, eng: &mut Engine, q: &Queue) -> Result<(), Lost> {
        let (Some(r), None, Some(run)) =
            (eng.offset_violation.take(), &eng.cold_fault, &mut eng.run)
        else {
            return Ok(());
        };
        if run.violation.is_some() {
            // Another motor's stage while the stop for the first one runs:
            // there is nothing more to stop.
            note!("machine: {r}");
            return Ok(());
        }
        run.violation = Some(r.clone());
        q.lock().pending.clear();
        if !eng.window.is_empty() {
            self.stop_window(eng)?;
        }
        eng.req_stop.get_or_insert(format!(
            "{r}; the toolhead was brought to rest and the rest of the queue was dropped"
        ));
        Ok(())
    }

    /// A line in the log for every stage held back for a considerable part
    /// of the run that ended.
    fn note_held_back(&self, run: &Run) {
        for rd in &run.devs {
            let period = rd.mt / self.devs[rd.dev].clock.rate.max(1.0);
            for (i, m) in &rd.tg.motors {
                if let Some(share) = m.stage.as_ref().and_then(|st| st.og.held_share(period)) {
                    note!(
                        "machine: the motor-offset stage of stepper `{}` was held back for {:.0} % \
                         of this run: the path left its queue no room",
                        self.motors[*i].stepper,
                        share * 100.0
                    );
                }
            }
        }
    }

    /// Commit window moves that start within the horizon. With `more`
    /// (items wait in `pending`, the window is capped by `window_time`),
    /// the window's last move is not committed: it is not the run's last,
    /// and the next pass pulls what follows it (K-386 review).
    fn commit(&mut self, eng: &mut Engine, more: bool) -> Result<(), Lost> {
        let now = self.clock().now();
        let Some(run) = &eng.run else { return Ok(()) };
        if run.finished_planning {
            return Ok(());
        }
        let npt = pt(run.epoch, now);
        let horizon = self.opts.queue.horizon.as_secs_f64();
        let mut committed_any = false;
        while let Some(front) = eng.window.front() {
            let run = eng.run.as_ref().ok_or_else(|| Lost {
                device: None,
                reason: "no run".into(),
            })?;
            let started_ok = run.started || committed_any;
            if run.committed_end >= npt + horizon && started_ok {
                break;
            }
            let (spec, exempt) = (front.spec, front.exempt);
            // A long dwell is committed in parts as print time reaches it
            // (`DWELL_PIECE`): its rest stays at the window's front.
            if let Kind::Dwell(d) = spec.kind
                && !exempt
            {
                let piece = DWELL_PIECE.as_secs_f64();
                let part = (npt + horizon - run.committed_end).max(piece);
                if d > part + piece {
                    let start = front.dwell_start.unwrap_or(run.committed_end);
                    let mut head = spec;
                    head.kind = Kind::Dwell(part);
                    let first = front.dwell_start.is_none();
                    if let Some(f) = eng.window.front_mut() {
                        f.spec.kind = Kind::Dwell(d - part);
                        f.dwell_start = Some(start);
                    }
                    if let Some(p) = eng.plan.front_mut() {
                        p.1.tc = d - part;
                    }
                    let tr = Trapezoid {
                        v0: 0.0,
                        vp: 0.0,
                        v1: 0.0,
                        accel: 1.0,
                        t1: 0.0,
                        tc: part,
                        t3: 0.0,
                        length: 0.0,
                    };
                    let sp = eng.plan.front().map(|p| p.0).unwrap_or_default();
                    let w = WinItem {
                        exempt: false,
                        spec: head,
                        after: Vec::new(),
                        controls: Vec::new(),
                        dwell_start: (!first).then_some(start),
                    };
                    self.commit_move(eng, w, sp, tr, false)?;
                    committed_any = true;
                    continue;
                }
            }
            if !exempt
                && run.last_spec.is_some()
                && let Err(r) = self.commit_guard(&spec)
            {
                // Bring the toolhead to rest along the queued path; the
                // machine faults once it is at rest (`step`).
                self.stop_window(eng)?;
                eng.cold = Some(r);
                continue;
            }
            if eng.dirty {
                self.replan(eng);
            }
            // `plan` and `window` stay parallel (one entry per move): a
            // break here would drop the popped move below silently.
            debug_assert_eq!(eng.plan.len(), eng.window.len());
            if more && eng.cold.is_none() && eng.window.len() == 1 && started_ok {
                break;
            }
            let Some(w) = eng.window.pop_front() else {
                break;
            };
            let (sp, tr) = match eng.plan.pop_front() {
                Some(p) => p,
                // `plan` and `window` stay parallel (one entry per move).
                None => break,
            };
            let last = eng.window.is_empty();
            self.commit_move(eng, w, sp, tr, last)?;
            committed_any = true;
            if last {
                break;
            }
        }
        if committed_any {
            let epoch = eng.run.as_ref().map(|r| r.epoch);
            if let (Some(r), Some(epoch)) = (&mut eng.run, epoch) {
                // A synchronisation checkpoint per device: the next sample's
                // wire tick and the instant it is planned for.
                for rd in &r.devs {
                    let g = self.grid(epoch, rd);
                    let k = rd.tg.next_k;
                    let tick = (rd.start_tick as f64 + (k as f64 - 1.0) * rd.mt) as u64;
                    if eng.stats.sync.len() < 100_000 {
                        eng.stats
                            .sync
                            .push((rd.dev, tick as u32, at_pt(epoch, g.t(k))));
                    }
                }
            }
        }
        Ok(())
    }

    fn commit_move(
        &mut self,
        eng: &mut Engine,
        w: WinItem,
        sp: Speeds,
        tr: Trapezoid,
        last: bool,
    ) -> Result<(), Lost> {
        let Some(run) = &mut eng.run else {
            return Ok(());
        };
        let t0 = run.committed_end;
        let pieces = lookahead::pieces(&w.spec, &tr, t0);
        let st = &mut eng.stats;
        match w.spec.kind {
            Kind::Move => {
                st.moves += 1;
                st.distance += w.spec.length;
                st.max_junction = st.max_junction.max(sp.entry);
                st.sum_junction += sp.entry;
                if sp.entry < lookahead::EPS && run.last_spec.is_some() {
                    st.stops += 1;
                }
            }
            // A dwell committed in parts counts once (its first part).
            Kind::Dwell(_) if w.dwell_start.is_none() => st.dwells += 1,
            Kind::Dwell(_) => {}
        }
        st.planned_s += tr.duration();
        if self.opts.queue.capture && matches!(w.spec.kind, Kind::Move) {
            eng.captured_moves.push(CapturedMove {
                end: w.spec.end,
                v_max: w.spec.v_max,
                accel: w.spec.accel,
                v_junction: w.spec.v_junction,
                run_accel: tr.accel,
                run_entry: tr.v0,
                run_peak: tr.vp,
                run_duration: tr.duration(),
            });
        }
        let epoch = run.epoch;
        let end_pose = w.spec.end;
        let n = pieces.len();
        // Motor-offset stages: one move sees one set of control values.
        for rd in run.devs.iter_mut() {
            for (i, g) in rd.tg.motors.iter_mut() {
                if let (Some(st), Some(slot)) = (g.stage.as_mut(), self.offsets.get(*i))
                    && *st.controls != *slot.controls
                {
                    st.controls = slot.controls.as_slice().into();
                }
            }
        }
        self.offset_controls_due(&w.controls);
        if !run.shape_init {
            run.shape_init = true;
            let mut sh = self.shaping;
            (sh.advance, sh.smooth_time) = w.spec.advance;
            run.shape = crate::shaping::Stage::new(&sh);
        }
        if let Some(stage) = &mut run.shape {
            // The transform stage: the shaped trajectory up to the end of
            // this move (it needs committed motion only); the final stop
            // adds the tail in which the last impulses come to rest.
            stage.push_move(&w.spec, &pieces);
            let span = stage.taps().span;
            let to = if last {
                stage.end() + span
            } else {
                stage.end()
            };
            for rd in run.devs.iter_mut() {
                let targets: Option<Vec<RawPosition>> = last.then(|| {
                    rd.tg
                        .motors
                        .iter()
                        .map(|(_, m)| m.map.target(end_pose))
                        .collect()
                });
                let grid = {
                    let c = &self.devs[rd.dev].clock;
                    let k_ref = rd.tg.next_k;
                    let tick = rd.start_tick as f64 + (k_ref as f64 - 1.0) * rd.mt;
                    SampleGrid {
                        t_ref: pt(epoch, c.instant_at(tick)),
                        k_ref,
                        period: rd.mt / c.rate.max(1.0),
                    }
                };
                crate::shaping::emit(stage, &mut rd.tg, &grid, to, targets.as_deref()).map_err(
                    |e| Lost {
                        device: Some(rd.dev),
                        reason: format!("segment generation: {}", e.0),
                    },
                )?;
            }
            stage.trim(stage.end() - span - 0.05);
        }
        if matches!(w.spec.kind, Kind::Move) {
            let shape = run.shape.as_ref();
            let span = shape.map_or(0.0, |s| s.taps().span);
            let there = |at: f64, by: f64| {
                // One straight line at one speed, so what holds at `by`
                // gives `at`.
                let back = at - by;
                let on = tr.v0 * tr.t1 + tr.accel * tr.t1 * tr.t1 / 2.0 + tr.vp * (by - t0 - tr.t1);
                let plan = w.spec.pose_at(on);
                let pose = shape.map_or(plan, |s| {
                    let [x, y, z, e, a] = s.pose_at(by);
                    [x, y, z, e + a]
                });
                let v = w.spec.dir.map(|d| d * tr.vp);
                let motors = (0..self.motors.len()).map(|i| {
                    // A follower goes as its leader, so many steps on.
                    let f = self.groups.follow.get(i).copied().flatten();
                    let map = self.motor_map(f.map_or(i, |f| f.leader));
                    let (p, speed) = match shape {
                        Some(s) => s.motor_line(&map, by),
                        None => (map.at(plan), (0..4).map(|c| map.c[c] * v[c]).sum()),
                    };
                    let p = p + speed * back;
                    let (usteps, speed) = match f {
                        // Whole steps `n` become `k - n`: [n, n + 1) from
                        // its other end.
                        Some(f) if f.inverted => (f.k as f64 + 1.0 - p, -speed),
                        Some(f) => (f.k as f64 + p, speed),
                        None => (p, speed),
                    };
                    crate::move_log::MotorCruise {
                        stepper: self.motors[i].stepper.clone(),
                        usteps,
                        speed,
                        reference_epoch: self.refs.epoch(i),
                    }
                });
                let motors = motors.collect();
                ([0, 1, 2, 3].map(|c| pose[c] + v[c] * back), motors)
            };
            crate::move_log::committed(
                &self.moves,
                &w.spec,
                |t| at_pt(epoch, t),
                t0,
                &tr,
                span,
                there,
            );
        }
        let shaped = run.shape.is_some();
        for rd in run.devs.iter_mut().filter(|_| !shaped) {
            let targets: Option<Vec<RawPosition>> = last.then(|| {
                rd.tg
                    .motors
                    .iter()
                    .map(|(i, m)| {
                        let _ = i;
                        m.map.target(end_pose)
                    })
                    .collect()
            });
            for (j, p) in pieces.iter().enumerate() {
                let grid = {
                    let c = &self.devs[rd.dev].clock;
                    let k_ref = rd.tg.next_k;
                    let tick = rd.start_tick as f64 + (k_ref as f64 - 1.0) * rd.mt;
                    SampleGrid {
                        t_ref: pt(epoch, c.instant_at(tick)),
                        k_ref,
                        period: rd.mt / c.rate.max(1.0),
                    }
                };
                let rest = if j + 1 == n { targets.as_deref() } else { None };
                rd.tg.add(p, &grid, rest).map_err(|e| Lost {
                    device: Some(rd.dev),
                    reason: format!("segment generation: {}", e.0),
                })?;
            }
            if last && n == 0 {
                // A zero-length final item (cannot happen: lines have a
                // length, dwells one piece); end at rest anyway.
                let grid = self.grid(epoch, rd);
                let p = lookahead::Piece {
                    t0,
                    duration: 0.0,
                    origin: end_pose,
                    dir: [0.0; 4],
                    s0: 0.0,
                    v: 0.0,
                    a: 0.0,
                };
                rd.tg.add(&p, &grid, targets.as_deref()).map_err(|e| Lost {
                    device: Some(rd.dev),
                    reason: format!("segment generation: {}", e.0),
                })?;
            }
        }
        // Learn each motor's segments per move (after merging) in the class
        // the planner predicted the move in (`seg_budget::SegClass`, stored
        // with it). Only segments in which the motor moves count
        // (`MotorGen::moving`): what it emits while it stands (moves that do
        // not turn it, dwells) belongs to no move. Emitted segments lag the
        // moves by up to half a horizon, so a move's last segments may be
        // counted with the next move that turns the motor; an average does
        // not mind.
        if w.spec.kind == Kind::Move {
            for rd in run.devs.iter_mut() {
                for (slot, (i, g)) in rd.tg.motors.iter().enumerate() {
                    let seen = rd.emitted_seen.get(slot).copied().unwrap_or(0);
                    let delta = g.emitted.saturating_sub(seen);
                    if let Some(x) = rd.emitted_seen.get_mut(slot) {
                        *x = g.emitted;
                    }
                    let mseen = rd.merged_seen.get(slot).copied().unwrap_or(0);
                    eng.stats.merged += g.merged.saturating_sub(mseen);
                    if let Some(x) = rd.merged_seen.get_mut(slot) {
                        *x = g.merged;
                    }
                    eng.stats.generated += delta;
                    let Some(ci) = w.spec.seg_class.get(*i).index() else {
                        continue;
                    };
                    let lseen = rd.learn_seen.get(slot).copied().unwrap_or(0);
                    // What the motion alone costs, without a stage.
                    let n = g.base_moving().saturating_sub(lseen) as f64;
                    if let Some(x) = rd.learn_seen.get_mut(slot) {
                        *x = g.base_moving();
                    }
                    if g.stage.is_some()
                        && let Some(o) = self.offsets.get_mut(*i)
                    {
                        o.count_base(n as u64);
                    }
                    if let Some(d) = self.seg_density.get_mut(*i) {
                        let w = model::DENSITY_WEIGHT;
                        for k in [ci, crate::seg_budget::ALL_MOVES] {
                            d[k] = ((1.0 - w) * d[k] + w * n).max(0.01);
                        }
                    }
                }
            }
        }
        run.committed_end = t0 + tr.duration();
        run.committed_exit = sp.exit;
        run.last_spec = Some(w.spec);
        let at = run.action_time();
        for (lead, f) in w.after {
            run.actions.push((at, lead, f));
        }
        if last {
            run.finished_planning = true;
            run.last_action = Some(at);
            if let Some(s) = &run.shape {
                run.committed_end += s.taps().span;
            }
        }
        Ok(())
    }

    /// Send every stream's segments as far as credit allows.
    fn send_all(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let Some(run) = &mut eng.run else {
            return Ok(());
        };
        if !run.started {
            // Every stream needs its first segment before any start.
            let ready = run
                .devs
                .iter()
                .all(|rd| rd.tg.motors.iter().all(|(_, m)| !m.out.is_empty()));
            if !ready {
                return Ok(());
            }
            self.history_run();
            let clk = self.clock();
            let rtt = self.link_rtts();
            let mut first = true;
            for rd in run.devs.iter_mut() {
                for slot in 0..rd.streams.len() {
                    let seg = rd.tg.motors[slot].1.out.pop_front().ok_or(Lost {
                        device: Some(rd.dev),
                        reason: "no first segment".into(),
                    })?;
                    let end = run.finished_planning
                        && rd.tg.closed()
                        && rd.tg.motors[slot].1.out.is_empty();
                    let st = &mut rd.streams[slot];
                    let body = StreamStart {
                        motor: st.index,
                        seq: 0,
                        start: rd.start_tick as u32,
                        end,
                        segment: seg,
                    };
                    let dn = self.cfg.devices[rd.dev].name.clone();
                    let c = &mut self.devs[rd.dev].client;
                    let sent = st.dl.send(slot, clk.now());
                    if first {
                        // The first start synchronously: a start already in
                        // the past is found before anything runs.
                        first = false;
                        let limit = resend::answer_limit(rtt[rd.dev]);
                        let mut again = false;
                        let r = loop {
                            let (_, r) =
                                c.request_within::<StartStream>(&body, limit).map_err(|e| {
                                    Lost {
                                        device: Some(rd.dev),
                                        reason: format!("device `{dn}`: {e}"),
                                    }
                                })?;
                            match r {
                                // Lost, or its answer: once more while there
                                // is time before the start.
                                Err(HostError::Timeout(_)) if clk.now() < run.epoch => {
                                    let l = &mut self.segment_loss[rd.dev];
                                    if !again {
                                        l.found(&self.motors[st.motor].stepper, 0, clk.now());
                                        eng.stats.lost_segments += 1;
                                    }
                                    l.resent += 1;
                                    eng.stats.resent_segments += 1;
                                    again = true;
                                }
                                r => {
                                    break r.map_err(|e| Lost {
                                        device: Some(rd.dev),
                                        reason: format!("device `{dn}`: {e}"),
                                    })?;
                                }
                            }
                        };
                        match r {
                            Ok(a) => {
                                st.completions = Completions::base(a.completed);
                                st.based = true;
                                st.dl.has(1, clk.now());
                            }
                            // The device has it from the time before: only
                            // the answer was lost.
                            Err(EnqueueError::BadStart) if again => {
                                st.based = true;
                                st.dl.has(1, clk.now());
                            }
                            Err(e) => {
                                return Err(Lost {
                                    device: Some(rd.dev),
                                    reason: format!(
                                        "device `{dn}`: stepper `{}` start rejected: {e:?}",
                                        self.motors[st.motor].stepper
                                    ),
                                });
                            }
                        }
                    } else {
                        let seq = c.send_request::<StartStream>(&body).map_err(|e| Lost {
                            device: Some(rd.dev),
                            reason: format!("device `{dn}`: {e}"),
                        })?;
                        // Not gated by `has_room`: one start per stream
                        // slot, far below `MAX_IN_FLIGHT`.
                        let _ = rd.inflight.push(seq, sent);
                    }
                    st.push(&seg, rd.start_tick, self.history.as_ref())
                        .map_err(|e| Lost {
                            device: Some(rd.dev),
                            reason: format!("mirror: {e}"),
                        })?;
                    if self.opts.queue.capture {
                        eng.captured.push((st.motor, seg));
                    }
                    st.sent = 1;
                    st.end_sent = end;
                    let n = start_len(&body);
                    let pd = &mut eng.stats.per_device[rd.dev];
                    pd.0 += 1;
                    pd.1 += n as u64;
                    pd.2 += can_frames(n);
                }
            }
            run.started = true;
            if self.clock().now() > run.epoch {
                return Err(Lost {
                    device: None,
                    reason: "stream starts reached the devices after the start time".into(),
                });
            }
        }
        let clk = self.clock();
        for rd in run.devs.iter_mut() {
            let planned = run.finished_planning && rd.tg.closed();
            for slot in 0..rd.streams.len() {
                loop {
                    let st = &mut rd.streams[slot];
                    if !st.dl.may_send() || !rd.inflight.has_room() {
                        break;
                    }
                    if st.dl.next < st.sent {
                        // Sent before, and lost: again, bit for bit.
                        let k = st.dl.next;
                        let c = &mut self.devs[rd.dev].client;
                        let seq = resend_segment(c, st, k, rd.start_tick).map_err(|e| Lost {
                            device: Some(rd.dev),
                            reason: format!("device `{}`: {e}", self.cfg.devices[rd.dev].name),
                        })?;
                        let sent = st.dl.send(slot, clk.now());
                        // One it passes over is found lost by its age.
                        let _ = rd.inflight.push(seq, sent);
                        self.segment_loss[rd.dev].resent += 1;
                        eng.stats.resent_segments += 1;
                        continue;
                    }
                    if !st.based {
                        break; // its start's ack (with the count base) first
                    }
                    let outstanding = st.sent - st.completions.total;
                    if outstanding >= st.depth || st.end_sent {
                        break;
                    }
                    let out = &mut rd.tg.motors[slot].1.out;
                    let Some(seg) = out.pop_front() else {
                        rd.streams[slot].dl.nothing_waits();
                        break;
                    };
                    let end = planned && out.is_empty();
                    let st = &mut rd.streams[slot];
                    let body = EnqueueSegment {
                        motor: st.index,
                        seq: st.sent as u8,
                        segment: seg,
                    };
                    let c = &mut self.devs[rd.dev].client;
                    let r = if end {
                        c.send_request::<EnqueueEnd>(&body)
                    } else {
                        c.send_request::<Enqueue>(&body)
                    };
                    let seq = r.map_err(|e| Lost {
                        device: Some(rd.dev),
                        reason: format!("device `{}`: {e}", self.cfg.devices[rd.dev].name),
                    })?;
                    let _ = rd.inflight.push(seq, st.dl.send(slot, clk.now()));
                    st.push(&seg, rd.start_tick, self.history.as_ref())
                        .map_err(|e| Lost {
                            device: Some(rd.dev),
                            reason: format!("mirror: {e}"),
                        })?;
                    if self.opts.queue.capture {
                        eng.captured.push((st.motor, seg));
                    }
                    st.sent += 1;
                    st.end_sent = end;
                    let n = enq_len(&body);
                    let pd = &mut eng.stats.per_device[rd.dev];
                    pd.0 += 1;
                    pd.1 += n as u64;
                    pd.2 += can_frames(n);
                }
            }
        }
        // Instrumentation: the most in flight right after the sends.
        let st = &mut eng.stats;
        st.inflight_max_interval.resize(self.devs.len(), 0);
        for rd in &run.devs {
            let n = &mut st.inflight_max_interval[rd.dev];
            *n = (*n).max(rd.inflight.len());
        }
        Ok(())
    }

    /// Every device's recent round trip, for the answer limits.
    fn link_rtts(&self) -> Vec<Duration> {
        let rtt = |d: &Device<HubLink>| d.clock.recent_rtt().unwrap_or_default();
        self.devs.iter().map(rtt).collect()
    }

    /// Acks, credit, faults, lost segments; probes when credit is overdue.
    fn pump_run(&mut self, eng: &mut Engine) -> Result<(), Lost> {
        let rtt = self.link_rtts();
        let Some(run) = &mut eng.run else {
            return Ok(());
        };
        let now = self.clock().now();
        let epoch = run.epoch;
        for rd in run.devs.iter_mut() {
            let d = rd.dev;
            let name = self.cfg.devices[d].name.clone();
            let lost = |reason: String| Lost {
                device: Some(d),
                reason,
            };
            let c = &mut self.devs[d].client;
            c.pump(Duration::ZERO)
                .map_err(|e| lost(format!("device `{name}`: {e}")))?;
            for ev in c.drain_events() {
                match ev {
                    Event::Fault(f) => {
                        let mut hint = "";
                        if f.code == FaultCode::SequenceGap {
                            // Firmware from before segments were sent again.
                            hint = ": a segment was lost on the link and this firmware stops on that; flash the device with this version, which recovers";
                            if let FaultSource::Motor(m) = f.source
                                && let Some(st) = rd.streams.iter().find(|s| s.index == m)
                            {
                                let k = u64::from(f.detail >> 16);
                                let l = &mut self.segment_loss[d];
                                l.found(&self.motors[st.motor].stepper, k, now);
                            }
                        }
                        return Err(lost(format!(
                            "device `{name}` fault {:?} on {:?} ({:?}){hint}",
                            f.code, f.source, f.severity
                        )));
                    }
                    Event::Credit(cr) => {
                        if let Some(st) = rd.streams.iter_mut().find(|s| s.index == cr.motor)
                            && st.based
                            && st.completions.observe(cr.completed)
                        {
                            st.last_progress = now;
                        }
                    }
                    Event::Response { key, seq, body, at }
                        if key == GetClock::RESP_ID || key == HostAliveEp::RESP_ID =>
                    {
                        if let (VarSeq::Seq1(s), Some((want, t0))) = (seq, rd.sample)
                            && s == want
                        {
                            rd.sample = None;
                            if let Ok(cs) = decode::<ClockSample>(&body) {
                                self.devs[d].clock.add(t0, cs.tick, at);
                                self.last_sample[d] = at;
                                self.clock_samples += 1;
                            }
                        }
                    }
                    Event::Response { key, seq, body, at }
                        if key == StartStream::RESP_ID
                            || key == Enqueue::RESP_ID
                            || key == EnqueueEnd::RESP_ID
                            || key == ERROR_KEY =>
                    {
                        let VarSeq::Seq1(s) = seq else { continue };
                        // In order: a lost reply never hands a later one to
                        // the wrong stream (`kiseki_host::inflight`).
                        let Some((req, passed)) = rd.inflight.answer_passing(s) else {
                            continue;
                        };
                        rd.heard = now;
                        let st = &mut rd.streams[req.slot];
                        let mut gone = Vec::new();
                        if key == ERROR_KEY {
                            // It arrived as something the device could not
                            // read: not queued, as if it had not arrived.
                            gone.push(req);
                        } else {
                            let r: EnqueueResult = decode(&body)
                                .map_err(|_| lost(format!("device `{name}`: bad enqueue reply")))?;
                            match r {
                                Ok(a) => {
                                    st.dl.has(req.k + 1, now);
                                    if !st.based {
                                        // The start's ack: the count base. The
                                        // start itself completes later.
                                        st.completions = Completions::base(a.completed);
                                        st.based = true;
                                    } else if !st.completions.known {
                                        // Nothing completes before the start,
                                        // so an ack from then has the base.
                                        if st.completions.total == 0
                                            && at + Duration::from_millis(1) < epoch
                                        {
                                            st.completions = Completions::base(a.completed);
                                        }
                                    } else if st.completions.observe(a.completed) {
                                        st.last_progress = now;
                                    }
                                }
                                Err(EnqueueError::SequenceGap { expected, .. }) if req.k > 0 => {
                                    let stepper = &self.motors[st.motor].stepper;
                                    if st.dl.refused(req, expected, st.sent, now).map_err(|e| {
                                        lost(format!("device `{name}`: stepper `{stepper}`: {e}"))
                                    })? {
                                        gone.push(req);
                                    }
                                }
                                // A start sent again that the device had
                                // already: only its answer was lost.
                                Err(EnqueueError::BadStart) if req.k == 0 && st.dl.sent_again() => {
                                    st.dl.has(1, now);
                                    st.based = true;
                                }
                                Err(e) => {
                                    return Err(lost(format!(
                                        "device `{name}`: stepper `{}` segment rejected: {e:?}",
                                        self.motors[st.motor].stepper
                                    )));
                                }
                            }
                        }
                        for r in passed.into_iter().chain(gone) {
                            let st = &mut rd.streams[r.slot];
                            if st.dl.is_lost(r) && st.dl.again(st.sent, now) {
                                eng.stats.lost_segments += 1;
                                let stepper = &self.motors[st.motor].stepper;
                                self.segment_loss[d].found(stepper, st.dl.accepted, now);
                            }
                        }
                    }
                    _ => {}
                }
            }
            // Requests that nothing followed, so that no later answer tells
            // of them.
            let owes = |st: &RunStream| st.dl.overdue(now, rd.heard, rtt[d]);
            if rd.streams.iter().any(owes) {
                // A silent link: do not let what it lost fill the window.
                let all = rd.inflight.len() > kiseki_host::inflight::MAX_IN_FLIGHT / 2;
                if all {
                    rd.inflight.clear();
                }
                for st in &mut rd.streams {
                    if (st.dl.overdue(now, rd.heard, rtt[d]) || all && st.dl.next > st.dl.accepted)
                        && st.dl.again(st.sent, now)
                    {
                        eng.stats.lost_segments += 1;
                        let stepper = &self.motors[st.motor].stepper;
                        self.segment_loss[d].found(stepper, st.dl.accepted, now);
                    }
                }
            }
            self.segment_loss[d].catching_up = rd.streams.iter().any(|s| s.dl.catching_up());
            // Probe streams blocked on credit whose next report is overdue.
            let grid = {
                let c = &self.devs[d].clock;
                let tick = rd.start_tick as f64;
                SampleGrid {
                    t_ref: pt(epoch, c.instant_at(tick)),
                    k_ref: 1,
                    period: rd.mt / c.rate.max(1.0),
                }
            };
            let npt = pt(epoch, now);
            for slot in 0..rd.streams.len() {
                let st = &rd.streams[slot];
                if st.dl.lost_for(now).is_some_and(|t| t >= resend::DRY_MARGIN) {
                    // The device has run out by now, whether it can say so
                    // or not.
                    let dry = npt > grid.t(st.accepted_ticks()) + resend::DRY_MARGIN.as_secs_f64();
                    if dry || st.dl.given_up(now) {
                        return Err(lost(format!(
                            "device `{name}` does not take the segments sent to it{}",
                            if dry {
                                " and has run out of motion"
                            } else {
                                ""
                            }
                        )));
                    }
                }
                // Not while segments are sent again: their answers say more.
                if !st.based || st.dl.catching_up() {
                    continue;
                }
                let blocked = st.sent - st.completions.total >= st.depth
                    && !rd.tg.motors[slot].1.out.is_empty();
                let tail_wait =
                    st.dl.accepted == st.sent && st.end_sent && st.completions.total < st.sent;
                if !(blocked || tail_wait) {
                    continue;
                }
                let half = (st.depth / 2).max(1);
                let due_tick = st.log.ticks_after(st.completions.total + half - 1);
                let due = grid.t(due_tick) + 0.005;
                if npt < due
                    || now.saturating_duration_since(st.last_probe) < Duration::from_millis(5)
                {
                    continue;
                }
                let rep = self.read_position(st.motor)?;
                let st = &mut rd.streams[slot];
                st.last_probe = now;
                // The device counts in u32 (wraps after 59.6 h at 20 kHz, 119 h at 10 kHz,
                // a whole print is one run): extend near what the log says.
                let ticks =
                    extend_ticks(rep.stream_ticks, st.log.ticks_after(st.completions.total));
                if let Some(mp) = st.log.position_at(ticks)
                    && mp != rep.position
                {
                    return Err(lost(format!(
                        "stepper `{}`: device position {} differs from the mirror's {mp} at stream tick {ticks}",
                        self.motors[st.motor].stepper, rep.position
                    )));
                }
                let before = st.completions.total;
                st.completions.raise_to(st.log.completed_at(ticks));
                if st.completions.total > before {
                    st.last_progress = now;
                }
                if !rep.moving && st.completions.total < st.sent {
                    return Err(lost(format!(
                        "stepper `{}` stopped after {} of {} segments",
                        self.motors[st.motor].stepper, st.completions.total, st.sent
                    )));
                }
            }
            for st in &mut rd.streams {
                let k = st.completions.total;
                st.log.trim(k);
            }
        }
        Ok(())
    }

    /// The run is over once every stream sent its end and completed it:
    /// then every motor must stand exactly on its mirror's end.
    fn run_done(&mut self, eng: &mut Engine) -> Result<bool, Lost> {
        let Some(run) = &mut eng.run else {
            return Ok(false);
        };
        if !run.finished_planning || !run.started {
            return Ok(false);
        }
        let all_sent = run.devs.iter().all(|rd| {
            rd.streams
                .iter()
                .all(|s| s.end_sent && s.based && s.dl.accepted == s.sent)
                && rd.tg.motors.iter().all(|(_, m)| m.out.is_empty())
        });
        if !all_sent {
            return Ok(false);
        }
        let now = self.clock().now();
        let end_pt = run.committed_end;
        if pt(run.epoch, now) < end_pt {
            return Ok(false);
        }
        let since = *run.end_check_since.get_or_insert(now);
        for rd in run.devs.iter_mut() {
            if rd.done {
                continue;
            }
            let mut all = true;
            for st in &rd.streams {
                let p = self.read_position(st.motor)?;
                if p.moving {
                    all = false;
                    break;
                }
                if p.position != st.log.tail {
                    return Err(Lost {
                        device: Some(rd.dev),
                        reason: format!(
                            "stepper `{}` stopped at {} instead of {} (stream tick {})",
                            self.motors[st.motor].stepper, p.position, st.log.tail, p.stream_ticks
                        ),
                    });
                }
            }
            if !all {
                if now.saturating_duration_since(since) > Duration::from_secs(2) {
                    return Err(Lost {
                        device: Some(rd.dev),
                        reason: "motors still moving 2 s after the planned end".into(),
                    });
                }
                return Ok(false);
            }
            rd.done = true;
        }
        // Every action left fires now (their time has passed).
        let epoch = run.epoch;
        let actions = std::mem::take(&mut run.actions);
        let mut worst = eng.stats.worst_end_error;
        for rd in &run.devs {
            for (slot, st) in rd.streams.iter().enumerate() {
                self.motors[st.motor].raw = st.log.tail;
                worst = worst.max(rd.tg.motors[slot].1.worst_end_error);
            }
        }
        // Followers of joined groups had no stream: their leader's motion.
        self.sync_followers();
        self.history_rest();
        eng.stats.worst_end_error = worst;
        for (t, _, f) in actions {
            self.fire(f, at_pt(epoch, t), &mut eng.stats)?;
        }
        Ok(true)
    }

    /// Instantaneous raw position of motor `i` (predicted from the run's
    /// streams while one runs).
    pub(crate) fn live_raw(&self, i: usize) -> RawPosition {
        if let Some(f) = self.groups.follow.get(i).copied().flatten() {
            return crate::motor_groups::derived(self.live_raw(f.leader), f);
        }
        let Some(run) = &self.engine.run else {
            return self.motors[i].raw;
        };
        for rd in &run.devs {
            if let Some(st) = rd.streams.iter().find(|s| s.motor == i) {
                let c = &self.devs[rd.dev].clock;
                let now_tick = c.tick_at_f64(self.clock().now());
                let k = ((now_tick - rd.start_tick as f64) / rd.mt).floor() + 1.0;
                if k < 1.0 {
                    return self.motors[i].raw;
                }
                let k = (k as u64).min(st.log.tail_ticks);
                return st.log.position_at(k).unwrap_or(st.log.tail);
            }
        }
        self.motors[i].raw
    }
}

/// The device's wrapping u32 stream tick count `got`, extended to the u64
/// count nearest `near` (both within 2^31 ticks of each other: probes run
/// within a queue's time of the reference).
pub(crate) fn extend_ticks(got: u32, near: u64) -> u64 {
    kiseki_proto::extend_tick(got, near)
}

/// Send segment `k` of `st` again, as it went out the first time.
fn resend_segment(
    c: &mut kiseki_host::Client<HubLink>,
    st: &RunStream,
    k: u64,
    start_tick: u64,
) -> Result<u8, HostError> {
    let segment = st.log.wire(k).ok_or_else(|| {
        HostError::Invalid(format!("lost segment {k} is not kept any more (a bug)"))
    })?;
    let end = st.end_sent && k + 1 == st.sent;
    if k == 0 {
        return c.send_request::<StartStream>(&StreamStart {
            motor: st.index,
            seq: 0,
            start: start_tick as u32,
            end,
            segment,
        });
    }
    let body = EnqueueSegment {
        motor: st.index,
        seq: k as u8,
        segment,
    };
    if end {
        c.send_request::<EnqueueEnd>(&body)
    } else {
        c.send_request::<Enqueue>(&body)
    }
}

/// Encoded size (header included) of a stream start.
fn start_len(body: &StreamStart) -> usize {
    let mut buf = [0u8; 96];
    kiseki_proto::encode(&mut buf, StartStream::REQ_ID, 0, body).unwrap_or(0)
}

/// Encoded size (header included) of an enqueue.
fn enq_len(body: &EnqueueSegment) -> usize {
    let mut buf = [0u8; 96];
    kiseki_proto::encode(&mut buf, Enqueue::REQ_ID, 0, body).unwrap_or(0)
}

/// The motion thread: run [`Inner::engine_step`] whenever kicked or due.
pub(crate) fn engine_loop(
    inner: &kiseki_time::Lock<Inner>,
    q: &Queue,
    rt: Option<u8>,
    health: &crate::health::Health,
    clock: &kiseki_time::Clock,
) {
    // Any end of this thread (a panic outside the catch below included)
    // stops heater duty (`Health::check`).
    let _exit = crate::health::ExitFlag(&health.motion_dead);
    // The same real-time request as the relay threads (real machines only).
    if let Some(p) = rt
        && let Err(e) = kiseki_host::relay::request_realtime(p)
    {
        note!("note: real-time priority refused for the motion thread ({e}); running normally");
    }
    let mut wake: Option<Instant> = None;
    loop {
        let stop = q.wait_until(wake, |s| {
            if s.stop {
                return Some(true);
            }
            if s.kicked {
                s.kicked = false;
                return Some(false);
            }
            None
        });
        if stop == Some(true) {
            break;
        }
        // Before the lock: the wait for it counts as lateness.
        let woke = clock.now();
        let mut g = inner.lock();
        wake = match crate::health::catch(|| g.engine_step(q, woke)) {
            Ok(w) => w,
            Err(p) => {
                // A bug in planning, streaming or an action: fault (heaters
                // off first, every device halted), drop the queue (waiters
                // get the error).
                let reason = format!("motion thread {p}");
                g.engine = Engine::default();
                g.fault(reason.clone());
                g.drop_queue(q, &reason);
                None
            }
        };
    }
}

/// Planner limits of a move along `dir` (pose change per mm of path) at
/// `feed`; `None` when the move cannot run (zero speed).
pub(crate) fn junction_for(prev: Option<&MoveSpec>, m: &MoveSpec, c: &Cornering) -> f64 {
    prev.map_or(0.0, |p| lookahead::junction_speed(p, m, c))
}

#[cfg(test)]
mod tests {
    use super::{Trapezoid, extend_ticks, final_stop};

    /// The slowing down over several moves counts as a whole, with the move
    /// that it begins in; one before it that slows down for a corner does not.
    #[test]
    fn the_stop_at_the_end_of_a_plan() {
        let t = |l, v0, v1| Trapezoid::new(l, v0, v1, 100.0, 1000.0);
        let v = |back: f64| (2.0 * 1000.0 * back).sqrt();
        let corner = t(10.0, 100.0, 20.0);
        let cruise = t(10.0, 100.0, 100.0);
        let begins = t(2.0, 100.0, v(4.0));
        let slows = [t(2.0, v(4.0), v(2.0)), t(2.0, v(2.0), 0.0)];
        let sum = |all: &[&Trapezoid]| all.iter().map(|t| t.duration()).sum::<f64>();
        let plan = [&corner, &cruise, &begins, &slows[0], &slows[1]];
        let got = final_stop(plan.into_iter());
        let want = sum(&plan[2..]);
        assert!((got - want).abs() < 1e-9, "{got} {want}");
        let one = t(50.0, 0.0, 0.0);
        assert!((final_stop([&corner, &one].into_iter()) - one.duration()).abs() < 1e-9);
        assert_eq!(final_stop(std::iter::empty()), 0.0);
    }

    #[test]
    fn stream_ticks_extend_across_the_u32_wrap() {
        let wrap = 1u64 << 32;
        assert_eq!(extend_ticks(5, 3), 5);
        assert_eq!(extend_ticks(3, wrap + 10), wrap + 3);
        assert_eq!(extend_ticks(7, wrap - 2), wrap + 7);
        assert_eq!(extend_ticks(u32::MAX - 1, wrap + 4), wrap - 2);
        assert_eq!(extend_ticks(100, 3 * wrap + 90), 3 * wrap + 100);
    }
}
