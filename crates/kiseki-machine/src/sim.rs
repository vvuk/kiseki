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

pub mod plant;
pub mod rotor;

use crate::MachineLink;
use crate::kinematics::{Kinematics, KinematicsModel};
use kiseki_config::{Axis, Direction, LinkClass, PrinterConfig};
use kiseki_link::mem::{DelayHandle, link_pair};
use kiseki_proto::LinkKind;
use kiseki_sim::tmc::TSTEP_STANDSTILL;
use kiseki_sim::{InputFn, InputSource, SimConfig, SimHandle, SimOutputs, SimResources};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One heater report as the host's supervision processed it (test
/// observation, [`crate::Machine::sim_heater_report_trace`]).
#[derive(Debug, Clone)]
pub struct HeaterReportTrace {
    /// Heater name.
    pub heater: String,
    /// Host instant supervision processed the report.
    pub at: Instant,
    /// Device tick the report carries.
    pub tick: u32,
    /// Device time of the report, s: the time the runaway monitor is given.
    pub device_time: f64,
    /// Applied duty the report carries (0..1), as the monitor sees it.
    pub applied: f64,
    /// The machine alarm this report raised, if any.
    pub alarm: Option<String>,
}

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
    /// Delivery grid of the device -> host direction per device (cycled;
    /// virtual time only; zero or empty: none): a reply is delivered at the
    /// next multiple of this period, as a full-speed USB device's reply
    /// waits for the host's next 1 ms poll ([`kiseki_link::vlink`]).
    pub frame_up: Vec<Duration>,
    /// Record every device's step samples with ticks
    /// (`SimOutputs::step_log`).
    pub record_steps: bool,
    /// Record when each device's host-loss timer was restarted
    /// (`SimOutputs::host_heard_log`; liveness tests).
    pub record_host_heard: bool,
    /// Record every segment each device is sent
    /// (`SimOutputs::segment_log`; the bench replay of a print).
    pub record_segments: bool,
    /// Physical toolhead start; `None`: the middle of every axis.
    pub start: Option<[f64; 3]>,
    /// Serve each device on a pty (serial framing) instead of in memory.
    pub pty: bool,
    /// Report this board hash instead of the board file's (per device).
    pub board_hash: Vec<Option<u64>>,
    /// Report this image id (K-475) instead of none (per device).
    pub image_id: Vec<Option<kiseki_proto::ImageId>>,
    /// Motors each device's image leaves unused (inert slots, as built with
    /// `unused-motors`), as board stepper names, per device (missing
    /// entries: none), on top of those the config leaves unused (its
    /// `firmware { unused-motors }` and the motors no stepper uses, as
    /// `cargo fw` derives them).
    pub unused_motors: Vec<Vec<String>>,
    /// The device id each simulated device reports instead of the config's
    /// (per device; missing or `None`: the config's), as a board that still
    /// has old firmware after a rename in the config.
    pub device_id: Vec<Option<String>>,
    /// Per device (missing or `None`: the config's): the chip suffix a
    /// chip-suffixed device's simulated chip gives (four lowercase hex
    /// digits, or `none` for a chip without a unique id), as another board
    /// of the kind running the same image.
    pub chip_suffix: Vec<Option<String>>,
    /// Step limit per motor per motion tick (default the simulator's 8).
    pub max_steps_per_tick: Option<u8>,
    /// Segment queue depth of every simulated device (`None`: each
    /// device's image's, `kiseki_board::build_target::ChipFamily::segment_queue_depth`
    /// of its board's chip: 64 on an STM32F103, else 127, the simulator's
    /// `kiseki_sim::SIM_QUEUE`; `Some(64)`: every device at the shallow
    /// depth; nothing else).
    pub queue_depth: Option<usize>,
    /// Per device (missing entries: none): latched at boot as the firmware
    /// does for a failed boot check (`SimConfig::boot_lock_out`).
    pub boot_lock_out: Vec<Vec<kiseki_proto::Fault>>,
    /// Per device (missing entries: none): ordinary faults latched at boot
    /// (`SimConfig::boot_fault`), as a board left faulted by an earlier
    /// host.
    pub boot_fault: Vec<Vec<kiseki_proto::Fault>>,
    /// How each axis's endstop is wired (X, Y, Z); `None`: as the config
    /// expects ([`EndstopWiring::expected`]). Tests set a different wiring
    /// to check that pull or polarity mistakes show up.
    pub wiring: [Option<EndstopWiring>; 3],
    /// Put every CAN device on one in-memory CAN bus, found by discovery
    /// and its device id as on hardware (instead of a point-to-point
    /// in-memory link per device). Ignored with `pty`.
    pub can_bus: bool,
    /// The host's interface onto the CAN bus when a device bridges it
    /// (`bridge "can"`, with `can_bus`): when it appears, whether the OS
    /// brought it up, and whose USB strings it carries.
    pub bridge_net: SimBridgeNet,
    /// Discovery timing on the simulated bus.
    pub discovery: kiseki_host::can_discovery::DiscoveryOptions,
    /// Thermal plant per config heater name (default: a hotend plant for
    /// a heater of kind `hotend`, else a bed plant).
    pub plants: Vec<(String, kiseki_thermal::plant::PlantParams)>,
    /// ADC noise, uniform ± codes.
    pub adc_noise: f64,
    /// Per device (cycled): it reports a running hardware watchdog; empty
    /// = every device does (simulate a no-watchdog build with `false`).
    pub watchdog: Vec<bool>,
    /// Per device (cycled): image built with the heat-without-watchdog
    /// override; empty = none.
    pub heat_without_watchdog: Vec<bool>,
    /// The simulated eddy-current probe's model (for a config with a
    /// `probe`; default [`kiseki_sim::SimEddyProbeSpec::default`] on
    /// the config's reference clock, which has no nozzle contact).
    pub eddy_probe_spec: Option<kiseki_sim::SimEddyProbeSpec>,
    /// The simulated load cells' model (for a config with a `load-cell`;
    /// default [`kiseki_sim::SimLoadCellSpec::default`]; the rate is the
    /// config's whatever this says, unless `load_cell_chip_rate_sps`).
    pub load_cell_spec: Option<kiseki_sim::SimLoadCellSpec>,
    /// The simulated chips' own rate, conversions per second, when it is
    /// not the board's (a RATE pin wired the other way; `None`: the
    /// board's).
    pub load_cell_chip_rate_sps: Option<f64>,
    /// Physical toolhead Z at which the nozzle touches the bed (the
    /// probe's height is toolhead Z minus this; default 0).
    pub bed_z: f64,
    /// Bed surface error (gap added at the probe X/Y, mm): `[c, per mm
    /// of X, per mm of Y]`, i.e. the bed is `c + bx x + by y` further from
    /// the nozzle than a flat bed on equal Z motors (default 0: flat). See
    /// [`SimPrinter::bed_gap`]. Both simulated probes see it (the switch
    /// probe when it is the Z endstop, the eddy probe at its coil).
    pub bed_tilt: [f64; 3],
    /// Play of the Z drive, mm (default 0), felt by the eddy probe and by
    /// the nozzle it sees meeting the bed: the toolhead follows Z down
    /// this much above it, and stands still for the first part of a lift.
    /// [`SimPrinter::nozzle_gap`] is the commanded gap, without it.
    pub z_lash: f64,
    /// With `quad-gantry-level`: the gap each corner of the gantry starts
    /// with on equal Z motors, mm, in the order of
    /// [`kiseki_config::gantry_level::CORNERS`] (default 0: level). Between
    /// the corners it is bilinear, so four free values tilt and twist it.
    pub gantry_corners: [f64; 4],
    /// A non-planar bed surface on top of the tilt (default flat).
    pub bed_surface: BedSurface,
    /// Switch-probe trigger noise (Z endstop): uniform ±
    /// this, mm, drawn again for every approach (default 0).
    pub probe_noise: f64,
    /// Every device's transmit path (`kiseki_sim::SimTx`, e.g.
    /// `SimTx::FIRMWARE`); `None`: unbounded (the default).
    pub tx: Option<kiseki_sim::SimTx>,
    /// The transmit path of every CAN device instead of `tx` (e.g.
    /// `SimTx::firmware_can`, the firmware's CAN path at a bit rate);
    /// `None`: `tx`.
    pub tx_can: Option<kiseki_sim::SimTx>,
    /// Per device: seconds after its start at which its 32-bit tick wraps
    /// (by its nominal rate). `None` or missing: at a time of the
    /// simulator's own.
    pub tick_wraps_s: Vec<Option<f64>>,
    /// Device ticks per motion tick every simulated device reports and
    /// runs (the simulator's clock is 10 MHz: 500 = 20 kHz); not applied
    /// to an RP2040 device, which keeps its firmware's rates. `None`: the
    /// target firmware's rate: with burst steps the board's
    /// (`kiseki_sim::firmware_burst_motion_tick_ticks`: G0 and F103 1000 = 10 kHz,
    /// H7 500 = 20 kHz, boards the firmware does not build 500), with
    /// precise-ring the family's: the G0 firmware's 5 kHz
    /// (`kiseki_sim::SimTimedSpec::G0_MOTION_TICK_TICKS`, 2000), the H7's
    /// and the F4's 10 kHz.
    pub motion_tick_ticks: Option<u32>,
    /// Every device's step output (`kiseki_sim::SimStepOutput`; default
    /// burst).
    pub step_output: kiseki_sim::SimStepOutput,
    /// Give every device the config's motor groups on it
    /// (`kiseki_sim::SimConfig::motor_groups`, as a `motor-groups` image
    /// would carry them; used on precise-ring and on burst off an RP2040).
    /// Default off: no device carries a group.
    pub motor_groups: bool,
    /// The simulated accelerometer's model, for a config with an
    /// `accelerometer` (default [`kiseki_sim::SimAccelSpec::default`]; its
    /// `chip` is always the board resource's `kind=`).
    pub accel_spec: Option<kiseki_sim::SimAccelSpec>,
    /// The mechanical plant the accelerometer reads ([`plant`]; default
    /// [`plant::SimPlantSpec::default`]). It runs only in virtual time and
    /// only for a config with an `accelerometer`; otherwise the toolhead is
    /// where the motors put it and nothing here runs.
    pub plant: Option<plant::SimPlantSpec>,
    /// Periodic position errors of motors ([`rotor`]), felt by the plant
    /// only (default none: every motor is where its steps say). Several
    /// entries of one motor add up. Refused without an accelerometer in the
    /// config and in real time, where no plant runs.
    pub rotor_errors: Vec<rotor::RotorError>,
    /// Where drivers' microstep counters (`MSCNT`, 0 to 1023) stand when
    /// the simulation starts, by stepper name (default 0): a real driver
    /// keeps its counter as long as it has its supply, whatever its board
    /// and the host do meanwhile, so `MSCNT` says nothing about the steps
    /// counted since the board started. A power cycle of the chip sets it
    /// to 0. For a driver without registers: the electrical angle its
    /// motor starts at.
    pub mscnt: Vec<(String, u16)>,
}

