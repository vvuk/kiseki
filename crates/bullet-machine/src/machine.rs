// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machine: devices from a printer config, their supervision, and
//! motion in toolhead space.

use crate::MachineError;
use crate::kinematics::Kinematics;
use crate::planner::{self, Phases, Profile};
use bullet_config::{Axis, DeviceConfig, HostLossTimeout, LinkClass, PrinterConfig, Transport};
use bullet_host::motion::Mirror;
use bullet_host::relay::{Hub, HubConfig, HubLink};
use bullet_host::trigger::Device;
use bullet_host::{Client, Event, HostError};
use bullet_motion_eval::{ONE, RawPosition};
use bullet_proto::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Machine life cycle (see `docs/host-architecture.md`, "Machine").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No device connected yet.
    Disconnected,
    /// Every device identified and checked against the config; clocks
    /// synchronised. Drivers not configured.
    Connected,
    /// Drivers configured; motors released.
    Configured,
    /// Motors enabled (holding); moves and homing allowed.
    Ready,
    /// A device fault, link loss or failed move: every reachable device
    /// was halted, homing is lost. Needs [`Machine::recover`].
    Faulted(String),
    /// Halted and released by [`Machine::shutdown`]; final.
    Shutdown,
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            State::Disconnected => f.write_str("disconnected"),
            State::Connected => f.write_str("connected (drivers not configured)"),
            State::Configured => f.write_str("configured (motors released)"),
            State::Ready => f.write_str("ready (motors enabled)"),
            State::Faulted(r) => write!(f, "faulted ({r})"),
            State::Shutdown => f.write_str("shut down"),
        }
    }
}

/// A device link, as opened from the config or provided by a simulator.
pub enum MachineLink {
    /// In-memory link (simulator).
    Mem(bullet_link::mem::MemLink),
    /// Serial port or pty (USB CDC-ACM, UART, `bullet-sim --pty`).
    Serial(bullet_link::serial::SerialLink),
    /// SocketCAN.
    #[cfg(feature = "socketcan")]
    Can(bullet_link::canlink::CanLink<bullet_link::socketcan_io::SocketCanIo>),
}

impl std::fmt::Debug for MachineLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MachineLink::Mem(_) => "MachineLink::Mem",
            MachineLink::Serial(_) => "MachineLink::Serial",
            #[cfg(feature = "socketcan")]
            MachineLink::Can(_) => "MachineLink::Can",
        })
    }
}

/// CAN ids of node `id`: (host sends, device sends). PROPOSED.
pub fn can_ids(node_id: u8) -> (u32, u32) {
    let base = 0x100 + 2 * u32::from(node_id);
    (base, base + 1)
}

/// Open every device's link as the config says. Devices with
/// `Transport::Sim` cannot be opened here (use `sim::SimPrinter`).
pub fn open_links(cfg: &PrinterConfig) -> Result<Vec<MachineLink>, MachineError> {
    cfg.devices
        .iter()
        .map(|d| match &d.link.transport {
            Transport::Serial { path } => bullet_link::serial::SerialLink::open(path)
                .map(MachineLink::Serial)
                .map_err(|e| MachineError::Open {
                    device: d.name.clone(),
                    link: path.clone(),
                    msg: e.to_string(),
                }),
            #[cfg(feature = "socketcan")]
            Transport::Can { interface, node_id } => {
                let (tx, rx) = can_ids(*node_id);
                bullet_link::socketcan_io::SocketCanIo::open(interface)
                    .map(|io| MachineLink::Can(bullet_link::canlink::CanLink::new(io, tx, rx)))
                    .map_err(|e| MachineError::Open {
                        device: d.name.clone(),
                        link: interface.clone(),
                        msg: format!("{e:?}"),
                    })
            }
            #[cfg(not(feature = "socketcan"))]
            Transport::Can { interface, .. } => Err(MachineError::Open {
                device: d.name.clone(),
                link: interface.clone(),
                msg: "this build has no SocketCAN support (feature `socketcan`)".into(),
            }),
            Transport::Sim => Err(MachineError::Open {
                device: d.name.clone(),
                link: "sim".into(),
                msg: "`sim=#true` devices need the simulator (`--sim`)".into(),
            }),
        })
        .collect()
}

/// Options.
#[derive(Debug, Clone, Copy)]
pub struct MachineOptions {
    /// Time from planning a move to its start on every device (covers
    /// sending the segments to every motor). PROPOSED 100 ms.
    pub lead: Duration,
    /// Clock sample interval of the background clock service (and during
    /// moves). PROPOSED 100 ms: with the 64-sample window that is 6.4 s of
    /// history, and a model is never older than the 1 s the triggered-move
    /// policy asks for.
    pub clock_interval: Duration,
    /// Re-sync when a model is older than this or worse than
    /// `max_uncertainty` before a move (normally the service keeps it
    /// fresh; this is the backstop).
    pub max_age: Duration,
    /// See `max_age`.
    pub max_uncertainty: Duration,
    /// Hub (link threads) options.
    pub hub: HubConfig,
    /// Driver settle time after enable (TMC2209: `ENABLE_SETTLE`).
    pub settle: Duration,
    /// Clock samples at connect.
    pub connect_samples: usize,
}

impl Default for MachineOptions {
    fn default() -> Self {
        Self {
            lead: Duration::from_millis(100),
            clock_interval: Duration::from_millis(100),
            max_age: Duration::from_secs(1),
            max_uncertainty: Duration::from_micros(250),
            hub: HubConfig::default(),
            settle: bullet_host::tmc2209::ENABLE_SETTLE,
            connect_samples: 24,
        }
    }
}

