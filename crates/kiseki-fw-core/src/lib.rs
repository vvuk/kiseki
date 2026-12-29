// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HAL-independent device logic for Kiseki firmware.
//!
//! The firmware crate for a chip family (e.g. `fw/kiseki-fw-stm32`, Embassy)
//! provides the small traits [`Clock`], [`Pins`], [`StepOutput`], [`Sensors`] and an [`Outbox`] for
//! outgoing messages, splits one [`Shared`] into two contexts
//! ([`ctx::split`]) and drives them: [`MotionCtx`] (the motion interrupt, M
//! every tick plus H's intake and one chore) and [`LinkCtx`] (thread mode:
//! [`LinkCtx::handle`] per datagram and [`LinkCtx::pump`] for the transmit
//! path).
//!
//! No allocation, no panics on any input: every error is a typed protocol
//! response or a [`Fault`] message.
//!
//! Motor drivers start released; only `kiseki/motor/enable` energises one
//! ([`StepOutput::set_enabled`]). Driver register requests
//! (`kiseki/driver/reg`) are not answered inside [`LinkCtx::handle`]: the bus
//! transaction is slow (milliseconds of UART), so board code takes the job
//! with [`LinkCtx::take_driver_job`], runs it outside the motion interrupt
//! (the codec is in [`tmc_uart`]) and hands the result to
//! [`LinkCtx::finish_driver_job`], which sends the reply. One job at a
//! time; others get `Busy`.
//!
//! Configuration gate: a motor whose driver has a register bus
//! ([`StepOutput::driver`] is `Some`: the image's build-time driver table
//! holds an entry for it, whether a soldered driver on a UART bus, a
//! soldered TMC2209 on its own line, an SPI driver or a socket module the
//! printer config names) starts unconfigured, from boot. Until
//! `kiseki/driver/configured` marks it configured (accepted only after a
//! successful register write), enable, stream start and group join are
//! refused with `NotConfigured`. Register writes are refused while the
//! motor moves (a stream queued or running); on an enabled motor at
//! standstill they are accepted for the retune registers only (current,
//! chopper, StallGuard; user decision 2026-12-06) and keep the motor
//! configured, and no stream may start while such a write is pending.
//! The configured flag is refused while the motor is enabled or moving.
//! Motors without a register bus (plain STEP/DIR: no table entry) are not
//! gated. fw-core does not know a driver's transport: board code routes
//! each job by its motor; every job follows the same rules (reads at any
//! time, writes as above).
//!
//! Host-loss watchdog ([`HostTimeout`], `kiseki/host/timeout`): every
//! request or topic from the host with a known key restarts it. When it
//! expires, the device halts (motion, pin schedule, stop groups) and
//! releases every driver, latching a `HostLost` fault (severity
//! `Shutdown`) if anything was moving or enabled. The device boots with
//! [`HOST_TIMEOUT_DEFAULT_MS`]; `Off` disables it. Board code reports a
//! link disconnect (USB port closed, DTR dropped) with
//! [`LinkCtx::host_link_lost`]: motion stops at once (a `StopMotion`
//! `HostLost` fault if any ran), drivers stay enabled until the timeout.
//! The elapsed ticks accrue in 64 bits in H's host watch
//! ([`HouseCore`]), so any timeout up to [`HOST_TIMEOUT_MAX_MS`] works
//! across tick wraps. The driver-configured flags are not touched: they
//! stay set until the device resets.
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

use kiseki_motion_eval::Prepared;
use kiseki_proto::*;
use serde::Serialize;

pub mod accel;
pub mod can_node;
pub mod can_port;
pub mod contact;
pub mod ctx;
pub mod eddy_probe;
mod groups;
mod house;
pub mod led;
mod link;
pub mod load_cell;
mod motion;
mod ring;
#[cfg(any(feature = "sensor-only", test))]
pub mod sensor_codec;
#[cfg(any(feature = "sensor-only", test))]
pub mod sensor_only;
pub mod shared;
pub mod thermal;
pub use thermal::Thermal;
pub mod tmc_spi;
pub mod tmc_uart;
#[cfg(any(feature = "uart-bus", test))]
pub mod tmc_uart_bus;
pub use accel::{AccelJob, AccelPort, AccelRun, Accelerometers, MAX_ACCELS};
pub use ctx::{LinkCtx, MotionCtx, MotionStore, MotorMotion, TickDone};
pub use eddy_probe::{EddyProbeJob, EddyProbes, MAX_EDDY_PROBES};
pub use groups::MAX_GROUPS;
pub use house::{HouseCore, HouseHal};
pub use led::{LedDriver, LedPort, Leds, MAX_LED_BYTES, MAX_LED_CHAINS};
pub use link::{EnqueuePrep, LinkCore, LinkHal, SegmentWork};
pub use load_cell::{LoadCells, MAX_LOAD_CELLS};
pub use motion::{MotionCore, MotionHal};
pub use ring::Ring;
pub use shared::{HousePort, LinkPort, MotionPort, Ports, Shared};

mod preempt;
#[cfg(test)]
mod schedule;
#[cfg(test)]
mod test_api;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_accel;
#[cfg(test)]
mod tests_ctx;
#[cfg(test)]
mod tests_ctx_host_loss;
#[cfg(test)]
mod tests_ctx_schedule;
#[cfg(test)]
mod tests_driver;
#[cfg(test)]
mod tests_eddy_probe;
#[cfg(test)]
mod tests_groups;
#[cfg(test)]
mod tests_host;
#[cfg(test)]
mod tests_led;
#[cfg(test)]
mod tests_load_cell;
#[cfg(test)]
mod tests_motor_groups;
#[cfg(test)]
mod tests_motor_groups_members;
#[cfg(test)]
mod tests_prepared;
#[cfg(test)]
mod tests_schedule;
#[cfg(test)]
mod tests_sensor_only;
#[cfg(test)]
mod tests_thermal;

/// Maximum sensors handled by fw-core. PROVISIONAL.
pub const MAX_SENSORS: usize = 2;

/// Free-running device tick counter.
pub trait Clock {
    /// Current tick (wrapping).
    fn now(&self) -> Tick;