/// A non-planar simulated bed surface: the gap it adds at X/Y (mm, + =
/// the bed further from the nozzle), the sum of the terms below, each
/// relative to `centre` and scaled by `radius` (`r = distance / radius`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BedSurface {
    /// Middle of the bed, mm.
    pub centre: (f64, f64),
    /// Scale, mm (half the bed's width, say); 0: flat.
    pub radius: f64,
    /// Bowl: `bowl r²` (positive: the edges lower than the middle).
    pub bowl: f64,
    /// Twist: `twist (dx dy) / radius²` (opposite corners up and down).
    pub twist: f64,
    /// Smooth random bumps: amplitude of each, mm (0: none).
    pub bumps: f64,
    /// Number of bumps.
    pub bump_count: usize,
    /// Width (Gaussian sigma) of each bump, mm.
    pub bump_width: f64,
    /// Seed of the bump positions and signs.
    pub bump_seed: u64,
}

impl BedSurface {
    /// The gap the surface adds at `(x, y)`, mm.
    pub fn gap(&self, x: f64, y: f64) -> f64 {
        if self.radius <= 0.0 {
            return 0.0;
        }
        let (dx, dy) = (x - self.centre.0, y - self.centre.1);
        let r2 = (dx * dx + dy * dy) / (self.radius * self.radius);
        let mut g = self.bowl * r2 + self.twist * dx * dy / (self.radius * self.radius);
        if self.bumps != 0.0 && self.bump_width > 0.0 {
            let mut st = self.bump_seed | 1;
            let mut next = || {
                st ^= st << 13;
                st ^= st >> 7;
                st ^= st << 17;
                (st >> 11) as f64 / (1u64 << 53) as f64
            };
            for _ in 0..self.bump_count {
                let bx = self.centre.0 + self.radius * (2.0 * next() - 1.0);
                let by = self.centre.1 + self.radius * (2.0 * next() - 1.0);
                let sign = if next() < 0.5 { -1.0 } else { 1.0 };
                let d2 = (x - bx).powi(2) + (y - by).powi(2);
                g += sign * self.bumps * (-d2 / (2.0 * self.bump_width * self.bump_width)).exp();
            }
        }
        g
    }
}

/// The accelerometer's view of the plant.
struct PlantSource {
    plant: Arc<Mutex<plant::SimPlant>>,
    world: Arc<kiseki_time::World>,
}

impl kiseki_sim::AccelSource for PlantSource {
    fn latest(&self) -> Option<Instant> {
        let ns = self.plant.lock().ok()?.latest_ns()?;
        Some(self.world.instant(ns))
    }
    fn velocity(&self, t: Instant) -> Option<[f64; 3]> {
        let ns = self.world.ns_of(t);
        self.plant.lock().ok()?.velocity_at(ns)
    }
}

/// The plant's step at world time `at`, then the next one, while the
/// printer (`alive`) and the plant exist.
fn schedule_plant(
    world: Arc<kiseki_time::World>,
    plant: std::sync::Weak<Mutex<plant::SimPlant>>,
    alive: std::sync::Weak<()>,
    phys: Arc<Phys>,
    at: u64,
) {
    let w2 = world.clone();
    world.schedule(at, move || {
        if alive.upgrade().is_none() {
            return;
        }
        let Some(p) = plant.upgrade() else { return };
        let next = {
            let Ok(mut g) = p.lock() else { return };
            phys.rotors.follow();
            g.step(at, phys.felt_toolhead());
            at + g.step_ns()
        };
        drop(p);
        schedule_plant(w2, plant, alive, phys, next);
    });
}

/// Interval of the nozzle-gap tracker's virtual-time events
/// ([`SimPrinter::reset_min_nozzle_gap`]): one motion tick of the STM32G0
/// (100 µs), so every burst of steps is seen (at 200 mm/s the nozzle moves
/// 0.02 mm between two events).
const NOZZLE_TRACK_NS: u64 = 100_000;

/// The least gaps to the bed under the nozzle and under the probe while the
/// printer did one kind of move ([`SimPrinter::take_least_gaps`]), mm;
/// infinite where it made none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeastGaps {
    /// While X or Y moved.
    pub travel: (f64, f64),
    /// With `quad-gantry-level`, while its motors moved apart: a correction
    /// or an undo.
    pub apart: (f64, f64),
}

const NO_GAPS: LeastGaps = LeastGaps {
    travel: (f64::INFINITY, f64::INFINITY),
    apart: (f64::INFINITY, f64::INFINITY),
};

/// [`LeastGaps`] so far, and where the motors were at the last event.
#[derive(Debug)]
struct GapTrack {
    least: LeastGaps,
    last: Option<([f64; 3], [f64; 4])>,
}

impl GapTrack {
    fn see(&mut self, bed: &Bed, phys: &Phys, bed_z: f64) {
        let mm = phys.motor_mm();
        let at = phys.toolhead_at(&mm);
        let z = bed.gantry.as_ref().map_or([0.0; 4], |g| {
            g.motors.map(|i| mm.get(i).copied().unwrap_or(0.0))
        });
        // Each motor against the first: a common move changes nothing.
        let apart = z.map(|v| v - z[0]);
        if let Some((was, were)) = self.last.replace((at, apart)) {
            let gaps = (bed.gap_at(phys, (0.0, 0.0)) - bed_z, bed.gap(phys) - bed_z);
            let least = |l: &mut (f64, f64)| *l = (l.0.min(gaps.0), l.1.min(gaps.1));
            if (at[0] - was[0]).hypot(at[1] - was[1]) > 1e-9 {
                least(&mut self.least.travel);
            }
            // More than the step the motors of a common move are apart by.
            if (0..4).any(|i| (apart[i] - were[i]).abs() > 1e-9)
                && (0..4).any(|i| (apart[i]).abs() > 0.01)
            {
                least(&mut self.least.apart);
            }
        }
    }
}

/// The nozzle-gap tracker's event at world time `at`, then the next one,
/// while `alive` exists.
#[allow(clippy::too_many_arguments)]
fn schedule_nozzle_track(
    world: Arc<kiseki_time::World>,
    alive: std::sync::Weak<()>,
    bed: Bed,
    phys: Arc<Phys>,
    bed_z: f64,
    min: Arc<Mutex<f64>>,
    gaps: Arc<Mutex<GapTrack>>,
    at: u64,
) {
    let w2 = world.clone();
    world.schedule(at, move || {
        if alive.upgrade().is_none() {
            return;
        }
        let gap = bed.gap_at(&phys, (0.0, 0.0)) - bed_z;
        if let Ok(mut m) = min.lock() {
            *m = m.min(gap);
        }
        if let Ok(mut g) = gaps.lock() {
            g.see(&bed, &phys, bed_z);
        }
        schedule_nozzle_track(w2, alive, bed, phys, bed_z, min, gaps, at + NOZZLE_TRACK_NS);
    });
}

/// The physical endstop behind an axis's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndstopWiring {
    /// A sensor that drives the line both ways: high when `high_when_hit`
    /// at the endstop position, else low. Pulls do not matter.
    Driven {
        /// Level at the endstop position.
        high_when_hit: bool,
    },
    /// A switch or open-collector output between the line and GND
    /// (`to_gnd`) or V+; `normally_open`: closes at the endstop position,
    /// else opens there. An open contact leaves the line to the pulls.
    Contact {
        /// Contact to GND (else to V+).
        to_gnd: bool,
        /// Closes when hit (else opens when hit).
        normally_open: bool,
    },
}

impl EndstopWiring {
    /// The wiring a config's endstop implies: with a pull (MCU or board) a
    /// contact against it (pull-up: contact to GND), normally open when the
    /// triggered level is the contact's level; with no pull a driven sensor.
    pub fn expected(e: &kiseki_config::EndstopConfig) -> Self {
        use kiseki_config::Pull;
        let pull = if e.pull == Pull::None {
            e.external_pull
        } else {
            e.pull
        };
        match pull {
            Pull::None => EndstopWiring::Driven {
                high_when_hit: e.active_high,
            },
            p => {
                let to_gnd = p == Pull::Up;
                EndstopWiring::Contact {
                    to_gnd,
                    normally_open: e.active_high != to_gnd,
                }
            }
        }
    }
}

/// `ks-printer check`'s notes on motor groups
/// (`docs/config.md` "Motor groups"; hints, never
/// errors; every step output carries groups): a role with
/// `group=#false`, with its limit as independent motors and as a group (none
/// where the group would not change it: burst on an H7 or F4). Rates in steps/s per motor, so
/// outputs with different motion ticks compare; the limits are the
/// firmware build's (`kiseki_sim::firmware_rate`,
/// `kiseki_sim::firmware_grouping_limits`). A device on a simulated board
/// or link, or a chip the firmware does not build, gets none.
pub fn motor_group_notes(cfg: &PrinterConfig) -> Vec<String> {
    use kiseki_sim::SimStepOutput as O;
    let view = cfg.firmware_view();
    let at = |o: &kiseki_config::Origin| format!("{}:{}", o.file.display(), o.line);
    let rate = |l: u8, hz: u32| group_digits(u64::from(l) * u64::from(hz));
    let mut notes = Vec::new();
    for (i, d) in cfg.devices.iter().enumerate() {
        let groups: Vec<&kiseki_config::MotorGroupConfig> =
            cfg.motor_groups.iter().filter(|g| g.device == i).collect();
        let opted: Vec<&kiseki_config::MotorGroupConfig> = cfg
            .opted_out_groups
            .iter()
            .filter(|g| g.device == i)
            .collect();
        if groups.is_empty() && opted.is_empty() {
            continue;
        }
        let name = d
            .firmware
            .step_output
            .as_ref()
            .map_or("burst", |s| s.value.as_str());
        let output = match name {
            "precise-ring" => O::PreciseRing(kiseki_sim::SimTimedSpec::G0),
            "precise-dma" => O::PreciseDma(Default::default()),
            _ => O::Burst,
        };
        let edges = step_edges(d);
        let resolved = d.board.resolve(&d.choices).ok();
        let unavailable = image_drivers(&view, i, d, &SimOptions::default())
            .map(|(_, unused)| {
                unused
                    .iter()
                    .filter_map(|n| d.board.motor_index(n))
                    .filter(|&m| m < 8)
                    .fold(0u8, |a, m| a | (1 << m))
            })
            .unwrap_or(0);
        let mask = |g: &kiseki_config::MotorGroupConfig| g.mask(&cfg.steppers);
        let mut table = [0u8; kiseki_proto::MAX_MOTOR_GROUPS];
        for (k, g) in groups.iter().enumerate() {
            if let Some(t) = table.get_mut(k) {
                *t = mask(g);
            }
        }
        // Every limit-table entry with the groups of `table` (and `extra`).
        let limits = |out: O, extra: Option<u8>| {
            let mut t = table;
            if let Some(m) = extra
                && let Some(slot) = t.iter_mut().find(|s| **s == 0)
            {
                *slot = m;
            }
            let all = t
                .iter()
                .enumerate()
                .filter(|(_, m)| **m != 0)
                .fold(0usize, |a, (k, _)| a | (1 << k));
            let dev = resolved.as_ref()?;
            let l = kiseki_sim::firmware_grouping_limits(dev, unavailable, out, edges, t)?;
            let (_, hz) = kiseki_sim::firmware_rate(dev, unavailable, out, edges)?;
            Some((l[0], l[all], hz))
        };
        // Whether this device's image carries the groups (every output;
        // not for an unknown output name).
        let carries =
            kiseki_board::build_target::build_target(&d.board.mcu.chip).is_some_and(|t| {
                kiseki_config::firmware_options::carries_motor_groups(t.family, Some(name))
            });
        if !carries {
            continue;
        }
        {
            for g in &opted {
                // Without any group the image is a plain one: today's
                // merger and limit (precise-ring: every motor slot a
                // track).
                let now = if groups.is_empty() {
                    resolved
                        .as_ref()
                        .and_then(|dev| kiseki_sim::firmware_rate(dev, unavailable, output, edges))
                } else {
                    limits(output, None).map(|(_, joined, hz)| (joined, hz))
                };
                let Some((now, hz)) = now else {
                    continue;
                };
                let Some((_, grouped, _)) = limits(output, Some(mask(g))) else {
                    continue;
                };
                if grouped == now {
                    continue;
                }
                notes.push(format!(
                    "{} ({}): group=#false: {} independent schedules on device `{}`, limit {now} per tick ({} steps/s); as a group: {grouped} ({})",
                    g.label,
                    at(&g.origin),
                    g.members().len(),
                    d.name,
                    rate(now, hz),
                    rate(grouped, hz)
                ));
            }
        }
    }
    notes
}

