// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Simulated Bullet device: `bullet-fw-core` on a thread with a simulated,
//! deliberately drifting clock, reachable over any [`Link`].
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod tmc;
pub use tmc::{SimTmc2209, SimTmcBus, TmcFault};

use bullet_fw_core::{Clock, Config, Device, Outbox, OutboxFull, Pins, Sensors, StepOutput};
use bullet_link::BlockingLink;
use bullet_proto::{DriverInfo, DriverKind, LinkKind, Tick};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Motors in the default simulated device ([`SimResources::default`]).
pub const SIM_MOTORS: usize = 3;
/// Most motors a simulated device can have (a stop group's motor mask is
/// 8 bits).
pub const MAX_SIM_MOTORS: usize = 8;
/// Queue depth of the simulated device.
pub const SIM_QUEUE: usize = 16;
/// Pin schedule depth.
pub const SIM_PIN_SLOTS: usize = 8;
/// Most microsteps per motor per motion tick the simulated step generator
/// takes (as the STM32 firmware's `MAX_STEPS_PER_TICK`); more raises a
/// `Late` `StopMotion` fault after the sample, like the firmware.
pub const SIM_MAX_STEPS_PER_TICK: u8 = 8;

/// Digital inputs (trigger sources) of the default simulated device.
pub const SIM_INPUTS: usize = 2;

/// What a simulated device has: its motors (each with or without a
/// TMC2209 on a driver bus), inputs, pins and the board hash it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimResources {
    /// Per motor: `Some((bus, address))` of its TMC2209, or `None` for a
    /// plain STEP/DIR driver (no register bus, not gated).
    pub motors: Vec<Option<(u8, u8)>>,
    /// Digital trigger inputs.
    pub inputs: usize,
    /// Toggle pins.
    pub pins: u8,
    /// Board hash reported at Identify.
    pub board_hash: u64,
}

impl Default for SimResources {
    /// 3 motors with a TMC2209 each at address = motor on bus 0, 2 inputs,
    /// 4 pins, board hash 0.
    fn default() -> Self {
        Self {
            motors: (0..SIM_MOTORS as u8).map(|m| Some((0, m))).collect(),
            inputs: SIM_INPUTS,
            pins: 4,
            board_hash: 0,
        }
    }
}

impl SimResources {
    /// The resources a firmware image built from `board` exposes: motor i
    /// = i-th `stepper` (with its TMC2209 if the board has it on a
    /// `uart-bus`, bus number = that bus's position among the board's
    /// buses), inputs = `input` nodes, pins = `led` nodes, and the board
    /// hash. Errors when the board has more than [`MAX_SIM_MOTORS`]
    /// steppers.
    pub fn from_board(board: &bullet_board::Board) -> Result<Self, String> {
        use bullet_board::model::{DriverKind, ResourceKind};
        let motors: Vec<Option<(u8, u8)>> = board
            .steppers()
            .map(|(_, s)| {
                let d = s.driver.as_ref()?;
                let u = d.uart.as_ref()?;
                (d.kind == DriverKind::Tmc2209).then_some(())?;
                let bus = board
                    .buses
                    .iter()
                    .position(|b| b.name == u.bus)
                    .unwrap_or(0) as u8;
                Some((bus, u.address))
            })
            .collect();
        if motors.is_empty() || motors.len() > MAX_SIM_MOTORS {
            return Err(format!(
                "board {} has {} steppers; the simulator takes 1..={MAX_SIM_MOTORS}",
                board.id,
                motors.len()
            ));
        }
        Ok(Self {
            motors,
            inputs: board.inputs().count(),
            pins: board
                .resources
                .iter()
                .filter(|r| matches!(r.kind, ResourceKind::Led(_)))
                .count() as u8,
            board_hash: board.hash(),
        })
    }
}