    /// The scheduled time of the motion tick being run: the time the
    /// motion pass decides against which samples are due (ksk-dphk). Board
    /// code whose `now` moves while the tick runs (interrupt entry jitter,
    /// the intake before the motion pass) returns the tick's place on its
    /// timer grid, so how many samples a tick plays does not depend on how
    /// long the intake took: each sample plays at the first tick at or
    /// after its time. Never later than [`Clock::now`]. Default: `now()`
    /// (a caller whose clock stands still during a tick, as the
    /// simulator's).
    #[inline(always)]
    fn tick_time(&self) -> Tick {
        self.now()
    }

    /// Profiling hook: a motion tick ([`MotionCtx::tick`]) finished
    /// `phase`. Board code may
    /// read its own timer here (the firmware's `tick-profile` build); the
    /// default does nothing and compiles away. fw-core never reads a timer
    /// for this.
    #[inline(always)]
    fn mark(&mut self, _phase: TickPhase) {}

    /// Motion tick statistics for `kiseki/system/timing` (board code
    /// measures them; fw-core only relays). `page`: the page being read
    /// (pages are read in order, so page 0 may take the snapshot the
    /// others reuse); `reset`: start a new window after this reading.
    /// Called from request handling only. Default: not measured.
    fn timing(&mut self, _page: u8, _reset: bool) -> Option<TickTiming> {
        None
    }

    /// Diagnostic hook: a stop group's keepalive expired (called by the
    /// motion core in the motion tick, once per expiry, after the group's
    /// motors stopped). Board code may log it; the default does nothing.
    #[inline(always)]
    fn keepalive_lost(&mut self, _lost: &KeepaliveLost) {}

    /// The board's receive counters for `kiseki/link/stats`: the link's
    /// line errors, ring overruns, framing drops and the receive gap
    /// (`rx_bad` and `alive_unmatched` are fw-core's and filled in by it).
    /// Called from request handling only; may reset the windowed maxima.
    /// Default: all 0.
    fn link_counters(&mut self) -> LinkStats {
        LinkStats::default()
    }
}

/// What the motion core saw of an arming whose keepalive expired
/// ([`Clock::keepalive_lost`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepaliveLost {
    /// The arming.
    pub group: GroupRef,
    /// `group/alive` messages it took (saturating).
    pub alives: u16,
    /// Arrival tick of the newest of them.
    pub last_alive: Tick,
    /// The deadline that passed (`last_alive` plus the keepalive).
    pub deadline: Tick,
    /// The tick at which the motion core found it passed.
    pub expired: Tick,
}

/// The phases of a motion tick ([`MotionCtx::tick`]), in order, for
/// [`Clock::mark`]. The first six are the fast path (every motion tick);
/// [`TickPhase::Chore`] ends the housekeeping item that followed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickPhase {
    /// M takes in what H and L published (stop words, commands, stream
    /// starts); on the nothing-new path two loads and the idle check.
    MotionIntake,
    /// Pin schedule.
    Pins,
    /// Segment evaluation and step output.
    Motion,
    /// Stop group triggers (digital and eddy probe) and keepalives.
    Groups,
    /// H and L take in what M published this tick (heater disarm after an
    /// M fault, fault records); nothing when M published nothing.
    HouseIntake,
    /// Group reports (`Triggered`, `GroupStopped`, `TriggerAlive`) and
    /// faults: the end of the fast path.
    Reports,
    /// The housekeeping item ([`Chore`]) of this tick.
    Chore,
}

impl TickPhase {
    /// Number of phases.
    pub const COUNT: usize = 7;