/// The `step-edges` of `d`'s image.
fn step_edges(d: &kiseki_config::DeviceConfig) -> kiseki_sim::StepEdges {
    if d.firmware.both_edges() {
        kiseki_sim::StepEdges::Both
    } else {
        kiseki_sim::StepEdges::Rising
    }
}

/// `n` with a space between groups of three digits (`340 000`).
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (k, c) in s.chars().enumerate() {
        if k > 0 && (s.len() - k).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Device `index`'s image as `cargo fw` builds it from the config:
/// its socket modules (the `socket-modules` option) and its unused motors
/// (the `unused-motors` option: the `firmware` node's list and, outside
/// board mode, every motor no stepper uses), plus the test's
/// [`SimOptions::unused_motors`].
fn image_drivers(
    view: &kiseki_config::FirmwareView,
    index: usize,
    d: &kiseki_config::DeviceConfig,
    opts: &SimOptions,
) -> Result<(Vec<kiseki_board::build_options::SocketModule>, Vec<String>), String> {
    let mut modules: Vec<_> = view
        .socket_modules
        .iter()
        .filter(|m| m.device == index)
        .map(|m| kiseki_board::build_options::SocketModule {
            motor: m.socket.clone(),
            kind: m.kind,
            address: m.address,
        })
        .collect();
    modules.sort_by_key(|m| d.board.motor_index(&m.motor));
    let written: Vec<String> = d
        .firmware
        .unused_motors
        .as_ref()
        .map(|s| s.value.clone())
        .unwrap_or_default();
    let extra = opts.unused_motors.get(index).cloned().unwrap_or_default();
    let mut unused = Vec::new();
    for (i, (r, _)) in d.board.steppers().enumerate() {
        let free = !view.board_mode
            && !view
                .motors_used
                .iter()
                .any(|&(di, m)| di == index && usize::from(m) == i);
        if free || written.contains(&r.name) || extra.contains(&r.name) {
            unused.push(r.name.clone());
        }
    }
    if let Some(name) = written
        .iter()
        .chain(&extra)
        .find(|n| d.board.motor_index(n).is_none())
    {
        return Err(format!(
            "unused motor `{name}`: no such stepper on board {}",
            d.board.id
        ));
    }
    // The test's unused motors stand for an image built from another
    // config: it has no module there.
    modules.retain(|m| !extra.contains(&m.motor));
    Ok((modules, unused))
}

/// The device id a simulated device reports: the config's `id=`, else
/// the device name made into a valid id, else `sim`.
pub fn sim_device_id(d: &kiseki_config::DeviceConfig) -> kiseki_proto::DeviceId {
    if let Some(id) = &d.link.device_id
        && let Ok(id) = kiseki_proto::identity::parse_device_id(id)
    {
        return id;
    }
    let s: String = d
        .name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(kiseki_proto::DEVICE_ID_MAX)
        .collect();
    kiseki_proto::identity::parse_device_id(s.trim_matches('-')).unwrap_or_else(|_| {
        kiseki_proto::DeviceId::new(kiseki_sim::DEFAULT_SIM_ID).unwrap_or_default()
    })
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
            frame_up: Vec::new(),
            record_steps: false,
            record_host_heard: false,
            record_segments: false,
            start: None,
            pty: false,
            board_hash: Vec::new(),
            image_id: Vec::new(),
            max_steps_per_tick: None,
            queue_depth: None,
            unused_motors: Vec::new(),
            wiring: [None; 3],
            can_bus: false,
            bridge_net: SimBridgeNet::default(),
            discovery: kiseki_host::can_discovery::DiscoveryOptions::default(),
            plants: Vec::new(),
            adc_noise: 1.0,
            watchdog: Vec::new(),
            heat_without_watchdog: Vec::new(),
            eddy_probe_spec: None,
            load_cell_spec: None,
            load_cell_chip_rate_sps: None,
            bed_z: 0.0,
            bed_tilt: [0.0; 3],
            z_lash: 0.0,
            gantry_corners: [0.0; 4],
            bed_surface: BedSurface::default(),
            probe_noise: 0.0,
            tx: None,
            tx_can: None,
            tick_wraps_s: Vec::new(),
            motion_tick_ticks: None,
            step_output: kiseki_sim::SimStepOutput::Burst,
            motor_groups: false,
            accel_spec: None,
            plant: None,
            rotor_errors: Vec::new(),
            mscnt: Vec::new(),
            boot_lock_out: Vec::new(),
            device_id: Vec::new(),
            chip_suffix: Vec::new(),
            boot_fault: Vec::new(),
        }
    }
}

/// The simulated host interface of a bridged CAN bus
/// ([`SimOptions::bridge_net`]); the bus itself carries its presence
/// ([`kiseki_link::membus::MemCanBus::remove_interface`]).
///
/// Bring-up runs the real path's gate (`bridge::gate_bridged`) with this
/// as its probe. Where the simulation differs from a real host:
/// - there is one simulated bus: it stands for every interface the
///   config's CAN devices name, and this one model answers for each;
/// - without a bus (`can_bus` off, as with `--sim-pty`) every device has
///   its own link and the `bridge` node has no effect;
/// - a reset of the bridging device ([`SimPrinter::unplug_device`])
///   removes the bus's interface (when a CAN device uses the bridged
///   interface) and mutes its link; a real reset closes its tty instead.
#[derive(Clone, Debug)]
pub struct SimBridgeNet {
    /// When the interface appears after the spawn (`None`: never, as with
    /// an image without the bridge). Default at once.
    pub appears_after: Option<Duration>,
    /// Whether the OS brings it up. Default yes.
    pub up: bool,
    /// The strings of the USB device behind it; `None` (default): the
    /// bridging device's (`Kiseki`, `Kiseki device`, its reported id).
    pub usb: Option<kiseki_link::owner::UsbStrings>,
}

impl Default for SimBridgeNet {
    fn default() -> Self {
        Self {
            appears_after: Some(Duration::ZERO),
            up: true,
            usb: None,
        }
    }
}

/// The bridge's interface as bring-up sees it ([`crate::bridge::NetProbe`]).
struct SimNet {
    bus: kiseki_link::membus::MemCanBus,
    clock: kiseki_time::Clock,
    appear: Option<Instant>,
    up: bool,
    usb: kiseki_link::owner::UsbStrings,
}