/// Simulator configuration.
#[derive(Debug, Clone)]
pub struct SimConfig {
    /// Advertised (nominal) tick rate.
    pub tick_rate_hz: u32,
    /// Actual clock error in parts per million (host must estimate it).
    pub drift_ppm: f64,
    /// Tick value at simulator start.
    pub initial_tick: u32,
    /// Device ticks per motion tick.
    pub motion_tick_ticks: u32,
    /// Simulated-time speed relative to real time (1.0 = real time). Tests
    /// use < 1.0 so real-time scheduling margins grow on a loaded machine;
    /// the host's clock estimation absorbs it like any rate error.
    pub time_scale: f64,
    /// Link kind reported at Identify.
    pub link: LinkKind,
    /// Motors, inputs, pins and board hash.
    pub resources: SimResources,
    /// Step limit per motor per motion tick (reported and enforced).
    pub max_steps_per_tick: u8,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            tick_rate_hz: 10_000_000,
            drift_ppm: 75.0,
            initial_tick: 0xC000_0000,
            motion_tick_ticks: 500,
            time_scale: 1.0,
            link: LinkKind::Virtual,
            resources: SimResources::default(),
            max_steps_per_tick: SIM_MAX_STEPS_PER_TICK,
        }
    }
}

/// Simulated free-running clock: real time scaled by the drifting rate.
/// Can be frozen from a [`SimHandle`] (test hook).
#[derive(Debug, Clone)]
pub struct SimClock {
    origin: Instant,
    base: u32,
    rate: f64,
    /// `NOT_FROZEN`, or the tick the clock is frozen at.
    frozen: Arc<AtomicU64>,
}

const NOT_FROZEN: u64 = u64::MAX;

impl SimClock {
    /// New clock per `cfg`.
    pub fn new(cfg: &SimConfig) -> Self {
        Self {
            origin: Instant::now(),
            base: cfg.initial_tick,
            rate: f64::from(cfg.tick_rate_hz) * (1.0 + cfg.drift_ppm * 1e-6) * cfg.time_scale,
            frozen: Arc::new(AtomicU64::new(NOT_FROZEN)),
        }
    }

    /// Ground truth: the real instant at which the (running, unfrozen)
    /// clock reads `tick`, taking the wrap nearest to now.
    pub fn instant_of(&self, tick: Tick) -> Instant {
        let now = self.running_now();
        let d = f64::from(tick.wrapping_sub(now) as i32) / self.rate;
        let base = Instant::now();
        if d >= 0.0 {
            base + Duration::from_secs_f64(d)
        } else {
            base.checked_sub(Duration::from_secs_f64(-d))
                .unwrap_or(base)
        }
    }

    /// True tick rate (nominal x drift x time scale), ticks per real second.
    pub fn true_rate(&self) -> f64 {
        self.rate
    }

    fn running_now(&self) -> Tick {
        let t = self.origin.elapsed().as_secs_f64() * self.rate;
        // Truncation to u64 then wrap to u32 is the intended counter model.
        self.base.wrapping_add((t as u64) as u32)
    }
}

impl Clock for SimClock {
    fn now(&self) -> Tick {
        match self.frozen.load(Ordering::Relaxed) {
            NOT_FROZEN => self.running_now(),
            t => t as Tick,
        }
    }
}

/// Observable simulated outputs.
#[derive(Debug, Default, Clone)]
pub struct SimOutputs {
    /// Net microsteps emitted per motor.
    pub steps: Vec<i64>,
    /// Pin toggles: (pin, tick).
    pub toggles: Vec<(u8, Tick)>,
    /// Driver enable state per motor (`bullet/motor/enable`).
    pub enabled: Vec<bool>,
}

impl SimOutputs {
    /// Outputs of a device with `motors` motors.
    pub fn new(motors: usize) -> Self {
        Self {
            steps: vec![0; motors],
            toggles: Vec::new(),
            enabled: vec![false; motors],
        }
    }
}

/// A test-supplied input level (see [`InputSource::Custom`]).
#[derive(Clone)]
pub struct InputFn(pub Arc<dyn Fn() -> bool + Send + Sync>);

impl std::fmt::Debug for InputFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputFn")
    }
}

/// What drives a simulated digital input.
#[derive(Debug, Clone)]
pub enum InputSource {
    /// A fixed level set by the test.
    Level(bool),
    /// Any level function, read at every input poll (e.g. an endstop
    /// whose level follows the simulated toolhead position).
    Custom(InputFn),
    /// High while a motor's net microsteps (on this or another simulated
    /// device) are at least `steps` (`above`) or at most `steps`
    /// (`!above`): an endstop or probe closing at a physical position.
    Motor {
        /// The motor device's outputs ([`SimHandle::outputs_handle`]).
        outputs: Arc<Mutex<SimOutputs>>,
        /// The motor device's clock ([`SimHandle::clock`]), for the ground
        /// truth record.
        clock: SimClock,
        /// Motor index.
        motor: usize,
        /// Threshold in microsteps.
        steps: i64,
        /// Compare direction.
        above: bool,
    },
}

