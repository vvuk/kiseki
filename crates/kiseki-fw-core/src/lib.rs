// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HAL-independent device logic for Kiseki firmware.
//!
//! The firmware crate for a chip family (e.g. `fw/kiseki-fw-stm32`, Embassy)
//! provides the small traits [`Clock`], [`Pins`], [`StepOutput`], [`Sensors`] and an [`Outbox`] for
//! outgoing messages, feeds every received datagram to [`Device::handle`] and
//! calls [`Device::poll`] often (on a real chip, motion sampling would move to
//! a timer interrupt; `poll` catches up on all samples that are due).
//!
//! No allocation, no panics on any input: every error is a typed protocol
//! response or a [`Fault`] message.
//!
//! Motor drivers start released; only `kiseki/motor/enable` energises one
//! ([`StepOutput::set_enabled`]). Driver register requests
//! (`kiseki/driver/reg`) are not answered inside [`Device::handle`]: the bus
//! transaction is slow (milliseconds of UART), so board code takes the job
//! with [`Device::take_driver_job`], runs it outside any lock (the codec is
//! in [`tmc_uart`]) and hands the result to [`Device::finish_driver_job`],
//! which sends the reply. One job at a time; others get `Busy`.
//!
//! Configuration gate: a motor whose driver has a register bus
//! ([`StepOutput::driver`] is `Some`) starts unconfigured. Until
//! `kiseki/driver/configured` marks it configured (accepted only after a
//! successful register write), enable, stream start and group join are
//! refused with `NotConfigured`. Register writes and the configured flag
//! are refused while the motor is enabled or moving. Motors without a
//! register bus are not gated.
//!
//! Socket lines: a motor whose board socket has a dedicated single-wire
//! line ([`StepOutput::comm_line`]) has no bus until the host attaches a
//! module (`kiseki/driver/attach`, the module kind is a printer-config
//! fact); from then on it is gated exactly like a board driver, and its
//! jobs carry [`DriverJob::socket`]. The board code's software UART masks
//! interrupts for up to the reply window, so a socket transaction never
//! overlaps anything timed by the motion tick: a socket job is accepted
//! and taken only while [`Device::socket_quiet`] (no stream running or
//! queued, no stop group slot in use, no pin toggle scheduled), and while
//! one is taken, stream starts, group joins, trigger arms and pin toggles
//! are refused with `SocketBusy`. Attaching is refused on an enabled or moving motor,
//! so there is no window in which an attached, unconfigured motor is
//! enabled.
//!
//! Host-loss watchdog ([`HostTimeout`], `kiseki/host/timeout`): every
//! request or topic from the host with a known key restarts it. When it
//! expires, the device halts (motion, pin schedule, stop groups) and
//! releases every driver, latching a `HostLost` fault (severity
//! `Shutdown`) if anything was moving or enabled. The device boots with
//! [`HOST_TIMEOUT_DEFAULT_MS`]; `Off` disables it. Board code reports a
//! link disconnect (USB port closed, DTR dropped) with
//! [`Device::host_link_lost`]: motion stops at once (a `StopMotion`
//! `HostLost` fault if any ran), drivers stay enabled until the timeout,
//! so a quick reconnect does not drop an unbraked axis. The timer counts
//! elapsed ticks in 64 bits inside [`Device::poll`], so any timeout up to
//! [`HOST_TIMEOUT_MAX_MS`] works across tick wraps as long as `poll` runs
//! at least once per 2^31 ticks (268 s at 8 MHz); it runs every motion
//! tick. The driver-configured flags are not touched: they stay set until
//! the device resets.
#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects
    )
)]

use kiseki_motion_eval::{Evaluator, Segment, end_state, ends_at_rest, validate};
use kiseki_proto::*;
use serde::Serialize;

pub mod can_node;
pub mod can_port;
mod groups;
pub mod probe;
mod ring;
pub mod thermal;
pub use thermal::Thermal;
use thermal::ThermalCore;
pub mod tmc_uart;
pub use groups::MAX_GROUPS;
use groups::{Group, Trigger, Watch};
pub use probe::{MAX_PROBES, ProbeJob, Probes};
use probe::{PendingProbe, ProbeState};
pub use ring::Ring;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_driver;
#[cfg(test)]
mod tests_groups;
#[cfg(test)]
mod tests_host;
#[cfg(test)]
mod tests_probe;
#[cfg(test)]
mod tests_thermal;

/// Maximum sensors handled by fw-core. PROVISIONAL.
pub const MAX_SENSORS: usize = 2;

/// Free-running device tick counter.
pub trait Clock {
    /// Current tick (wrapping).
    fn now(&self) -> Tick;

    /// Profiling hook: [`Device::poll`] finished `phase`. Board code may
    /// read its own timer here (the firmware's `tick-profile` build); the
    /// default does nothing and compiles away. fw-core never reads a timer
    /// for this.
    #[inline(always)]
    fn mark(&mut self, _phase: TickPhase) {}
}

/// The phases of [`Device::tick`] and [`Device::poll`], in order, for
/// [`Clock::mark`]. The first four are the fast path (every motion tick);
/// [`TickPhase::Chore`] ends the housekeeping item that followed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickPhase {
    /// Pin schedule.
    Pins,
    /// Segment evaluation and step output.
    Motion,
    /// Stop group triggers (digital and probe) and keepalives.
    Groups,
    /// Group reports (`Triggered`, `GroupStopped`, `TriggerAlive`) and
    /// faults: the end of the fast path.
    Reports,
    /// The housekeeping item ([`Chore`]) of this tick.
    Chore,
}

impl TickPhase {
    /// Number of phases.
    pub const COUNT: usize = 5;

    /// Index `0..COUNT`, in order.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Housekeeping run by [`Device::tick`]: exactly one per motion tick, in
/// the fixed [`CHORE_ROTATION`] (ksk-2v2n). Everything that is not needed
/// for step timing, the pin schedule or the trigger latency is here; each
/// item is time-based (it does what is due at `now`), so running it less
/// often delays its work by at most one rotation slot spacing and loses
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chore {
    /// Heater deadlines, heater and fan PWM, ADC sampling; on every 16th
    /// sample the thermal checks and the `ThermalReport`.
    Thermal,
    /// `Credit` messages.
    Credits,
    /// Host-loss watchdog.
    HostWatch,
    /// Sensor sampling and batches.
    Sensors,
    /// Probe sample batches.
    ProbeFlush,
    /// Nothing in fw-core: board code's own housekeeping (the firmware's
    /// supervisor-beat check).
    Board,
}

impl Chore {
    /// Number of kinds.
    pub const COUNT: usize = 6;

