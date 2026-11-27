// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated printer built from a printer config (feature `sim`).
//!
//! One `kiseki-sim` device per config device, each with the resources of
//! its board file (motors with their TMC2209s, inputs, LEDs, board hash)
//! and the link kind the config uses, its own drifting clock, and an
//! in-memory link with an injected delay (or a pty with the serial
//! framing). The endstops are physical: every endstop input follows the
//! simulated toolhead position, computed from the motors' emitted
//! microsteps through the same kinematics, and closes at the axis's homing
//! position. The simulated toolhead starts in the middle of every axis.

use crate::MachineLink;
use crate::kinematics::Kinematics;
use kiseki_config::{Axis, Direction, LinkClass, PrinterConfig};
use kiseki_link::mem::{DelayHandle, link_pair};
use kiseki_proto::LinkKind;
use kiseki_sim::{InputFn, InputSource, SimConfig, SimHandle, SimOutputs, SimResources};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Simulation options.
#[derive(Debug, Clone)]
pub struct SimOptions {
    /// Time source. `None` (default): real time, each device on a thread
    /// behind a real-time in-memory link. A virtual clock
    /// ([`kiseki_time::World::new`]): every device is an event handler of
    /// that world and every link a [`kiseki_link::vlink`] link, so the whole
    /// printer (and the host using its links) runs in virtual time.
    pub clock: Option<kiseki_time::Clock>,
    /// Seed of the links' jitter generators (virtual time).
    pub seed: u64,
    /// Simulated time per real time (real time only; 1.0 normally).
    pub time_scale: f64,
    /// Clock drift per device (ppm), cycled when there are more devices.
    pub drift_ppm: Vec<f64>,
    /// Link delay host -> device (and device -> host unless `delay_up`
    /// is set), per device (cycled).
    pub delay: Vec<Duration>,
    /// Link delay device -> host per device (cycled); empty: `delay`.
    pub delay_up: Vec<Duration>,
    /// Largest extra random delay per datagram, each direction, per device
    /// (cycled; virtual time only, seeded by `seed`). Order is kept.
    pub jitter: Vec<Duration>,
    /// Record every device's step samples with ticks
    /// (`SimOutputs::step_log`).
    pub record_steps: bool,
    /// Physical toolhead start; `None`: the middle of every axis.
    pub start: Option<[f64; 3]>,
    /// Serve each device on a pty (serial framing) instead of in memory.
    pub pty: bool,
    /// Report this board hash instead of the board file's (per device).
    pub board_hash: Vec<Option<u64>>,
    /// Step limit per motor per motion tick (default the simulator's 8).
    pub max_steps_per_tick: Option<u8>,
}

impl Default for SimOptions {
    fn default() -> Self {
        Self {
            clock: None,
            seed: 1,
            time_scale: 1.0,
            drift_ppm: vec![75.0, -120.0, 40.0, -60.0],
            delay: vec![Duration::from_micros(200)],
            delay_up: Vec::new(),
            jitter: Vec::new(),
            record_steps: false,
            start: None,
            pty: false,
            board_hash: Vec::new(),
            max_steps_per_tick: None,
        }
    }
}

/// The moment an endstop closed in the simulation.
#[derive(Debug, Clone, Copy)]
pub struct TriggerTruth {
    /// Axis of the endstop.
    pub axis: Axis,
    /// Physical toolhead when it closed.
    pub toolhead: [f64; 3],
    /// When.
    pub at: Instant,
}

struct Phys {
    outs: Vec<Arc<Mutex<SimOutputs>>>,
    /// Per stepper: (device, motor index, microsteps per mm, sign, mm at 0).
    motors: Vec<(usize, usize, f64, f64, f64)>,
    kin: Kinematics,
}

impl Phys {
    fn motor_steps(&self) -> Vec<i64> {
        self.motors
            .iter()
            .map(|&(d, m, ..)| {
                self.outs[d]
                    .lock()
                    .ok()
                    .and_then(|o| o.steps.get(m).copied())
                    .unwrap_or(0)
            })
            .collect()
    }