/// Ground truth recorded the first time an input read returned high.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputTruth {
    /// This device's tick at that read.
    pub tick: Tick,
    /// For [`InputSource::Motor`]: the motor device's tick at the same
    /// instant, and the motor's net microsteps then.
    pub motor: Option<(Tick, i64)>,
}

#[derive(Debug, Clone)]
struct SimInput {
    source: InputSource,
    truth: Option<InputTruth>,
}

type Inputs = Arc<Mutex<Vec<SimInput>>>;

fn new_inputs(n: usize) -> Inputs {
    let i = SimInput {
        source: InputSource::Level(false),
        truth: None,
    };
    Arc::new(Mutex::new(vec![i; n]))
}

/// The simulated board.
#[derive(Debug)]
pub struct SimHal {
    clock: SimClock,
    outputs: Arc<Mutex<SimOutputs>>,
    inputs: Inputs,
    sensor_phase: u16,
    tmc: Arc<Mutex<SimTmcBus>>,
    resources: SimResources,
    max_steps: u8,
    /// First sample above `max_steps` since the last check: (motor, steps).
    overrun: Option<(u8, i32)>,
}

impl Clock for SimHal {
    fn now(&self) -> Tick {
        self.clock.now()
    }
}
impl Pins for SimHal {
    fn pin_count(&self) -> u8 {
        self.resources.pins
    }
    fn toggle(&mut self, pin: u8) {
        let now = self.clock.now();
        if let Ok(mut o) = self.outputs.lock() {
            o.toggles.push((pin, now));
        }
    }
    fn input_count(&self) -> u8 {
        u8::try_from(self.resources.inputs).unwrap_or(u8::MAX)
    }
    fn read_input(&mut self, input: u8) -> bool {
        let Ok(mut inputs) = self.inputs.lock() else {
            return false;
        };
        let Some(i) = inputs.get_mut(usize::from(input)) else {
            return false;
        };
        let now = self.clock.now();
        let (v, motor) = match &i.source {
            InputSource::Level(v) => (*v, None),
            InputSource::Custom(f) => ((f.0)(), None),
            InputSource::Motor {
                outputs,
                clock,
                motor,
                steps,
                above,
            } => {
                let t = clock.now();
                let s = outputs
                    .lock()
                    .ok()
                    .and_then(|o| o.steps.get(*motor).copied())
                    .unwrap_or(0);
                let v = if *above { s >= *steps } else { s <= *steps };
                (v, Some((t, s)))
            }
        };
        if v && i.truth.is_none() {
            i.truth = Some(InputTruth { tick: now, motor });
        }
        v
    }
}
impl StepOutput for SimHal {
    fn step(&mut self, motor: u8, steps: i32) {
        if steps.unsigned_abs() > u32::from(self.max_steps) && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        if let Ok(mut o) = self.outputs.lock()
            && let Some(s) = o.steps.get_mut(usize::from(motor))
        {
            *s += i64::from(steps);
        }
    }
    fn set_enabled(&mut self, motor: u8, on: bool) {
        if let Ok(mut o) = self.outputs.lock()
            && let Some(e) = o.enabled.get_mut(usize::from(motor))
        {
            *e = on;
        }
        if let Ok(mut t) = self.tmc.lock()
            && let Some(c) = t.chips.get_mut(usize::from(motor))
        {
            c.enabled = on;
        }
    }
    /// Per [`SimResources::motors`].
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        let (_, address) = (*self.resources.motors.get(usize::from(motor))?)?;
        Some(DriverInfo {
            kind: DriverKind::Tmc2209,
            address,
            configured: false,
        })
    }
}
impl Sensors for SimHal {
    fn sensor_count(&self) -> u8 {
        1
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        self.sensor_phase = self.sensor_phase.wrapping_add(97);
        self.sensor_phase
    }
}