    /// Index `0..COUNT`.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Rotation of [`Device::tick`]: slot `n % 8` at the `n`-th call. Thermal
/// and credits every 4 ticks, the rest every 8 (at 20 kHz: 200 us and
/// 400 us). PROPOSED (docs/decisions.md).
pub const CHORE_ROTATION: [Chore; 8] = [
    Chore::Thermal,
    Chore::Credits,
    Chore::HostWatch,
    Chore::Sensors,
    Chore::Thermal,
    Chore::Credits,
    Chore::ProbeFlush,
    Chore::Board,
];

/// Most motion ticks between two runs of `c` in [`CHORE_ROTATION`]
/// (checked against the rotation by the fw-core test
/// `tick_runs_one_chore_per_call_at_the_documented_rates`).
pub const fn chore_spacing(c: Chore) -> u32 {
    match c {
        Chore::Thermal | Chore::Credits => 4,
        Chore::HostWatch | Chore::Sensors | Chore::ProbeFlush | Chore::Board => 8,
    }
}

/// Digital output pins.
pub trait Pins {
    /// Number of pins.
    fn pin_count(&self) -> u8;
    /// Toggle pin `pin` (< `pin_count`).
    fn toggle(&mut self, pin: u8);
    /// Number of digital inputs usable as trigger sources (endstops, probe
    /// outputs). Default: none.
    fn input_count(&self) -> u8 {
        0
    }
    /// Read digital input `input` (< `input_count`); `true` = high/active.
    /// Called from the motion-tick path once per armed trigger per tick, so
    /// it must be a cheap register read. Default: `false`.
    fn read_input(&mut self, _input: u8) -> bool {
        false
    }
    /// Configure input `input` (< `input_count`) as a digital input with
    /// MCU pull `pull` (`Some`), or release it (`None`: input without pull).
    /// Called only from request handling, never from the motion tick.
    /// Returns `false` when this image cannot use that pin as an input.
    /// fw-core calls [`Pins::read_input`] only for configured inputs.
    /// Default: not available.
    fn configure_input(&mut self, _input: u8, _pull: Option<InputPull>) -> bool {
        false
    }
}

/// Step pulse generation, driver enable and driver register buses.
pub trait StepOutput {
    /// Emit `steps` microsteps on `motor` (sign = direction) for one sample.
    /// Board code may buffer the steps and emit every motor's together in
    /// [`StepOutput::flush_steps`]; a second `step` for the same motor
    /// before the flush (a catch-up sample) must keep the order.
    fn step(&mut self, motor: u8, steps: i32);
    /// Every sample of this poll has been handed to [`StepOutput::step`]:
    /// emit what is buffered. Called once per poll after motion evaluation
    /// and before stop groups read their inputs. Default: nothing buffered.
    fn flush_steps(&mut self) {}
    /// Energise (`true`) or release `motor`'s driver. Called only when the
    /// state changes; every driver starts released. Default: no enable pin.
    fn set_enabled(&mut self, _motor: u8, _on: bool) {}
    /// The register bus behind `motor`'s driver, if any. Default: none
    /// (plain STEP/DIR driver).
    fn driver(&self, _motor: u8) -> Option<DriverInfo> {
        None
    }
    /// Whether `motor`'s socket has a dedicated driver line the board code
    /// can run a register bus on once a module is attached
    /// (`kiseki/driver/attach`). Only consulted when [`StepOutput::driver`]
    /// is `None`. Default: no line.
    fn comm_line(&self, _motor: u8) -> bool {
        false
    }
    /// Whether this image drives `motor` (< `M`). `false`: an inert slot
    /// (`KISEKI_UNUSED_MOTORS`): the index keeps its place, fw-core never
    /// enables, steps or addresses it and refuses every motor request to
    /// it with `Unavailable`. Default: every motor is available.
    fn motor_available(&self, _motor: u8) -> bool {
        true
    }
}

/// A driver register transaction for board code to run
/// ([`Device::take_driver_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverJob {
    /// Motor index.
    pub motor: u8,
    /// Driver chip and bus address (from [`StepOutput::driver`]).
    pub driver: DriverInfo,
    /// Register address (checked: <= 0x7F).
    pub reg: u8,
    /// Value to write, or `None` to read.
    pub write: Option<u32>,
    /// On the motor's socket line (an attached module,
    /// [`StepOutput::comm_line`]), not on a board driver bus.
    pub socket: bool,
}

impl DriverJob {
    /// As a [`tmc_uart::Op`].
    pub fn op(&self) -> tmc_uart::Op {
        match self.write {
            Some(value) => tmc_uart::Op::Write {
                reg: self.reg,
                value,
            },
            None => tmc_uart::Op::Read { reg: self.reg },
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingDriver {
    hdr: Header,
    job: DriverJob,
    taken: bool,
}

/// Raw sensors.
pub trait Sensors {
    /// Number of sensors.
    fn sensor_count(&self) -> u8;
    /// Read sensor `sensor`.
    fn read(&mut self, sensor: u8) -> u16;
}

/// Who the device is (reported by the stable `kiseki/identify`). Every
/// method has a default, so a board only overrides what it has.
pub trait DeviceIdentity {
    /// The MCU's unique id (STM32: the 96-bit UID), empty if the chip has
    /// none. Feeds the default [`DeviceIdentity::device_id`] and the CAN
    /// discovery key.
    fn unique_id(&self) -> &[u8] {
        &[]
    }
    /// The device id: by default derived from [`DeviceIdentity::unique_id`]
    /// (`kiseki_proto::identity::derive_device_id`), or `"unset"` without
    /// one. Boards return a build-time override (`KISEKI_DEVICE_ID`) here.
    fn device_id(&self) -> DeviceId {
        let uid = self.unique_id();
        if uid.is_empty() {
            DeviceId::new("unset").unwrap_or_default()
        } else {
            identity::derive_device_id(uid)
        }
    }
    /// Firmware version string; default the fw-core crate version.
    fn firmware_version(&self) -> FirmwareVersion {
        FirmwareVersion::new(env!("CARGO_PKG_VERSION")).unwrap_or_default()
    }
}

/// Everything a board provides.
pub trait Hal: Clock + Pins + StepOutput + Sensors + DeviceIdentity + Thermal + Probes {}
impl<T: Clock + Pins + StepOutput + Sensors + DeviceIdentity + Thermal + Probes> Hal for T {}

/// Outgoing message sink full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxFull;

/// Sink for outgoing datagrams, grant/commit style so the device encodes
/// straight into the transport's buffer (no per-message stack buffer).
pub trait Outbox {
    /// Borrow space for one datagram (at least [`MIN_LINK_MESSAGE`] bytes,
    /// which every fixed-size device message fits).
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull>;
    /// Commit the first `len` bytes of the last grant as one datagram.
    fn commit(&mut self, len: usize);
}

/// Static device configuration.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// Board hash reported at Identify (from the board file at build time).
    pub board_hash: u64,
    /// Link this image was built for, reported at Identify.
    pub link: LinkKind,
    /// Nominal tick rate.
    pub tick_rate_hz: u32,
    /// Device ticks per motion tick.
    pub motion_tick_ticks: u32,
    /// Max segment order accepted (<= 3).
    pub max_segment_order: u8,
    /// Largest datagram the board's link and receive buffer accept (header +
    /// body), reported at Identify. A property of the link: 255 for the CAN
    /// framing, larger for e.g. USB. Clamped to at least
    /// [`MIN_LINK_MESSAGE`] in the report (a smaller link cannot carry the
    /// protocol).
    pub max_message: u16,
    /// Most microsteps per motor per motion tick the board's step
    /// generator emits on time, reported at Identify
    /// (`Capabilities::max_steps_per_tick`); enforcing it is board code.
    pub max_steps_per_tick: u8,
    /// Bootloader of this image (`kiseki/system/info`); decides whether
    /// `kiseki/bootloader/enter` is accepted
    /// ([`BootloaderKind::software_entry`]).
    pub bootloader: BootloaderKind,
    /// Reset cause of this boot, read by board code (`kiseki/system/info`).
    pub reset_cause: ResetCause,
    /// Whether board code runs a hardware watchdog (`kiseki/system/info`).
    pub watchdog: bool,
}

/// Delay board code leaves between accepting `kiseki/bootloader/enter`
/// and the reset, so the reply leaves the device first (reported in
/// [`BootloaderAck::reboot_after_ms`]). PROPOSED.
pub const BOOTLOADER_REBOOT_DELAY_MS: u16 = 100;

/// Any of the three enqueue requests, normalised.
#[derive(Clone, Copy, Debug)]
struct SegReq {
    motor: u8,
    seq: u8,
    start: Option<Tick>,
    end: bool,
    segment: WireSegment,
}

#[derive(Clone, Copy, Debug, Default)]
struct Queued {
    seg: Segment,
    seq: u8,
    end: bool,
}

#[derive(Debug)]
struct Motor<const Q: usize> {
    queue: Ring<Queued, Q>,
    eval: Evaluator,
    current_seq: u8,
    current_end: bool,
    active: bool,
    /// The last queued segment closed the stream.
    closed: bool,
    next_sample: Tick,
    last_sample: Tick,
    stream_ticks: u32,
    tail_position: i128,
    expected_seq: Option<u8>,
    completed: u8,
    last_completed_seq: Option<u8>,
    /// Free slots as last reported to the host (ack or Credit).
    reported_free: u16,
    /// A Credit wake-up is due.
    credit_due: bool,
    /// Driver energised.
    enabled: bool,
    /// Tick of the last enable state change.
    enabled_since: Tick,
    /// Driver marked configured (`kiseki/driver/configured`).
    configured: bool,
    /// A register write to the driver succeeded since `configured` last
    /// changed.
    wrote: bool,
    /// Module attached to the socket line (`kiseki/driver/attach`).
    attached: Option<DriverInfo>,
}

impl<const Q: usize> Motor<Q> {
    const fn new() -> Self {
        Self {
            queue: Ring::new(),
            eval: Evaluator::new(0),
            current_seq: 0,
            current_end: false,
            active: false,
            closed: false,
            next_sample: 0,
            last_sample: 0,
            stream_ticks: 0,
            tail_position: 0,
            expected_seq: None,
            completed: 0,
            last_completed_seq: None,
            reported_free: Q as u16,
            credit_due: false,
            enabled: false,
            enabled_since: 0,
            configured: false,
            wrote: false,
            attached: None,
        }
    }

    fn stop(&mut self) {
        // Only a motor that had something to stop changes its credit state.
        if self.active || !self.queue.is_empty() {
            self.credit_due = true;
        }
        self.queue.clear();
        self.eval.stop();
        self.active = false;
        self.closed = false;
        self.tail_position = self.eval.position();
        self.expected_seq = None;
    }

    fn free(&self) -> u16 {
        Q.saturating_sub(self.queue.len()) as u16
    }

    /// After a completion: wake the host once half the queue came free
    /// since its last report.
    fn note_completion(&mut self) {
        // A quarter of the queue (was half): the host learns of free slots
        // sooner, so it keeps about 3/4 of the queue filled (PROPOSED).
        let step = (Q / 4).max(2) as u16;
        if self.free() >= self.reported_free.saturating_add(step) {
            self.credit_due = true;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SensorState {
    interval: u32,
    next: Tick,
    first: Tick,
    fill: usize,
    buf: [u16; SENSOR_BATCH_LEN],
}

/// Diagnostic counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Messages that could not be queued for sending.
    pub tx_dropped: u32,
    /// Requests that failed to decode or had unknown keys.
    pub bad_messages: u32,
}

/// The device: `M` motors, segment queue depth `Q`, `P` scheduled toggles.
#[derive(Debug)]
pub struct Device<H, const M: usize, const Q: usize, const P: usize> {
    hal: H,
    cfg: Config,
    motors: [Motor<Q>; M],
    pins: [Option<(u8, Tick)>; P],
    sensors: [SensorState; MAX_SENSORS],
    groups: [Option<Group>; MAX_GROUPS],
    fault: Option<Fault>,
    pending_faults: Ring<Fault, 4>,
    topic_seq: u8,
    counters: Counters,
    driver_job: Option<PendingDriver>,
    host: HostWatch,
    /// `kiseki/bootloader/enter` accepted: board code resets into the
    /// bootloader; every further message is dropped.
    bootloader_pending: bool,
    /// A host message with a known key arrived at least once.
    host_seen: bool,
    /// Bit `i`: input `i` configured ([`InputConfigEp`]); all clear at boot.
    inputs_configured: u32,
    thermal: ThermalCore,
    /// `SupervisorLost` (bit 0) / `MotionStalled` (bit 1) raised since the
    /// last `ClearFault`.
    liveness_raised: u8,
    probes: [ProbeState; MAX_PROBES],
    probe_job: Option<PendingProbe>,
    /// [`PROBE_BATCH_MIN_MS`] in device ticks, computed once in
    /// [`Device::new`] (the per-tick flush has no 64-bit divide).
    probe_batch_min: u32,
    /// [`Device::tick_overrun`] latched: the fault cannot be cleared until
    /// reset.
    locked_out: bool,
    /// Next [`CHORE_ROTATION`] slot of [`Device::tick`].
    rotation: u8,
    /// Fast-path hints: `false` only when the fast path itself (or a
    /// refresh) saw nothing of the kind, so that it skips the work. Every
    /// [`Device::handle`] (the only way pins, streams and groups are added)
    /// ends with [`Device::refresh_hints`], which sets each from the state.
    /// A `true` hint is never wrong (it costs only the scan).
    hint_pins: bool,
    hint_motion: bool,
    hint_groups: bool,
}

/// Host-loss watchdog state.
#[derive(Debug, Clone, Copy)]
struct HostWatch {
    timeout: HostTimeout,
    /// Tick up to which `silent` is counted.
    last: Tick,
    /// Device ticks since the last host message (64-bit: never wraps).
    silent: u64,
    /// Already acted on this silence.
    expired: bool,
    /// `timeout` in device ticks (`None`: off), computed when the timeout
    /// is set so the per-tick check has no 64-bit multiply or divide.
    limit_ticks: Option<u64>,
}

/// Host-loss timeout in device ticks (`None`: off).
fn host_limit_ticks(t: HostTimeout, tick_rate_hz: u32) -> Option<u64> {
    match t {
        HostTimeout::Millis(ms) => {
            Some(u64::from(ms).saturating_mul(u64::from(tick_rate_hz)) / 1000)
        }
        HostTimeout::Off => None,
    }
}

/// [`PROBE_BATCH_MIN_MS`] in device ticks.
fn probe_batch_min(tick_rate_hz: u32) -> u32 {
    let min = u64::from(tick_rate_hz).saturating_mul(u64::from(PROBE_BATCH_MIN_MS)) / 1000;
    u32::try_from(min).unwrap_or(u32::MAX)
}

impl<H: Hal, const M: usize, const Q: usize, const P: usize> Device<H, M, Q, P> {
    /// Create a device.
    pub fn new(hal: H, cfg: Config) -> Self {
        const {
            assert!(
                Q <= MAX_QUEUE_DEPTH as usize,
                "queue depth above MAX_QUEUE_DEPTH"
            );
            assert!(Q >= 2, "queue depth below 2 cannot stream");
            assert!(M <= 255 && P <= 255, "motor/pin-slot counts must fit u8");
            assert!(
                MAX_GROUPS <= MAX_WIRE_GROUPS,
                "group slots must fit GroupList"
            );
        }
        let boot = hal.now();
        Self {
            hal,
            cfg,
            motors: [const { Motor::new() }; M],
            pins: [None; P],
            sensors: [SensorState::default(); MAX_SENSORS],
            groups: [None; MAX_GROUPS],
            fault: None,
            pending_faults: Ring::new(),
            topic_seq: 0,
            counters: Counters::default(),
            driver_job: None,
            inputs_configured: 0,
            thermal: ThermalCore::new(boot, cfg.tick_rate_hz),
            liveness_raised: 0,
            probes: [const { ProbeState::new() }; MAX_PROBES],
            probe_job: None,
            probe_batch_min: probe_batch_min(cfg.tick_rate_hz),
            locked_out: false,
            rotation: 0,
            hint_pins: true,
            hint_motion: true,
            hint_groups: true,
            host: HostWatch {
                timeout: HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS),
                last: boot,
                silent: 0,
                expired: false,
                limit_ticks: host_limit_ticks(
                    HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS),
                    cfg.tick_rate_hz,
                ),
            },
            bootloader_pending: false,
            host_seen: false,
        }
    }

    /// `kiseki/bootloader/enter` was accepted: board code must reset into
    /// the bootloader [`BOOTLOADER_REBOOT_DELAY_MS`] after the reply was
    /// queued (outputs are already safe: motion halted, drivers released).
    pub fn bootloader_pending(&self) -> bool {
        self.bootloader_pending
    }

    /// A host is talking to the device: it sent a known message since boot
    /// and the host-loss timer has not expired since (for a status LED;
    /// with the timeout `Off` this stays true after the host left, so board
    /// code also uses its link state). A CAN device refuses an unforced
    /// node-id reset while this holds.
    pub fn host_active(&self) -> bool {
        self.host_seen && !self.host.expired
    }

    /// Accept or refuse `kiseki/bootloader/enter`. Refused without
    /// [`BOOTLOADER_MAGIC`] (nothing changes), for a bootloader
    /// that cannot be entered from the application and while any motor
    /// stream runs or is queued (the host halts first: a reboot must never
    /// be the way motion stops). Accepted: halt (pin schedule, groups),
    /// release every driver, every heater off, then board code resets.
    fn enter_bootloader(&mut self, r: BootloaderEnter) -> BootloaderResult {
        if r.magic != BOOTLOADER_MAGIC {
            return Err(BootloaderError::BadMagic);
        }
        if !self.cfg.bootloader.software_entry() {
            return Err(BootloaderError::NotSupported);
        }
        if self.motors.iter().any(|m| m.active || !m.queue.is_empty()) {
            return Err(BootloaderError::MotorsMoving);
        }
        self.halt();
        self.release_all();
        // Heaters off before the reset (the bootloader leaves the pins in
        // their reset state; the firmware forces them off once more).
        self.thermal.heaters_off(&mut self.hal);
        self.bootloader_pending = true;
        Ok(BootloaderAck {
            kind: self.cfg.bootloader,
            reboot_after_ms: BOOTLOADER_REBOOT_DELAY_MS,
        })
    }

    /// Current host-loss timeout setting.
    pub fn host_timeout(&self) -> HostTimeout {
        self.host.timeout
    }

    /// Board code: the link to the host reported a disconnect or a session
    /// change (USB port closed, DTR dropped, bus reset). Stops all motion at
    /// once (latching a `StopMotion` `HostLost` fault, `detail` 0, if a
    /// stream or pin schedule was running) and leaves the drivers enabled:
    /// the host-loss timer keeps counting from the last host message and
    /// releases them if no host speaks within the timeout.
    pub fn host_link_lost(&mut self) {
        let busy = self.motors.iter().any(|m| m.active || !m.queue.is_empty())
            || self.pins.iter().any(Option::is_some)
            || self.thermal.any_active();
        self.halt();
        // No host to refresh heater deadlines: off now.
        self.thermal.heaters_off(&mut self.hal);
        if busy {
            let tick = self.hal.now();
            self.raise(Fault {
                source: FaultSource::System,
                code: FaultCode::HostLost,
                severity: Severity::StopMotion,
                tick,
                detail: 0,
            });
        }
    }

    /// The stable identity (`kiseki/identify` reply body). State-free: for
    /// the CAN identity-by-key reply, which must not count as host traffic
    /// (it never goes through [`Device::handle`]).
    pub fn identity(&self) -> kiseki_proto::Identity {
        kiseki_proto::Identity {
            protocol_version: PROTOCOL_VERSION,
            schema_hash: SCHEMA_HASH,
            build_hash: self.cfg.board_hash,
            device_id: self.hal.device_id(),
            firmware: self.hal.firmware_version(),
        }
    }

    fn host_heard(&mut self) {
        self.host_seen = true;
        self.host.last = self.hal.now();
        self.host.silent = 0;
        self.host.expired = false;
    }

    fn set_host_timeout(&mut self, r: HostTimeoutReq) -> HostTimeoutResult {
        match r {
            Some(HostTimeout::Millis(ms))
                if !(HOST_TIMEOUT_MIN_MS..=HOST_TIMEOUT_MAX_MS).contains(&ms) =>
            {
                return Err(HostTimeoutError::OutOfRange);
            }
            Some(t) => {
                self.host.timeout = t;
                self.host.limit_ticks = host_limit_ticks(t, self.cfg.tick_rate_hz);
            }
            None => {}
        }
        Ok(self.host.timeout)
    }

    /// Host-loss watchdog: count the ticks since the last call, act once
    /// when the silence reaches the timeout.
    fn run_host_watch(&mut self, now: Tick) {
        let d = u64::from(tick_diff(now, self.host.last).max(0) as u32);
        self.host.last = now;
        self.host.silent = self.host.silent.saturating_add(d);
        let Some(limit) = self.host.limit_ticks else {
            return;
        };
        if self.host.expired || self.host.silent < limit {
            return;
        }
        self.host.expired = true;
        let busy = self
            .motors
            .iter()
            .any(|m| m.enabled || m.active || !m.queue.is_empty())
            || self.pins.iter().any(Option::is_some)
            || self.thermal.any_active();
        self.halt();
        self.thermal.heaters_off(&mut self.hal);
        if busy {
            self.raise(Fault {
                source: FaultSource::System,
                code: FaultCode::HostLost,
                severity: Severity::Shutdown,
                tick: now,
                detail: match self.host.timeout {
                    HostTimeout::Millis(ms) => ms,
                    HostTimeout::Off => 0,
                },
            });
        }
    }

    /// Board access.
    pub fn hal(&self) -> &H {
        &self.hal
    }

    /// Mutable board access.
    pub fn hal_mut(&mut self) -> &mut H {
        &mut self.hal
    }

    /// Latched fault, if any.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Diagnostic counters.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Whether `motor` has a stream: running or with queued segments.
    /// Board code uses it for the enable pin (the protocol has no
    /// motor-enable concept yet). `false` for a motor that does not exist.
    pub fn motor_busy(&self, motor: u8) -> bool {
        self.motors
            .get(usize::from(motor))
            .is_some_and(|m| m.active || !m.queue.is_empty())
    }

    /// Whether `motor`'s driver is enabled. `false` for a motor that does
    /// not exist.
    pub fn motor_enabled(&self, motor: u8) -> bool {
        self.motors
            .get(usize::from(motor))
            .is_some_and(|m| m.enabled)
    }

    /// Raise a fault detected by board code (for example a step burst the
    /// board cannot emit in one motion tick). Same handling as a fault
    /// raised inside fw-core: severity >= `StopMotion` stops all motion and
    /// latches; the `Fault` message goes out on the next `poll` or `handle`.
    pub fn raise_fault(&mut self, f: Fault) {
        self.raise(f);
    }

    /// Capabilities advertised by this device.
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            tick_rate_hz: self.cfg.tick_rate_hz,
            motion_tick_ticks: self.cfg.motion_tick_ticks,
            max_segment_order: self.cfg.max_segment_order.min(3),
            motors: M as u8,
            queue_depth: Q as u16,
            pins: self.hal.pin_count(),
            pin_schedule_depth: P as u8,
            sensors: self.hal.sensor_count().min(MAX_SENSORS as u8),
            inputs: self.hal.input_count(),
            groups: MAX_GROUPS as u8,
            max_message: self.cfg.max_message.max(MIN_LINK_MESSAGE as u16),
            max_steps_per_tick: self.cfg.max_steps_per_tick,
            unavailable_motors: self.unavailable_mask(),
        }
    }