    fn toolhead(&self) -> [f64; 3] {
        let steps = self.motor_steps();
        let mm: Vec<f64> = self
            .motors
            .iter()
            .zip(steps)
            .map(|(&(_, _, spm, sign, off), s)| sign * s as f64 / spm + off)
            .collect();
        self.kin.toolhead_from_motors(&mm)
    }
}

/// A running simulated printer.
pub struct SimPrinter {
    sims: Vec<SimHandle>,
    #[allow(dead_code)]
    ptys: Vec<kiseki_sim::PtySim>,
    delays: Vec<Option<(DelayHandle, DelayHandle)>>,
    phys: Arc<Phys>,
    truths: Arc<Mutex<Vec<TriggerTruth>>>,
    clock: kiseki_time::Clock,
}

impl std::fmt::Debug for SimPrinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimPrinter")
            .field("devices", &self.sims.len())
            .finish()
    }
}

impl SimPrinter {
    /// Start the devices of `cfg`; returns the printer and the host-side
    /// links in device order (for [`crate::Machine::connect`]).
    pub fn spawn(
        cfg: &PrinterConfig,
        opts: &SimOptions,
    ) -> Result<(SimPrinter, Vec<MachineLink>), String> {
        let kin = Kinematics::from_config(cfg)?;
        let start = opts.start.unwrap_or_else(|| {
            let a = |x: Axis| (cfg.axis(x).min + cfg.axis(x).max) / 2.0;
            [a(Axis::X), a(Axis::Y), a(Axis::Z)]
        });
        let start_mm = kin.motors_from_toolhead(start);
        let mut sims = Vec::new();
        let mut ptys = Vec::new();
        let mut links = Vec::new();
        let mut delays = Vec::new();
        for (i, d) in cfg.devices.iter().enumerate() {
            let mut res = SimResources::from_board(&d.board)?;
            if let Some(Some(h)) = opts.board_hash.get(i) {
                res.board_hash = *h;
            }
            let pick = |v: &[f64], dflt: f64| {
                if v.is_empty() { dflt } else { v[i % v.len()] }
            };
            let sc = SimConfig {
                drift_ppm: pick(&opts.drift_ppm, 75.0),
                time_scale: opts.time_scale,
                initial_tick: 0xC000_0000u32.wrapping_add(0x1357_9bdf_u32.wrapping_mul(i as u32)),
                link: match d.link.kind {
                    LinkClass::Usb => LinkKind::Usb,
                    LinkClass::Can => LinkKind::Can,
                    LinkClass::Uart => LinkKind::Uart,
                },
                resources: res,
                max_steps_per_tick: opts
                    .max_steps_per_tick
                    .unwrap_or(kiseki_sim::SIM_MAX_STEPS_PER_TICK),
                record_steps: opts.record_steps,
                ..SimConfig::default()
            };
            let cycle = |v: &[Duration]| {
                if v.is_empty() {
                    None
                } else {
                    Some(v[i % v.len()])
                }
            };
            let delay = cycle(&opts.delay).unwrap_or(Duration::ZERO);
            let delay_up = cycle(&opts.delay_up).unwrap_or(delay);
            if opts.pty {
                let p = kiseki_sim::spawn_pty(sc).map_err(|e| e.to_string())?;
                let l = kiseki_link::serial::SerialLink::open(&p.path)
                    .map_err(|e| format!("{}: {e}", p.path))?;
                links.push(MachineLink::Serial(l));
                delays.push(None);
                // The handle is moved out; the pty pair stays open in `ptys`.
                ptys.push(p);
            } else {
                // CAN carries at most 255-byte messages; USB firmware 512.
                let mtu = if d.link.kind == LinkClass::Can {
                    255
                } else {
                    512
                };
                if let Some(c) = opts.clock.as_ref().filter(|c| c.is_virtual()) {
                    let seed = opts.seed ^ (i as u64).wrapping_mul(0x9E37_79B9);
                    let (h, dl) = kiseki_link::vlink::link_pair(c, mtu, seed);
                    let (dh, du) = (h.delay_handle(), dl.delay_handle());
                    dh.set(delay);
                    du.set(delay_up);
                    let j = cycle(&opts.jitter).unwrap_or(Duration::ZERO);
                    h.jitter_handle().set(j);
                    dl.jitter_handle().set(j);
                    delays.push(Some((dh, du)));
                    sims.push(kiseki_sim::spawn_virtual(dl, sc));
                    links.push(MachineLink::Virtual(h));
                } else {
                    let (h, dl) = link_pair(mtu);
                    let (dh, du) = (h.delay_handle(), dl.delay_handle());
                    dh.set(delay);
                    du.set(delay_up);
                    delays.push(Some((dh, du)));
                    sims.push(kiseki_sim::spawn(dl, sc));
                    links.push(MachineLink::Mem(h));
                }
            }
        }
        let handles: Vec<&SimHandle> = if opts.pty {
            ptys.iter().map(|p| &p.handle).collect()
        } else {
            sims.iter().collect()
        };
        let outs = handles.iter().map(|h| h.outputs_handle()).collect();
        let motors = cfg
            .steppers
            .iter()
            .zip(&start_mm)
            .map(|(s, &mm)| {
                (
                    s.motor.device,
                    usize::from(s.motor.index),
                    s.steps_per_mm(),
                    if s.invert { -1.0 } else { 1.0 },
                    mm,
                )
            })
            .collect();
        let phys = Arc::new(Phys { outs, motors, kin });
        let truths: Arc<Mutex<Vec<TriggerTruth>>> = Arc::default();
        let clock = opts.clock.clone().unwrap_or_default();
        for s in &cfg.steppers {
            let (Some(es), Some(h)) = (&s.endstop, &cfg.axis(s.axis).homing) else {
                continue;
            };
            let (axis, pos, dir, high) = (s.axis, h.position, h.direction, es.active_high);
            let (phys, truths, clock) = (phys.clone(), truths.clone(), clock.clone());
            let was = AtomicBool::new(false);
            let f = move || {
                let p = phys.toolhead();
                let v = p[axis.index()];
                let hit = match dir {
                    Direction::Min => v <= pos,
                    Direction::Max => v >= pos,
                };
                if hit && !was.swap(true, Ordering::Relaxed) {
                    if let Ok(mut t) = truths.lock() {
                        t.push(TriggerTruth {
                            axis,
                            toolhead: p,
                            at: clock.now(),
                        });
                    }
                } else if !hit {
                    was.store(false, Ordering::Relaxed);
                }
                hit == high
            };
            handles[es.device].set_input(
                usize::from(es.index),
                InputSource::Custom(InputFn(Arc::new(f))),
            );
        }
        Ok((
            SimPrinter {
                sims,
                ptys,
                delays,
                phys,
                truths,
                clock,
            },
            links,
        ))
    }