    /// Index `0..COUNT`, in order.
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Housekeeping run by [`MotionCtx::tick`]: exactly one per motion tick, in
/// the fixed [`CHORE_ROTATION`] (ksk-2v2n). Everything that is not needed
/// for step timing, the pin schedule or the trigger latency is here; each
/// item is time-based (it does what is due at `now`), so running it less
/// often delays its work by at most one rotation slot spacing and loses
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chore {
    /// Heater deadlines, heater and PWM output switching, ADC sampling; on every 16th
    /// sample the thermal checks and the `ThermalReport`.
    Thermal,
    /// `Credit` messages.
    Credits,
    /// Host-loss watchdog.
    HostWatch,
    /// Sensor sampling and batches.
    Sensors,
    /// EddyProbe sample batches.
    EddyProbeFlush,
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

/// Rotation of [`MotionCtx::tick`]: slot `n % 8` at the `n`-th call. Thermal
/// and credits every 4 ticks, the rest every 8 (at 20 kHz, the H723: 200 us
/// and 400 us; at 10 kHz, a G0 burst image: 400 us and 800 us; at 5 kHz, a
/// G0 timed image: 800 us and 1.6 ms). PROPOSED (docs/decisions.md).
pub const CHORE_ROTATION: [Chore; 8] = [
    Chore::Thermal,
    Chore::Credits,
    Chore::HostWatch,
    Chore::Sensors,
    Chore::Thermal,
    Chore::Credits,
    Chore::EddyProbeFlush,
    Chore::Board,
];

/// Most motion ticks between two runs of `c` in [`CHORE_ROTATION`]
/// (checked against the rotation by the fw-core test
/// `tick_runs_one_chore_per_call_at_the_documented_rates`).
pub const fn chore_spacing(c: Chore) -> u32 {
    match c {
        Chore::Thermal | Chore::Credits => 4,
        Chore::HostWatch | Chore::Sensors | Chore::EddyProbeFlush | Chore::Board => 8,
    }
}

/// Digital output pins.
pub trait Pins {
    /// Number of pins.
    fn pin_count(&self) -> u8;
    /// Toggle pin `pin` (< `pin_count`).
    fn toggle(&mut self, pin: u8);
    /// Number of digital inputs usable as trigger sources (endstops, eddy probe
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
    /// and before stop groups read their inputs, on every poll in which
    /// [`StepOutput::step`] was called (a poll without steps may skip it).
    /// Default: nothing buffered.
    fn flush_steps(&mut self) {}
    /// Timed step output: device ticks by
    /// which every sample is evaluated *before* its instant, so its steps
    /// can be placed inside its own window `[at, at + motion tick)`.
    /// `0` (default): the burst output; samples are evaluated at their
    /// instant, [`StepOutput::step`] receives them and nothing else in
    /// this trait is called. Non-zero: a timed back end; fw-core calls
    /// [`StepOutput::step_timed`] instead of `step` and evaluates a sample
    /// once `now + lead` reaches its instant (positions, counts and the
    /// evaluator are unchanged; only when a sample is evaluated moves).
    /// Must be constant for the device's life.
    #[inline(always)]
    fn step_lead(&self) -> u32 {
        0
    }
    /// A sample's steps for a timed back end (only when
    /// [`StepOutput::step_lead`] is non-zero): `steps` as for `step`
    /// (exact), `at` the sample's instant (its window start), `eval` the
    /// motor's evaluator right after the sample
    /// ([`kiseki_motion_eval::Evaluator::chord_before_last`] gives the
    /// chord). The back end places every step inside the window (count
    /// exact) and plays them later; [`StepOutput::flush_steps`] follows as
    /// for `step`. A triggered stop, a disarm and every ordinary stop
    /// (halt, host stop, session end, a `StopMotion` fault) let everything
    /// already handed over play (no call; DECIDED, see
    /// `docs/decisions.md`). Default: `step`.
    #[inline(always)]
    fn step_timed(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        let _ = (at, eval);
        self.step(motor, steps);
    }
    /// The firmware no longer trusts itself (a lock-out: tick overrun,
    /// internal error; a `Shutdown` fault): drop every step handed over but
    /// not yet on the pins (a timed back end's frames). Called after the
    /// motors were stopped. Ordinary stops do not call it (their steps
    /// play out). The burst output has nothing pending. Default: nothing.
    #[inline(always)]
    fn discard_steps(&mut self) {}
    /// Energise (`true`) or release `motor`'s driver. Called only when the
    /// state changes; every driver starts released. Default: no enable pin.
    fn set_enabled(&mut self, _motor: u8, _on: bool) {}
    /// The register-bus driver of `motor`, if any: the image's build-time
    /// driver table (kind and address; `configured` is ignored). Fixed for
    /// the life of the image: a motor with an entry is gated from boot
    /// until configured. Default: none (plain STEP/DIR driver).
    fn driver(&self, _motor: u8) -> Option<DriverInfo> {
        None
    }
    /// Whether this image drives `motor` (< `M`). `false`: an inert slot
    /// (`unused-motors`): the index keeps its place, fw-core never
    /// enables, steps or addresses it and refuses every motor request to
    /// it with `Unavailable`. Default: every motor is available.
    fn motor_available(&self, _motor: u8) -> bool {
        true
    }
    /// Every edge of STEP is a step in this image (`step-edges "both"`),
    /// reported as `Capabilities::step_both_edges`: a CHOPCONF write whose
    /// dedge bit differs is refused. Default: a step is a pulse.
    fn step_both_edges(&self) -> bool {
        false
    }
    /// The image has motor groups (`docs/protocol.md` "Motor groups"):
    /// `false` (the default) compiles fw-core's group code out (join and
    /// split, every follower path); the link core then answers
    /// `kiseki/motor-group/set` with `NoSuchGroup` and
    /// `kiseki/motor-group/get` with no group, as fixed bytes.
    const MOTOR_GROUPS: bool = false;
    /// The image's motor groups (only read with
    /// [`StepOutput::MOTOR_GROUPS`]): member masks of the driven motors
    /// 0..8, at most [`kiseki_proto::MAX_MOTOR_GROUPS`], no motor in two,
    /// the leader the lowest bit; 0 for an unused slot. Fixed for the
    /// image's life. Default: none.
    fn motor_groups(&self) -> [u8; kiseki_proto::MAX_MOTOR_GROUPS] {
        [0; kiseki_proto::MAX_MOTOR_GROUPS]
    }
    /// Join (`Some(invert)`, the members inverted relative to the leader)
    /// or split (`None`) motor group `group` in the step output: the
    /// schedule table and the tracks' handover. Called by the motion core
    /// with every motor idle, only for an actual change (fw-core keeps
    /// the grouping and answers repeats itself). A refusal changes
    /// nothing. Default: `NoSuchGroup`.
    fn motor_group_switch(
        &mut self,
        _group: u8,
        _join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        Err(kiseki_proto::MotorGroupError::NoSuchGroup)
    }
    /// The step limit (`Capabilities::max_steps_per_tick`'s rule) with the
    /// groups of mask `joined` joined; `None`: [`Config::max_steps_per_tick`]
    /// (default). The board enforces the limit of the grouping in force
    /// (its `Late` check).
    fn grouping_limit(&self, _joined: u8) -> Option<u8> {
        None
    }
}

/// A driver register transaction for board code to run
/// ([`LinkCtx::take_driver_job`]).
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
}

impl DriverJob {
    /// As a [`tmc_spi::Op`] (SPI chips, [`kiseki_proto::DriverKind::spi`]).
    pub fn spi_op(&self) -> tmc_spi::Op {
        match self.write {
            Some(value) => tmc_spi::Op::Write {
                reg: self.reg,
                value,
            },
            None => tmc_spi::Op::Read { reg: self.reg },
        }
    }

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

/// Raw sensors.
pub trait Sensors {
    /// The image has raw sensors at all. `false` (the default) compiles
    /// fw-core's sensor requests and the sensor chore out: `kiseki/sensor`
    /// answers [`kiseki_proto::ConfigureSensor`] like any unknown key and
    /// no `kiseki/sensor` batches are produced (flash on small boards).
    /// A HAL whose `sensor_count` is above 0 must set it `true`: identify
    /// reports `sensor_count` whatever this says.
    const SENSORS: bool = false;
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
    /// one. Boards return a build-time override (`device-id`) here.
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
    /// Which image this is (`kiseki_proto::ImageId`, K-475): the value
    /// `ks-fw build` wrote into the image after the link. Default
    /// [`ImageId::NONE`] (not known), as for the simulator.
    fn image_id(&self) -> ImageId {
        ImageId::NONE
    }
    /// The schema hash reported by Identify and Describe: this build's
    /// [`kiseki_proto::SCHEMA_HASH`]. Only the simulator overrides it, to
    /// stand for firmware built from other sources (the flash's come-back
    /// tests, K-475/K-505).
    fn schema_hash(&self) -> u64 {
        kiseki_proto::SCHEMA_HASH
    }
    /// Whether the frozen `kiseki/chip-id` is answered (K-924): always,
    /// on firmware. Only the simulator overrides it, to stand for an image
    /// older than the message (which answers the unknown-key error).
    fn answers_chip_id(&self) -> bool {
        true
    }
    /// Whether the frozen bootloader request is answered (K-924): always,
    /// on firmware. Only the simulator overrides it, to stand for an image
    /// older than the request (2026-12-03), which answers the unknown-key
    /// error.
    fn answers_bootloader_request(&self) -> bool {
        true
    }
}

/// Everything a board provides.
pub trait Hal: LinkHal {}
impl<T: LinkHal> Hal for T {}

/// Outgoing message sink full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxFull;

/// Sink for outgoing datagrams, grant/commit style so the device encodes
/// straight into the transport's buffer (no per-message stack buffer).
pub trait Outbox {
    /// Borrow space for one datagram (at least [`MIN_LINK_MESSAGE`] bytes,
    /// which every fixed-size device message fits).
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull>;
    /// [`Outbox::grant`] for a topic message (Credit, Fault, reports):
    /// a bounded transport refuses it while only its reply reserve
    /// ([`REPLY_RESERVE`]) is free, so a request handled with a free slot
    /// always has room for its reply. Every topic the device sends is
    /// either retried (Credit, Fault, Triggered, GroupStopped, eddy probe
    /// batches) or periodic (thermal reports, sensor batches); a refusal is
    /// counted in `tx_dropped`.
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.grant()
    }
    /// [`Outbox::grant_topic`] for a batch of a bulk stream (the
    /// accelerometer's, [`crate::accel`]): a bounded transport grants it
    /// only while no more than [`STREAM_QUEUED_MAX`] datagrams are queued,
    /// so a stream the link drains more slowly than it is made holds at
    /// most one datagram of the queue and every other topic (thermal
    /// reports, Credits, fault records) still finds a slot (ksk-dq4h). A
    /// refusal is not counted in `tx_dropped`: the batch waits in the
    /// stream's buffers. The default, for an unbounded outbox: as
    /// [`Outbox::grant_topic`]. Not
    /// in the vtable (`Self: Sized`): an image that streams nothing
    /// carries none of it.
    fn grant_stream(&mut self) -> Result<&mut [u8], OutboxFull>
    where
        Self: Sized,
    {
        self.grant_topic()
    }
    /// Commit the first `len` bytes of the last grant as one datagram.
    fn commit(&mut self, len: usize);
}

/// Datagrams a bounded outbox may already hold for
/// [`Outbox::grant_stream`] to grant: none, so a stream holds at most one
/// queued datagram (and the link's transmit path what it has taken from
/// the queue).
pub const STREAM_QUEUED_MAX: usize = 0;

/// Transmit slots a bounded outbox keeps for replies: topics are refused
/// while no more than this many are free ([`Outbox::grant_topic`]). Board
/// receive loops handle a request only while a slot is free, so its reply
/// is never dropped.
pub const REPLY_RESERVE: usize = 2;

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
    /// Bench measurement image (`kiseki/system/info`): board code holds
    /// the driver enables inactive, has no driver bus and skips the heater
    /// and PWM output pin writes. With feature `bench` fw-core also refuses every
    /// heater and PWM output configuration (`ThermalError::Bench`) and drops
    /// heater and PWM output commands; the thermal chore runs as usual.
    pub bench: bool,
}