    /// Bit i set: motor i exists but is unavailable
    /// ([`StepOutput::motor_available`]).
    fn unavailable_mask(&self) -> u8 {
        (0..M.min(8) as u8)
            .filter(|&i| !self.hal.motor_available(i))
            .fold(0u8, |a, i| a | (1u8 << i))
    }

    /// `motor` < `M` and not available.
    fn unavailable(&self, motor: u8) -> bool {
        usize::from(motor) < M && !self.hal.motor_available(motor)
    }

    // ------------------------------------------------------------ dispatch

    /// Handle one received datagram, sending the response to `out`.
    pub fn handle(&mut self, msg: &[u8], out: &mut impl Outbox) {
        self.handle_inner(msg, out);
        self.refresh_hints();
    }

    /// Set the fast-path hints from the state (see `hint_pins`).
    fn refresh_hints(&mut self) {
        self.hint_pins = self.pins.iter().any(Option::is_some);
        self.hint_motion = self.motors.iter().any(|m| m.active);
        self.hint_groups = self.groups.iter().any(Option::is_some);
    }

    /// A motor may be streaming (cheap: the fast-path hint, `true` whenever
    /// any motor is active; it can stay `true` for one tick after the last
    /// stream ended).
    pub fn motion_hint(&self) -> bool {
        self.hint_motion
    }