impl crate::bridge::NetProbe for SimNet {
    fn interface(&self, _iface: &str) -> kiseki_link::owner::NetInterface {
        let present =
            self.bus.interface_present() && self.appear.is_some_and(|t| self.clock.now() >= t);
        kiseki_link::owner::NetInterface {
            present,
            up: present && self.up,
            usb: present.then(|| self.usb.clone()),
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
    /// The motors' periodic errors, which only the plant feels.
    rotors: rotor::Rotors,
}

impl Phys {
    /// The toolhead the plant is driven to: [`Phys::toolhead`], with the
    /// motors' periodic errors.
    fn felt_toolhead(&self) -> [f64; 3] {
        let mut mm = self.motor_mm();
        for (i, error, unseen) in self.rotors.now() {
            if let Some(x) = mm.get_mut(i) {
                *x += error + unseen;
            }
        }
        self.toolhead_at(&mm)
    }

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

    fn motor_mm(&self) -> Vec<f64> {
        let steps = self.motor_steps();
        self.motors
            .iter()
            .zip(steps)
            .map(|(&(_, _, spm, sign, off), s)| sign * s as f64 / spm + off)
            .collect()
    }

    fn toolhead(&self) -> [f64; 3] {
        self.toolhead_at(&self.motor_mm())
    }

    /// The physical toolhead for motor travel `mm`: the exact map where
    /// the kinematics has one (the mechanism itself; for the linear kinds
    /// the same expression as `toolhead_from_motors`, and the test
    /// kinematics' unknown positions are the host's knowledge, not the
    /// mechanism's), else the kinematics' inverse map. The simulated
    /// mechanics always has a toolhead: a kinematics without one for the
    /// simulated motors is a broken test setup, and stops it here.
    #[allow(clippy::panic)]
    fn toolhead_at(&self, mm: &[f64]) -> [f64; 3] {
        mechanism(&self.kin, mm).unwrap_or_else(|| {
            panic!(
                "simulated printer: the kinematics has no toolhead position for the simulated motors at {mm:?} (mm); the simulated mechanics needs one"
            )
        })
    }
}

/// [`Phys::toolhead_at`], `None` without a position.
fn mechanism(kin: &Kinematics, mm: &[f64]) -> Option<[f64; 3]> {
    kin.linear()
        .filter(|l| l.motors() == mm.len())
        .map(|l| l.toolhead_from_motors(mm))
        .or_else(|| kin.toolhead_from_motors(mm))
}

/// Which motors move the toolhead: it is elsewhere when one is, 1 mm from
/// its place `at`.
fn drives_toolhead(kin: &Kinematics, at: &[f64]) -> Vec<bool> {
    let still = mechanism(kin, at);
    (0..at.len())
        .map(|i| {
            let mut mm = at.to_vec();
            mm[i] += 1.0;
            mechanism(kin, &mm) != still
        })
        .collect()
}

/// The gantry of `quad-gantry-level`: its corners move independently, each
/// with its motor.
#[derive(Debug, Clone)]
struct SimGantry {
    shape: kiseki_config::gantry_level::Gantry,
    /// Stepper index per corner.
    motors: [usize; 4],
    /// [`SimOptions::gantry_corners`].
    start: [f64; 4],
    /// The corner whose motor takes corrections the wrong way.
    reversed: Arc<Mutex<Option<usize>>>,
}

impl SimGantry {
    /// The gap the gantry makes at `(x, y)` over a flat bed.
    fn gap(&self, mm: &[f64], at: (f64, f64)) -> f64 {
        let mut c = self.motors.map(|i| mm.get(i).copied().unwrap_or(0.0));
        let mean = c.iter().sum::<f64>() / 4.0;
        if let Some(i) = self.reversed.lock().ok().and_then(|r| *r) {
            // Corrections sum to zero, so the mean is the common Z.
            c[i] = 2.0 * mean - c[i];
        }
        for (c, s) in c.iter_mut().zip(self.start) {
            *c += s;
        }
        self.shape.height(&c, at)
    }
}

/// The bed: with `quad-gantry-level` under a gantry on four corners
/// ([`SimGantry`]), with `z-tilt` a plane carried by the Z motors at their
/// pivots (two pivots: a gantry line, level across it; else at the
/// toolhead's Z), plus a surface error (tilt and
/// [`BedSurface`]).
#[derive(Debug, Clone)]
struct Bed {
    /// (stepper index, pivot X, pivot Y); empty without `z-tilt`.
    pivots: Vec<(usize, f64, f64)>,
    gantry: Option<SimGantry>,
    /// Shared: [`SimPrinter::set_bed_tilt`] changes it under a running
    /// printer.
    tilt: Arc<Mutex<[f64; 3]>>,
    surface: BedSurface,
    offset: (f64, f64),
}

impl Bed {
    /// Nozzle-to-bed gap measured at the probe (toolhead X/Y + offset), in
    /// the frame where equal Z motors at height `z` give gap `z`.
    fn gap(&self, phys: &Phys) -> f64 {
        self.gap_at(phys, self.offset)
    }

    /// The same gap at toolhead X/Y + `offset` (`(0, 0)`: under the
    /// nozzle).
    fn gap_at(&self, phys: &Phys, offset: (f64, f64)) -> f64 {
        let mm = phys.motor_mm();
        let p = phys.toolhead_at(&mm);
        let (x, y) = (p[0] + offset.0, p[1] + offset.1);
        let t = self.tilt.lock().map_or([0.0; 3], |t| *t);
        let error = t[0] + t[1] * x + t[2] * y + self.surface.gap(x, y);
        if let Some(g) = &self.gantry {
            return g.gap(&mm, (x, y)) + error;
        }
        let pts: Vec<(f64, f64, f64)> = self
            .pivots
            .iter()
            .map(|&(i, px, py)| (px, py, mm.get(i).copied().unwrap_or(0.0)))
            .collect();
        let pv: Vec<(f64, f64)> = pts.iter().map(|q| (q.0, q.1)).collect();
        let pl = crate::ztilt::fit_bed(&pts, &pv).unwrap_or([p[2], 0.0, 0.0]);
        pl[0] + pl[1] * x + pl[2] * y + error
    }
}

/// A running simulated printer.
pub struct SimPrinter {
    /// The plant (config with an accelerometer, virtual time) and the
    /// token its event chain runs while alive.
    plant: Option<(Arc<Mutex<plant::SimPlant>>, Arc<()>)>,
    accel: Option<Arc<Mutex<kiseki_sim::SimAccel>>>,
    bed: Option<Bed>,
    eddy_probe: Option<Arc<Mutex<kiseki_sim::SimEddyProbe>>>,
    load_cells: Vec<Arc<Mutex<kiseki_sim::SimLoadCell>>>,
    sims: Vec<SimHandle>,
    #[allow(dead_code)]
    ptys: Vec<kiseki_sim::PtySim>,
    delays: Vec<Option<(DelayHandle, DelayHandle)>>,
    /// Jitter handles (host -> device, device -> host), virtual links only.
    jitters: Vec<Option<(DelayHandle, DelayHandle)>>,
    phys: Arc<Phys>,
    truths: Arc<Mutex<Vec<TriggerTruth>>>,
    clock: kiseki_time::Clock,
    bus: Option<kiseki_link::membus::MemCanBus>,
    /// The device that bridges `bus` (`bridge "can"`), if one does.
    bridging: Option<usize>,
    notes: Vec<String>,
    /// Lowest nozzle-to-bed gap under the NOZZLE seen
    /// ([`SimPrinter::min_nozzle_gap`]).
    min_nozzle: Arc<Mutex<f64>>,
    /// [`SimPrinter::take_least_gaps`].
    least_gaps: Arc<Mutex<GapTrack>>,
    /// The token the nozzle-gap tracker's event chain runs while alive
    /// (started by the first [`SimPrinter::reset_min_nozzle_gap`]).
    nozzle_track: Mutex<Option<Arc<()>>>,
    /// [`SimOptions::bed_z`].
    bed_z: f64,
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
        let start_mm = kin
            .motors_from_toolhead(start, None)
            .map_err(|e| format!("simulated start position {start:?}: {e}"))?;
        let drives = drives_toolhead(&kin, &start_mm);
        rotor::steppers(cfg, &opts.rotor_errors, &drives)?;
        let mscnt = rotor::starts(cfg, &opts.mscnt)?;
        if !opts.rotor_errors.is_empty() && !opts.clock.as_ref().is_some_and(|c| c.is_virtual()) {
            return Err("a rotor error needs virtual time: the simulator on the real clock has no mechanical plant".into());
        }
        let mut sims = Vec::new();
        let mut ptys = Vec::new();
        let mut links = Vec::new();
        let mut delays = Vec::new();
        let mut jitters = Vec::new();
        let mut slots: Vec<Option<MachineLink>> = Vec::new();
        let clock = opts.clock.clone().unwrap_or_default();
        // Not with `pty` (devices are then indexed by pty).
        let bus = (opts.can_bus
            && !opts.pty
            && cfg.devices.iter().any(|d| d.link.kind == LinkClass::Can))
        .then(|| {
            let b = kiseki_link::membus::MemCanBus::new(&clock, opts.seed);
            b.set_latency(
                opts.delay.first().copied().unwrap_or_default(),
                opts.jitter.first().copied().unwrap_or_default(),
            );
            b
        });
        let mut on_bus: Vec<(usize, &str, String)> = Vec::new();
        // Per device, the id its simulated image reports (its USB serial).
        let mut reported_ids: Vec<String> = Vec::new();
        // The images' driver tables and inert motors, from the same view
        // `cargo fw` derives the build options from.
        let view = cfg.firmware_view();
        for (i, d) in cfg.devices.iter().enumerate() {
            let resolved = d.board.resolve(&d.choices)?;
            let (modules, unused) = image_drivers(&view, i, d, opts)?;
            let unused: Vec<&str> = unused.iter().map(String::as_str).collect();
            let mut res = SimResources::from_device(&resolved, &modules, &unused)
                .map_err(|e| format!("device `{}`: {e}", d.name))?;
            // The hash the config implies, as the image `cargo fw`
            // builds for this device reports it.
            res.board_hash = cfg.expected_build(i).hash;
            if let Some(Some(h)) = opts.board_hash.get(i) {
                res.board_hash = *h;
            }
            if let Some(Some(id)) = opts.image_id.get(i) {
                res.image_id = *id;
            }
            let pick = |v: &[f64], dflt: f64| {
                if v.is_empty() { dflt } else { v[i % v.len()] }
            };
            // The step output of this device's image: precise-dma on an
            // STM32H7 only, precise-ring on an STM32G0, STM32H7 or STM32F4
            // (with that family's model), burst on the others.
            let output = kiseki_sim::firmware_step_output(&resolved, opts.step_output);
            // The firmware's own limit for this board (burst: the chip's cost
            // model; precise-dma: `step_ring::h7_dma`; precise-ring:
            // the family's `step_event_ring::RingFamily`), unless the
            // options set one: a limit set from the bench later reaches the
            // simulator through `kiseki_sim::firmware_step_limit`.
            let rp = kiseki_sim::firmware_rp_ticks(&resolved);
            // An RP2040 device advertises its firmware's limit: 0 for a
            // probe-only device (it drives no motor), the burst
            // model's limit for one with motors.
            // A precise-pio image runs burst-shaped here, with its own cap.
            let pio = d
                .firmware
                .step_output
                .as_ref()
                .is_some_and(|s| s.value == "precise-pio");
            let pio_cap = |n: u8| match pio {
                true => n.min(kiseki_sim::PIO_STEP_CAP),
                false => n,
            };
            let edges = step_edges(d);
            let max_steps_per_tick = opts.max_steps_per_tick.unwrap_or_else(|| {
                if rp.is_some() {
                    return kiseki_sim::firmware_step_limit(
                        &resolved,
                        res.unavailable_motors,
                        output,
                        edges,
                    )
                    .map_or(0, pio_cap);
                }
                kiseki_sim::firmware_step_limit(&resolved, res.unavailable_motors, output, edges)
                    .filter(|n| *n > 0)
                    .unwrap_or(kiseki_sim::SIM_MAX_STEPS_PER_TICK)
            });
            let unavailable = res.unavailable_motors;
            // The device id: a test's override, else the config's; a
            // chip-suffixed one (`id-suffix="chip"`) is simulated as the
            // image is built: the prefix, the suffix flag, and a chip UID
            // whose suffix is the config's.
            let forced = opts
                .device_id
                .get(i)
                .and_then(|o| o.as_deref())
                .and_then(|s| kiseki_proto::identity::parse_device_id(s).ok());
            let base_uid = format!("sim-uid-{i}");
            let suffixed = d
                .link
                .device_id
                .as_deref()
                .filter(|_| d.link.chip_suffix && forced.is_none())
                .and_then(kiseki_proto::identity::split_chip_suffixed_id)
                .and_then(|(prefix, suffix)| {
                    let suffix = opts
                        .chip_suffix
                        .get(i)
                        .and_then(|o| o.as_deref())
                        .unwrap_or(suffix);
                    let uid = if suffix == "none" {
                        Vec::new()
                    } else {
                        kiseki_sim::sim_uid_for_chip_suffix(&base_uid, suffix)?
                    };
                    Some((kiseki_proto::identity::parse_device_id(prefix).ok()?, uid))
                });
            let (device_id, chip_suffix, unique_id) = match (forced, suffixed) {
                (Some(id), _) => (id, false, base_uid.into_bytes()),
                (None, Some((prefix, uid))) => (prefix, true, uid),
                (None, None) => (sim_device_id(d), false, base_uid.into_bytes()),
            };
            let sc = SimConfig {
                drift_ppm: pick(&opts.drift_ppm, 75.0),
                time_scale: opts.time_scale,
                initial_tick: match opts.tick_wraps_s.get(i).copied().flatten() {
                    Some(s) => {
                        let hz = rp.map_or(SimConfig::default().tick_rate_hz, |(hz, _)| hz);
                        ((s * f64::from(hz)) as i64).wrapping_neg() as u32
                    }
                    None => 0xC000_0000u32.wrapping_add(0x1357_9bdf_u32.wrapping_mul(i as u32)),
                },
                link: match d.link.kind {
                    LinkClass::Usb => LinkKind::Usb,
                    LinkClass::Can => LinkKind::Can,
                    LinkClass::Uart => LinkKind::Uart,
                    LinkClass::Process => LinkKind::Virtual,
                },
                // The image's `can-bitrate` is the config's bitrate=
                // (`cargo fw` derives it), so the simulated device
                // bounds an accelerometer stream's share with it.
                link_bit_rate: d.can_bitrate.unwrap_or(0),
                resources: res,
                max_steps_per_tick,
                // The image's depth: its chip family's (64 on the F103),
                // unless the options set one for every device.
                queue_depth: opts.queue_depth.unwrap_or_else(|| {
                    kiseki_board::build_target::ChipFamily::of_chip(&resolved.mcu.chip)
                        .map_or(kiseki_sim::SIM_QUEUE, |f| f.segment_queue_depth())
                }),
                record_steps: opts.record_steps,
                record_host_heard: opts.record_host_heard,
                record_segments: opts.record_segments,
                track_rotors: cfg
                    .steppers
                    .iter()
                    .zip(&drives)
                    .filter(|(_, drives)| **drives && !opts.rotor_errors.is_empty())
                    .map(|(s, _)| s)
                    .filter(|s| s.motor.device == i && s.motor.index < 8)
                    .fold(0, |m, s| m | (1 << s.motor.index)),
                device_id,
                chip_suffix,
                // Deterministic per device position: distinct discovery keys.
                unique_id,
                thermal: thermal_spec(cfg, i, opts),
                watchdog: if opts.watchdog.is_empty() {
                    true
                } else {
                    opts.watchdog[i % opts.watchdog.len()]
                },
                heat_without_watchdog: !opts.heat_without_watchdog.is_empty()
                    && opts.heat_without_watchdog[i % opts.heat_without_watchdog.len()],
                eddy_probe: cfg.eddy_probe.as_ref().filter(|p| p.device == i).map(|p| {
                    opts.eddy_probe_spec.unwrap_or_else(|| {
                        let mut spec = kiseki_sim::SimEddyProbeSpec::default();
                        // The oscillator is the one the config names.
                        if p.clock == kiseki_config::eddy_probe::ClockSource::External {
                            spec.external_hz = p.clock_hz;
                        }
                        // The RP2040 image drives its board bus 0 (clock
                        // and pull-ups at run time, from the config).
                        if rp.is_some() {
                            spec.bus = Some(kiseki_proto::EddyProbeBus::Board(0));
                        }
                        spec
                    })
                }),
                // The rate is the board's (`rate-sps`), whatever the spec
                // says, unless the chip's own is given.
                load_cell: cfg.load_cells.iter().find(|l| l.device == i).map(|l| {
                    kiseki_sim::SimLoadCellSpec {
                        rate_sps: opts
                            .load_cell_chip_rate_sps
                            .unwrap_or(f64::from(l.rate_sps)),
                        ..opts.load_cell_spec.unwrap_or_default()
                    }
                }),
                // The chip is the board's (`kind=`), whatever the spec says.
                accel: cfg.accelerometers.iter().find(|a| a.device == i).map(|a| {
                    kiseki_sim::SimAccelSpec {
                        chip: a.kind,
                        ..opts.accel_spec.unwrap_or_default()
                    }
                }),
                // The STM32F103 image with both sensors shares their DMA
                // channels, one at a time (K-553); a bit-banged
                // accelerometer uses none.
                step_edges: edges,
                shared_sensor_dma: cfg.eddy_probe.as_ref().is_some_and(|p| p.device == i)
                    && cfg
                        .accelerometers
                        .iter()
                        .any(|a| a.device == i && !a.bit_banged)
                    && kiseki_board::build_target::build_target(&resolved.mcu.chip)
                        .is_some_and(|t| t.family == kiseki_board::build_target::ChipFamily::F1),
                boot_lock_out: opts.boot_lock_out.get(i).cloned().unwrap_or_default(),
                boot_fault: opts.boot_fault.get(i).cloned().unwrap_or_default(),
                tx: match d.link.kind {
                    LinkClass::Can => opts.tx_can.or(opts.tx),
                    _ => opts.tx,
                },
                // An addressable LED chain where the config has one.
                neopixel: cfg.neopixels.iter().any(|n| n.device == i && n.driven),
                step_output: output,
                motor_groups: {
                    let mut g = [0u8; kiseki_proto::MAX_MOTOR_GROUPS];
                    // Every output's image carries the groups (an
                    // RP2040's precise-pio runs burst-shaped here).
                    if opts.motor_groups {
                        for (k, mg) in cfg
                            .motor_groups
                            .iter()
                            .filter(|g| g.device == i)
                            .enumerate()
                        {
                            if let Some(slot) = g.get_mut(k) {
                                *slot = mg.mask(&cfg.steppers);
                            }
                        }
                    }
                    g
                },
                // An RP2040 device runs at its firmware's rates (1 MHz
                // device tick, 10 kHz motion tick) whatever the options
                // set for the others (`motion_tick_ticks` is in 10 MHz
                // ticks of the STM32 simulation).
                tick_rate_hz: rp.map_or(SimConfig::default().tick_rate_hz, |(hz, _)| hz),
                motion_tick_ticks: match (rp, opts.motion_tick_ticks) {
                    (Some((_, t)), _) => t,
                    (None, Some(t)) => t,
                    (None, None) => match output {
                        // Precise-dma keeps the H7 burst build's 20 kHz
                        // (user decision 5, 2026-12-11).
                        kiseki_sim::SimStepOutput::Burst
                        | kiseki_sim::SimStepOutput::PreciseDma(_) => {
                            kiseki_sim::firmware_burst_motion_tick_ticks(&resolved, unavailable)
                                .unwrap_or(SimConfig::default().motion_tick_ticks)
                        }
                        // The G0's 5 kHz, the H7's 10 kHz (user decision
                        // 2026-12-14).
                        kiseki_sim::SimStepOutput::PreciseRing(spec) => spec.motion_tick_ticks(),
                    },
                },
                ..SimConfig::default()
            };
            // A burst motor group image's limit per grouping, as its build
            // computes it (unless the options set the limit).
            let mut sc = sc;
            if let (kiseki_sim::SimStepOutput::Burst, None, true) = (
                output,
                opts.max_steps_per_tick,
                sc.motor_groups != [0; kiseki_proto::MAX_MOTOR_GROUPS],
            ) {
                sc.burst_group_limits = kiseki_sim::firmware_grouping_limits(
                    &resolved,
                    unavailable,
                    output,
                    edges,
                    sc.motor_groups,
                )
                .map(|t| t.map(pio_cap));
            }
            kiseki_sim::check_step_output(&sc).map_err(|e| format!("device `{}`: {e}", d.name))?;
            reported_ids.push(sc.reported_device_id().to_string());
            let cycle = |v: &[Duration]| {
                if v.is_empty() {
                    None
                } else {
                    Some(v[i % v.len()])
                }
            };
            let delay = cycle(&opts.delay).unwrap_or(Duration::ZERO);
            let delay_up = cycle(&opts.delay_up).unwrap_or(delay);
            if let (Some(bus), LinkClass::Can) = (&bus, d.link.kind) {
                // The id the config wants (the device may report another).
                on_bus.push((i, d.name.as_str(), sim_device_id(d).to_string()));
                sims.push(kiseki_sim::spawn_can_virtual(bus.endpoint(), &clock, sc));
                slots.push(None);
                delays.push(None);
                jitters.push(None);
            } else if opts.pty {
                let p = kiseki_sim::spawn_pty(sc).map_err(|e| e.to_string())?;
                let l = kiseki_link::serial::SerialLink::open(&p.path)
                    .map_err(|e| format!("{}: {e}", p.path))?;
                slots.push(Some(MachineLink::Serial(l)));
                delays.push(None);
                jitters.push(None);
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
                    let (jh, ju) = (h.jitter_handle(), dl.jitter_handle());
                    jh.set(j);
                    ju.set(j);
                    dl.frame_handle()
                        .set(cycle(&opts.frame_up).unwrap_or(Duration::ZERO));
                    jitters.push(Some((jh, ju)));
                    delays.push(Some((dh, du)));
                    sims.push(kiseki_sim::spawn_virtual(dl, sc));
                    slots.push(Some(MachineLink::Virtual(h)));
                } else {
                    let (h, dl) = link_pair(mtu);
                    let (dh, du) = (h.delay_handle(), dl.delay_handle());
                    dh.set(delay);
                    du.set(delay_up);
                    delays.push(Some((dh, du)));
                    jitters.push(None);
                    sims.push(kiseki_sim::spawn(dl, sc));
                    slots.push(Some(MachineLink::Mem(h)));
                }
            }
        }
        let mut notes = Vec::new();
        // A device that bridges the bus: its link is up already (spawned
        // above); bring-up waits for the bridge's interface and checks it
        // is that device's, through the real path's gate
        // (`bridge::gate_bridged`) with the
        // simulated interface as its probe. The one simulated bus stands
        // for every interface the config's CAN devices name.
        let mut bridging = None;
        if let Some(bus) = &bus {
            let mut ifaces: Vec<&str> = Vec::new();
            for d in &cfg.devices {
                if let kiseki_config::Transport::Can { interface, .. } = &d.link.transport
                    && !ifaces.contains(&interface.as_str())
                {
                    ifaces.push(interface);
                }
            }
            for iface in ifaces {
                let Some((b, _)) = crate::bridge::bridging_device(cfg, iface) else {
                    continue;
                };
                bridging = Some(b);
                let net = SimNet {
                    bus: bus.clone(),
                    clock: clock.clone(),
                    appear: opts.bridge_net.appears_after.map(|d| clock.now() + d),
                    up: opts.bridge_net.up,
                    usb: opts.bridge_net.usb.clone().unwrap_or_else(|| {
                        kiseki_link::owner::UsbStrings {
                            manufacturer: kiseki_link::owner::USB_MANUFACTURER.into(),
                            product: "Kiseki device".into(),
                            serial: reported_ids[b].clone(),
                        }
                    }),
                };
                crate::bridge::gate_bridged(cfg, iface, &net, &clock, |i| slots[i].take())
                    .map_err(|e| e.to_string())?;
            }
        }
        if let Some(bus) = &bus {
            let want: Vec<crate::devices::Wanted<'_>> = on_bus
                .iter()
                .map(|(i, n, id)| (*i, *n, id.as_str()))
                .collect();
            let previous: Vec<(usize, &str)> = on_bus
                .iter()
                .filter_map(|(i, ..)| Some((*i, cfg.devices[*i].link.previous_id.as_deref()?)))
                .collect();
            let mut host = bus.host_endpoint();
            let (found, n) = crate::devices::open_can_bus(
                &want,
                &previous,
                "sim-can",
                &mut host,
                &clock,
                &opts.discovery,
                false,
                |node| {
                    let (tx, rx) = crate::can_ids(node);
                    Ok(kiseki_link::canlink::CanLink::with_clock(
                        bus.host_endpoint(),
                        tx,
                        rx,
                        clock.clone(),
                    ))
                },
            )
            .map_err(|e| e.to_string())?;
            notes = n;
            for (i, l) in found {
                slots[i] = Some(MachineLink::MemCan(l));
            }
        }
        links.extend(slots.into_iter().flatten());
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
        for (s, &counts) in cfg.steppers.iter().zip(&mscnt).filter(|(_, n)| **n != 0) {
            if let Some(h) = handles.get(s.motor.device)
                && let Ok(mut t) = h.tmc().lock()
            {
                t.set_mscnt(usize::from(s.motor.index), counts);
            }
        }
        let rotors = rotor::Rotors::new(cfg, &opts.rotor_errors, &drives, &mscnt, |d| {
            handles.get(d)?.rotors()
        })?;
        let phys = Arc::new(Phys {
            outs,
            motors,
            kin,
            rotors,
        });
        let truths: Arc<Mutex<Vec<TriggerTruth>>> = Arc::default();
        let bed_cfg = Some(Bed {
            pivots: cfg
                .z_tilt
                .as_ref()
                .map(|t| t.pivots.clone())
                .unwrap_or_default(),
            gantry: cfg.gantry_level.as_ref().map(|q| SimGantry {
                shape: q.gantry,
                motors: q.motors,
                start: opts.gantry_corners,
                reversed: Arc::default(),
            }),
            tilt: Arc::new(Mutex::new(opts.bed_tilt)),
            surface: opts.bed_surface,
            offset: cfg.probe_xy_offset(),
        });
        for ac in &cfg.axes {
            let (Some(es), Some(h)) = (&ac.endstop, &ac.homing) else {
                continue;
            };
            let (axis, pos, dir) = (ac.axis, h.position, h.direction);
            let wiring = opts.wiring[axis.index()].unwrap_or_else(|| EndstopWiring::expected(es));
            let (outs_all, clk) = (phys.outs.clone(), clock.clone());
            let (phys, truths, clock) = (phys.clone(), truths.clone(), clock.clone());
            let was = AtomicBool::new(false);
            let bed = bed_cfg.clone().filter(|_| axis == Axis::Z);
            // (noise of this approach, generator state).
            let noise = Mutex::new((0.0f64, opts.seed | 1));
            let amp = opts.probe_noise;
            let hit_now = move || {
                let p = phys.toolhead();
                let n = noise.lock().map_or(0.0, |g| g.0);
                let v = match &bed {
                    Some(b) => b.gap(&phys) + n,
                    None => p[axis.index()],
                };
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
                } else if !hit && was.swap(false, Ordering::Relaxed) && amp > 0.0 {
                    // Released: the next approach gets new noise.
                    if let Ok(mut g) = noise.lock() {
                        let mut x = g.1;
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        g.1 = x;
                        g.0 = amp * (2.0 * (x >> 11) as f64 / (1u64 << 53) as f64 - 1.0);
                    }
                }
                hit
            };
            if let Some(st) = &ac.stall {
                // Sensorless: DIAG of the stall stepper's simulated TMC2209,
                // asserted while the axis is at/past its end ("blocked")
                // and the chip's StallGuard conditions hold for the motor's
                // current speed (TSTEP from its step rate over >= 2 ms).
                let s = &cfg.steppers[st.stepper];
                let (dev, mi) = (s.motor.device, usize::from(s.motor.index));
                let tmc = handles[dev].tmc();
                let outs = outs_all[dev].clone();
                let mres = u32::from(s.microsteps);
                // (window start, steps then, TSTEP, previous call, last
                // step change, steps at the previous call). The device samples the input every tick
                // while a trigger is armed; a gap over 1 ms since the
                // previous call restarts the estimate at standstill.
                type Win = (Instant, i64, u32, Instant, Instant, i64);
                let win: Mutex<Option<Win>> = Mutex::new(None);
                let diag = move || {
                    let blocked = hit_now();
                    let steps = outs
                        .lock()
                        .ok()
                        .and_then(|o| o.steps.get(mi).copied())
                        .unwrap_or(0);
                    let now = clk.now();
                    let Ok(mut w) = win.lock() else { return false };
                    let ms = Duration::from_millis(1);
                    let (mut t0, mut s0, mut ts, _, mut change, last) = match *w {
                        Some(x) if now.saturating_duration_since(x.3) <= ms => x,
                        _ => (now, steps, TSTEP_STANDSTILL, now, now, steps),
                    };
                    if now.saturating_duration_since(t0) >= Duration::from_millis(2) {
                        let dt = now.saturating_duration_since(t0).as_secs_f64();
                        let v = (steps - s0) as f64 / dt;
                        // From the simulated step rate, not the host's
                        // `tstep()`, so an error there does not cancel out.
                        ts = kiseki_sim::tmc::tstep_of(v, mres);
                        t0 = now;
                        s0 = steps;
                    }
                    if last != steps {
                        change = now;
                    }
                    *w = Some((t0, s0, ts, now, change, steps));
                    // No step for 1 ms: standing.
                    let tstep = if now.saturating_duration_since(change) > ms {
                        TSTEP_STANDSTILL
                    } else {
                        ts
                    };
                    let Ok(mut t) = tmc.lock() else { return false };
                    let Some(c) = t.chips.get_mut(mi) else {
                        return false;
                    };
                    c.tstep = tstep;
                    c.diag(blocked, tstep)
                };
                handles[es.device].set_input(
                    usize::from(es.index),
                    InputSource::Custom(InputFn(Arc::new(diag))),
                );
                continue;
            }
            let source = match wiring {
                EndstopWiring::Driven { high_when_hit } => {
                    InputSource::Custom(InputFn(Arc::new(move || hit_now() == high_when_hit)))
                }
                EndstopWiring::Contact {
                    to_gnd,
                    normally_open,
                } => InputSource::Contact {
                    closed: InputFn(Arc::new(move || hit_now() == normally_open)),
                    to_gnd,
                },
            };
            handles[es.device].set_input(usize::from(es.index), source);
        }
        // Buttons at rest; a test presses one.
        for b in cfg.emergency_stops.iter().map(|b| &b.input) {
            handles[b.device].set_input(usize::from(b.index), InputSource::Level(!b.active_high));
        }
        let mut eddy_probe = None;
        let min_nozzle = Arc::new(Mutex::new(f64::INFINITY));
        if let Some(p) = &cfg.eddy_probe {
            let h = handles[p.device].eddy_probe();
            let (phys, bed_z) = (phys.clone(), opts.bed_z);
            let b = bed_cfg.clone();
            let mn = min_nozzle.clone();
            // Where the nozzle meets the bed (`SimEddyProbeSpec::contact`):
            // under the nozzle, not under the coil.
            let (n_phys, n_bed) = (phys.clone(), b.clone());
            // How far the play lets the toolhead stand above Z.
            let play = {
                let (phys, lash) = (phys.clone(), opts.z_lash.max(0.0));
                let at = Mutex::new(phys.toolhead()[2]);
                Arc::new(move || {
                    if lash == 0.0 {
                        return 0.0;
                    }
                    let z = phys.toolhead()[2];
                    at.lock().map_or(0.0, |mut at| {
                        *at = at.clamp(z, z + lash);
                        *at - z
                    })
                })
            };
            let n_play = play.clone();
            if let Ok(mut g) = h.lock() {
                g.nozzle = Some(Arc::new(move || {
                    n_play()
                        + match &n_bed {
                            Some(b) => b.gap_at(&n_phys, (0.0, 0.0)) - bed_z,
                            None => n_phys.toolhead()[2] - bed_z,
                        }
                }));
                g.height = Some(Arc::new(move || {
                    // The nozzle's own gap (same bed, no coil offset),
                    // tracked at every simulated sample: the crash check of
                    // the travel guard's tests.
                    let (coil, nozzle) = match &b {
                        Some(b) => (b.gap(&phys) - bed_z, b.gap_at(&phys, (0.0, 0.0)) - bed_z),
                        None => {
                            let z = phys.toolhead()[2] - bed_z;
                            (z, z)
                        }
                    };
                    if let Ok(mut m) = mn.lock() {
                        *m = m.min(nozzle);
                    }
                    coil + play()
                }));
            }
            eddy_probe = Some(h);
        }
        // Every load cell sees the nozzle's own gap (pressed: negative).
        let mut load_cells = Vec::new();
        for l in &cfg.load_cells {
            let Some(h) = handles.get(l.device).and_then(|h| h.load_cell()) else {
                continue;
            };
            let (phys, bed_z, b) = (phys.clone(), opts.bed_z, bed_cfg.clone());
            if let Ok(mut g) = h.lock() {
                g.gap = Some(Arc::new(move || match &b {
                    Some(b) => b.gap_at(&phys, (0.0, 0.0)) - bed_z,
                    None => phys.toolhead()[2] - bed_z,
                }));
            }
            load_cells.push(h);
        }
        // The accelerometer and, in virtual time, the plant it reads.
        let mut accel = None;
        let mut plant = None;
        if let Some(a) = cfg.accelerometers.first()
            && let Some(h) = handles.get(a.device).and_then(|h| h.accel())
        {
            if let Some(world) = clock.world().cloned() {
                let spec = opts.plant.unwrap_or_default();
                let now = world.now_ns();
                let p = Arc::new(Mutex::new(plant::SimPlant::new(spec, now, phys.toolhead())));
                let alive = Arc::new(());
                let step = p.lock().map_or(50_000, |g| g.step_ns());
                schedule_plant(
                    world.clone(),
                    Arc::downgrade(&p),
                    Arc::downgrade(&alive),
                    phys.clone(),
                    now + step,
                );
                if let Ok(mut g) = h.lock() {
                    g.source = Some(Arc::new(PlantSource {
                        plant: p.clone(),
                        world,
                    }));
                }
                plant = Some((p, alive));
            }
            accel = Some(h);
        }
        let bed = bed_cfg;
        Ok((
            SimPrinter {
                plant,
                accel,
                bed,
                eddy_probe,
                load_cells,
                sims,
                ptys,
                delays,
                jitters,
                phys,
                truths,
                clock,
                bus,
                bridging,
                notes,
                min_nozzle,
                least_gaps: Arc::new(Mutex::new(GapTrack {
                    least: NO_GAPS,
                    last: None,
                })),
                nozzle_track: Mutex::new(None),
                bed_z: opts.bed_z,
            },
            links,
        ))
    }

    /// Test hook: device `i` leaves USB (a reset, a reflash, a hub reset):
    /// it vanishes from its link ([`SimHandle::mute`]: everything it sends
    /// or receives is dropped; it keeps running) and, if it bridges the CAN
    /// bus, the bridge's interface goes with it: every host socket on the
    /// bus fails from now on ([`kiseki_link::membus::MemCanBus::remove_interface`]),
    /// while the devices keep their bus. A new interface needs a new
    /// bring-up (a restart of the machine spawns a new simulated printer).
    pub fn unplug_device(&self, i: usize) {
        if let Some(h) = self.sims.get(i) {
            h.mute(true);
        }
        if self.bridging == Some(i)
            && let Some(b) = &self.bus
        {
            b.remove_interface();
        }
    }

    /// The device that bridges the simulated CAN bus, if one does.
    pub fn bridging_device(&self) -> Option<usize> {
        self.bridging
    }

    /// The simulated CAN bus (with [`SimOptions::can_bus`]): attach more
    /// endpoints (another device, a second host) to it.
    pub fn can_bus(&self) -> Option<&kiseki_link::membus::MemCanBus> {
        self.bus.as_ref()
    }

    /// Notes from bring-up (discovery warnings, devices not in the config).
    pub fn notes(&self) -> &[String] {
        &self.notes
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

    /// Link jitter handles (host -> device, device -> host) of device `i`
    /// (virtual-time links only): tests change a link's jitter mid-run.
    pub fn jitter(&self, i: usize) -> Option<&(DelayHandle, DelayHandle)> {
        self.jitters.get(i).and_then(Option::as_ref)
    }

    /// The printer's time source (virtual or real).
    pub fn clock(&self) -> &kiseki_time::Clock {
        &self.clock
    }

    /// Physical toolhead position from the emitted microsteps.
    pub fn toolhead(&self) -> [f64; 3] {
        self.phys.toolhead()
    }

    /// The physical gap between the probe and the bed at the probe's X/Y
    /// now (a switch probe triggers at the Z homing position; the eddy
    /// probe reads this minus [`SimOptions::bed_z`]), from the Z motors'
    /// emitted microsteps, the pivots (with `z-tilt`),
    /// [`SimOptions::bed_tilt`] and [`SimOptions::bed_surface`] (no noise).
    pub fn bed_gap(&self) -> Option<f64> {
        self.bed.as_ref().map(|b| b.gap(&self.phys))
    }

    /// The physical gap between the NOZZLE and the bed under it now (the
    /// same bed as [`SimPrinter::bed_gap`], at the toolhead's X/Y), minus
    /// [`SimOptions::bed_z`]: 0 = the nozzle touches the bed.
    pub fn nozzle_gap(&self) -> Option<f64> {
        self.bed
            .as_ref()
            .map(|b| b.gap_at(&self.phys, (0.0, 0.0)) - self.bed_z)
    }

    /// Lowest [`SimPrinter::nozzle_gap`] seen since bring-up or
    /// [`SimPrinter::reset_min_nozzle_gap`] (below 0: the nozzle went into
    /// the bed); infinite before any sample.
    ///
    /// Sampled at every simulated eddy probe sample and, in virtual time
    /// once [`SimPrinter::reset_min_nozzle_gap`] has been called, every
    /// 100 µs of virtual time whatever the probe does (also while its
    /// stream is silent, and with a switch probe or none). In real time only the probe's samples count, so
    /// the figure can miss the lowest point between two of them.
    pub fn min_nozzle_gap(&self) -> f64 {
        self.min_nozzle.lock().map_or(f64::NAN, |m| *m)
    }

    /// Start [`SimPrinter::min_nozzle_gap`] afresh; in virtual time the
    /// first call starts the 100 µs tracker.
    pub fn reset_min_nozzle_gap(&self) {
        if let Ok(mut m) = self.min_nozzle.lock() {
            *m = f64::INFINITY;
        }
        let (Some(world), Some(bed), Ok(mut t)) =
            (self.clock.world(), &self.bed, self.nozzle_track.lock())
        else {
            return;
        };
        if t.is_some() {
            return;
        }
        let alive = Arc::new(());
        schedule_nozzle_track(
            world.clone(),
            Arc::downgrade(&alive),
            bed.clone(),
            self.phys.clone(),
            self.bed_z,
            self.min_nozzle.clone(),
            self.least_gaps.clone(),
            world.now_ns() + NOZZLE_TRACK_NS,
        );
        *t = Some(alive);
    }

    /// The least gaps of each kind of move since the last call, by the
    /// tracker that the first [`SimPrinter::reset_min_nozzle_gap`] started.
    pub fn take_least_gaps(&self) -> LeastGaps {
        self.least_gaps
            .lock()
            .map_or(NO_GAPS, |mut g| std::mem::replace(&mut g.least, NO_GAPS))
    }

    /// Replace the bed surface error ([`SimOptions::bed_tilt`]) under the
    /// running printer: the bed knocked out of level.
    pub fn set_bed_tilt(&self, tilt: [f64; 3]) {
        if let Some(b) = &self.bed
            && let Ok(mut t) = b.tilt.lock()
        {
            *t = tilt;
        }
    }

    /// The motor at `corner` (an index into
    /// [`kiseki_config::gantry_level::CORNERS`]) follows a Z move of all
    /// four, and from now on takes a correction the wrong way. Nothing
    /// without `quad-gantry-level`.
    pub fn reverse_gantry_corrections(&self, corner: usize) {
        if let Some(g) = self.bed.as_ref().and_then(|b| b.gantry.as_ref())
            && let Ok(mut r) = g.reversed.lock()
        {
            *r = Some(corner);
        }
    }

    /// Physical travel per stepper, mm (config order).
    pub fn motor_mm(&self) -> Vec<f64> {
        self.phys.motor_mm()
    }

    /// How far each stepper's motor is from its steps now, mm
    /// ([`SimOptions::rotor_errors`]; config order).
    pub fn rotor_errors(&self) -> Vec<f64> {
        let mut mm = vec![0.0; self.phys.motors.len()];
        for (i, error, _) in self.phys.rotors.now() {
            if let Some(x) = mm.get_mut(i) {
                *x += error;
            }
        }
        mm
    }

    /// Net emitted microsteps per stepper (config order).
    pub fn motor_steps(&self) -> Vec<i64> {
        self.phys.motor_steps()
    }

    /// The simulated eddy-current probe (config with a `probe`): fault
    /// injection, `min_height` (the crash check).
    pub fn eddy_probe(&self) -> Option<Arc<Mutex<kiseki_sim::SimEddyProbe>>> {
        self.eddy_probe.clone()
    }

    /// The simulated load cells (config `load-cell` order): fault
    /// injection, heat offset, `max_penetration` (the crash check).
    pub fn load_cells(&self) -> Vec<Arc<Mutex<kiseki_sim::SimLoadCell>>> {
        self.load_cells.clone()
    }

    /// The simulated accelerometer (config with an `accelerometer`): fault
    /// injection, truth log.
    pub fn accel(&self) -> Option<Arc<Mutex<kiseki_sim::SimAccel>>> {
        self.accel.clone()
    }

    /// The mechanical plant (config with an `accelerometer`, virtual time):
    /// its true modes, its recorded steps.
    pub fn plant(&self) -> Option<Arc<Mutex<plant::SimPlant>>> {
        self.plant.as_ref().map(|p| p.0.clone())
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

/// An eddy-probe calibration computed from the simulator's own model (`spec`,
/// default [`kiseki_sim::SimEddyProbeSpec::default`]) for `p`'s settings, as
/// if the paper test had found the bed exactly. FOR THE SIMULATOR ONLY:
/// tests and `--sim` inject it; never write it as a machine's calibration.
pub fn model_calibration(
    p: &kiseki_config::eddy_probe::EddyProbeConfig,
    spec: Option<kiseki_sim::SimEddyProbeSpec>,
) -> Result<kiseki_config::eddy_probe::FreqMap, String> {
    let spec = spec.unwrap_or_default();
    let c = p.calibrate;
    let n = (c.height / c.step).round() as usize;
    let pts: Vec<(f64, f64)> = (0..=n)
        .map(|i| {
            let h = i as f64 * c.step;
            (h, spec.freq(h))
        })
        .collect();
    kiseki_config::eddy_probe::FreqMap::fit(&pts, p.settings()).map(|(m, _)| m)
}

/// `cfg` with [`model_calibration`] in force for its eddy probe (unchanged
/// without one). For tests and `--sim` only.
pub fn with_model_calibration(mut cfg: PrinterConfig) -> PrinterConfig {
    if let Some(p) = cfg.eddy_probe.as_mut()
        && let Ok(m) = model_calibration(p, None)
    {
        p.calibration = Some(m);
        p.calibration_problem = None;
    }
    cfg
}

/// The default plant of a `temperature-sensor`: an electronics bay,
/// 10 W of heat at `ext_heat` 1 into 50 J/K, 0.2 W/K loss (50 °C rise, 250 s
/// time constant), a fan at full quadruples the loss (12.5 °C rise), 2 s
/// sensor lag.
pub const ELECTRONICS_PLANT: kiseki_thermal::plant::PlantParams =
    kiseki_thermal::plant::PlantParams {
        power: 10.0,
        capacity: 50.0,
        loss: 0.2,
        fan_loss: 3.0,
        sensor_tau: 2.0,
        ambient: 22.0,
        soak_capacity: 0.0,
        soak_conductance: 0.0,
        loss_rise: 0.0,
        power_fall: 0.0,
    };

/// The simulated thermal hardware of device `dev`: a channel for each
/// sensor its image reads (`PrinterConfig::channels`; the divider of the heater using it, else a
/// 100k NTC on its pull-up at ambient), every board `heater` an output
/// heating the plant of the config heater on it, every board `fan` an
/// output; a fan cools the plants of the heaters whose model names it, and
/// the toolhead's part fan cools its heater's plant.
pub fn thermal_spec(
    cfg: &PrinterConfig,
    dev: usize,
    opts: &SimOptions,
) -> kiseki_sim::SimThermalSpec {
    use kiseki_board::model::ResourceKind;
    use kiseki_thermal::plant::PlantParams;
    use kiseki_thermal::sensor::{Curve, Divider};
    let board = &cfg.devices[dev].board;
    let heaters: Vec<&kiseki_config::HeaterConfig> = cfg
        .heaters
        .iter()
        .filter(|h| h.output.device == dev)
        .collect();
    let plants: Vec<PlantParams> = heaters
        .iter()
        .map(|h| {
            opts.plants
                .iter()
                .find(|(n, _)| *n == h.name)
                .map(|(_, p)| *p)
                .unwrap_or(if h.kind.bed_like() {
                    PlantParams::bed()
                } else {
                    PlantParams::hotend()
                })
        })
        .collect();
    // A `temperature-sensor` on this device gets a plant of its own, after
    // the heaters' (no heater output drives it: tests warm it through
    // `SimThermal::ext_heat`); a `cool` fan on that sensor cools it.
    let sensors: Vec<&kiseki_config::SensorConfig> = cfg
        .sensors
        .iter()
        .filter(|t| t.sensor.device == dev)
        .collect();
    let mut plants = plants;
    for t in &sensors {
        plants.push(
            opts.plants
                .iter()
                .find(|(n, _)| *n == t.name)
                .map(|(_, p)| *p)
                .unwrap_or(ELECTRONICS_PLANT),
        );
    }
    let mut channels = Vec::new();
    let mut outs = Vec::new();
    let mut fans = Vec::new();
    for r in &board.resources {
        match &r.kind {
            ResourceKind::Heater(_) => {
                outs.push(heaters.iter().position(|h| h.output.name == r.name));
            }
            ResourceKind::PwmOutput(_) => {
                let name = cfg
                    .fans
                    .iter()
                    .find(|f| f.output.device == dev && f.output.name == r.name)
                    .map(|f| f.name.clone());
                let cooled = cfg
                    .fans
                    .iter()
                    .find(|f| f.output.device == dev && f.output.name == r.name)
                    .and_then(|f| f.cool.as_ref())
                    .map(|c| c.sensor.clone());
                let cools = heaters
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| {
                        let named = matches!(&h.control, kiseki_config::ControlConfig::Model { fan: Some(f), .. } if Some(f) == name.as_ref());
                        // The toolhead's part fan cools its hotend.
                        named
                            || (name.is_some()
                                && name.as_deref() == cfg.part_fan()
                                && Some(h.name.as_str()) == cfg.tool_heater())
                    })
                    .map(|(i, _)| i)
                    .chain(
                        sensors
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| Some(&t.name) == cooled.as_ref())
                            .map(|(i, _)| heaters.len() + i),
                    )
                    .collect();
                fans.push(cools);
            }
            _ => {}
        }
    }
    // The channels the image has, by the mapping it is built with.
    let map = &cfg.channels[dev];
    for (index, name) in map.thermistors().iter().chain(map.rtds()).enumerate() {
        let user = heaters
            .iter()
            .position(|h| usize::from(h.sensor.index) == index);
        let sens = sensors
            .iter()
            .position(|t| usize::from(t.sensor.index) == index);
        let rtd = cfg
            .rtds
            .iter()
            .find(|r| r.device == dev && r.spec.chip == *name);
        let divider = match (user, sens, rtd) {
            (Some(p), _, _) => heaters[p].model(12, 1),
            (None, Some(p), _) => sensors[p].model(12, 1),
            (None, None, Some(r)) => kiseki_thermal::sensor::RtdConverter {
                curve: Curve::Platinum {
                    r0: r.reference / 4.3,
                },
                reference: r.reference,
            }
            .into(),
            (None, None, None) => Divider {
                curve: Curve::builtin("ntc-100k-3950").unwrap_or(Curve::Platinum { r0: 1000.0 }),
                pullup: match board.resource(name).map(|r| &r.kind) {
                    Some(ResourceKind::Thermistor(t)) => f64::from(t.pullup_ohm),
                    _ => 4700.0,
                },
                series: 0.0,
                bits: 12,
                oversample: 1,
            }
            .into(),
        };
        channels.push(kiseki_sim::SimChannelSpec {
            divider,
            plant: user.or(sens.map(|p| heaters.len() + p)),
        });
    }
    kiseki_sim::SimThermalSpec {
        plants,
        channels,
        heaters: outs,
        pwm_outputs: fans,
        noise_codes: opts.adc_noise,
        seed: opts.seed ^ 0x7e57 ^ dev as u64,
    }
}