/// Delay board code leaves between accepting `kiseki/bootloader/enter`
/// and the reset, so the reply leaves the device first (reported in
/// [`BootloaderAck::reboot_after_ms`]). PROPOSED.
pub const BOOTLOADER_REBOOT_DELAY_MS: u16 = 100;

/// A queued segment: what L pushes into a motor's ring for M.
///
/// L validated the segment against the stream's tail position when it
/// queued it and keeps the result ([`Prepared`]: the internal-scale terms
/// `validate` returned and the duration, the same 28 bytes as the wire
/// terms). M's segment start is then a copy
/// ([`kiseki_motion_eval::Evaluator::load_prepared`]): the tail position
/// is M's position when the segment starts (a stop changes the epoch and
/// discards the ring), so this is what `Evaluator::load` would compute.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Queued {
    pub(crate) prep: Prepared,
    pub(crate) seq: u8,
    pub(crate) end: bool,
    /// With `is_start`: a stream start at this tick (the first segment of
    /// a stream). Not an `Option`: the slot stays 48 B with `at`.
    pub(crate) start_at: Tick,
    pub(crate) is_start: bool,
    /// M's stop epoch L saw when it pushed; M drops older ones.
    pub(crate) epoch: u32,
    /// [`pos_check`] of the tail position `prep` was validated at: M
    /// compares it with its position at the segment start (one compare,
    /// once per segment) and faults on a mismatch instead of running the
    /// terms from another position.
    pub(crate) at: u32,
}

impl Queued {
    /// The stream start tick, if this entry starts a stream.
    pub(crate) fn start(&self) -> Option<Tick> {
        self.is_start.then_some(self.start_at)
    }
}

/// A 32-bit check word of a raw position: the low word of the whole
/// microsteps XOR the low word of the fraction. A change confined to one
/// of the two low words always changes it; changes to both can cancel
/// (equal bit flips in both words), and the high bits are not covered. A
/// defensive check, not a proof of equal positions.
#[inline]
pub(crate) fn pos_check(pos: kiseki_motion_eval::RawPosition) -> u32 {
    (pos as u32) ^ ((pos >> kiseki_motion_eval::FRAC_BITS) as u32)
}