/// One motor as the machine tracks it.
#[derive(Debug, Clone)]
pub(crate) struct Motor {
    pub stepper: String,
    pub device: usize,
    pub index: u8,
    /// Microsteps per mm of motor travel.
    pub spm: f64,
    /// -1 for `invert-direction`.
    pub sign: f64,
    /// Device position (bit-exact with the device).
    pub raw: RawPosition,
    /// Machine-frame motor travel at device position 0 (set by homing).
    pub offset_mm: f64,
}

impl Motor {
    /// Machine-frame travel (mm) at the whole microstep of device position
    /// `raw` (where the motor physically is: the device emits a step when
    /// the whole part changes).
    pub fn mm_at(&self, raw: RawPosition) -> f64 {
        let n = (raw >> bullet_motion_eval::FRAC_BITS) as i64;
        self.sign * n as f64 / self.spm + self.offset_mm
    }
    /// Microsteps the motor stands at (the device's whole microsteps).
    pub fn usteps(&self) -> i64 {
        (self.raw >> bullet_motion_eval::FRAC_BITS) as i64
    }
    /// Machine-frame travel at the whole microstep it stands at.
    pub fn mm(&self) -> f64 {
        self.sign * self.usteps() as f64 / self.spm + self.offset_mm
    }
    /// Device target (microstep `n`, aimed at its middle so wire rounding
    /// cannot land on the neighbour) for machine-frame travel `mm`.
    pub fn target_for(&self, mm: f64) -> (i64, RawPosition) {
        let n = ((mm - self.offset_mm) * self.spm * self.sign).round() as i64;
        (n, i128::from(n) * i128::from(ONE) + i128::from(ONE / 2))
    }
}

/// Per-device status.
#[derive(Debug, Clone)]
pub struct DeviceStatus {
    /// Name.
    pub name: String,
    /// Board id.
    pub board: String,
    /// Clock rate error vs nominal, ppm.
    pub ppm: f64,
    /// Clock model uncertainty now.
    pub uncertainty: Duration,
    /// Clock samples in the model.
    pub samples: usize,
    /// Link failure, if any.
    pub link_failed: Option<String>,
}

/// Machine status.
#[derive(Debug, Clone)]
pub struct Status {
    /// State.
    pub state: State,
    /// Homed axes (X, Y, Z).
    pub homed: [bool; 3],
    /// Toolhead position (meaningful for homed axes).
    pub position: [f64; 3],
    /// Devices.
    pub devices: Vec<DeviceStatus>,
    /// Background clock samples taken since connect.
    pub clock_samples: u64,
}

/// A motor's position.
#[derive(Debug, Clone, PartialEq)]
pub struct MotorPosition {
    /// Stepper name.
    pub stepper: String,
    /// Device name.
    pub device: String,
    /// Device motor index.
    pub index: u8,
    /// Whole microsteps.
    pub usteps: i64,
    /// Machine-frame travel, mm.
    pub mm: f64,
}

/// Where the machine is.
#[derive(Debug, Clone, PartialEq)]
pub struct Position {
    /// Toolhead X, Y, Z (mm), from the motors' whole microsteps.
    pub toolhead: [f64; 3],
    /// Homed axes.
    pub homed: [bool; 3],
    /// Motors.
    pub motors: Vec<MotorPosition>,
}

/// Result of one move.
#[derive(Debug, Clone)]
pub struct MoveReport {
    /// Toolhead distance, mm.
    pub distance: f64,
    /// Planned duration, s.
    pub duration: f64,
    /// The common host start instant.
    pub start_at: Instant,
    /// Per motor: (machine motor index, device, device start tick,
    /// segments, motion ticks).
    pub motors: Vec<(usize, usize, Tick, usize, u64)>,
    /// Max wire-rounding bound over the motors, microsteps.
    pub rounding_bound: f64,
    /// Per involved device: its clock model's uncertainty at the start
    /// instant (the start tick's error bound for symmetric link delay).
    pub start_uncertainty: Vec<(usize, Duration)>,
}

pub(crate) struct Inner {
    pub cfg: Arc<PrinterConfig>,
    pub kin: Kinematics,
    pub opts: MachineOptions,
    // Devices before the hub: their clients hold hub links.
    pub devs: Vec<Device<HubLink>>,
    pub hub: Hub,
    pub motors: Vec<Motor>,
    pub state: State,
    pub homed: [bool; 3],
    pub seq: u8,
    pub last_sample: Vec<Instant>,
    pub clock_samples: u64,
}