    fn handle_inner(&mut self, msg: &[u8], out: &mut impl Outbox) {
        let Ok((hdr, body)) = split(msg) else {
            self.counters.bad_messages = self.counters.bad_messages.saturating_add(1);
            return;
        };
        if self.bootloader_pending {
            // Going away: nothing more is accepted.
            return;
        }
        let k = &hdr.key;
        let mut known = true;
        if key_matches(k, Identify::REQ_ID) {
            let id = self.identity();
            self.reply(out, &hdr, Identify::RESP_ID, &id);
        } else if key_matches(k, Describe::REQ_ID) {
            let info = DeviceInfo {
                schema_hash: SCHEMA_HASH,
                protocol_version: PROTOCOL_VERSION,
                board_hash: self.cfg.board_hash,
                link: self.cfg.link,
                caps: self.capabilities(),
            };
            self.reply(out, &hdr, Describe::RESP_ID, &info);
        } else if key_matches(k, GetClock::REQ_ID) {
            let s = ClockSample {
                tick: self.hal.now(),
            };
            self.reply(out, &hdr, GetClock::RESP_ID, &s);
        } else if key_matches(k, ScheduleToggleEp::REQ_ID) {
            match decode::<ScheduleToggle>(body) {
                Ok(r) => {
                    let res = self.schedule_toggle(r);
                    self.reply(out, &hdr, ScheduleToggleEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, ConfigureSensor::REQ_ID) {
            match decode::<SensorConfig>(body) {
                Ok(r) => {
                    let res = self.configure_sensor(r);
                    self.reply(out, &hdr, ConfigureSensor::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, StartStream::REQ_ID) {
            match decode::<StreamStart>(body) {
                Ok(r) => {
                    let req = SegReq {
                        motor: r.motor,
                        seq: r.seq,
                        start: Some(r.start),
                        end: r.end,
                        segment: r.segment,
                    };
                    let res = self.enqueue(req);
                    self.reply(out, &hdr, StartStream::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, Enqueue::REQ_ID) || key_matches(k, EnqueueEnd::REQ_ID) {
            let end = key_matches(k, EnqueueEnd::REQ_ID);
            let resp = if end {
                EnqueueEnd::RESP_ID
            } else {
                Enqueue::RESP_ID
            };
            match decode::<EnqueueSegment>(body) {
                Ok(r) => {
                    let req = SegReq {
                        motor: r.motor,
                        seq: r.seq,
                        start: None,
                        end,
                        segment: r.segment,
                    };
                    let res = self.enqueue(req);
                    self.reply(out, &hdr, resp, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, Position::REQ_ID) {
            match decode::<GetPosition>(body) {
                Ok(r) => {
                    let res = self.position(r.motor);
                    self.reply(out, &hdr, Position::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, HaltEp::REQ_ID) {
            self.halt();
            let ack = HaltAck {
                tick: self.hal.now(),
            };
            self.reply(out, &hdr, HaltEp::RESP_ID, &ack);
        } else if key_matches(k, ClearFaultEp::REQ_ID) {
            let cleared = self.clear_fault();
            // A locked-out device's fault goes out ahead of the ack.
            self.flush_faults(out);
            let ack = ClearFaultAck {
                tick: self.hal.now(),
                cleared,
            };
            self.reply(out, &hdr, ClearFaultEp::RESP_ID, &ack);
        } else if key_matches(k, GroupStopTopic::TOPIC_ID) {
            // Topics have no reply; a bad body only counts.
            match decode::<GroupRef>(body) {
                Ok(r) => {
                    let now = self.hal.now();
                    self.stop_group(r, StopCause::StopMessage, now);
                }
                Err(_) => self.count_bad(),
            }
        } else if key_matches(k, GroupAliveTopic::TOPIC_ID) {
            match decode::<GroupRef>(body) {
                Ok(r) => self.group_alive(r),
                Err(_) => self.count_bad(),
            }
        } else if key_matches(k, GroupJoinEp::REQ_ID) {
            match decode::<GroupJoin>(body) {
                Ok(r) => {
                    let res = self.group_join(r);
                    self.reply(out, &hdr, GroupJoinEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, TriggerArmEp::REQ_ID) {
            match decode::<TriggerArm>(body) {
                Ok(r) => {
                    let res = self.trigger_arm(r);
                    self.reply(out, &hdr, TriggerArmEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, GroupListEp::REQ_ID) {
            let mut l = GroupList {
                armings: [None; MAX_WIRE_GROUPS],
            };
            for (dst, g) in l.armings.iter_mut().zip(self.groups.iter()) {
                *dst = g.map(|g| g.id);
            }
            self.reply(out, &hdr, GroupListEp::RESP_ID, &l);
        } else if key_matches(k, InputReadEp::REQ_ID) {
            let count = self.hal.input_count();
            let configured = self.inputs_configured;
            let mut levels = 0u32;
            for i in 0..count.min(32) {
                if configured & (1 << i) != 0 && self.hal.read_input(i) {
                    levels |= 1 << i;
                }
            }
            self.reply(
                out,
                &hdr,
                InputReadEp::RESP_ID,
                &InputLevels {
                    count,
                    levels,
                    configured,
                },
            );
        } else if key_matches(k, InputConfigEp::REQ_ID) {
            match decode::<InputConfig>(body) {
                Ok(r) => {
                    let res = self.configure_input(r);
                    self.reply(out, &hdr, InputConfigEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, MotorEnableEp::REQ_ID) {
            match decode::<MotorEnable>(body) {
                Ok(r) => {
                    let res = self.motor_enable(r);
                    self.reply(out, &hdr, MotorEnableEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, DriverInfoEp::REQ_ID) {
            match decode::<u8>(body) {
                Ok(motor) => {
                    let res = self.driver_info(motor);
                    self.reply(out, &hdr, DriverInfoEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, DriverRegEp::REQ_ID) {
            match decode::<DriverReg>(body) {
                Ok(r) => {
                    // Accepted jobs are answered by `finish_driver_job`.
                    if let Err(e) = self.driver_request(hdr, r) {
                        let res: DriverRegResult = Err(e);
                        self.reply(out, &hdr, DriverRegEp::RESP_ID, &res);
                    }
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, DriverAttachEp::REQ_ID) {
            match decode::<DriverAttach>(body) {
                Ok(r) => {
                    let res = self.driver_attach(r);
                    self.reply(out, &hdr, DriverAttachEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, DriverConfiguredEp::REQ_ID) {
            match decode::<DriverConfigured>(body) {
                Ok(r) => {
                    let res = self.driver_configured(r);
                    self.reply(out, &hdr, DriverConfiguredEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, GroupDisarmEp::REQ_ID) {
            match decode::<GroupRef>(body) {
                Ok(r) => {
                    let ack = self.group_disarm(r);
                    self.reply(out, &hdr, GroupDisarmEp::RESP_ID, &ack);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, ThermalInfoEp::REQ_ID) {
            let info = self.thermal.info(&self.hal, self.cfg.watchdog);
            self.reply(out, &hdr, ThermalInfoEp::RESP_ID, &info);
        } else if key_matches(k, HeaterConfigEp::REQ_ID) {
            match decode::<HeaterConfig>(body) {
                Ok(r) => {
                    let faulted = self.fault.is_some();
                    let res = self
                        .thermal
                        .configure(&self.hal, r, self.cfg.watchdog, faulted);
                    self.reply(out, &hdr, HeaterConfigEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, HeaterReleaseEp::REQ_ID) {
            match decode::<u8>(body) {
                Ok(h) => {
                    let res = self.thermal.release(&self.hal, h);
                    self.reply(out, &hdr, HeaterReleaseEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, FanConfigEp::REQ_ID) {
            match decode::<FanConfig>(body) {
                Ok(r) => {
                    // After a tick-overrun trip nothing is configured
                    // (fans included): refused at the source.
                    let res = if self.locked_out {
                        Err(kiseki_proto::ThermalError::Faulted)
                    } else {
                        self.thermal.fan_config(&self.hal, r)
                    };
                    self.reply(out, &hdr, FanConfigEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, HeaterSetTopic::TOPIC_ID) {
            match decode::<HeaterSet>(body) {
                Ok(r) => {
                    let now = self.hal.now();
                    let faulted = self.fault.is_some();
                    self.thermal.heater_set(&self.hal, r, now, faulted);
                }
                Err(_) => self.count_bad(),
            }
        } else if key_matches(k, FanSetTopic::TOPIC_ID) {
            match decode::<FanSet>(body) {
                // Ignored after a tick-overrun trip (a topic has no reply).
                Ok(r) if !self.locked_out => self.thermal.fan_set(&self.hal, r),
                Ok(_) => {}
                Err(_) => self.count_bad(),
            }
        } else if key_matches(k, HostTimeoutEp::REQ_ID) {
            match decode::<HostTimeoutReq>(body) {
                Ok(r) => {
                    let res = self.set_host_timeout(r);
                    self.reply(out, &hdr, HostTimeoutEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, BootloaderEnterEp::REQ_ID) {
            match decode::<BootloaderEnter>(body) {
                Ok(r) => {
                    let res = self.enter_bootloader(r);
                    self.reply(out, &hdr, BootloaderEnterEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, ProbeConfigEp::REQ_ID) {
            match decode::<ProbeConfig>(body) {
                Ok(r) => {
                    // Accepted jobs are answered by `finish_probe_job`.
                    if let Err(e) = self.probe_request(hdr, r) {
                        let res: ProbeConfigResult = Err(e);
                        self.reply(out, &hdr, ProbeConfigEp::RESP_ID, &res);
                    }
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, ProbeStreamEp::REQ_ID) {
            match decode::<ProbeStream>(body) {
                Ok(r) => {
                    let res = self.probe_stream(r);
                    self.reply(out, &hdr, ProbeStreamEp::RESP_ID, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, SystemInfoEp::REQ_ID) {
            let info = SystemInfo {
                bootloader: self.cfg.bootloader,
                reset_cause: self.cfg.reset_cause,
                watchdog: self.cfg.watchdog,
            };
            self.reply(out, &hdr, SystemInfoEp::RESP_ID, &info);
        } else {
            known = false;
            self.wire_error(out, &hdr, WireError::UnknownKey);
        }
        if known {
            // Any message from the host with a known key: it is alive.
            self.host_heard();
        }
        // Faults and group reports raised while handling go out right away.
        self.flush_faults(out);
        self.flush_group_reports(out);
    }

    fn count_bad(&mut self) {
        self.counters.bad_messages = self.counters.bad_messages.saturating_add(1);
    }

    fn reply<T: Serialize>(&mut self, out: &mut impl Outbox, req: &Header, key: WireKey, body: &T) {
        let hdr = Header {
            key,
            seq_no: req.seq_no,
        };
        let _ = self.send_with(out, &hdr, body);
    }

    fn wire_error(&mut self, out: &mut impl Outbox, req: &Header, e: WireError) {
        self.counters.bad_messages = self.counters.bad_messages.saturating_add(1);
        self.reply(out, req, ERROR_KEY, &e);
    }

    fn publish<T: Serialize>(&mut self, out: &mut impl Outbox, key: WireKey, body: &T) -> bool {
        let hdr = Header {
            key,
            seq_no: VarSeq::Seq1(self.topic_seq),
        };
        self.topic_seq = self.topic_seq.wrapping_add(1);
        self.send_with(out, &hdr, body)
    }

    /// Returns whether the message was handed to the outbox.
    fn send_with<T: Serialize>(&mut self, out: &mut impl Outbox, hdr: &Header, body: &T) -> bool {
        let ok = match out.grant() {
            Ok(buf) => match encode_with_header(buf, hdr, body) {
                Ok(n) => {
                    out.commit(n);
                    true
                }
                Err(_) => false,
            },
            Err(OutboxFull) => false,
        };
        if !ok {
            self.counters.tx_dropped = self.counters.tx_dropped.saturating_add(1);
        }
        ok
    }

    // ------------------------------------------------------------ handlers

    fn schedule_toggle(&mut self, r: ScheduleToggle) -> ToggleResult {
        if self.fault.is_some() {
            return Err(PinError::Faulted);
        }
        if self.socket_job_taken() {
            return Err(PinError::SocketBusy);
        }
        if r.pin >= self.hal.pin_count() {
            return Err(PinError::NoSuchPin);
        }
        if tick_diff(r.tick, self.hal.now()) < 0 {
            return Err(PinError::InPast);
        }
        let slot = self
            .pins
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(PinError::ScheduleFull)?;
        *slot = Some((r.pin, r.tick));
        Ok(())
    }

    /// The register bus behind `motor`: the board's driver, else an
    /// attached socket module; `bool` = on the socket line.
    fn bus(&self, motor: u8) -> Option<(DriverInfo, bool)> {
        if let Some(d) = self.hal.driver(motor) {
            return Some((d, false));
        }
        self.motors
            .get(usize::from(motor))
            .and_then(|m| m.attached)
            .map(|d| (d, true))
    }

    /// No motor has a stream running or queued.
    pub fn motion_idle(&self) -> bool {
        self.motors.iter().all(|m| !m.active && m.queue.is_empty())
    }

    /// Nothing on this device is timed by the motion tick: no stream
    /// running or queued, no stop group slot in use (joined, trigger armed,
    /// keepalive running, or stopped and not yet disarmed) and no pin
    /// toggle scheduled. The precondition for a socket-line job, whose
    /// software UART masks interrupts.
    pub fn socket_quiet(&self) -> bool {
        self.motion_idle()
            && self.groups.iter().all(Option::is_none)
            && self.pins.iter().all(Option::is_none)
    }

    /// A socket-line job is taken (its transaction may be running with
    /// interrupts masked): tick-timed work is refused until it finishes.
    fn socket_job_taken(&self) -> bool {
        self.driver_job.is_some_and(|p| p.taken && p.job.socket)
    }

    /// The motor has a driver bus and is not configured.
    fn gated(&self, motor: u8) -> bool {
        self.bus(motor).is_some()
            && self
                .motors
                .get(usize::from(motor))
                .is_some_and(|m| !m.configured)
    }

    /// A register write job for `motor` is pending or running.
    fn write_pending(&self, motor: u8) -> bool {
        self.driver_job
            .is_some_and(|p| p.job.motor == motor && p.job.write.is_some())
    }

    fn motor_enable(&mut self, r: MotorEnable) -> EnableResult {
        if self.unavailable(r.motor) {
            return Err(EnableError::Unavailable);
        }
        let now = self.hal.now();
        let faulted = self.fault.is_some();
        let gated = self.gated(r.motor);
        let writing = self.write_pending(r.motor);
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(EnableError::NoSuchMotor)?;
        if r.enable != m.enabled {
            if r.enable && gated {
                return Err(EnableError::NotConfigured);
            }
            if r.enable && writing {
                return Err(EnableError::DriverBusy);
            }
            if r.enable && faulted {
                return Err(EnableError::Faulted);
            }
            if !r.enable && (m.active || !m.queue.is_empty()) {
                return Err(EnableError::Busy);
            }
            m.enabled = r.enable;
            m.enabled_since = now;
            self.hal.set_enabled(r.motor, r.enable);
        }
        Ok(EnableAck {
            since: m.enabled_since,
            enabled: m.enabled,
        })
    }

    /// Release every driver (a `Shutdown` fault). Motion is already stopped.
    fn release_all(&mut self) {
        let now = self.hal.now();
        for (i, m) in self.motors.iter_mut().enumerate() {
            if m.enabled {
                m.enabled = false;
                m.enabled_since = now;
                self.hal.set_enabled(i as u8, false);
            }
        }
    }

    fn driver_info(&self, motor: u8) -> DriverInfoResult {
        if self.unavailable(motor) {
            return Err(DriverError::Unavailable);
        }
        let m = self
            .motors
            .get(usize::from(motor))
            .ok_or(DriverError::NoSuchMotor)?;
        let (mut info, _) = self.bus(motor).ok_or(DriverError::NoBus)?;
        info.configured = m.configured;
        Ok(info)
    }

    fn driver_attach(&mut self, r: DriverAttach) -> ConfiguredResult {
        if self.locked_out {
            return Err(DriverError::Faulted);
        }
        if self.unavailable(r.motor) {
            return Err(DriverError::Unavailable);
        }
        if usize::from(r.motor) >= M {
            return Err(DriverError::NoSuchMotor);
        }
        if self.hal.driver(r.motor).is_some() {
            return Err(DriverError::BoardDriver);
        }
        if !self.hal.comm_line(r.motor) {
            return Err(DriverError::NoBus);
        }
        let max = match r.kind {
            DriverKind::Tmc2209 => 3,
        };
        if r.address > max {
            return Err(DriverError::BadAddress);
        }
        if self.driver_job.is_some_and(|p| p.job.motor == r.motor) {
            return Err(DriverError::Busy);
        }
        let want = DriverInfo {
            kind: r.kind,
            address: r.address,
            configured: false,
        };
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(DriverError::NoSuchMotor)?;
        if m.attached == Some(want) {
            return Ok(());
        }
        // Never gate a motor that is already energised or moving: the
        // gate must hold from attach until "configured".
        if m.enabled || m.active || !m.queue.is_empty() {
            return Err(DriverError::MotorActive);
        }
        m.attached = Some(want);
        m.configured = false;
        m.wrote = false;
        Ok(())
    }

    /// Enabled or with a stream running or queued.
    fn motor_active(&self, motor: u8) -> bool {
        self.motors
            .get(usize::from(motor))
            .is_some_and(|m| m.enabled || m.active || !m.queue.is_empty())
    }

    fn driver_request(&mut self, hdr: Header, r: DriverReg) -> Result<(), DriverError> {
        if self.locked_out {
            return Err(DriverError::Faulted);
        }
        let driver = self.driver_info(r.motor)?;
        let socket = self.bus(r.motor).is_some_and(|(_, s)| s);
        if r.reg > 0x7F {
            return Err(DriverError::BadRegister);
        }
        if r.write.is_some() && self.motor_active(r.motor) {
            return Err(DriverError::MotorActive);
        }
        if socket && !self.motion_idle() {
            // The socket line's software UART masks interrupts for the
            // reply window: never while anything steps.
            return Err(DriverError::MotorActive);
        }
        if socket && !self.socket_quiet() {
            // ... nor while a group, trigger, keepalive or pin toggle is
            // checked by the motion tick.
            return Err(DriverError::Busy);
        }
        if self.driver_job.is_some() {
            return Err(DriverError::Busy);
        }
        self.driver_job = Some(PendingDriver {
            hdr,
            job: DriverJob {
                motor: r.motor,
                driver,
                reg: r.reg,
                write: r.write,
                socket,
            },
            taken: false,
        });
        Ok(())
    }

    /// Take the pending driver register job, if one is waiting. The job
    /// keeps the slot (further requests get `Busy`) until
    /// [`Device::finish_driver_job`]. Board code runs the bus transaction
    /// without holding the device.
    pub fn take_driver_job(&mut self) -> Option<DriverJob> {
        let p = self.driver_job.as_mut()?;
        if p.taken {
            return None;
        }
        p.taken = true;
        Some(p.job)
    }

    /// Take the pending driver job for a socket line: as
    /// [`Device::take_driver_job`], but a socket job is refused (finished
    /// with `MotorActive` if a stream runs or is queued, else `Busy`)
    /// unless [`Device::socket_quiet`] holds now. Taking under the same
    /// lock as request handling, this closes the gap between acceptance
    /// and take; once taken, [`Device::socket_job_taken`] refuses new
    /// tick-timed work, so the transaction never overlaps any.
    pub fn take_socket_job(&mut self, out: &mut impl Outbox) -> Option<DriverJob> {
        let job = self.take_driver_job()?;
        if job.socket && !self.socket_quiet() {
            let e = if self.motion_idle() {
                DriverError::Busy
            } else {
                DriverError::MotorActive
            };
            self.finish_driver_job(Err(e), out);
            return None;
        }
        Some(job)
    }

    /// Finish the taken driver job: send its reply (the value read, or for
    /// a write the value written) and free the slot. Does nothing without a
    /// taken job.
    pub fn finish_driver_job(&mut self, result: Result<u32, DriverError>, out: &mut impl Outbox) {
        let Some(p) = self.driver_job.filter(|p| p.taken) else {
            return;
        };
        self.driver_job = None;
        if result.is_ok()
            && p.job.write.is_some()
            && let Some(m) = self.motors.get_mut(usize::from(p.job.motor))
        {
            // A write starts a (re)configuration: "done" must follow.
            m.wrote = true;
            m.configured = false;
        }
        let res: DriverRegResult = result;
        self.reply(out, &p.hdr, DriverRegEp::RESP_ID, &res);
    }

    /// Drop the pending or running driver job without a reply (host
    /// session ended: a late reply must not reach the next session). A
    /// running job's later `finish_driver_job` is then ignored, and its
    /// write does not count towards configuration.
    pub fn cancel_driver_job(&mut self) {
        self.driver_job = None;
    }

    fn driver_configured(&mut self, r: DriverConfigured) -> ConfiguredResult {
        if self.locked_out {
            return Err(DriverError::Faulted);
        }
        self.driver_info(r.motor)?;
        let now = self.hal.now();
        let writing = self.write_pending(r.motor);
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(DriverError::NoSuchMotor)?;
        if m.active || !m.queue.is_empty() {
            return Err(DriverError::MotorActive);
        }
        if r.configured {
            if m.enabled {
                return Err(DriverError::MotorActive);
            }
            if writing {
                return Err(DriverError::Busy);
            }
            if !m.wrote {
                return Err(DriverError::NotWritten);
            }
            m.configured = true;
        } else {
            m.configured = false;
            if m.enabled {
                // The driver is in an unknown state: release it.
                m.enabled = false;
                m.enabled_since = now;
                self.hal.set_enabled(r.motor, false);
            }
        }
        m.wrote = false;
        Ok(())
    }

    // ------------------------------------------------------------ probe

    fn probe_count(&self) -> u8 {
        self.hal.probe_count().min(MAX_PROBES as u8)
    }

    fn probe_armed(&self, probe: u8) -> bool {
        self.groups.iter().flatten().any(|g| {
            g.trigger.is_some_and(|t| {
                matches!(t.watch, Watch::Probe { probe: p, .. } if p == probe) && t.fired.is_none()
            })
        })
    }

    fn probe_request(&mut self, hdr: Header, r: ProbeConfig) -> Result<(), ProbeError> {
        if self.locked_out {
            return Err(ProbeError::Faulted);
        }
        if r.probe >= self.probe_count() {
            return Err(ProbeError::NoSuchProbe);
        }
        probe::check(&r, (self.cfg.tick_rate_hz / 1000).max(1))?;
        if self.probe_armed(r.probe) {
            return Err(ProbeError::Armed);
        }
        if self.probe_job.is_some() {
            return Err(ProbeError::Busy);
        }
        if let Some(st) = self.probes.get_mut(usize::from(r.probe)) {
            // Not configured until the job succeeds: no stale sample of
            // an older configuration can arm a trigger.
            st.cfg = None;
            st.latest = None;
        }
        self.probe_job = Some(PendingProbe {
            seq: hdr.seq_no,
            job: ProbeJob {
                probe: r.probe,
                cfg: r,
            },
            taken: false,
        });
        Ok(())
    }

    /// Take the pending probe configuration job, if one is waiting. The
    /// slot stays busy until [`Device::finish_probe_job`]. Board code
    /// writes the registers without holding the device, and stops pushing
    /// samples for that probe until the job is finished.
    pub fn take_probe_job(&mut self) -> Option<ProbeJob> {
        let p = self.probe_job.as_mut()?;
        if p.taken {
            return None;
        }
        p.taken = true;
        Some(p.job)
    }

    /// Finish the taken probe job: on success the probe counts as
    /// configured (samples are accepted from now on); send the reply.
    pub fn finish_probe_job(&mut self, result: ProbeConfigResult, out: &mut impl Outbox) {
        let Some(p) = self.probe_job.filter(|p| p.taken) else {
            return;
        };
        self.probe_job = None;
        if let Some(st) = self.probes.get_mut(usize::from(p.job.probe)) {
            st.cfg = result.ok().map(|_| p.job.cfg);
            st.latest = None;
        }
        let hdr = Header {
            key: ProbeConfigEp::RESP_ID,
            seq_no: p.seq,
        };
        let _ = self.send_with(out, &hdr, &result);
    }

    /// Drop the pending or running probe job without a reply (host
    /// session ended).
    pub fn cancel_probe_job(&mut self) {
        self.probe_job = None;
    }

    /// The configuration probe `probe` is sampling with, if any (board
    /// code: what to poll).
    pub fn probe_config(&self, probe: u8) -> Option<ProbeConfig> {
        self.probes.get(usize::from(probe)).and_then(|s| s.cfg)
    }

    /// A new reading of probe `probe` (a conversion, or the error that
    /// came instead), read at device tick `read_tick`. Ignored while the
    /// probe is not configured. Constant work: call it under the device
    /// lock right after the bus transaction.
    pub fn probe_sample(&mut self, probe: u8, read_tick: Tick, reading: ProbeReading) {
        let Some(st) = self.probes.get_mut(usize::from(probe)) else {
            return;
        };
        let Some(cfg) = st.cfg else {
            return;
        };
        st.push(ProbeSample {
            tick: read_tick.wrapping_sub(cfg.sample_offset_ticks),
            reading,
        });
    }

    fn probe_stream(&mut self, r: ProbeStream) -> ProbeStreamResult {
        if self.locked_out {
            return Err(ProbeError::Faulted);
        }
        if r.probe >= self.probe_count() {
            return Err(ProbeError::NoSuchProbe);
        }
        let st = self
            .probes
            .get_mut(usize::from(r.probe))
            .ok_or(ProbeError::NoSuchProbe)?;
        st.decimate = r.decimate;
        st.dec_count = 0;
        st.fill = 0;
        st.dropped = 0;
        Ok(())
    }

    fn flush_probe_batches(&mut self, now: Tick, out: &mut impl Outbox) {
        let min = self.probe_batch_min;
        for i in 0..MAX_PROBES {
            // Checked by reference first: no copy of the sample buffer on
            // the common path (batch not full).
            if !self
                .probes
                .get(i)
                .is_some_and(|st| usize::from(st.fill) >= PROBE_BATCH_LEN)
            {
                continue;
            }
            let Some(st) = self.probes.get(i).copied() else {
                continue;
            };
            if let Some(last) = st.last_batch
                && tick_diff(now, last) >= 0
                && (tick_diff(now, last) as u32) < min
            {
                continue;
            }
            let b = ProbeBatch {
                probe: i as u8,
                dropped: st.dropped,
                count: st.fill,
                samples: st.buf,
            };
            if self.publish(out, ProbeTopic::TOPIC_ID, &b)
                && let Some(st) = self.probes.get_mut(i)
            {
                st.fill = 0;
                st.dropped = 0;
                st.last_batch = Some(now);
            }
        }
    }

    fn configure_sensor(&mut self, r: SensorConfig) -> SensorResult {
        if self.locked_out {
            return Err(SensorError::Faulted);
        }
        let n = usize::from(self.hal.sensor_count()).min(MAX_SENSORS);
        let s = self
            .sensors
            .get_mut(usize::from(r.sensor))
            .filter(|_| usize::from(r.sensor) < n);
        let s = s.ok_or(SensorError::NoSuchSensor)?;
        // One read per sensors slot (every `chore_spacing(Sensors)` motion
        // ticks): a shorter interval would need several reads per slot,
        // microseconds apart, labelled as evenly spaced samples. Refused.
        let min_ticks = chore_spacing(Chore::Sensors).saturating_mul(self.cfg.motion_tick_ticks);
        if r.interval_ticks != 0 && r.interval_ticks < min_ticks {
            return Err(SensorError::IntervalTooShort { min_ticks });
        }
        let now = self.hal.now();
        *s = SensorState {
            interval: r.interval_ticks,
            next: now,
            first: now,
            ..SensorState::default()
        };
        Ok(())
    }

    fn enqueue(&mut self, r: SegReq) -> EnqueueResult {
        if self.fault.is_some() {
            return Err(EnqueueError::Faulted);
        }
        if self.unavailable(r.motor) {
            return Err(EnqueueError::Unavailable);
        }
        if r.start.is_some() && self.socket_job_taken() {
            return Err(EnqueueError::SocketBusy);
        }
        self.group_gate(r.motor, r.start.is_some())?;
        let gated = self.gated(r.motor);
        let now = self.hal.now();
        let max_order = self.cfg.max_segment_order;
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(EnqueueError::NoSuchMotor)?;
        let idle = !m.active && m.queue.is_empty();
        // A start segment on an idle motor (re)sets the sequence, whatever
        // ended the previous stream (clean stop, halt, clear-fault).
        let restart = idle && r.start.is_some();
        // A start on a busy motor is a plain rejection: it never touches the
        // running stream or latches a fault, whatever its sequence number.
        if r.start.is_some() && !idle {
            return Err(EnqueueError::BadStart);
        }
        if r.start.is_some() && gated {
            return Err(EnqueueError::DriverUnconfigured);
        }
        if r.start.is_some() && !m.enabled {
            return Err(EnqueueError::MotorDisabled);
        }
        if let Some(exp) = m.expected_seq
            && !restart
            && r.seq != exp
        {
            let f = Fault {
                source: FaultSource::Motor(r.motor),
                code: FaultCode::SequenceGap,
                severity: Severity::StopMotion,
                tick: now,
                detail: (u32::from(exp) << 16) | u32::from(r.seq),
            };
            self.raise(f);
            return Err(EnqueueError::SequenceGap {
                expected: exp,
                got: r.seq,
            });
        }
        if m.queue.is_full() {
            return Err(EnqueueError::QueueFull);
        }
        let seg = Segment {
            duration: r.segment.duration,
            d1: r.segment.d1,
            d2: r.segment.d2,
            d3: r.segment.d3,
        };
        if seg.order() > max_order || validate(m.tail_position, &seg).is_err() {
            return Err(EnqueueError::BadSegment);
        }
        let start = r.start;
        match (idle, start) {
            (true, Some(t)) => {
                if tick_diff(t, now) < 0 {
                    return Err(EnqueueError::StartInPast);
                }
            }
            (false, None) if !m.closed => {}
            _ => return Err(EnqueueError::BadStart),
        }
        let end = end_state(m.tail_position, &seg).map_err(|_| EnqueueError::BadSegment)?;
        let is_end = r.end;
        if is_end && !ends_at_rest(&end) {
            return Err(EnqueueError::EndNotAtRest);
        }
        let q = Queued {
            seg,
            seq: r.seq,
            end: is_end,
        };
        if m.queue.push(q).is_err() {
            return Err(EnqueueError::QueueFull);
        }
        if let (true, Some(t)) = (idle, start) {
            m.active = true;
            m.next_sample = t;
            m.last_sample = t;
            m.stream_ticks = 0;
        }
        m.closed = is_end;
        m.tail_position = end.position;
        m.expected_seq = Some(r.seq.wrapping_add(1));
        m.reported_free = m.free();
        Ok(EnqueueAck {
            free: m.free(),
            completed: m.completed,
        })
    }

    fn position(&self, motor: u8) -> PositionResult {
        if self.unavailable(motor) {
            return Err(MotorError::Unavailable);
        }
        let m = self
            .motors
            .get(usize::from(motor))
            .ok_or(MotorError::NoSuchMotor)?;
        Ok(PositionReport {
            motor,
            tick: if m.active {
                m.last_sample
            } else {
                self.hal.now()
            },
            stream_ticks: m.stream_ticks,
            last_completed_seq: m.last_completed_seq,
            position: m.eval.position(),
            moving: m.active,
            enabled: m.enabled,
        })
    }

    /// Immediate halt: discard queues and scheduled toggles, and disarm
    /// every stop group and trigger. A latched fault stays latched (see
    /// [`Device::clear_fault`]).
    pub fn halt(&mut self) {
        for m in &mut self.motors {
            m.stop();
        }
        self.pins = [None; P];
        self.groups = [None; MAX_GROUPS];
    }

    // ------------------------------------------------------------ stop groups

    /// Largest tick parameter: wrapping tick arithmetic compares signed
    /// 32-bit differences.
    const MAX_PARAM_TICKS: u32 = i32::MAX as u32;

    /// Slot for arming `id`: the slot holding that group id (another seq
    /// there is `GroupBusy`), else a free slot.
    fn group_slot(&mut self, id: GroupRef) -> Result<&mut Group, GroupError> {
        let idx = match self
            .groups
            .iter()
            .position(|g| g.is_some_and(|g| g.id.group == id.group))
        {
            Some(i) => i,
            None => self
                .groups
                .iter()
                .position(Option::is_none)
                .ok_or(GroupError::NoSlot)?,
        };
        let slot = self.groups.get_mut(idx).ok_or(GroupError::NoSlot)?;
        match slot {
            Some(g) if g.id != id => return Err(GroupError::GroupBusy),
            Some(_) => {}
            None => *slot = Some(Group::new(id)),
        }
        slot.as_mut().ok_or(GroupError::NoSlot)
    }

    fn group_join(&mut self, r: GroupJoin) -> JoinResult {
        if self.fault.is_some() {
            return Err(GroupError::Faulted);
        }
        if self.socket_job_taken() {
            return Err(GroupError::SocketBusy);
        }
        let all: u8 = if M >= 8 {
            u8::MAX
        } else {
            (1u8 << M).wrapping_sub(1)
        };
        if r.motors == 0 || r.motors & !all != 0 {
            return Err(GroupError::NoSuchMotor);
        }
        if r.motors & self.unavailable_mask() != 0 {
            return Err(GroupError::Unavailable);
        }
        if r.keepalive_ticks > Self::MAX_PARAM_TICKS {
            return Err(GroupError::BadParameter);
        }
        // Any other arming holding one of these motors, stopped or not.
        let other = self
            .groups
            .iter()
            .flatten()
            .any(|g| g.id.group != r.group.group && g.motors & r.motors != 0);
        if other {
            return Err(GroupError::MotorInOtherGroup);
        }
        let busy =
            self.motors.iter().enumerate().any(|(i, m)| {
                i < 8 && r.motors & (1u8 << i) != 0 && (m.active || !m.queue.is_empty())
            });
        if busy {
            return Err(GroupError::MotorBusy);
        }
        if (0..M.min(8)).any(|i| r.motors & (1u8 << i) != 0 && self.gated(i as u8)) {
            return Err(GroupError::NotConfigured);
        }
        let g = self.group_slot(r.group)?;
        // A join is a fresh arming of these motors: a leftover stopped or
        // fired state of the same (group, seq) is cleared.
        if g.stopped.is_some() || g.trigger.is_some_and(|t| t.fired.is_some()) {
            *g = Group::new(r.group);
        } else if g.motors != 0 || g.alive_seen {
            // A live arming already has members: a second join could change
            // the keepalive of moving motors. One join per device per arming.
            return Err(GroupError::AlreadyJoined);
        }
        g.motors |= r.motors;
        g.keepalive_ticks = r.keepalive_ticks;
        g.alive_seen = false;
        Ok(())
    }

    fn input_configured(&self, input: u8) -> bool {
        input < 32 && self.inputs_configured & (1u32 << input) != 0
    }

    fn configure_input(&mut self, r: InputConfig) -> InputConfigResult {
        if self.locked_out {
            return Err(InputConfigError::Faulted);
        }
        if r.input >= self.hal.input_count() || r.input >= 32 {
            return Err(InputConfigError::NoSuchInput);
        }
        let armed = self.groups.iter().flatten().any(|g| {
            g.trigger.is_some_and(|t| {
                matches!(t.watch, Watch::Digital { input, .. } if input == r.input)
                    && t.fired.is_none()
            })
        });
        if armed {
            return Err(InputConfigError::Armed);
        }
        if !self.hal.configure_input(r.input, r.pull) {
            return Err(InputConfigError::Unavailable);
        }
        let bit = 1u32 << r.input;
        match r.pull {
            Some(_) => self.inputs_configured |= bit,
            None => self.inputs_configured &= !bit,
        }
        Ok(r.pull)
    }

    fn trigger_arm(&mut self, r: TriggerArm) -> ArmResult {
        if self.fault.is_some() {
            return Err(GroupError::Faulted);
        }
        if self.socket_job_taken() {
            return Err(GroupError::SocketBusy);
        }
        let min_alive = (self.cfg.tick_rate_hz / 1000).max(1);
        if r.alive_ticks > Self::MAX_PARAM_TICKS || (r.alive_ticks > 0 && r.alive_ticks < min_alive)
        {
            return Err(GroupError::BadParameter);
        }
        let now = self.hal.now();
        let watch = match r.condition {
            TriggerCondition::Digital {
                input,
                level,
                min_ticks,
            } => {
                if input >= self.hal.input_count() {
                    return Err(GroupError::NoSuchInput);
                }
                if !self.input_configured(input) {
                    return Err(GroupError::InputNotConfigured);
                }
                if min_ticks > Self::MAX_PARAM_TICKS {
                    return Err(GroupError::BadParameter);
                }
                if self.hal.read_input(input) == level {
                    return Err(GroupError::AlreadyTriggered);
                }
                Watch::Digital {
                    input,
                    level,
                    min_ticks,
                }
            }
            TriggerCondition::Probe {
                probe,
                above,
                threshold,
                count,
            } => {
                if probe >= self.probe_count() {
                    return Err(GroupError::NoSuchInput);
                }
                if count == 0 || count > PROBE_MAX_COUNT || threshold >= 1 << 28 {
                    return Err(GroupError::BadParameter);
                }
                let st = self
                    .probes
                    .get(usize::from(probe))
                    .ok_or(GroupError::NoSuchInput)?;
                let cfg = st.cfg.ok_or(GroupError::ProbeNotReady)?;
                // A fresh, error-free sample is required: a stale or
                // failing probe must never be armed. A tolerated "far"
                // reading (`ProbeReading::Far`) is fresh and below any
                // threshold (the coil is far from metal).
                let s = st.latest.ok_or(GroupError::ProbeNotReady)?;
                let v = match s.reading {
                    ProbeReading::Far(_) => None,
                    r => Some(r.value().ok_or(GroupError::ProbeNotReady)?),
                };
                let age = tick_diff(now, s.tick);
                if age < 0 || age as u32 > cfg.stale_ticks {
                    return Err(GroupError::ProbeNotReady);
                }
                if v.is_some_and(|v| probe_past(v, above, threshold)) {
                    return Err(GroupError::AlreadyTriggered);
                }
                Watch::Probe {
                    probe,
                    above,
                    threshold,
                    count,
                    run: 0,
                    seen: st.seq,
                }
            }
        };
        let g = self.group_slot(r.group)?;
        if g.stopped.is_some() || g.trigger.is_some_and(|t| t.fired.is_some()) {
            // Leftover of an earlier use of this (group, seq): only the
            // motors, if any, are kept for a fresh join.
            return Err(GroupError::GroupBusy);
        }
        if g.trigger.is_some() {
            return Err(GroupError::AlreadyArmed);
        }
        g.trigger = Some(Trigger {
            watch,
            since: None,
            alive_ticks: r.alive_ticks,
            next_alive: now,
            fired: None,
        });
        Ok(ArmAck { tick: now })
    }

    /// Disarm. Member motors that still have motion (the group neither
    /// fired nor stopped) are stopped first: disarm-while-moving is a stop,
    /// so a host that gives up on a move can never leave it running.
    fn group_disarm(&mut self, r: GroupRef) -> DisarmAck {
        let now = self.hal.now();
        let Some(idx) = self
            .groups
            .iter()
            .position(|g| g.is_some_and(|g| g.id == r))
        else {
            return DisarmAck {
                triggered: None,
                stopped: None,
            };
        };
        let Some(mut g) = self.groups.get_mut(idx).and_then(Option::take) else {
            return DisarmAck {
                triggered: None,
                stopped: None,
            };
        };
        if g.stopped.is_none() && g.motors != 0 {
            let mut any = false;
            for (i, m) in self.motors.iter_mut().enumerate() {
                if i < 8 && g.motors & (1u8 << i) != 0 && (m.active || !m.queue.is_empty()) {
                    m.stop();
                    any = true;
                }
            }
            if any {
                g.stopped = Some((now, StopCause::Disarm));
            }
        }
        DisarmAck {
            triggered: g.trigger.and_then(|t| t.fired),
            stopped: g.stopped,
        }
    }

    fn group_alive(&mut self, r: GroupRef) {
        let now = self.hal.now();
        for g in self.groups.iter_mut().flatten() {
            if g.id == r && g.keepalive_ticks > 0 && g.stopped.is_none() {
                g.alive_seen = true;
                g.deadline = now.wrapping_add(g.keepalive_ticks);
            }
        }
    }

    /// Group check for an enqueue on `motor`.
    fn group_gate(&self, motor: u8, start: bool) -> Result<(), EnqueueError> {
        if motor >= 8 {
            return Ok(());
        }
        let bit = 1u8 << motor;
        for g in self.groups.iter().flatten() {
            if g.motors & bit == 0 {
                continue;
            }
            if g.stopped.is_some() {
                return Err(EnqueueError::GroupStopped);
            }
            let armed = if g.keepalive_ticks > 0 {
                g.alive_seen
            } else {
                g.trigger.is_some()
            };
            if start && !armed {
                return Err(EnqueueError::GroupNotArmed);
            }
        }
        Ok(())
    }

    /// Stop the member motors of arming `r` now, once. Repeats and stops for
    /// any other (group, seq) are ignored. All member motors stop in this
    /// call, so within the same motion tick.
    fn stop_group(&mut self, r: GroupRef, cause: StopCause, now: Tick) {
        let Some(g) = self
            .groups
            .iter_mut()
            .flatten()
            .find(|g| g.id == r && g.motors != 0)
        else {
            return;
        };
        if g.stopped.is_some() {
            return;
        }
        g.stopped = Some((now, cause));
        g.report_stopped = true;
        let mask = g.motors;
        for (i, m) in self.motors.iter_mut().enumerate() {
            if i < 8 && mask & (1u8 << i) != 0 {
                m.stop();
            }
        }
    }

    /// Trigger and keepalive checks. Runs right after the motion samples due
    /// at `now`, so a local trigger stops its motors before the next sample.
    /// Constant work: one input read per armed trigger, no allocation. On a
    /// chip this belongs in the motion-tick interrupt.
    fn run_groups(&mut self, now: Tick) {
        self.hint_groups = self.groups.iter().any(Option::is_some);
        for i in 0..MAX_GROUPS {
            // Empty slots cost no struct copy.
            if !matches!(self.groups.get(i), Some(Some(_))) {
                continue;
            }
            let Some(Some(mut g)) = self.groups.get(i).copied() else {
                continue;
            };
            let mut stop = None;
            let mut probe_fault = None;
            if let Some(t) = g.trigger.as_mut() {
                if t.fired.is_none() {
                    match &mut t.watch {
                        Watch::Digital {
                            input,
                            level,
                            min_ticks,
                        } => {
                            if self.hal.read_input(*input) == *level {
                                let since = *t.since.get_or_insert(now);
                                if tick_diff(now, since) >= 0
                                    && tick_diff(now, since) as u32 >= *min_ticks
                                {
                                    t.fired = Some(since);
                                    g.report_triggered = true;
                                    stop = Some(StopCause::LocalTrigger);
                                }
                            } else {
                                t.since = None;
                            }
                        }
                        Watch::Probe {
                            probe,
                            above,
                            threshold,
                            count,
                            run,
                            seen,
                        } => match probe_check(
                            self.probes.get(usize::from(*probe)),
                            now,
                            *above,
                            *threshold,
                            seen,
                        ) {
                            ProbeCheck::Nothing => {}
                            ProbeCheck::Below => {
                                *run = 0;
                                t.since = None;
                            }
                            ProbeCheck::Past(tick) => {
                                let since = *t.since.get_or_insert(tick);
                                *run = run.saturating_add(1);
                                if *run >= *count {
                                    t.fired = Some(since);
                                    g.report_triggered = true;
                                    stop = Some(StopCause::LocalTrigger);
                                }
                            }
                            ProbeCheck::Fault(code, detail) => {
                                stop = Some(StopCause::ProbeFault);
                                probe_fault = Some((*probe, code, detail));
                            }
                        },
                    }
                }
                if t.alive_ticks > 0 && tick_diff(now, t.next_alive) >= 0 {
                    // Before firing: "still armed". After firing the alive
                    // stops and the Triggered report is repeated instead,
                    // so nothing from a fired group can keep a motor going
                    // and a lost stop is retried at the same rate.
                    if t.fired.is_some() {
                        g.report_triggered = true;
                    } else {
                        g.alive_due = true;
                    }
                    t.next_alive = t.next_alive.wrapping_add(t.alive_ticks);
                    if tick_diff(now, t.next_alive) >= 0 {
                        // Fell behind (e.g. long stall): do not burst.
                        t.next_alive = now.wrapping_add(t.alive_ticks);
                    }
                }
            }
            // A real trigger in the same tick wins over the keepalive.
            let expired = stop.is_none()
                && g.keepalive_ticks > 0
                && g.alive_seen
                && g.stopped.is_none()
                && g.motors != 0
                && tick_diff(now, g.deadline) > 0;
            if expired {
                stop = Some(StopCause::KeepaliveLost);
            }
            if let Some(slot) = self.groups.get_mut(i) {
                *slot = Some(g);
            }
            if let Some(cause) = stop {
                self.stop_group(g.id, cause, now);
            }
            if let Some((probe, code, detail)) = probe_fault {
                // Disarm the trigger (one fault per arming); the latched
                // fault stops every motor of this device.
                if let Some(Some(slot)) = self.groups.get_mut(i)
                    && let Some(t) = slot.trigger.as_mut()
                {
                    t.fired = None;
                    slot.trigger = None;
                }
                self.raise(Fault {
                    source: FaultSource::Probe(probe),
                    code,
                    severity: Severity::StopMotion,
                    tick: now,
                    detail,
                });
            }
            if expired {
                self.raise(Fault {
                    source: FaultSource::Group(g.id.group),
                    code: FaultCode::KeepaliveLost,
                    severity: Severity::StopMotion,
                    tick: now,
                    detail: u32::from(g.id.seq),
                });
            }
        }
    }

    fn flush_group_reports(&mut self, out: &mut impl Outbox) {
        for i in 0..MAX_GROUPS {
            // Nothing to report: no struct copy and write-back.
            if !matches!(self.groups.get(i), Some(Some(g))
                if g.report_triggered || g.report_stopped || g.alive_due)
            {
                continue;
            }
            let Some(Some(g)) = self.groups.get(i).copied() else {
                continue;
            };
            let mut g2 = g;
            if g.report_triggered
                && let Some(tick) = g.trigger.and_then(|t| t.fired)
            {
                let m = Triggered { group: g.id, tick };
                // Retried on the next poll if the outbox is full.
                if self.publish(out, TriggeredTopic::TOPIC_ID, &m) {
                    g2.report_triggered = false;
                }
            }
            if g.report_stopped
                && let Some((tick, cause)) = g.stopped
            {
                let m = GroupStopped {
                    group: g.id,
                    tick,
                    cause,
                };
                if self.publish(out, GroupStoppedTopic::TOPIC_ID, &m) {
                    g2.report_stopped = false;
                }
            }
            if g.alive_due && self.publish(out, TriggerAliveTopic::TOPIC_ID, &g.id) {
                g2.alive_due = false;
            }
            if let Some(slot) = self.groups.get_mut(i) {
                *slot = Some(g2);
            }
        }
    }

    /// Clear the latched fault (re-arm), returning it. Motion is already
    /// stopped while a fault is latched.
    pub fn clear_fault(&mut self) -> Option<Fault> {
        // Clears the fault and the liveness bits together: `liveness_fault`
        // skips `heaters_off` while one is latched, which is safe only
        // because nothing clears `fault` without the bits.
        if self.locked_out {
            // `tick_overrun`/`lock_out`: latched until reset; sent again
            // so a host that missed it (boot-time lock-out) learns why.
            if let Some(f) = self.fault
                && self.pending_faults.push(f).is_err()
            {
                self.counters.tx_dropped = self.counters.tx_dropped.saturating_add(1);
            }
            return None;
        }
        self.liveness_raised = 0;
        self.fault.take()
    }

    /// Board code: the motion interrupt overran its budget
    /// ([`FaultCode::TickOverrun`], `detail` = the cost in device ticks).
    /// Everything stops at once as for any `Shutdown` fault (motion and pin
    /// schedule halted, every driver released, every heater off and
    /// disarmed), the fault replaces whatever was latched (it is the root
    /// cause) and it can never be cleared: `ClearFault` answers `None`
    /// until reset, so motion, enables and heating stay refused, and so do
    /// fan configuration (`fan/set` is ignored), driver attach, register
    /// and configured requests, probe configuration and streams, and sensor
    /// configuration and input configuration (`Faulted`). Requests
    /// that only read (identify, describe, clock, position) and
    /// `kiseki/bootloader/enter` still work. Board code then stops calling
    /// [`Device::poll`].
    pub fn tick_overrun(&mut self, cost: u32) {
        let f = Fault {
            source: FaultSource::System,
            code: FaultCode::TickOverrun,
            severity: Severity::Shutdown,
            tick: self.hal.now(),
            detail: cost,
        };
        self.lock_out(f);
    }

    /// Board code: latch `f` with the same lock-out as
    /// [`Device::tick_overrun`] (raised at once, replaces any latched
    /// fault, never cleared until reset, motion, enables, heating and
    /// configuration refused; reads and `kiseki/bootloader/enter` still
    /// work). Unlike a tick overrun, board code keeps calling
    /// [`Device::poll`]. For faults found by board checks
    /// ([`FaultCode::InterruptPriority`]).
    pub fn lock_out(&mut self, f: Fault) {
        self.raise(f);
        self.fault = Some(f);
        self.locked_out = true;
    }

    /// [`Device::tick_overrun`] latched (until reset).
    pub fn locked_out(&self) -> bool {
        self.locked_out
    }

    fn raise(&mut self, f: Fault) {
        if f.severity >= Severity::StopMotion {
            for m in &mut self.motors {
                m.stop();
            }
            self.pins = [None; P];
            // Any latched fault: every heater off.
            self.thermal.heaters_off(&mut self.hal);
            if self.fault.is_none() {
                self.fault = Some(f);
            }
        }
        if f.severity >= Severity::Shutdown {
            self.release_all();
        }
        if self.pending_faults.push(f).is_err() {
            self.counters.tx_dropped = self.counters.tx_dropped.saturating_add(1);
        }
    }

    fn flush_faults(&mut self, out: &mut impl Outbox) {
        while let Some(f) = self.pending_faults.pop() {
            let _ = self.publish(out, FaultTopic::TOPIC_ID, &f);
        }
    }

    // ------------------------------------------------------------ poll

    /// Run everything that is due at the current tick: the fast path and
    /// every housekeeping item. For callers that poll rarely or irregularly
    /// (unit tests); a board's motion interrupt calls [`Device::tick`].
    pub fn poll(&mut self, out: &mut impl Outbox) {
        self.refresh_hints();
        let now = self.fast_path(out);
        for c in [
            Chore::HostWatch,
            Chore::Thermal,
            Chore::Sensors,
            Chore::ProbeFlush,
            Chore::Credits,
        ] {
            self.housekeeping(c, now, out);
        }
        // A fault raised by a chore goes out in this call, as before.
        self.flush_faults(out);
        self.hal.mark(TickPhase::Chore);
    }

    /// One motion tick (board code: once per motion interrupt). The fast
    /// path every time: scheduled pins, motion samples and step output,
    /// trigger and keepalive checks (the probe trigger included), then
    /// the urgent reports (`Triggered`, `GroupStopped`, `TriggerAlive`,
    /// faults). Then exactly one housekeeping item, the next of
    /// [`CHORE_ROTATION`], which is returned ([`Chore::Board`]: board code
    /// runs its own). A fault a chore raises goes out on the next tick's
    /// fast path (one tick later).
    ///
    /// The two halves are separate entry points ([`Device::fast_path`],
    /// [`Device::next_chore`] + [`Device::housekeeping`]) so that a board
    /// can later run housekeeping in another context; today both run in
    /// the motion interrupt, in this order.
    pub fn tick(&mut self, out: &mut impl Outbox) -> Chore {
        let now = self.fast_path(out);
        let c = self.next_chore();
        self.housekeeping(c, now, out);
        self.hal.mark(TickPhase::Chore);
        c
    }

    /// The next item of [`CHORE_ROTATION`] (advances the rotation).
    pub fn next_chore(&mut self) -> Chore {
        // 8 slots: a mask, no divide.
        const _: () = assert!(CHORE_ROTATION.len() == 8);
        let slot = self.rotation & 7;
        self.rotation = slot.wrapping_add(1) & 7;
        CHORE_ROTATION
            .get(usize::from(slot))
            .copied()
            .unwrap_or(Chore::Board)
    }

    /// The fast path of [`Device::tick`]: pins, motion, triggers, urgent
    /// reports. Returns `now`, the tick the samples were taken at.
    pub fn fast_path(&mut self, out: &mut impl Outbox) -> Tick {
        // Test builds: a cleared hint must mean the state is empty. A future
        // public mutator that adds pins, streams or groups outside `handle`
        // without refreshing the hints is caught here (review ksk-2v2n 8).
        #[cfg(test)]
        {
            assert!(self.hint_pins || self.pins.iter().all(Option::is_none));
            assert!(self.hint_motion || self.motors.iter().all(|m| !m.active));
            assert!(self.hint_groups || self.groups.iter().all(Option::is_none));
        }
        let now = self.hal.now();
        if self.hint_pins {
            self.run_pins(now);
        }
        self.hal.mark(TickPhase::Pins);
        if self.hint_motion {
            self.run_motion(now);
        }
        self.hal.mark(TickPhase::Motion);
        if self.hint_groups {
            self.run_groups(now);
            // Group reports first: a Triggered is the most urgent message.
            self.flush_group_reports(out);
        }
        self.hal.mark(TickPhase::Groups);
        self.flush_faults(out);
        self.hal.mark(TickPhase::Reports);
        now
    }

    /// Run housekeeping item `c` for `now` ([`Chore::Board`]: nothing).
    pub fn housekeeping(&mut self, c: Chore, now: Tick, out: &mut impl Outbox) {
        match c {
            Chore::Thermal => self.run_thermal(now, out),
            Chore::Credits => self.flush_credits(out),
            Chore::HostWatch => self.run_host_watch(now),
            Chore::Sensors => self.run_sensors(now, out),
            Chore::ProbeFlush => self.flush_probe_batches(now, out),
            Chore::Board => {}
        }
    }

    fn flush_credits(&mut self, out: &mut impl Outbox) {
        for i in 0..M {
            let Some(m) = self.motors.get_mut(i) else {
                continue;
            };
            if m.credit_due {
                let c = Credit {
                    motor: i as u8,
                    free: m.free(),
                    completed: m.completed,
                };
                // Only a Credit that went out counts as reported; otherwise
                // it is retried at the next credits slot.
                if self.publish(out, CreditTopic::TOPIC_ID, &c)
                    && let Some(m) = self.motors.get_mut(i)
                {
                    m.credit_due = false;
                    m.reported_free = c.free;
                }
            }
        }
    }

    fn run_pins(&mut self, now: Tick) {
        let mut left = false;
        for slot in &mut self.pins {
            if let Some((pin, t)) = *slot {
                if tick_diff(now, t) >= 0 {
                    self.hal.toggle(pin);
                    *slot = None;
                } else {
                    left = true;
                }
            }
        }
        self.hint_pins = left;
    }

    fn run_motion(&mut self, now: Tick) {
        let mt = self.cfg.motion_tick_ticks.max(1);
        let mut live = false;
        for i in 0..M {
            let mut fault = None;
            if let Some(m) = self.motors.get_mut(i) {
                while m.active && tick_diff(now, m.next_sample) >= 0 {
                    if m.eval.is_idle() {
                        let Some(q) = m.queue.pop() else {
                            // Unreachable by construction (we stop or fault at
                            // segment end), kept as a defensive stop.
                            m.active = false;
                            break;
                        };
                        if m.eval.load(&q.seg).is_err() {
                            // Cannot happen: validated at enqueue from tail.
                            m.active = false;
                            break;
                        }
                        m.current_seq = q.seq;
                        m.current_end = q.end;
                    }
                    let Some(s) = m.eval.tick() else { break };
                    if s.steps != 0 {
                        self.hal.step(i as u8, s.steps);
                    }
                    m.last_sample = m.next_sample;
                    m.next_sample = m.next_sample.wrapping_add(mt);
                    m.stream_ticks = m.stream_ticks.wrapping_add(1);
                    if s.segment_done {
                        m.completed = m.completed.wrapping_add(1);
                        m.last_completed_seq = Some(m.current_seq);
                        m.note_completion();
                        if m.queue.is_empty() {
                            // Clean stop only after a segment flagged End
                            // (which enqueue checked ends at rest); anything
                            // else running dry is an underrun.
                            if !m.current_end {
                                fault = Some(Fault {
                                    source: FaultSource::Motor(i as u8),
                                    code: FaultCode::QueueUnderrun,
                                    severity: Severity::StopMotion,
                                    tick: m.last_sample,
                                    detail: u32::from(m.current_seq),
                                });
                            }
                            m.active = false;
                            m.closed = false;
                            m.credit_due = true;
                            // Drops the residual (<= END_D1_TOLERANCE)
                            // velocity of an end segment; position stays.
                            m.eval.stop();
                            break;
                        }
                    }
                }
            }
            if self.motors.get(i).is_some_and(|m| m.active) {
                live = true;
            }
            if let Some(f) = fault {
                self.raise(f);
            }
        }
        self.hal.flush_steps();
        // A fault raised above stops every motor: `live` may be stale
        // `true` for one tick, never stale `false`.
        self.hint_motion = live;
    }

    fn run_thermal(&mut self, now: Tick, out: &mut impl Outbox) {
        // Every output off and no ADC sample due (the common case, and
        // always with nothing configured): nothing to do. Deadlines only
        // exist for a heater that drives, and level re-assertion happens at
        // the samples, so this skips no safety work.
        if self.thermal.idle(now) {
            return;
        }
        let want_report = self.hal.adc_count() > 0 && self.host_active();
        let mut faults = [None; MAX_WIRE_HEATERS + 1];
        let report = self
            .thermal
            .run(&mut self.hal, now, want_report, &mut faults);
        for (heater, code, detail) in faults.into_iter().flatten() {
            let severity = if code == FaultCode::HeaterDeadline {
                Severity::Warning
            } else {
                Severity::StopMotion
            };
            if code == FaultCode::OverTemp {
                // The heater may be stuck on: cut power by other means too
                // (again on every report while it persists).
                self.hal.power_cutoff();
            }
            if severity >= Severity::StopMotion && self.fault.is_some() {
                // Already latched (heaters are off): no repeat every report.
                continue;
            }
            self.raise(Fault {
                source: FaultSource::Heater(heater),
                code,
                severity,
                tick: now,
                detail,
            });
        }
        // Reports only to a host that is talking to the device and only
        // for a device with ADC channels: no unsolicited traffic on a
        // shared bus (CAN discovery) before a session. The checks above
        // run regardless.
        if let Some(r) = report {
            let _ = self.publish(out, ThermalTopic::TOPIC_ID, &r);
        }
    }

    /// Board code: the thread-mode supervisor stalled (the motion
    /// interrupt watches its beat; `kiseki-fw-support::stall`). Every heater
    /// off and disarmed, `SupervisorLost` latched (once).
    pub fn supervisor_lost(&mut self) {
        self.liveness_fault(FaultCode::SupervisorLost, 1);
    }

    /// Board code (supervisor task): the motion interrupt stalled; the
    /// supervisor forced every pin safe. Every heater off and disarmed,
    /// `MotionStalled` latched (once). When the motion tick resumes the
    /// heaters stay off until the host clears the fault and re-arms them.
    pub fn motion_stalled(&mut self) {
        self.liveness_fault(FaultCode::MotionStalled, 2);
    }

    /// Heaters off; raise `code` once per latch (`bit` in
    /// `liveness_raised`, cleared by `ClearFault`), whatever else is
    /// latched: no queue flood from a per-tick caller.
    fn liveness_fault(&mut self, code: FaultCode, bit: u8) {
        if self.liveness_raised & bit != 0 {
            // Already latched: every heater was turned off and disarmed
            // then, and only a `ClearFault` (which clears this bit) and a
            // reconfiguration can arm one again. No repeated work from a
            // periodic caller, which runs exactly when thread mode is
            // starved.
            return;
        }
        self.thermal.heaters_off(&mut self.hal);
        self.liveness_raised |= bit;
        let tick = self.hal.now();
        self.raise(Fault {
            source: FaultSource::System,
            code,
            severity: Severity::StopMotion,
            tick,
            detail: 0,
        });
    }

    /// Thermal commands refused since boot (unconfigured heater, latched
    /// fault, bad index).
    pub fn thermal_refused(&self) -> u32 {
        self.thermal.refused
    }

    /// Every sample due at `now`, at most one batch per sensor per call:
    /// with the sensors slot every 8 motion ticks, samples due between two
    /// slots are taken together (the value read at the slot, the batch
    /// ticks nominal), so an interval below 8 motion ticks repeats
    /// readings but keeps the batch rate and its timestamps.
    /// At most one read per sensor per slot (intervals shorter than the
    /// slot spacing are refused by `configure_sensor`): a sample is never
    /// repeated or invented. A sample is read at the first slot at or after
    /// its nominal tick (up to one slot spacing late) and labelled with the
    /// nominal tick. After a stall the schedule restarts from `now` rather
    /// than catching up with back-to-back reads.
    fn run_sensors(&mut self, now: Tick, out: &mut impl Outbox) {
        let n = usize::from(self.hal.sensor_count()).min(MAX_SENSORS);
        for i in 0..n {
            // Checked by reference: no copy of the batch buffer unless due.
            if !self
                .sensors
                .get(i)
                .is_some_and(|s| s.interval != 0 && tick_diff(now, s.next) >= 0)
            {
                continue;
            }
            let Some(s) = self.sensors.get(i).copied() else {
                continue;
            };
            let v = self.hal.read(i as u8);
            let mut s = s;
            if s.fill == 0 {
                s.first = s.next;
            }
            if let Some(slot) = s.buf.get_mut(s.fill) {
                *slot = v;
            }
            s.fill = s.fill.saturating_add(1);
            s.next = s.next.wrapping_add(s.interval);
            let behind = i32::try_from(s.interval).unwrap_or(i32::MAX);
            if tick_diff(now, s.next) >= behind {
                // Two intervals behind (a stall, not slot jitter): no burst
                // of reads to catch up. The partial batch is dropped (its
                // spacing would no longer hold) and sampling restarts at
                // `now`.
                s.next = now.wrapping_add(s.interval);
                s.fill = 0;
            }
            if s.fill >= SENSOR_BATCH_LEN {
                let b = SensorBatch {
                    sensor: i as u8,
                    first_tick: s.first,
                    interval_ticks: s.interval,
                    samples: s.buf,
                };
                s.fill = 0;
                let _ = self.publish(out, SensorTopic::TOPIC_ID, &b);
            }
            if let Some(slot) = self.sensors.get_mut(i) {
                *slot = s;
            }
        }
    }
}

/// `v` is past `threshold` in the trigger's direction.
fn probe_past(v: u32, above: bool, threshold: u32) -> bool {
    if above {
        v >= threshold
    } else {
        v <= threshold
    }
}

enum ProbeCheck {
    /// No new sample, and the latest is not stale.
    Nothing,
    /// A new sample, not past the threshold.
    Below,
    /// A new sample past the threshold, with its tick.
    Past(Tick),
    /// Error reading, bus error or stale: fault code and detail.
    Fault(FaultCode, u32),
}

/// One armed probe trigger's check at `now`: evaluates the latest sample
/// if it is newer than `seen` (updated), and the stale bound.
fn probe_check(
    st: Option<&ProbeState>,
    now: Tick,
    above: bool,
    threshold: u32,
    seen: &mut u32,
) -> ProbeCheck {
    let Some(st) = st else {
        return ProbeCheck::Fault(FaultCode::ProbeError, u32::MAX);
    };
    let (Some(cfg), Some(s)) = (st.cfg, st.latest) else {
        // Reconfigured or reset under an armed trigger (refused by the
        // request path; defensive).
        return ProbeCheck::Fault(FaultCode::ProbeError, u32::MAX);
    };
    if st.seq != *seen {
        *seen = st.seq;
        if let ProbeReading::Far(_) = s.reading {
            // Tolerated flags only: fresh and "far", never toward the
            // trigger (resets a run).
            return ProbeCheck::Below;
        }
        return match s.reading.value() {
            Some(v) if probe_past(v, above, threshold) => ProbeCheck::Past(s.tick),
            Some(_) => ProbeCheck::Below,
            None => ProbeCheck::Fault(FaultCode::ProbeError, s.reading.code()),
        };
    }
    let age = tick_diff(now, s.tick);
    if age > 0 && age as u32 > cfg.stale_ticks {
        return ProbeCheck::Fault(FaultCode::ProbeStale, age as u32);
    }
    ProbeCheck::Nothing
}