/// Encode `body` under `hdr` into `out`; whether it was committed.
pub(crate) fn send_with<T: Serialize>(out: &mut impl Outbox, hdr: &Header, body: &T) -> bool {
    send_class(out, hdr, body, false)
}

/// [`send_with`] for a topic message ([`Outbox::grant_topic`]).
pub(crate) fn send_topic_with<T: Serialize>(out: &mut impl Outbox, hdr: &Header, body: &T) -> bool {
    send_class(out, hdr, body, true)
}

/// [`send_topic_with`] through [`Outbox::grant_stream`] (a bulk stream's
/// batch).
pub(crate) fn send_stream_with<T: Serialize>(
    out: &mut impl Outbox,
    hdr: &Header,
    body: &T,
) -> bool {
    match out.grant_stream() {
        Ok(buf) => match encode_with_header(buf, hdr, body) {
            Ok(n) => {
                out.commit(n);
                true
            }
            Err(_) => false,
        },
        Err(OutboxFull) => false,
    }
}

fn send_class<T: Serialize>(out: &mut impl Outbox, hdr: &Header, body: &T, topic: bool) -> bool {
    let g = if topic {
        out.grant_topic()
    } else {
        out.grant()
    };
    match g {
        Ok(buf) => match encode_with_header(buf, hdr, body) {
            Ok(n) => {
                out.commit(n);
                true
            }
            Err(_) => false,
        },
        Err(OutboxFull) => false,
    }
}

/// Diagnostic counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Refusals to queue a message for sending (all three cores). A topic
    /// that is retried (Credit, fault record, Triggered, GroupStopped) and
    /// delivered later is counted too, so this counts refusals, not
    /// losses (second review of ctx3, minor 4).
    pub tx_dropped: u32,
    /// Requests that failed to decode or had unknown keys.
    pub bad_messages: u32,
}

/// The device: `M` motors, segment queue depth `Q`, `P` scheduled toggles.
///
/// Three cores that cannot reach each other's state ([`MotionCore`],
/// [`HouseCore`], [`LinkCore`]) joined only by [`Shared`]
/// (`docs/dev/05-firmware-architecture.md`). This type is the step-2
/// wrapper: it owns all three and the board, and every entry point runs
/// the core it belongs to and then lets the others absorb what it
/// published, in a fixed order, so behaviour equals the single-lock
/// device. Boards that run the cores in separate contexts (steps 3 and 4)
/// call the cores directly instead.
#[cfg(test)]
#[derive(Debug)]
pub struct Device<H, const M: usize, const Q: usize, const P: usize> {
    hal: H,
    sh: Shared<M, Q>,
    /// Board code sends H's messages from thread mode ([`Device::link_work`]).
    defer_link: bool,
    m: MotionCore<M, Q, P>,
    h: HouseCore<M, Q>,
    l: LinkCore<M, Q, P>,
}