/// TEST SUPPORT: a host-side link of a simulated device (virtual time)
/// that can be handed out again and again, as a USB device stays plugged
/// in while host processes come and go. [`Reattach::link`] gives a fresh
/// link for each bring-up; dropping it (the host's session ending) leaves
/// the simulated device running with all its state (a board that keeps
/// what an earlier host left it in). One link is attached at a time: a new
/// one replaces the last for the device's replies.
pub struct Reattach {
    clock: kiseki_time::Clock,
    mtu: usize,
    to_dev: Arc<Mutex<kiseki_link::vlink::VirtualTx>>,
    to_host: Arc<Mutex<Option<kiseki_link::vlink::VirtualTx>>>,
    seed: u64,
    /// The attached link's number; datagrams of an older one are dropped.
    attached: Arc<std::sync::atomic::AtomicU64>,
}

impl std::fmt::Debug for Reattach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reattach")
    }
}

impl Reattach {
    /// Take over `link` (one of [`SimPrinter::spawn`]'s links in a virtual
    /// world); `None` for any other kind.
    pub fn new(link: MachineLink) -> Option<Reattach> {
        use kiseki_link::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
        let MachineLink::Virtual(v) = link else {
            return None;
        };
        let (clock, mtu) = (v.clock(), v.mtu());
        let (tx, mut rx) = v.split();
        let to_host: Arc<Mutex<Option<kiseki_link::vlink::VirtualTx>>> = Arc::default();
        let th = to_host.clone();
        // The device's replies go to whichever host link is attached; ends
        // when the simulated device stops.
        clock
            .spawn_daemon("reattach-up", move || {
                let mut buf = vec![0u8; mtu];
                while let Ok(r) = rx.recv_timeout(&mut buf, Duration::MAX) {
                    if let Some(n) = r
                        && let Ok(mut g) = th.lock()
                        && let Some(t) = g.as_mut()
                    {
                        let _ = t.send(&buf[..n]);
                    }
                }
            })
            .ok()?;
        Some(Reattach {
            clock,
            mtu,
            to_dev: Arc::new(Mutex::new(tx)),
            to_host,
            seed: 1,
            attached: Arc::default(),
        })
    }