/// The simulated device type with `M` motors.
pub type SimDevice<const M: usize> = Device<SimHal, M, SIM_QUEUE, SIM_PIN_SLOTS>;

/// Outgoing messages plus one grant buffer sized to the link's MTU.
struct VecOut(Vec<Vec<u8>>, Vec<u8>);
impl Outbox for VecOut {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.len() >= 64 {
            return Err(OutboxFull);
        }
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        self.0.push(self.1.get(..len).unwrap_or(&[]).to_vec());
    }
}

/// Simulator errors (reported when the thread is joined).
#[derive(Debug, thiserror::Error)]
pub enum SimError {
    /// The link failed (usually: host side dropped).
    #[error("link error: {0}")]
    Link(String),
    /// The simulator thread panicked.
    #[error("simulator thread panicked")]
    Panicked,
}

/// Handle to a running simulator thread.
#[derive(Debug)]
pub struct SimHandle {
    stop: Arc<AtomicBool>,
    halt: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
    clock: SimClock,
    outputs: Arc<Mutex<SimOutputs>>,
    inputs: Inputs,
    tmc: Arc<Mutex<SimTmcBus>>,
    join: Option<JoinHandle<Result<(), SimError>>>,
}

impl SimHandle {
    /// The simulator thread has ended (link failure or panic).
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Device clock as the simulated device sees it (frozen or running).
    pub fn device_now(&self) -> Tick {
        self.clock.now()
    }

    /// Snapshot of outputs.
    pub fn outputs(&self) -> SimOutputs {
        self.outputs.lock().map(|o| o.clone()).unwrap_or_default()
    }

    /// Shared outputs, for an [`InputSource::Motor`] on another device.
    pub fn outputs_handle(&self) -> Arc<Mutex<SimOutputs>> {
        self.outputs.clone()
    }

    /// The device clock, for an [`InputSource::Motor`] on another device.
    pub fn clock(&self) -> SimClock {
        self.clock.clone()
    }

    /// Drive input `input` from `source` and forget its ground truth.
    pub fn set_input(&self, input: usize, source: InputSource) {
        if let Ok(mut i) = self.inputs.lock()
            && let Some(i) = i.get_mut(input)
        {
            *i = SimInput {
                source,
                truth: None,
            };
        }
    }

    /// Ground truth of the first high read of `input` since it was set.
    pub fn input_truth(&self, input: usize) -> Option<InputTruth> {
        self.inputs
            .lock()
            .ok()
            .and_then(|i| i.get(input).and_then(|i| i.truth))
    }

    /// The simulated TMC2209 bus (inspect registers, inject faults).
    pub fn tmc(&self) -> Arc<Mutex<SimTmcBus>> {
        self.tmc.clone()
    }

    /// Test hook: the device vanishes from the link (`true`): everything it
    /// would send and everything it receives is dropped, while it keeps
    /// running (its motors, triggers and timeouts). `false` reconnects.
    pub fn mute(&self, mute: bool) {
        self.mute.store(mute, Ordering::Relaxed);
    }

    /// Test hook: halt the device from outside, as another client's
    /// `bullet/halt` would.
    pub fn halt_device(&self) {
        self.halt.store(true, Ordering::Relaxed);
    }

    /// Test hook: the link reports a host disconnect (as a USB port close
    /// or DTR drop would): `Device::host_link_lost`.
    pub fn host_disconnect(&self) {
        self.disconnect.store(true, Ordering::Relaxed);
    }