#[cfg(test)]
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
        let mut d = Self {
            hal,
            sh: Shared::new(),
            defer_link: false,
            m: MotionCore::new(
                cfg.motion_tick_ticks,
                cfg.tick_rate_hz,
                cfg.max_steps_per_tick,
            ),
            h: HouseCore::new(boot, cfg.tick_rate_hz, cfg.motion_tick_ticks, cfg.watchdog),
            l: LinkCore::new(cfg),
        };
        let lp = d.sh.link();
        d.l.publish_gates(&d.hal, &lp);
        d
    }

    /// Every core absorbs what the others published (step-2 order: M, H,
    /// then L takes the fault records and, with `send`, serialises what H
    /// handed over).
    fn settle(&mut self, out: &mut impl Outbox) {
        self.settle_with(out, usize::MAX);
    }

    /// [`Device::settle`] for entry points without an outbox: L sends
    /// nothing (H's messages wait for the next entry that has one), and
    /// nothing else may write: a reply or report due here would be lost.
    /// Tests check that no core even asked for room.
    fn settle_quiet(&mut self) {
        let mut sink = NullOutbox::default();
        self.settle_with(&mut sink, 0);
        #[cfg(test)]
        assert_eq!(sink.asked, 0, "a core wrote into a discarding outbox");
    }

    /// `send`: how many of H's messages L serialises (0: none).
    fn settle_with(&mut self, out: &mut impl Outbox, send: usize) {
        let (_, hw, lw) = self.sh.words();
        if self.m.has_news(hw, lw) {
            let mut mp = self.sh.motion();
            self.m.absorb(&mut self.hal, &mut mp, out, usize::MAX);
        }
        let (mw, _, lw) = self.sh.words();
        if self.h.has_news(mw, lw) {
            let mut hp = self.sh.house();
            self.h.absorb(&mut self.hal, &mut hp, out, usize::MAX);
        }
        if self.sh.faults_pending() || (send > 0 && self.sh.house_msgs_pending()) {
            let mut lp = self.sh.link();
            self.l.collect_faults(&mut lp);
            if send > 0 {
                self.l.flush_house(&mut lp, out, send);
            }
        }
        // L's acknowledgements of what it sent (Credits) are H's news.
        let (mw, _, lw) = self.sh.words();
        if self.h.has_news(mw, lw) {
            let mut hp = self.sh.house();
            self.h.absorb(&mut self.hal, &mut hp, out, usize::MAX);
        }
    }

    /// Board code: from now on [`Device::tick`] and
    /// [`Device::housekeeping`] leave what housekeeping hands the link
    /// (thermal reports, Credits, sensor batches) queued instead of
    /// serialising it inside the motion interrupt; board code calls
    /// [`Device::link_work`] from thread mode whenever
    /// [`Device::link_pending`] holds (every other entry point with an
    /// outbox sends them too). Off by default (tests, simulator).
    pub fn set_link_deferred(&mut self, on: bool) {
        self.defer_link = on;
    }

    /// Housekeeping handed the link something not sent yet.
    pub fn link_pending(&self) -> bool {
        self.sh.house_msgs_pending()
    }

    /// Thread mode: send what housekeeping handed the link (see
    /// [`Device::set_link_deferred`]).
    pub fn link_work(&mut self, out: &mut impl Outbox) {
        self.settle(out);
        self.l.flush_faults(self.sh.topic_seq(), out);
    }

    /// [`Device::link_work`] bounded for a caller that holds a lock across
    /// it: at most one of H's messages is serialised; returns whether more
    /// are waiting (call again, after releasing the lock in between, so the
    /// motion interrupt is held off for one message at a time).
    pub fn link_work_step(&mut self, out: &mut impl Outbox) -> bool {
        self.settle_with(out, 1);
        self.l.flush_faults(self.sh.topic_seq(), out);
        self.sh.house_msgs_pending()
    }

    /// `kiseki/bootloader/enter` was accepted: board code must reset into
    /// the bootloader [`BOOTLOADER_REBOOT_DELAY_MS`] after the reply was
    /// queued (outputs are already safe: motion halted, drivers released).
    pub fn bootloader_pending(&self) -> bool {
        self.l.bootloader_pending()
    }

    /// A host is talking to the device: it sent a known message since boot
    /// and the host-loss timer has not expired since.
    pub fn host_active(&self) -> bool {
        self.l.host_seen() && !self.sh.host_expired()
    }

    /// Current host-loss timeout setting.
    pub fn host_timeout(&self) -> HostTimeout {
        self.h.host_timeout()
    }

    /// Board code: the link to the host reported a disconnect or a session
    /// change. Stops all motion (a `StopMotion` `HostLost` fault if a
    /// stream, pin schedule or heater was running), forces every heater
    /// pin off at once, and leaves the drivers enabled until the timeout.
    pub fn host_link_lost(&mut self) {
        {
            let mut lp = self.sh.link();
            self.l.host_link_lost(&mut self.hal, &mut lp);
        }
        self.settle_quiet();
    }

    /// The stable identity (`kiseki/identify` reply body).
    pub fn identity(&self) -> kiseki_proto::Identity {
        self.l.identity(&self.hal)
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
        self.l.fault().or(self.m.fault())
    }

    /// Diagnostic counters (summed over the cores).
    pub fn counters(&self) -> Counters {
        let mp = self.sh.dropped();
        Counters {
            tx_dropped: self
                .l
                .tx_dropped()
                .saturating_add(mp.0)
                .saturating_add(mp.1),
            bad_messages: self.l.bad_messages(),
        }
    }

    /// Whether `motor` has a stream: running or with queued segments.
    pub fn motor_busy(&self, motor: u8) -> bool {
        usize::from(motor) < M
            && (self.m.motor_active(motor) || self.sh.seg_len(usize::from(motor)) != 0)
    }

    /// Whether `motor`'s driver is enabled.
    pub fn motor_enabled(&self, motor: u8) -> bool {
        self.sh.motor_status(usize::from(motor)) & shared::ENABLED != 0
    }

    /// Raise a fault detected by board code (for example a step burst the
    /// board cannot emit in one motion tick): M's fault handling.
    pub fn raise_fault(&mut self, f: Fault) {
        {
            let mut mp = self.sh.motion();
            self.m.raise(&mut self.hal, &mut mp, f);
        }
        self.settle_quiet();
    }

    /// Capabilities advertised by this device.
    pub fn capabilities(&self) -> Capabilities {
        self.l.capabilities(&self.hal)
    }

    // ------------------------------------------------------------ dispatch

    /// Handle one received datagram, sending the response to `out`.
    pub fn handle(&mut self, msg: &[u8], out: &mut impl Outbox) {
        self.handle_inner(msg, None, out);
    }

    /// [`Device::handle`] with the segment arithmetic done before the lock:
    /// board code calls `let w = prep.work(msg);` outside the device lock,
    /// then this inside it. Replies, refusals and their order are those of
    /// [`Device::handle`]; `prep` learns the tail of the motor the request
    /// was for (a copy, no lock needed to read it next time).
    pub fn handle_prepared(
        &mut self,
        msg: &[u8],
        work: Option<SegmentWork>,
        prep: &mut EnqueuePrep<M>,
        out: &mut impl Outbox,
    ) {
        self.handle_inner(msg, work, out);
        self.l.end_work(prep);
    }

    fn handle_inner(&mut self, msg: &[u8], work: Option<SegmentWork>, out: &mut impl Outbox) {
        // The clock request's timestamp: first thing, before decoding.
        let now = self.hal.now();
        self.l.begin_work(work);
        {
            let mut lp = self.sh.link();
            self.l.handle(msg, now, &mut self.hal, &mut lp, out);
        }
        self.settle(out);
        self.l.flush_faults(self.sh.topic_seq(), out);
        let mp = self.sh.motion();
        self.m.flush_group_reports(&mp, out);
    }

    /// A motor may be streaming (cheap fast-path hint).
    pub fn motion_hint(&self) -> bool {
        self.m.motion_hint()
    }

    /// Segments started since boot (wrapping): board code compares it
    /// around a tick to attribute that tick's cost (bench statistics).
    pub fn segment_starts(&self) -> u32 {
        self.m.segment_starts()
    }

    /// Motor ticks that ended still behind after the catch-up cap
    /// (`CATCH_UP` samples per motor per tick), since boot, wrapping.
    pub fn catch_up_capped(&self) -> u32 {
        self.m.catch_up_capped()
    }

    /// Segment starts that popped their ring in the boundary tick (test).
    #[cfg(test)]
    pub(crate) fn segment_start_pops(&self) -> u32 {
        self.m.segment_start_pops()
    }

    /// No motor has a stream running or queued.
    pub fn motion_idle(&mut self) -> bool {
        let lp = self.sh.link();
        self.l.motion_idle(&lp)
    }

    /// Take the pending driver register job, if one is waiting.
    pub fn take_driver_job(&mut self) -> Option<DriverJob> {
        self.l.take_driver_job()
    }

    /// Finish the taken driver job and send its reply.
    pub fn finish_driver_job(&mut self, result: Result<u32, DriverError>, out: &mut impl Outbox) {
        let lp = self.sh.link();
        self.l.finish_driver_job(result, &lp, out);
        self.l.publish_gates(&self.hal, &lp);
    }

    /// Drop the pending or running driver job without a reply.
    pub fn cancel_driver_job(&mut self) {
        self.l.cancel_driver_job();
    }

    /// Take the pending eddy probe configuration job, if one is waiting.
    pub fn take_eddy_probe_job(&mut self) -> Option<EddyProbeJob> {
        self.l.take_eddy_probe_job()
    }

    /// Finish the taken eddy probe job and send the reply.
    pub fn finish_eddy_probe_job(&mut self, result: EddyProbeConfigResult, out: &mut impl Outbox) {
        let lp = self.sh.link();
        self.l.finish_eddy_probe_job(&lp, result, out);
    }

    /// Drop the pending or running eddy probe job without a reply.
    pub fn cancel_eddy_probe_job(&mut self) {
        self.l.cancel_eddy_probe_job();
    }

    /// The configuration eddy probe `eddy probe` is sampling with, if any.
    pub fn eddy_probe_config(&self, eddy_probe: u8) -> Option<EddyProbeConfig> {
        self.l.eddy_probe_config(eddy_probe)
    }

    /// A new reading of eddy probe `eddy probe`, read at device tick `read_tick`
    /// (published to M through the eddy probe cell).
    pub fn eddy_probe_sample(
        &mut self,
        eddy_probe: u8,
        read_tick: Tick,
        reading: EddyProbeReading,
    ) {
        let lp = self.sh.link();
        self.l
            .eddy_probe_sample(&lp, eddy_probe, read_tick, reading);
    }

    /// The configuration of load cell `load_cell` and its generation, if
    /// configured: the reader resets the chip when the generation changes
    /// and passes it back with every reading.
    pub fn load_cell_config(&self, load_cell: u8) -> Option<(LoadCellConfig, u32)> {
        self.l.load_cell_config(load_cell)
    }

    /// A reading of load cell `load_cell` for configuration `generation`,
    /// read at device tick `read_tick` (published to M through the load
    /// cell's cell).
    pub fn load_cell_sample(
        &mut self,
        load_cell: u8,
        generation: u32,
        read_tick: Tick,
        reading: LoadCellReading,
    ) {
        let lp = self.sh.link();
        self.l
            .load_cell_sample(&lp, load_cell, generation, read_tick, reading);
    }

    /// The sampling task's timing of a poll of eddy probe `eddy probe` that read
    /// DATA: its duration and the longest interval between poll starts
    /// since the previous report, µs (`kiseki/eddy-probe/stats`, ksk-yr89).
    pub fn eddy_probe_poll_time(&mut self, eddy_probe: u8, dur_us: u32, interval_us: u32) {
        self.l.eddy_probe_poll_time(eddy_probe, dur_us, interval_us);
    }

    /// Immediate halt: discard queues and scheduled toggles, disarm every
    /// stop group and trigger. A latched fault stays latched.
    pub fn halt(&mut self) {
        let now = self.hal.now();
        let mut mp = self.sh.motion();
        self.m.halt::<H>(&mut mp, now);
        if motion::ORDINARY_STOP_DROPS_STEPS {
            self.hal.discard_steps();
        }
    }

    /// Clear the latched fault (re-arm), returning it.
    pub fn clear_fault(&mut self) -> Option<Fault> {
        let f = {
            let mut lp = self.sh.link();
            self.l.clear_fault(&mut lp)
        };
        self.settle_quiet();
        f
    }

    /// Board code: the motion interrupt overran its budget
    /// ([`FaultCode::TickOverrun`], `detail` = the cost in device ticks).
    /// Everything stops at once as for any `Shutdown` fault, the fault
    /// replaces whatever was latched and can never be cleared (`ClearFault`
    /// answers `None` until reset); motion, enables, heating, PWM output
    /// configuration, driver register/configured, eddy probe and sensor
    /// and input configuration stay refused.
    pub fn tick_overrun(&mut self, cost: u32) {
        {
            let mut mp = self.sh.motion();
            self.m.tick_overrun(&mut self.hal, &mut mp, cost);
        }
        self.settle_quiet();
    }

    /// Board code: latch `f` with the same lock-out as
    /// [`Device::tick_overrun`] (raised at once, replaces any latched
    /// fault, never cleared until reset; reads and
    /// `kiseki/bootloader/enter` still work). Board code keeps calling
    /// [`Device::poll`].
    pub fn lock_out(&mut self, f: Fault) {
        {
            let mut mp = self.sh.motion();
            self.m.lock_out(&mut self.hal, &mut mp, f);
        }
        self.settle_quiet();
    }

    /// [`Device::tick_overrun`] latched (until reset).
    pub fn locked_out(&self) -> bool {
        self.m.locked_out()
    }

    // ------------------------------------------------------------ poll

    /// Run everything that is due at the current tick: the fast path and
    /// every housekeeping item (unit tests; a board calls [`Device::tick`]).
    pub fn poll(&mut self, out: &mut impl Outbox) {
        let now = self.fast_path(out);
        for c in [
            Chore::HostWatch,
            Chore::Thermal,
            Chore::Sensors,
            Chore::EddyProbeFlush,
            Chore::Credits,
        ] {
            self.housekeeping(c, now, out);
        }
        self.l.flush_faults(self.sh.topic_seq(), out);
        let _ = self.l.led_poll(&mut self.hal, now);
        self.hal.mark(TickPhase::Chore);
    }

    /// One motion tick: the fast path, then exactly one housekeeping item
    /// of [`CHORE_ROTATION`], which is returned ([`Chore::Board`]: board
    /// code runs its own). A fault a chore raises goes out on the next
    /// tick's fast path.
    pub fn tick(&mut self, out: &mut impl Outbox) -> Chore {
        self.tick_link(out).0
    }

    /// [`Device::tick`], and whether the chore left the link something to
    /// send ([`Device::set_link_deferred`]: board code then runs
    /// [`Device::link_work`] in thread mode).
    pub fn tick_link(&mut self, out: &mut impl Outbox) -> (Chore, bool) {
        let now = self.fast_path(out);
        let c = self.next_chore();
        // The fast path settles, so the chore needs no intake first.
        let announced = self.chore(c, now, out);
        self.hal.mark(TickPhase::Chore);
        (c, announced && self.sh.house_msgs_pending())
    }

    /// The next item of [`CHORE_ROTATION`] (advances the rotation).
    pub fn next_chore(&mut self) -> Chore {
        self.h.next_chore()
    }

    /// The fast path of [`Device::tick`]: M (pins, motion, triggers, its
    /// reports), then L publishes the fault records. Returns `now`.
    pub fn fast_path(&mut self, out: &mut impl Outbox) -> Tick {
        self.fast_path_busy(out)
    }

    /// [`Device::fast_path`], out of line. This test-only wrapper has no
    /// "nothing new" shortcut (that shortcut was the step-2 wrapper's):
    /// every entry point runs its core and then settles, which is correct
    /// for the step-2 tests.
    #[inline(never)]
    fn fast_path_busy(&mut self, out: &mut impl Outbox) -> Tick {
        let before = self.sh.words().0.news();
        let now = {
            let mut mp = self.sh.motion();
            self.m.fast_path(&mut self.hal, &mut mp, out, true)
        };
        self.fast_path_settle(out, before);
        self.hal.mark(TickPhase::HouseIntake);
        self.l.flush_faults(self.sh.topic_seq(), out);
        self.hal.mark(TickPhase::Reports);
        now
    }

    /// H and L take in what M published this tick, then a full settle for
    /// whatever another entry point left unsent.
    #[inline(never)]
    fn fast_path_settle(&mut self, out: &mut impl Outbox, before: u32) {
        let (mw, _, lw) = self.sh.words();
        if mw.news() != before {
            // M announced during this tick: H disarms heaters after an M
            // fault (same tick, as before), L collects the fault record.
            if self.h.has_news(mw, lw) {
                let mut hp = self.sh.house();
                self.h.absorb(&mut self.hal, &mut hp, out, 0);
            }
            let mut lp = self.sh.link();
            self.l.collect_faults(&mut lp);
        }
        // Whatever is left (`halt`, the job calls): take it in now.
        let send = if self.defer_link { 0 } else { usize::MAX };
        self.settle_with(out, send);
    }

    /// Run housekeeping item `c` for `now` ([`Chore::Board`]: nothing;
    /// [`Chore::EddyProbeFlush`] is L's). Settles before the chore.
    pub fn housekeeping(&mut self, c: Chore, now: Tick, out: &mut impl Outbox) {
        let send = if self.defer_link { 0 } else { usize::MAX };
        self.settle_with(out, send);
        self.chore(c, now, out);
    }

    /// One chore, everything settled before it (asserted in tests).
    /// Settles what the chore handed over afterwards.
    #[inline(always)]
    fn chore(&mut self, c: Chore, now: Tick, out: &mut impl Outbox) -> bool {
        #[cfg(test)]
        {
            let (mw, _, lw) = self.sh.words();
            assert!(
                !self.h.has_news(mw, lw),
                "H not settled before a chore: {:?}",
                self.h.news_dbg(mw, lw)
            );
        }
        match c {
            Chore::EddyProbeFlush => {
                self.l
                    .flush_eddy_probe_batches(self.sh.topic_seq(), now, out);
                if H::LOAD_CELL {
                    self.l
                        .flush_load_cell_batches(self.sh.topic_seq(), now, out);
                }
                return false;
            }
            Chore::Board => return false,
            Chore::Thermal => self.h.run_thermal(&mut self.hal, &mut self.sh.house(), now),
            Chore::Credits => self.h.flush_credits(&mut self.sh.house()),
            Chore::HostWatch => {
                self.m
                    .watch_stop_inputs(&mut self.hal, &mut self.sh.motion(), now);
                self.h
                    .run_host_watch(&mut self.hal, &mut self.sh.house(), now);
            }
            Chore::Sensors => self.h.run_sensors(&mut self.hal, &mut self.sh.house(), now),
        }
        // Only H ran: settle what it handed over. (`true`: see
        // [`Device::tick_link`]; the "announced" distinction is gone with
        // the step-2 shortcut, and no caller of this test-only wrapper
        // reads the flag.)
        let send = if self.defer_link { 0 } else { usize::MAX };
        self.settle_with(out, send);
        true
    }

    /// Board code: the thread-mode supervisor stalled. Every heater off
    /// and disarmed, `SupervisorLost` latched (once). H's.
    pub fn supervisor_lost(&mut self) {
        {
            let mut hp = self.sh.house();
            self.h.supervisor_lost(&mut self.hal, &mut hp);
        }
        self.settle_quiet();
    }

    /// Board code (supervisor task): the motion interrupt stalled. Every
    /// heater off and disarmed, `MotionStalled` latched (once). L's.
    pub fn motion_stalled(&mut self) {
        {
            let mut lp = self.sh.link();
            self.l.motion_stalled(&mut self.hal, &mut lp);
        }
        self.settle_quiet();
    }

    /// Thermal commands refused since boot.
    pub fn thermal_refused(&self) -> u32 {
        self.h.thermal_refused()
    }
}

/// An outbox that takes nothing (entry points without one; the cores only
/// queue there, nothing is lost: replies need an outbox and none is due).
/// One concrete outbox type for the cores' out-of-line intake bodies
/// (`absorb_news`): compiled once instead of once per board outbox type
/// (flash on the 128 KiB G0 images). Not on the fast path.
pub(crate) struct DynOutbox<'a>(pub(crate) &'a mut dyn Outbox);

impl Outbox for DynOutbox<'_> {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.0.grant()
    }
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.0.grant_topic()
    }
    fn commit(&mut self, len: usize) {
        self.0.commit(len);
    }
}

#[cfg(test)]
#[derive(Default)]
struct NullOutbox {
    /// Grants asked for (must stay 0 in `Device::settle_quiet`).
    asked: u32,
}

#[cfg(test)]
impl Outbox for NullOutbox {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.asked += 1;
        Err(OutboxFull)
    }
    fn commit(&mut self, _len: usize) {}
}