/// A printer: its devices and motion.
pub struct Machine {
    inner: Arc<Mutex<Inner>>,
    cfg: Arc<PrinterConfig>,
    stop: Arc<AtomicBool>,
    service: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Machine")
            .field("config", &self.cfg.file)
            .finish()
    }
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Machine {
    /// Connect every device (`links[i]` is device `i` of the config) and
    /// check it against the config: identify (schema hash, protocol
    /// version), board hash, link kind, motor and input counts, driver
    /// kind and address; then synchronise clocks and start the background
    /// clock service. Ends in [`State::Connected`].
    pub fn connect(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
    ) -> Result<Machine, MachineError> {
        if links.len() != cfg.devices.len() {
            return Err(MachineError::Plan(format!(
                "{} links for {} devices",
                links.len(),
                cfg.devices.len()
            )));
        }
        let kin = Kinematics::from_config(&cfg).map_err(MachineError::Plan)?;
        let mut hub = Hub::with_config(opts.hub);
        let hub_links: Vec<HubLink> = links
            .into_iter()
            .map(|l| match l {
                MachineLink::Mem(m) => hub.attach(m),
                MachineLink::Serial(s) => hub.attach(s),
                #[cfg(feature = "socketcan")]
                MachineLink::Can(c) => hub.attach(c),
            })
            .collect();
        let mut devs = Vec::new();
        for (d, link) in cfg.devices.iter().zip(hub_links) {
            let desc = match &d.link.transport {
                Transport::Serial { path } => path.clone(),
                Transport::Can { interface, node_id } => format!("{interface} node {node_id}"),
                Transport::Sim => "the simulator".into(),
            };
            let dev =
                Device::connect(Client::new(link), opts.connect_samples).map_err(|e| match e {
                    HostError::Timeout(_) | HostError::Link(_) => MachineError::NoAnswer {
                        device: d.name.clone(),
                        link: desc.clone(),
                        source: e,
                    },
                    e => MachineError::Device {
                        device: d.name.clone(),
                        source: e,
                    },
                })?;
            let expected = d.board.hash();
            if dev.info.board_hash != expected {
                return Err(MachineError::BoardMismatch {
                    device: d.name.clone(),
                    board: d.board.id.clone(),
                    file: d.board_file.display().to_string(),
                    expected,
                    got: dev.info.board_hash,
                });
            }
            let want = match d.link.kind {
                LinkClass::Usb => LinkKind::Usb,
                LinkClass::Can => LinkKind::Can,
                LinkClass::Uart => LinkKind::Uart,
            };
            if dev.info.link != want {
                return Err(MachineError::LinkMismatch {
                    device: d.name.clone(),
                    link: d.link.name.clone(),
                    expected: want,
                    got: dev.info.link,
                });
            }
            let mut dev = dev;
            apply_host_timeout(&mut dev, d)?;
            devs.push(dev);
        }
        let mut motors = Vec::new();
        for s in &cfg.steppers {
            let caps = devs[s.motor.device].info.caps;
            let dname = &cfg.devices[s.motor.device].name;
            if s.motor.index >= caps.motors {
                return Err(MachineError::MissingResource {
                    device: dname.clone(),
                    what: format!(
                        "stepper `{}` uses motor {} ({}), the device has {} motors",
                        s.name, s.motor.index, s.motor.name, caps.motors
                    ),
                });
            }
            if caps.queue_depth < 4 || caps.groups < 1 {
                return Err(MachineError::MissingResource {
                    device: dname.clone(),
                    what: format!(
                        "queue depth {} and {} stop groups; need at least 4 and 1",
                        caps.queue_depth, caps.groups
                    ),
                });
            }
            if let Some(e) = &s.endstop {
                let ecaps = devs[e.device].info.caps;
                if e.index >= ecaps.inputs {
                    return Err(MachineError::MissingResource {
                        device: cfg.devices[e.device].name.clone(),
                        what: format!(
                            "endstop {} is input {}, the device has {} inputs",
                            e.name, e.index, ecaps.inputs
                        ),
                    });
                }
            }
            let info = devs[s.motor.device]
                .client
                .driver_info(s.motor.index)
                .map_err(|e| MachineError::Device {
                    device: dname.clone(),
                    source: e,
                })?;
            match (&s.driver, info) {
                (Some(want), Some(got)) => {
                    if got.kind != DriverKind::Tmc2209 || got.address != want.address {
                        return Err(MachineError::DriverMismatch {
                            stepper: s.name.clone(),
                            msg: format!(
                                "device reports {:?} at address {}, the board file says TMC2209 at {}",
                                got.kind, got.address, want.address
                            ),
                        });
                    }
                }
                (None, None) => {}
                (Some(_), None) => {
                    return Err(MachineError::DriverMismatch {
                        stepper: s.name.clone(),
                        msg: "the device has no driver register bus for this motor".into(),
                    });
                }
                (None, Some(_)) => {
                    return Err(MachineError::DriverMismatch {
                        stepper: s.name.clone(),
                        msg: "the device has a driver register bus the config does not configure"
                            .into(),
                    });
                }
            }
            let p = devs[s.motor.device]
                .client
                .request::<bullet_proto::Position>(&GetPosition {
                    motor: s.motor.index,
                })
                .map_err(|e| MachineError::Device {
                    device: dname.clone(),
                    source: e,
                })?
                .map_err(|e| MachineError::Device {
                    device: dname.clone(),
                    source: HostError::Invalid(format!("{e:?}")),
                })?;
            motors.push(Motor {
                stepper: s.name.clone(),
                device: s.motor.device,
                index: s.motor.index,
                spm: s.steps_per_mm(),
                sign: if s.invert { -1.0 } else { 1.0 },
                raw: p.position,
                offset_mm: 0.0,
            });
        }
        let n = devs.len();
        let cfg = Arc::new(cfg);
        let inner = Arc::new(Mutex::new(Inner {
            cfg: cfg.clone(),
            kin,
            opts,
            devs,
            hub,
            motors,
            state: State::Connected,
            homed: [false; 3],
            seq: 0,
            last_sample: vec![Instant::now(); n],
            clock_samples: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let service = {
            let (inner, stop) = (inner.clone(), stop.clone());
            std::thread::Builder::new()
                .name("machine-service".into())
                .spawn(move || service_loop(&inner, &stop))
                .ok()
        };
        Ok(Machine {
            inner,
            cfg,
            stop,
            service,
        })
    }

    /// [`Machine::connect`] then [`Machine::configure`].
    pub fn start(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
    ) -> Result<Machine, MachineError> {
        let m = Self::connect(cfg, links, opts)?;
        m.configure()?;
        Ok(m)
    }

    /// The config.
    pub fn config(&self) -> &PrinterConfig {
        &self.cfg
    }

    /// Configure every driver from the config (TMC2209 setup, verified,
    /// then "configured" on the device). Motors left enabled by an earlier
    /// session are released first. Connected -> Configured.
    pub fn configure(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        match g.state {
            State::Connected | State::Configured => {}
            ref s => {
                return Err(MachineError::State {
                    op: "configure drivers",
                    state: s.clone(),
                });
            }
        }
        let cfg = g.cfg.clone();
        for s in &cfg.steppers {
            let Some(d) = &s.driver else { continue };
            // The service thread is locked out meanwhile: keep every
            // device's host-loss timer fed between driver setups.
            g.service(&[]).map_err(MachineError::Faulted)?;
            let dname = cfg.devices[s.motor.device].name.clone();
            let c = &mut g.devs[s.motor.device].client;
            let p = c
                .request::<bullet_proto::Position>(&GetPosition {
                    motor: s.motor.index,
                })
                .map_err(|e| MachineError::Device {
                    device: dname.clone(),
                    source: e,
                })?;
            if p.is_ok_and(|p| p.enabled) {
                c.enable_motor(s.motor.index, false)
                    .map_err(|e| MachineError::Device {
                        device: dname.clone(),
                        source: e,
                    })?;
            }
            let settings = bullet_host::tmc2209::Settings {
                sense_ohm: d.sense_ohm,
                run_current: d.run_current,
                hold_fraction: d.hold_fraction,
                microsteps: s.microsteps,
                interpolate: d.interpolate,
                chopper: match d.chopper {
                    bullet_config::Chopper::StealthChop => {
                        bullet_host::tmc2209::Chopper::StealthChop
                    }
                    bullet_config::Chopper::SpreadCycle => {
                        bullet_host::tmc2209::Chopper::SpreadCycle
                    }
                },
                ..bullet_host::tmc2209::Settings::new(d.sense_ohm, d.run_current)
            };
            bullet_host::tmc2209::setup(c, s.motor.index, &settings).map_err(|e| {
                MachineError::DriverSetup {
                    stepper: s.name.clone(),
                    source: e,
                }
            })?;
        }
        g.state = State::Configured;
        Ok(())
    }

    /// Energise every motor and wait the driver settle time.
    /// Configured -> Ready.
    pub fn enable(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        match g.state {
            State::Configured | State::Ready => {}
            ref s => {
                return Err(MachineError::State {
                    op: "enable motors",
                    state: s.clone(),
                });
            }
        }
        let cfg = g.cfg.clone();
        let mut changed = false;
        for i in 0..g.motors.len() {
            let (d, m) = (g.motors[i].device, g.motors[i].index);
            let was = g.devs[d]
                .client
                .request::<bullet_proto::Position>(&GetPosition { motor: m })
                .ok()
                .and_then(Result::ok)
                .is_some_and(|p| p.enabled);
            g.devs[d]
                .client
                .enable_motor(m, true)
                .map_err(|e| MachineError::Device {
                    device: cfg.devices[d].name.clone(),
                    source: e,
                })?;
            changed |= !was;
        }
        if changed {
            std::thread::sleep(g.opts.settle);
        }
        g.state = State::Ready;
        Ok(())
    }

    /// Release every motor. Homing is lost (released motors can be moved
    /// by hand). Ready -> Configured.
    pub fn disable(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        match g.state {
            State::Configured | State::Ready => {}
            ref s => {
                return Err(MachineError::State {
                    op: "disable motors",
                    state: s.clone(),
                });
            }
        }
        g.release_all().map_err(|(d, e)| MachineError::Device {
            device: d,
            source: e,
        })?;
        g.homed = [false; 3];
        g.state = State::Configured;
        Ok(())
    }

    /// Current state.
    pub fn state(&self) -> State {
        lock(&self.inner).state.clone()
    }

    /// Homed axes.
    pub fn homed(&self) -> [bool; 3] {
        lock(&self.inner).homed
    }

    /// Status (state, position, clocks).
    pub fn status(&self) -> Status {
        let g = lock(&self.inner);
        let now = Instant::now();
        Status {
            state: g.state.clone(),
            homed: g.homed,
            position: g.toolhead(),
            devices: g
                .devs
                .iter()
                .enumerate()
                .map(|(i, d)| DeviceStatus {
                    name: g.cfg.devices[i].name.clone(),
                    board: g.cfg.devices[i].board.id.clone(),
                    ppm: d.clock.ppm(),
                    uncertainty: d.clock.uncertainty(now),
                    samples: d.clock.len(),
                    link_failed: g.hub.link_failed(i),
                })
                .collect(),
            clock_samples: g.clock_samples,
        }
    }

    /// Toolhead and motor positions.
    pub fn position(&self) -> Position {
        let g = lock(&self.inner);
        Position {
            toolhead: g.toolhead(),
            homed: g.homed,
            motors: g
                .motors
                .iter()
                .map(|m| MotorPosition {
                    stepper: m.stepper.clone(),
                    device: g.cfg.devices[m.device].name.clone(),
                    index: m.index,
                    usteps: m.usteps(),
                    mm: m.mm(),
                })
                .collect(),
        }
    }

    /// The motor microsteps a toolhead position maps to (what a move to
    /// `p` ends at), per motor in config order.
    pub fn motor_targets(&self, p: [f64; 3]) -> Vec<i64> {
        let g = lock(&self.inner);
        let mm = g.kin.motors_from_toolhead(p);
        g.motors
            .iter()
            .zip(mm)
            .map(|(m, v)| m.target_for(v).0)
            .collect()
    }

    /// Move the toolhead in a straight line to `target` (absent axes keep
    /// their position) at `feed` mm/s (capped by the limits), from rest to
    /// rest. Every moved axis must be homed and the target inside the axis
    /// limits.
    pub fn move_to(&self, target: [Option<f64>; 3], feed: f64) -> Result<MoveReport, MachineError> {
        let mut g = lock(&self.inner);
        g.require_ready("move")?;
        let cur = g.toolhead();
        let mut p = cur;
        let mut unhomed = String::new();
        for a in Axis::ALL {
            let i = a.index();
            if let Some(v) = target[i] {
                let ac = g.cfg.axis(a);
                if !v.is_finite() || v < ac.min || v > ac.max {
                    return Err(MachineError::OutOfLimits {
                        axis: a,
                        value: v,
                        min: ac.min,
                        max: ac.max,
                    });
                }
                if !g.homed[i] && (v - cur[i]).abs() > 1e-9 {
                    unhomed.push_str(a.name());
                }
                p[i] = v;
            }
        }
        if !unhomed.is_empty() {
            return Err(MachineError::NotHomed {
                axes: unhomed.to_uppercase(),
            });
        }
        g.move_toolhead(cur, p, feed, None)
    }

    /// Home `axes` (empty: X, Y, Z in that order). See `homing`.
    pub fn home(&self, axes: &[Axis]) -> Result<Vec<crate::HomingReport>, MachineError> {
        let mut g = lock(&self.inner);
        g.require_ready("home")?;
        let axes: Vec<Axis> = if axes.is_empty() {
            Axis::ALL.to_vec()
        } else {
            let mut v = axes.to_vec();
            v.sort();
            v.dedup();
            v
        };
        let mut out = Vec::new();
        for a in axes {
            out.push(g.home_axis(a)?);
        }
        Ok(out)
    }

    /// After a fault: clear every device's fault, re-read every motor's
    /// position (re-anchor), and go back to Ready (all motors still
    /// enabled), Configured (released) or Connected (a driver lost its
    /// configuration). Fails, staying faulted, if a link is lost (restart
    /// the machine) or a device does not answer. Homing stays lost.
    pub fn recover(&self) -> Result<State, MachineError> {
        let mut g = lock(&self.inner);
        if !matches!(g.state, State::Faulted(_)) {
            return Ok(g.state.clone());
        }
        g.recover()?;
        Ok(g.state.clone())
    }

    /// Halt every device and release every motor; the machine is then
    /// shut down (final). Errors are collected, not fatal: every device is
    /// tried.
    pub fn shutdown(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        if g.state == State::Shutdown {
            return Ok(());
        }
        g.halt_all();
        let r = g.release_all();
        g.state = State::Shutdown;
        g.homed = [false; 3];
        self.stop.store(true, Ordering::Relaxed);
        r.map_err(|(d, e)| MachineError::Device {
            device: d,
            source: e,
        })
    }

    /// Test and tool hook: run `f` with the connected devices and the hub
    /// (the machine is locked meanwhile).
    pub fn with_devices<R>(&self, f: impl FnOnce(&mut [Device<HubLink>], &Hub) -> R) -> R {
        let mut g = lock(&self.inner);
        let Inner { devs, hub, .. } = &mut *g;
        f(devs, hub)
    }
}

impl Drop for Machine {
    /// Stops the service thread and halts every device (motors keep their
    /// enable state; [`Machine::shutdown`] also releases them).
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.service.take() {
            let _ = h.join();
        }
        let mut g = lock(&self.inner);
        if g.state != State::Shutdown {
            g.halt_all();
        }
    }
}

/// Set the device's host-loss timeout from the config and check the
/// device's answer.
fn apply_host_timeout(dev: &mut Device<HubLink>, d: &DeviceConfig) -> Result<(), MachineError> {
    let want = match d.host_loss_timeout {
        HostLossTimeout::Off => HostTimeout::Off,
        HostLossTimeout::Millis(ms) => HostTimeout::Millis(ms),
    };
    let got = dev
        .client
        .host_timeout(Some(want))
        .map_err(|e| MachineError::Device {
            device: d.name.clone(),
            source: e,
        })?;
    if got != want {
        return Err(MachineError::Device {
            device: d.name.clone(),
            source: HostError::Protocol(format!(
                "host-loss timeout set to {want:?}, device reports {got:?}"
            )),
        });
    }
    Ok(())
}

/// Background service: keeps every clock model fresh, notices device
/// faults and failed links while the machine is idle (an operation in
/// progress holds the lock and services the devices itself).
fn service_loop(inner: &Mutex<Inner>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        let Ok(mut g) = inner.try_lock() else {
            continue;
        };
        if let Err(reason) = g.service(&[]) {
            g.fault(reason);
        }
    }
}

impl Inner {
    pub(crate) fn require_ready(&self, op: &'static str) -> Result<(), MachineError> {
        match &self.state {
            State::Ready => Ok(()),
            State::Faulted(r) => Err(MachineError::Faulted(r.clone())),
            s => Err(MachineError::State {
                op,
                state: s.clone(),
            }),
        }
    }

    fn dname(&self, d: usize) -> String {
        self.cfg.devices[d].name.clone()
    }

    /// Toolhead from the motors' whole microsteps.
    pub(crate) fn toolhead(&self) -> [f64; 3] {
        let mm: Vec<f64> = self.motors.iter().map(Motor::mm).collect();
        self.kin.toolhead_from_motors(&mm)
    }

    /// One service pass: pump every device's events (a fault is an
    /// error), check the hub links, and take a clock sample on every device
    /// whose last one is older than the interval. `skip_events` devices'
    /// events are left queued (an operation is reading them).
    pub(crate) fn service(&mut self, skip_events: &[usize]) -> Result<(), String> {
        if !matches!(
            self.state,
            State::Connected | State::Configured | State::Ready
        ) {
            return Ok(());
        }
        for i in 0..self.devs.len() {
            if let Some(e) = self.hub.link_failed(i) {
                return Err(format!("device `{}` link lost: {e}", self.dname(i)));
            }
            if !skip_events.contains(&i) {
                let d = &mut self.devs[i];
                d.client
                    .pump(Duration::ZERO)
                    .map_err(|e| format!("device `{}`: {e}", self.cfg.devices[i].name))?;
                for ev in d.client.drain_events() {
                    if let Event::Fault(f) = ev {
                        return Err(format!(
                            "device `{}` fault {:?} ({:?}, {:?})",
                            self.cfg.devices[i].name, f.code, f.source, f.severity
                        ));
                    }
                }
            }
            if self.last_sample[i].elapsed() >= self.opts.clock_interval {
                self.sample(i)?;
            }
        }
        Ok(())
    }

    fn sample(&mut self, i: usize) -> Result<(), String> {
        let d = &mut self.devs[i];
        match d.client.clock_sample() {
            Ok((t0, tick, t1)) => {
                d.clock.add(t0, tick, t1);
                self.last_sample[i] = Instant::now();
                self.clock_samples += 1;
                Ok(())
            }
            Err(e) => Err(format!(
                "device `{}` stopped answering ({e})",
                self.cfg.devices[i].name
            )),
        }
    }

    /// Bring `d`'s clock model within the move policy (age, uncertainty).
    fn ensure_clock(&mut self, d: usize) -> Result<(), String> {
        for _ in 0..3 {
            let now = Instant::now();
            let c = &self.devs[d].clock;
            if c.age(now) <= self.opts.max_age && c.uncertainty(now) <= self.opts.max_uncertainty {
                return Ok(());
            }
            self.devs[d]
                .sync_clock(8, Duration::from_millis(2))
                .map_err(|e| format!("device `{}`: clock sync: {e}", self.dname(d)))?;
            self.last_sample[d] = Instant::now();
        }
        let u = self.devs[d].clock.uncertainty(Instant::now());
        Err(format!(
            "device `{}`: clock model too poor ({u:?} after re-sync)",
            self.dname(d)
        ))
    }

    /// Enter [`State::Faulted`]: halt every reachable device (requests
    /// sent to all first, then the replies collected), lose homing.
    pub(crate) fn fault(&mut self, reason: String) {
        if matches!(self.state, State::Shutdown) {
            return;
        }
        self.halt_all();
        self.homed = [false; 3];
        if !matches!(self.state, State::Faulted(_)) {
            self.state = State::Faulted(reason);
        }
    }

    pub(crate) fn halt_all(&mut self) {
        let mut sent = Vec::new();
        for (i, d) in self.devs.iter_mut().enumerate() {
            if self.hub.link_failed(i).is_none()
                && let Ok(seq) = d.client.send_request::<HaltEp>(&Halt)
            {
                sent.push((i, seq));
            }
        }
        for (i, seq) in sent {
            let _ = self.devs[i]
                .client
                .wait_raw(HaltEp::RESP_KEY, seq, HaltEp::PATH);
        }
    }

    fn release_all(&mut self) -> Result<(), (String, HostError)> {
        let mut first = None;
        for i in 0..self.motors.len() {
            let (d, m) = (self.motors[i].device, self.motors[i].index);
            if self.hub.link_failed(d).is_some() {
                continue;
            }
            if let Err(e) = self.devs[d].client.enable_motor(m, false) {
                first.get_or_insert((self.dname(d), e));
            }
        }
        first.map_or(Ok(()), Err)
    }

    fn read_position(&mut self, i: usize) -> Result<PositionReport, MachineError> {
        let (d, m) = (self.motors[i].device, self.motors[i].index);
        let dn = self.dname(d);
        self.devs[d]
            .client
            .request::<bullet_proto::Position>(&GetPosition { motor: m })
            .map_err(|e| MachineError::Device {
                device: dn.clone(),
                source: e,
            })?
            .map_err(|e| MachineError::Device {
                device: dn,
                source: HostError::Invalid(format!("{e:?}")),
            })
    }

    fn recover(&mut self) -> Result<(), MachineError> {
        for i in 0..self.devs.len() {
            if let Some(e) = self.hub.link_failed(i) {
                return Err(MachineError::Faulted(format!(
                    "device `{}` link lost ({e}): restart the machine",
                    self.dname(i)
                )));
            }
            let dn = self.dname(i);
            self.devs[i]
                .client
                .clear_fault()
                .map_err(|e| MachineError::Device {
                    device: dn.clone(),
                    source: e,
                })?;
            self.devs[i].client.drain_events();
        }
        let mut enabled = 0;
        let mut configured = true;
        for i in 0..self.motors.len() {
            let t0 = Instant::now();
            let p = loop {
                let p = self.read_position(i)?;
                if !p.moving || t0.elapsed() > Duration::from_secs(2) {
                    break p;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            if p.moving {
                return Err(MachineError::Faulted(format!(
                    "stepper `{}` still moving after the halt",
                    self.motors[i].stepper
                )));
            }
            self.motors[i].raw = p.position;
            enabled += usize::from(p.enabled);
            let (d, m) = (self.motors[i].device, self.motors[i].index);
            if let Ok(Some(info)) = self.devs[d].client.driver_info(m) {
                configured &= info.configured;
            }
        }
        for i in 0..self.devs.len() {
            self.devs[i]
                .sync_clock(8, Duration::from_millis(2))
                .map_err(|e| MachineError::Device {
                    device: self.cfg.devices[i].name.clone(),
                    source: e,
                })?;
            self.last_sample[i] = Instant::now();
        }
        self.homed = [false; 3];
        self.state = if !configured {
            State::Connected
        } else if enabled == self.motors.len() {
            State::Ready
        } else {
            self.release_all().map_err(|(d, e)| MachineError::Device {
                device: d,
                source: e,
            })?;
            State::Configured
        };
        Ok(())
    }

    /// Limits for a straight move along unit direction `u`: toolhead
    /// limits, each axis's limit over its share, and the wire's
    /// microsteps-per-tick limit of every motor that moves.
    pub(crate) fn limits(&self, u: [f64; 3], feed: f64, accel: Option<f64>) -> (f64, f64) {
        let k = &self.cfg.kinematics;
        let mut v = feed.min(k.max_velocity);
        let mut a = accel.unwrap_or(k.max_accel).min(k.max_accel);
        for ax in Axis::ALL {
            let s = u[ax.index()].abs();
            if s > 1e-12 {
                let c = self.cfg.axis(ax);
                v = v.min(c.max_velocity / s);
                a = a.min(c.max_accel / s);
            }
        }
        for (i, m) in self.motors.iter().enumerate() {
            let r = self.kin.row(i);
            let share = (r[0] * u[0] + r[1] * u[1] + r[2] * u[2]).abs();
            if share > 1e-12 {
                let d = &self.devs[m.device];
                let f = d.clock.rate.max(1.0) / f64::from(d.info.caps.motion_tick_ticks.max(1));
                // 120 of the 127 microsteps per tick the wire allows.
                v = v.min(120.0 * f / (m.spm * share));
            }
        }
        (v, a)
    }

    /// Straight toolhead move from `from` to `to` (mm) with homing-free
    /// motor targets.
    pub(crate) fn move_toolhead(
        &mut self,
        from: [f64; 3],
        to: [f64; 3],
        feed: f64,
        accel: Option<f64>,
    ) -> Result<MoveReport, MachineError> {
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let mm = self.kin.motors_from_toolhead(to);
        let targets: Vec<(usize, RawPosition)> = self
            .motors
            .iter()
            .zip(mm)
            .enumerate()
            .map(|(i, (m, v))| (i, m.target_for(v).1))
            .collect();
        if dist < 1e-9 {
            return self.execute(&targets, None, 0.0);
        }
        let u = [d[0] / dist, d[1] / dist, d[2] / dist];
        let (v, a) = self.limits(u, feed, accel);
        let prof = planner::plan(dist, v, a).map_err(MachineError::Plan)?;
        self.execute(&targets, Some(&prof), dist)
    }

    /// Run motor targets with one profile on every device, from one host
    /// start instant. Motors whose target equals their position stay idle.
    /// Any device failure faults the machine (every device halted).
    pub(crate) fn execute(
        &mut self,
        targets: &[(usize, RawPosition)],
        prof: Option<&Profile>,
        distance: f64,
    ) -> Result<MoveReport, MachineError> {
        let moving: Vec<(usize, RawPosition)> = targets
            .iter()
            .copied()
            .filter(|&(i, t)| {
                t >> bullet_motion_eval::FRAC_BITS
                    != self.motors[i].raw >> bullet_motion_eval::FRAC_BITS
            })
            .collect();
        let start_at = Instant::now() + self.opts.lead;
        let Some(prof) = prof.filter(|_| !moving.is_empty()) else {
            return Ok(MoveReport {
                distance: 0.0,
                duration: 0.0,
                start_at,
                motors: Vec::new(),
                rounding_bound: 0.0,
                start_uncertainty: Vec::new(),
            });
        };
        match self.execute_inner(&moving, prof) {
            Ok(mut r) => {
                r.distance = distance;
                Ok(r)
            }
            Err(e) => {
                let reason = e.to_string();
                self.fault(reason.clone());
                Err(match e {
                    MachineError::Plan(_) | MachineError::Faulted(_) => e,
                    _ => MachineError::Faulted(reason),
                })
            }
        }
    }

    fn execute_inner(
        &mut self,
        moving: &[(usize, RawPosition)],
        prof: &Profile,
    ) -> Result<MoveReport, MachineError> {
        let mut devs: Vec<usize> = moving.iter().map(|&(i, _)| self.motors[i].device).collect();
        devs.sort_unstable();
        devs.dedup();
        for &d in &devs {
            self.ensure_clock(d).map_err(MachineError::Faulted)?;
        }
        // The device must stand where the host thinks it is.
        for &(i, _) in moving {
            let p = self.read_position(i)?;
            if p.moving || p.position != self.motors[i].raw {
                return Err(MachineError::Faulted(format!(
                    "stepper `{}`: device position {} (moving {}) differs from the host's {}",
                    self.motors[i].stepper, p.position, p.moving, self.motors[i].raw
                )));
            }
        }
        // Plan per device and motor (before anything is sent).
        let start_at = Instant::now() + self.opts.lead;
        let start_unc: Vec<(usize, Duration)> = devs
            .iter()
            .map(|&d| (d, self.devs[d].clock.uncertainty(start_at)))
            .collect();
        let mut plan = Vec::new();
        let mut bound = 0.0f64;
        for &(i, target) in moving {
            let m = &self.motors[i];
            let d = &self.devs[m.device];
            let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
            let f = d.clock.rate.max(1.0) / mt;
            let ph = Phases::new(prof, f).map_err(MachineError::Plan)?;
            let delta = (target - m.raw) as f64 / ONE as f64;
            let segs = planner::motor_segments(delta, &ph)
                .map_err(|e| MachineError::Plan(format!("stepper `{}`: {e}", m.stepper)))?;
            if segs.len() > usize::from(d.info.caps.queue_depth) {
                return Err(MachineError::Plan(format!(
                    "stepper `{}`: {} segments do not fit the device queue ({})",
                    m.stepper,
                    segs.len(),
                    d.info.caps.queue_depth
                )));
            }
            let mut mirror = Mirror::new(m.raw);
            for s in &segs {
                mirror
                    .push(s)
                    .map_err(|e| MachineError::Plan(e.to_string()))?;
            }
            bound = bound.max(planner::rounding_bound(&segs));
            let start_tick = d.clock.tick_at(start_at) as u32;
            plan.push((i, segs, mirror, start_tick, ph.total()));
        }
        // Send: every motor's whole move (it fits the queue).
        for (i, segs, _, start_tick, _) in &plan {
            let (d, motor) = (self.motors[*i].device, self.motors[*i].index);
            let dn = self.dname(d);
            let c = &mut self.devs[d].client;
            let err = |e: HostError| MachineError::Device {
                device: dn.clone(),
                source: e,
            };
            let rej = |e: EnqueueError| MachineError::Device {
                device: dn.clone(),
                source: HostError::Enqueue(e),
            };
            let (first, rest) = segs
                .split_first()
                .ok_or(MachineError::Plan("empty".into()))?;
            c.request::<StartStream>(&StreamStart {
                motor,
                seq: 0,
                start: *start_tick,
                end: rest.is_empty(),
                segment: *first,
            })
            .map_err(err)?
            .map_err(rej)?;
            for (k, w) in rest.iter().enumerate() {
                let body = EnqueueSegment {
                    motor,
                    seq: (k + 1) as u8,
                    segment: *w,
                };
                let r = if k + 1 == rest.len() {
                    c.request::<EnqueueEnd>(&body)
                } else {
                    c.request::<Enqueue>(&body)
                };
                r.map_err(err)?.map_err(rej)?;
            }
        }
        // Wait for the planned end, servicing every device meanwhile.
        let end_at = plan
            .iter()
            .map(|(i, _, _, _, ticks)| {
                let d = &self.devs[self.motors[*i].device];
                let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
                start_at + Duration::from_secs_f64(*ticks as f64 * mt / d.clock.rate.max(1.0))
            })
            .max()
            .unwrap_or(start_at);
        while Instant::now() < end_at {
            for &d in &devs {
                let c = &mut self.devs[d].client;
                c.pump(Duration::from_millis(1))
                    .map_err(|e| MachineError::Device {
                        device: self.cfg.devices[d].name.clone(),
                        source: e,
                    })?;
                for ev in c.drain_events() {
                    if let Event::Fault(f) = ev {
                        return Err(MachineError::Faulted(format!(
                            "device `{}` fault {:?} on {:?}",
                            self.cfg.devices[d].name, f.code, f.source
                        )));
                    }
                }
            }
            self.service(&devs).map_err(MachineError::Faulted)?;
        }
        // Every motor idle at exactly the mirror's end.
        let deadline = Instant::now() + Duration::from_secs(2);
        for (i, _, mirror, _, _) in &plan {
            loop {
                let p = self.read_position(*i)?;
                if !p.moving {
                    if p.position != mirror.end_position() {
                        return Err(MachineError::Faulted(format!(
                            "stepper `{}` stopped at {} instead of {} (stream tick {})",
                            self.motors[*i].stepper,
                            p.position,
                            mirror.end_position(),
                            p.stream_ticks
                        )));
                    }
                    self.motors[*i].raw = p.position;
                    break;
                }
                if Instant::now() > deadline {
                    return Err(MachineError::Faulted(format!(
                        "stepper `{}` still moving 2 s after the planned end",
                        self.motors[*i].stepper
                    )));
                }
                self.service(&devs).map_err(MachineError::Faulted)?;
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(MoveReport {
            distance: prof.distance,
            duration: prof.duration(),
            start_at,
            motors: plan
                .iter()
                .map(|(i, segs, _, t, n)| (*i, self.motors[*i].device, *t, segs.len(), *n))
                .collect(),
            rounding_bound: bound,
            start_uncertainty: start_unc,
        })
    }
}