    /// Test hook: freeze the device clock where it is (`true`) or let it
    /// run again (`false`; it jumps to real time). While frozen nothing is
    /// sampled but requests are still answered.
    /// Freezing an already frozen clock keeps the original frozen tick.
    pub fn freeze_clock(&self, freeze: bool) {
        if freeze {
            let now = u64::from(self.clock.running_now());
            // Only the first freeze takes effect.
            let _ = self.clock.frozen.compare_exchange(
                NOT_FROZEN,
                now,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        } else {
            self.clock.frozen.store(NOT_FROZEN, Ordering::Relaxed);
        }
    }

    /// Stop and join the thread.
    pub fn stop(mut self) -> Result<(), SimError> {
        self.stop.store(true, Ordering::Relaxed);
        match self.join.take() {
            Some(j) => j.join().map_err(|_| SimError::Panicked)?,
            None => Ok(()),
        }
    }
}

impl Drop for SimHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Run the device loop on the current thread until `stop` is set or the link fails.
pub fn run<L: BlockingLink>(
    link: L,
    cfg: SimConfig,
    outputs: Arc<Mutex<SimOutputs>>,
    stop: &AtomicBool,
) -> Result<(), SimError>
where
    L::Error: std::fmt::Debug,
{
    let hooks = Hooks {
        halt: Arc::default(),
        mute: Arc::default(),
        disconnect: Arc::default(),
        clock: SimClock::new(&cfg),
        inputs: new_inputs(cfg.resources.inputs),
        tmc: new_tmc(&cfg.resources),
    };
    run_with(link, cfg, outputs, stop, hooks)
}

struct Hooks {
    halt: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
    clock: SimClock,
    inputs: Inputs,
    tmc: Arc<Mutex<SimTmcBus>>,
}

fn new_tmc(r: &SimResources) -> Arc<Mutex<SimTmcBus>> {
    Arc::new(Mutex::new(SimTmcBus::for_motors(&r.motors)))
}

fn run_with<L: BlockingLink>(
    link: L,
    cfg: SimConfig,
    outputs: Arc<Mutex<SimOutputs>>,
    stop: &AtomicBool,
    hooks: Hooks,
) -> Result<(), SimError>
where
    L::Error: std::fmt::Debug,
{
    // The motor count is a const generic of the device core.
    match cfg.resources.motors.len() {
        1 => run_n::<1, L>(link, cfg, outputs, stop, hooks),
        2 => run_n::<2, L>(link, cfg, outputs, stop, hooks),
        3 => run_n::<3, L>(link, cfg, outputs, stop, hooks),
        4 => run_n::<4, L>(link, cfg, outputs, stop, hooks),
        5 => run_n::<5, L>(link, cfg, outputs, stop, hooks),
        6 => run_n::<6, L>(link, cfg, outputs, stop, hooks),
        7 => run_n::<7, L>(link, cfg, outputs, stop, hooks),
        _ => run_n::<MAX_SIM_MOTORS, L>(link, cfg, outputs, stop, hooks),
    }
}

fn run_n<const M: usize, L: BlockingLink>(
    mut link: L,
    cfg: SimConfig,
    outputs: Arc<Mutex<SimOutputs>>,
    stop: &AtomicBool,
    hooks: Hooks,
) -> Result<(), SimError>
where
    L::Error: std::fmt::Debug,
{
    if let Ok(mut o) = outputs.lock() {
        let n = cfg.resources.motors.len();
        o.steps.resize(n, 0);
        o.enabled.resize(n, false);
    }
    let hal = SimHal {
        clock: hooks.clock,
        outputs,
        inputs: hooks.inputs,
        sensor_phase: 0,
        tmc: hooks.tmc.clone(),
        resources: cfg.resources.clone(),
        max_steps: cfg.max_steps_per_tick,
        overrun: None,
    };
    let mut dev: SimDevice<M> = Device::new(
        hal,
        Config {
            board_hash: cfg.resources.board_hash,
            link: cfg.link,
            tick_rate_hz: cfg.tick_rate_hz,
            motion_tick_ticks: cfg.motion_tick_ticks,
            max_segment_order: 3,
            // The receive limit is the link's: 255 on CAN, more elsewhere.
            max_message: u16::try_from(link.mtu()).unwrap_or(u16::MAX),
            max_steps_per_tick: cfg.max_steps_per_tick,
        },
    );
    let mut buf = vec![0u8; link.mtu()];
    let mut out = VecOut(Vec::new(), vec![0; link.mtu()]);
    while !stop.load(Ordering::Relaxed) {
        let muted = hooks.mute.load(Ordering::Relaxed);
        match link.recv_timeout(&mut buf, Duration::from_micros(20)) {
            Ok(Some(_)) if muted => {}
            Ok(Some(n)) => dev.handle(buf.get(..n).unwrap_or(&[]), &mut out),
            Ok(None) => {}
            Err(e) => return Err(SimError::Link(format!("{e:?}"))),
        }
        if hooks.halt.swap(false, Ordering::Relaxed) {
            dev.halt();
        }
        if hooks.disconnect.swap(false, Ordering::Relaxed) {
            dev.host_link_lost();
        }
        dev.poll(&mut out);
        if let Some((motor, steps)) = dev.hal_mut().overrun.take() {
            // As the firmware: all steps were emitted, then the fault.
            let tick = dev.hal().clock.now();
            dev.raise_fault(bullet_proto::Fault {
                source: bullet_proto::FaultSource::Motor(motor),
                code: bullet_proto::FaultCode::Late,
                severity: bullet_proto::Severity::StopMotion,
                tick,
                detail: steps.unsigned_abs(),
            });
        }
        // The driver bus runs outside `handle`, as on hardware.
        if let Some(job) = dev.take_driver_job() {
            let bus = cfg
                .resources
                .motors
                .get(usize::from(job.motor))
                .copied()
                .flatten()
                .map_or(0, |(b, _)| b);
            let r = match hooks.tmc.lock() {
                Ok(mut b) => b.transact_on(bus, job.driver.address, job.op()),
                Err(_) => Err(bullet_proto::DriverError::Bus),
            };
            dev.finish_driver_job(r, &mut out);
        }
        if muted {
            out.0.clear();
        }
        for m in out.0.drain(..) {
            link.send(&m)
                .map_err(|e| SimError::Link(format!("{e:?}")))?;
        }
    }
    Ok(())
}

/// Spawn the simulator on its own thread.
pub fn spawn<L>(link: L, cfg: SimConfig) -> SimHandle
where
    L: BlockingLink + Send + 'static,
    L::Error: std::fmt::Debug,
{
    let stop = Arc::new(AtomicBool::new(false));
    let outputs = Arc::new(Mutex::new(SimOutputs::new(cfg.resources.motors.len())));
    let (s2, o2) = (stop.clone(), outputs.clone());
    let clock = SimClock::new(&cfg);
    let halt = Arc::new(AtomicBool::new(false));
    let mute = Arc::new(AtomicBool::new(false));
    let disconnect = Arc::new(AtomicBool::new(false));
    let inputs = new_inputs(cfg.resources.inputs);
    let tmc = new_tmc(&cfg.resources);
    let hooks = Hooks {
        halt: halt.clone(),
        mute: mute.clone(),
        disconnect: disconnect.clone(),
        clock: clock.clone(),
        inputs: inputs.clone(),
        tmc: tmc.clone(),
    };
    let join = std::thread::spawn(move || run_with(link, cfg, o2, &s2, hooks));
    SimHandle {
        stop,
        halt,
        mute,
        disconnect,
        clock,
        outputs,
        inputs,
        tmc,
        join: Some(join),
    }
}

/// A simulated device behind a pty: the device side runs the stream framing
/// (`bullet_link::serial`) on the pty master; a client opens [`PtySim::path`]
/// like a real USB serial device.
#[cfg(feature = "serial")]
#[derive(Debug)]
pub struct PtySim {
    /// Simulator handle.
    pub handle: SimHandle,
    /// Path of the pty slave to open (e.g. `/dev/pts/7`).
    pub path: String,
    /// Kept open so the master does not see a hang-up between clients.
    _slave: serialport::TTYPort,
}

/// Spawn the simulator on a new pty pair.
#[cfg(feature = "serial")]
pub fn spawn_pty(cfg: SimConfig) -> Result<PtySim, SimError> {
    use serialport::SerialPort as _;
    let (master, slave) = serialport::TTYPort::pair().map_err(|e| SimError::Link(e.to_string()))?;
    let path = slave
        .name()
        .ok_or_else(|| SimError::Link("pty has no name".into()))?;
    let link =
        bullet_link::serial::SerialLink::new(master).map_err(|e| SimError::Link(e.to_string()))?;
    Ok(PtySim {
        handle: spawn(link, cfg),
        path,
        _slave: slave,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freeze_is_idempotent() {
        let (a, _b) = bullet_link::mem::link_pair(255);
        let h = spawn(a, SimConfig::default());
        h.freeze_clock(true);
        let t = h.device_now();
        std::thread::sleep(Duration::from_millis(20));
        h.freeze_clock(true);
        assert_eq!(h.device_now(), t);
        h.freeze_clock(false);
        assert_ne!(h.device_now(), t);
        drop(_b);
        let _ = h.stop();
    }
}