    /// A fresh host-side link to the device.
    pub fn link(&mut self) -> MachineLink {
        use kiseki_link::{LinkRx, LinkTx, SplitLink};
        self.seed += 1;
        let (host, far) = kiseki_link::vlink::link_pair(&self.clock, self.mtu, self.seed);
        let (ftx, mut frx) = far.split();
        let attached = self.attached.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.to_host.lock() {
            *g = Some(ftx);
        }
        let (to_dev, mtu, now) = (self.to_dev.clone(), self.mtu, self.attached.clone());
        // The host's datagrams to the device, until the host drops its end.
        let _ = self.clock.spawn_daemon("reattach-down", move || {
            let mut buf = vec![0u8; mtu];
            while let Ok(r) = frx.recv_timeout(&mut buf, Duration::MAX) {
                if let Some(n) = r
                    && now.load(Ordering::SeqCst) == attached
                    && let Ok(mut t) = to_dev.lock()
                {
                    let _ = t.send(&buf[..n]);
                }
            }
        });
        MachineLink::Virtual(host)
    }

    /// Cut the attached link both ways, as a host that died (or a cable
    /// pulled at the host end): its later datagrams never reach the
    /// device, the device's replies go nowhere, and the host's link sees
    /// its far end close. The device notices nothing.
    pub fn sever(&self) {
        self.attached.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = self.to_host.lock() {
            *g = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The simulator's image ([`image_drivers`]) has the socket modules and
    /// unused motors `cargo fw` derives for every device of the
    /// repo's configs whose options derive (the firmware view's
    /// `socket-modules` and `unused-motors`).
    #[test]
    fn image_drivers_are_the_derived_build_options() {
        use kiseki_board::build_options::{OptionKey, parse_socket_modules};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/sim"), root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let mut files = Vec::new();
        for dir in ["configs/printers", "configs/machines", "configs/sim"] {
            for e in std::fs::read_dir(root.join(dir)).unwrap() {
                let p = e.unwrap().path();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if name.ends_with(".kdl") && !name.ends_with(".board.kdl") {
                    files.push(p);
                }
            }
        }
        // No repo config has a TMC5160 socket module: an Octopus with two
        // (and a TMC2209 module) is a case of its own.
        let dir = std::env::temp_dir().join(format!("kiseki-image-drivers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let octopus = dir.join("octopus.kdl");
        std::fs::write(&octopus, OCTOPUS_TMC5160).unwrap();
        files.push(octopus);
        let mut n = 0;
        let mut spi_modules = 0;
        for p in &files {
            let cfg = PrinterConfig::load(p, &o).unwrap();
            let view = cfg.firmware_view();
            for (i, d) in cfg.devices.iter().enumerate() {
                let Ok(derived) = kiseki_config::firmware_options::derive(&view, i) else {
                    continue;
                };
                let get = |k: OptionKey| {
                    derived
                        .options
                        .iter()
                        .find(|(o, _, _)| *o == k)
                        .map(|(_, v, _)| v.clone())
                        .unwrap_or_default()
                };
                let modules = parse_socket_modules(&get(OptionKey::SocketModules)).unwrap();
                let unused: Vec<String> = get(OptionKey::UnusedMotors)
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                spi_modules += modules
                    .iter()
                    .filter(|m| m.kind == kiseki_board::build_options::SocketModuleKind::Tmc5160)
                    .count();
                let got = image_drivers(&view, i, d, &SimOptions::default()).unwrap();
                assert_eq!(
                    got,
                    (modules, unused),
                    "{} device `{}`",
                    p.display(),
                    d.name
                );
                n += 1;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(n >= 7, "{n} devices");
        assert_eq!(spi_modules, 2, "the Octopus's TMC5160 modules were checked");
    }

    /// `ks-printer check`'s motor group notes: none for a group on
    /// precise-dma, precise-ring or burst (every output uses it); an
    /// opted-out role on precise-ring gets its
    /// limit with and without the group, on the H7's burst (one limit for
    /// every grouping) nothing.
    #[test]
    fn motor_group_notes_per_output() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let text =
            std::fs::read_to_string(root.join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
        let role = "z \"z-front-left\" \"z-rear\" \"z-front-right\"";
        assert!(text.contains(role));
        let ring = text.replace(
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {",
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {\n    firmware { step-output \"precise-ring\"; }",
        );
        let dir = std::env::temp_dir().join(format!("kiseki-mg-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = |name: &str, t: &str| {
            let p = dir.join(name);
            std::fs::write(&p, t).unwrap();
            motor_group_notes(&PrinterConfig::load(&p, &o).unwrap())
        };
        assert_eq!(notes("burst.kdl", &text), Vec::<String>::new());
        let dma = text.replace(
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {",
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {\n    firmware { step-output \"precise-dma\"; }",
        );
        // Every output carries the groups: no note for precise-dma.
        assert_eq!(notes("dma.kdl", &dma), Vec::<String>::new());
        assert_eq!(notes("ring.kdl", &ring), Vec::<String>::new());
        let opted = notes(
            "opted.kdl",
            &ring.replace(role, &format!("{role} group=#false")),
        );
        assert_eq!(opted.len(), 1, "{opted:?}");
        assert!(
            opted[0].ends_with(
                "group=#false: 3 independent schedules on device `main`, limit 3 per tick (30 000 steps/s); as a group: 13 (130 000)"
            ),
            "{}",
            opted[0]
        );
        // On burst an opted-out role gets nothing.
        let opted_burst = notes(
            "opted-burst.kdl",
            &text.replace(role, &format!("{role} group=#false")),
        );
        assert_eq!(opted_burst, Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1 000");
        assert_eq!(group_digits(1_234_567), "1 234 567");
    }

    /// The toolhead's part fan cools exactly its heater's plant, whatever
    /// its `max-temp`: a cool hotend is cooled, a hot heater of kind
    /// `other`, a chamber heater and the bed are not.
    #[test]
    fn the_part_fan_cools_only_the_toolheads_heater() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let heater = |name: &str, out: &str, sen: &str, max: u32| {
            format!(
                "heater \"{name}\" output=\"main:{out}\" sensor=\"main:{sen}\" {{\n    sensor-type \"ntc-100k-3950\"\n    max-temp {max}\n    max-target {}\n}}\n",
                max - 10
            )
        };
        let text = format!(
            "{OCTOPUS_TMC5160}{}{}{}{}fan \"part\" output=\"main:FAN0\"\ntoolhead \"t0\" {{\n    heater \"hotend\"\n    part-fan \"part\"\n}}\n",
            heater("plate", "HE1", "T1", 280),
            heater("hotend", "HE0", "T0", 120),
            heater("chamber", "HE2", "T2", 90),
            heater("bed", "BED", "TB", 120),
        );
        let dir = std::env::temp_dir().join(format!("kiseki-part-fan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.kdl");
        std::fs::write(&p, text).unwrap();
        let cfg = PrinterConfig::load(&p, &o);
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = cfg.unwrap();
        let spec = thermal_spec(&cfg, 0, &SimOptions::default());
        let hotend = cfg.heaters.iter().position(|h| h.name == "hotend").unwrap();
        assert_eq!(cfg.heaters[hotend].kind, kiseki_config::HeaterKind::Hotend);
        let fan0 = cfg.devices[0]
            .board
            .resources
            .iter()
            .filter(|r| matches!(r.kind, kiseki_board::model::ResourceKind::PwmOutput(_)))
            .position(|r| r.name == "FAN0")
            .unwrap();
        assert_eq!(spec.pwm_outputs[fan0], vec![hotend]);
        // The plants follow the kind too: the hot `plate` is a bed plant.
        let plate = cfg.heaters.iter().position(|h| h.name == "plate").unwrap();
        assert_eq!(
            spec.plants[plate],
            kiseki_thermal::plant::PlantParams::bed()
        );
        assert_eq!(
            spec.plants[hotend],
            kiseki_thermal::plant::PlantParams::hotend()
        );
    }

    /// An Octopus with two TMC5160 socket modules on SPI1 and a TMC2209
    /// module (the e2e tests' `tmc5160.rs` printer).
    const OCTOPUS_TMC5160: &str = r#"
format-version 1
device "main" board="btt-octopus-v1.1-h723" {
    link "usb" id="image-drivers"
}
spi-bus "drivers" from="main:SPI1-BUS"
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "belt-a"
    b "belt-b"
    z "z0"
}
stepper "belt-a" motor="main:MOTOR0" {
    rotation-distance 40
    microsteps 16
    driver "tmc5160" sense-ohm=0.075 bus="drivers"
    run-current 1.5
}
stepper "belt-b" motor="main:MOTOR1" {
    rotation-distance 40
    microsteps 16
    driver "tmc5160" sense-ohm=0.075 bus="drivers"
    run-current 1.5
    driver-mode "spreadcycle"
}
stepper "z0" motor="main:MOTOR2" {
    rotation-distance 8
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
axis "x" {
    position-min 0
    position-max 300
    endstop "main:DIAG4" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "y" {
    position-min 0
    position-max 300
    endstop "main:DIAG5" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "z" {
    position-min 0
    position-max 250
    max-velocity 15
    max-accel 200
    endstop "main:DIAG6" trigger="low"
    homing { direction "min"; position 0; speed 8; second-speed 2; retract 3; }
}
"#;
}