    /// Simulator handle of device `i`.
    pub fn device(&self, i: usize) -> &SimHandle {
        self.sims
            .get(i)
            .or_else(|| self.ptys.get(i).map(|p| &p.handle))
            .unwrap_or_else(|| &self.sims[0])
    }

    /// Pty path of device `i` (with `pty`).
    pub fn pty_path(&self, i: usize) -> Option<&str> {
        self.ptys.get(i).map(|p| p.path.as_str())
    }

    /// Link delay handles (host -> device, device -> host) of device `i`.
    pub fn delay(&self, i: usize) -> Option<&(DelayHandle, DelayHandle)> {
        self.delays.get(i).and_then(Option::as_ref)
    }

    /// The printer's time source (virtual or real).
    pub fn clock(&self) -> &kiseki_time::Clock {
        &self.clock
    }

    /// Physical toolhead position from the emitted microsteps.
    pub fn toolhead(&self) -> [f64; 3] {
        self.phys.toolhead()
    }

    /// Net emitted microsteps per stepper (config order).
    pub fn motor_steps(&self) -> Vec<i64> {
        self.phys.motor_steps()
    }

    /// Every endstop closing so far.
    pub fn truths(&self) -> Vec<TriggerTruth> {
        self.truths.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Stop every simulated device.
    pub fn stop(self) {
        for s in self.sims {
            let _ = s.stop();
        }
        for p in self.ptys {
            let _ = p.handle.stop();
        }
    }
}
