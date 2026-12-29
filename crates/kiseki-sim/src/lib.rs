// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Simulated Kiseki device: `kiseki-fw-core` on a thread with a simulated,
//! deliberately drifting clock, reachable over any [`Link`].
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod accel;
pub mod can;
pub mod eddy_probe;
pub mod load_cell;
pub mod precise_dma;
mod rotor;
pub mod thermal;
pub mod timed;
pub mod tmc;
pub mod tmc5160;
pub use accel::{AccelSource, AccelTruth, SimAccel, SimAccelFault, SimAccelSpec};
pub use eddy_probe::{
    HeightFn, SimEddyProbe, SimEddyProbeFault, SimEddyProbeSpec, SimNozzleContact,
};
pub use kiseki_fw_support::step::StepEdges;
pub use kiseki_fw_support::step_event_ring::MergeStats;
pub use load_cell::{GapFn, SimLoadCell, SimLoadCellFault, SimLoadCellSpec};
pub use precise_dma::{DmaStats, DmaSwitches, SimDmaSpec, SimMotorPins};
pub use rotor::{RotorAngle, RotorView};
pub use thermal::{ChannelFault, SimChannelSpec, SimThermal, SimThermalSpec};
pub use timed::{SimStepOutput, SimTimedSpec, TimedStats};
pub use tmc::{DriverFlag, SimTmc2209, SimTmcBus, StallFault, TmcFault};
pub use tmc5160::{SimTmc5160, SpiFault};

use kiseki_fw_core::{
    Clock, Config, DeviceIdentity, Outbox, OutboxFull, Pins, Sensors, StepOutput, Thermal,
};
use kiseki_link::BlockingLink;
use kiseki_proto::{DriverInfo, InputPull, LinkKind, Tick};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Motors in the default simulated device ([`SimResources::default`]).
pub const SIM_MOTORS: usize = 3;
/// Most motors a simulated device can have (a stop group's motor mask is
/// 8 bits).
pub const MAX_SIM_MOTORS: usize = 8;
/// Queue depth of the simulated device (default; as the STM32 G0B1 and H7
/// and the RP2040 images).
pub const SIM_QUEUE: usize = 127;
/// The other queue depth a simulated device can have
/// ([`SimConfig::queue_depth`]; as the STM32 F103 images).
pub const SIM_QUEUE_SHALLOW: usize = 64;
/// Pin schedule depth.
pub const SIM_PIN_SLOTS: usize = 8;
/// Most microsteps per motor per motion tick the simulated step generator
/// takes, for a device with no firmware limit of its own (a board only the
/// simulator has); more raises a `Late` `StopMotion` fault after the
/// sample, like the firmware.
pub const SIM_MAX_STEPS_PER_TICK: u8 = 25;
/// The cap of an RP2040 `precise-pio` image
/// (`kiseki_fw_support::step::PIO_STEP_CAP`), which the simulator runs
/// burst-shaped.
pub const PIO_STEP_CAP: u8 = kiseki_fw_support::step::PIO_STEP_CAP as u8;

/// The step limit the STM32 firmware advertises for `device` with the
/// motors in `unavailable` (bit i = motor i) not driven, for step output
/// `output`. Burst: `kiseki_fw_support::step::max_steps_per_tick`, as the
/// firmware's build script computes it from the STEP ports and the count
/// of the driven motors: G0 from the measured burst cost model at 10 kHz
/// (SKR with four motors 12, one motor 40; hardware test #73) for a board
/// with one STEP port (a G0 board with several, only the simulator's own
/// mainboard: `None`), H7 and F4 from the slot estimate. Precise-dma: STM32H7 only,
/// `kiseki_fw_support::step_ring::h7_dma` for the driven motors and
/// whether one has DIR on another port than STEP (21 on the real Sovol
/// Zero, whose X is cross-port, and on its simulator board, whose Z is;
/// 24 with every DIR on its STEP's port). Precise-ring: the chip
/// family's model (`kiseki_fw_support::step_event_ring::G0_RING`,
/// `H7_RING`, `F4_RING`, `F1_RING`) for the driven motors, the board's motor slots
/// and the driven motors' STEP ports (SKR with four: 5; the Sovol Zero:
/// 14). RP2040: burst only,
/// `kiseki_fw_support::step::rp2040_max_steps_per_tick` for the driven
/// motors (40 for one to four), 0 with no motor. A `precise-pio` printer
/// runs burst-shaped here (the simulator does not model its timing yet);
/// its firmware limit (`step::rp2040_pio_max_steps_per_tick`) is burst's
/// lowered to `step::PIO_STEP_CAP`, which a test pins and the simulated
/// printer applies. The simulator
/// follows the firmware's value; its burst device counts each sample's
/// steps and runs none of the firmware's slot loops (`step::emit`, the
/// F103's one-load waits and every-port stores), which fw-support's host
/// tests drive on modelled boards. `None`: a chip or
/// output the firmware does not build (the simulator then keeps
/// [`SIM_MAX_STEPS_PER_TICK`]).
pub fn firmware_step_limit(
    device: &kiseki_board::Device<'_>,
    unavailable: u8,
    output: SimStepOutput,
    edges: StepEdges,
) -> Option<u8> {
    // The RP2040 firmware: burst output only, its fitted cost model
    // (`step::rp2040_max_steps_per_tick`); 0 for a device with no motor
    // (the Eddy USB).
    if firmware_rp_ticks(device).is_some() {
        if !matches!(output, SimStepOutput::Burst) {
            return None;
        }
        let driven = device
            .board
            .steppers()
            .enumerate()
            .filter(|(i, _)| *i >= 8 || unavailable & (1 << i) == 0)
            .count() as u32;
        if driven == 0 {
            return Some(0);
        }
        return u8::try_from(kiseki_fw_support::step::rp2040_max_steps_per_tick(
            driven, edges,
        ))
        .ok();
    }
    if let SimStepOutput::Burst = output
        && let Some((model, _)) = burst_model(device, unavailable, edges)
    {
        let driven = device
            .board
            .steppers()
            .enumerate()
            .filter(|(i, _)| *i >= 8 || unavailable & (1 << i) == 0)
            .count() as u32;
        return match model {
            kiseki_fw_support::burst_group::BurstModel::Cost(c) => {
                u8::try_from(c.advertised(driven)).ok()
            }
            kiseki_fw_support::burst_group::BurstModel::Slot(l) => u8::try_from(l).ok(),
        };
    }
    if let SimStepOutput::PreciseRing(_) = output {
        let family = firmware_ring_family(device)?;
        let driven: Vec<_> = device
            .board
            .steppers()
            .enumerate()
            .filter(|(i, _)| *i >= 8 || unavailable & (1 << i) == 0)
            .map(|(_, (_, s))| s)
            .collect();
        let n = (driven.len() as u32).max(1);
        // The merger's tracks: every motor slot of the board.
        let tracks = device.board.steppers().count() as u32;
        // The STEP ports of the driven motors (`tables::step_ports`).
        let mut ports: Vec<char> = driven
            .iter()
            .filter_map(|s| s.step.pin.as_str().chars().nth(1))
            .collect();
        ports.sort_unstable();
        ports.dedup();
        let l = family.limits(n, tracks, (ports.len() as u32).max(1));
        return u8::try_from(l.steps_per_tick).ok();
    }
    let h7 = firmware_is_h7(device)?;
    match output {
        SimStepOutput::Burst | SimStepOutput::PreciseRing(_) => {}
        SimStepOutput::PreciseDma(_) => {
            if !h7 {
                return None;
            }
            let driven: Vec<_> = device
                .board
                .steppers()
                .enumerate()
                .filter(|(i, _)| *i >= 8 || unavailable & (1 << i) == 0)
                .map(|(_, (_, s))| s)
                .collect();
            // The reversal rule's input, as the build script's
            // `tables::precise_dma_cross_port`: a driven motor's DIR on
            // another GPIO port than its STEP.
            let port = |p: &str| p.chars().nth(1);
            let cross = driven
                .iter()
                .any(|s| port(s.step.pin.as_str()) != port(s.dir.pin.as_str()));
            let n = (driven.len() as u32).max(1);
            let l = kiseki_fw_support::step_ring::h7_dma(n, cross, edges);
            return u8::try_from(l.steps_per_tick).ok();
        }
    }
    let mut ports: Vec<char> = Vec::new();
    let mut driven = 0u32;
    for (i, (_, s)) in device.board.steppers().enumerate() {
        if i < 8 && unavailable & (1 << i) != 0 {
            continue;
        }
        driven += 1;
        if let Some(p) = s.step.pin.as_str().chars().nth(1)
            && !ports.contains(&p)
        {
            ports.push(p);
        }
    }
    let chip = if h7 {
        kiseki_fw_support::step::BurstChip::H7
    } else if ports.len() > 1 {
        // A G0 board with STEP on several ports: only the simulator's own
        // mainboard (no real G0 board here has one). The firmware's
        // several-port model (an estimate) gives its seven motors on three
        // ports 0, a build the firmware refuses, and the CoreXY printer's
        // six motors on two ports 2 steps per tick; the simulated printers
        // on it keep the simulator's limit instead (they plan faster than
        // such an image would allow; they do not fault).
        return None;
    } else {
        kiseki_fw_support::step::BurstChip::G0
    };
    kiseki_fw_support::step::max_steps_per_tick(chip, ports.len() as u32, driven, edges)
        .and_then(|n| u8::try_from(n).ok())
}

/// The step limit and the motion tick rate (Hz) of the STM32 firmware for
/// `device` with step output `output` and the motors of `unavailable` not
/// driven: the limit as [`firmware_step_limit`], the tick as the
/// firmware's `motion::MOTION_HZ` (G0 burst 10 kHz, H7 burst and
/// precise-dma 20 kHz, G0 and F103 precise-ring 5 kHz, H7 and F4
/// precise-ring 10 kHz; F103 burst 10 kHz). `None` for a chip or output
/// the firmware does not build. `ks-printer check`'s motor group notes.
pub fn firmware_rate(
    device: &kiseki_board::Device<'_>,
    unavailable: u8,
    output: SimStepOutput,
    edges: StepEdges,
) -> Option<(u8, u32)> {
    if let SimStepOutput::Burst = output
        && kiseki_board::build_target::build_target(&device.mcu.chip)
            .is_some_and(|t| t.family == kiseki_board::build_target::ChipFamily::F1)
    {
        let limit = firmware_step_limit(device, unavailable, output, edges)?;
        return Some((limit, 8_000_000 / kiseki_fw_support::step::G0_BURST_PERIOD));
    }
    if let SimStepOutput::PreciseRing(_) = output {
        let period = firmware_ring_family(device)?.period;
        let limit = firmware_step_limit(device, unavailable, output, edges)?;
        return Some((limit, 8_000_000 / period));
    }
    let h7 = firmware_is_h7(device)?;
    let period = match output {
        SimStepOutput::Burst if h7 => kiseki_fw_support::step::H7_BURST_PERIOD,
        SimStepOutput::Burst => kiseki_fw_support::step::G0_BURST_PERIOD,
        SimStepOutput::PreciseDma(_) if h7 => kiseki_fw_support::step::H7_BURST_PERIOD,
        _ => return None,
    };
    let limit = firmware_step_limit(device, unavailable, output, edges)?;
    Some((limit, 8_000_000 / period))
}

/// The step output a firmware image for `device` has when a simulated
/// printer asks for `output`: precise-dma only on an STM32H7, precise-ring
/// on every STM32 (with that family's model, [`SimTimedSpec::family`]; the
/// firmware builds it for no other chip) whose ring image fits its RAM
/// (not the Sovol Zero toolhead, [`RING_DOES_NOT_FIT`]),
/// burst elsewhere and always on an RP2040; the others as asked.
pub fn firmware_step_output(
    device: &kiseki_board::Device<'_>,
    output: SimStepOutput,
) -> SimStepOutput {
    // The RP2040 firmware has burst output only.
    if firmware_rp_ticks(device).is_some() {
        return SimStepOutput::Burst;
    }
    match output {
        SimStepOutput::PreciseDma(_) if firmware_is_h7(device) != Some(true) => {
            SimStepOutput::Burst
        }
        SimStepOutput::PreciseRing(spec) => match firmware_ring_family(device) {
            Some(family) => SimStepOutput::PreciseRing(SimTimedSpec { family, ..spec }),
            None => SimStepOutput::Burst,
        },
        o => o,
    }
}

/// The driven motors 0..8 of a simulated device (mask).
fn sim_driven_mask(res: &SimResources) -> u8 {
    (0..res.motors.len().min(8))
        .filter(|&i| res.unavailable_motors & (1 << i) == 0)
        .fold(0u8, |a, i| a | (1 << i))
}

/// The limit table of a motor-group image for `device` (the group branch
/// of [`firmware_step_limit`], `docs/motion.md`
/// "Motor groups on precise-ring"): entry `j` the step limit with the groups of mask `j` joined, entry
/// 0 the boot grouping (every group split), computed as the simulated
/// device does ([`SimConfig::motor_groups`]; an RP2040's precise-pio
/// runs burst-shaped, with burst's table). `None` for a chip the firmware
/// does not build, or groups the merger refuses (a member not driven, a
/// motor in two groups).
pub fn firmware_grouping_limits(
    device: &kiseki_board::Device<'_>,
    unavailable: u8,
    output: SimStepOutput,
    edges: StepEdges,
    groups: [u8; kiseki_proto::MAX_MOTOR_GROUPS],
) -> Option<[u8; kiseki_fw_support::motor_group::GROUPINGS]> {
    if let SimStepOutput::Burst = output {
        // Burst on an STM32 the model covers: the image's table
        // (`burst_group::burst_grouping_limits`, as `build.rs`).
        let (model, driven) = burst_model(device, unavailable, edges)?;
        if !kiseki_fw_support::motor_group::groups_valid(8, driven, &groups) {
            return None;
        }
        return Some(kiseki_fw_support::burst_group::burst_grouping_limits(
            model, driven, &groups,
        ));
    }
    if let SimStepOutput::PreciseDma(_) = output {
        // precise-dma on the H7: the image's table
        // (`dma_group::dma_grouping_limits`, as `precise_dma.rs`).
        if firmware_is_h7(device) != Some(true) {
            return None;
        }
        let mut driven = 0u8;
        let mut cross = false;
        let mut ports: Vec<char> = Vec::new();
        let mut step_ring = [kiseki_fw_support::dma_group::NO_RING; 8];
        for (i, (_, st)) in device.board.steppers().enumerate().take(8) {
            if unavailable & (1 << i) != 0 {
                continue;
            }
            driven |= 1 << i;
            let sp = st.step.pin.as_str().chars().nth(1).unwrap_or('?');
            let dp = st.dir.pin.as_str().chars().nth(1).unwrap_or('?');
            cross |= sp != dp;
            let r = match ports.iter().position(|p| *p == sp) {
                Some(r) => r,
                None => {
                    ports.push(sp);
                    ports.len() - 1
                }
            };
            step_ring[i] = r as u8;
        }
        if !kiseki_fw_support::motor_group::groups_valid(8, driven, &groups) {
            return None;
        }
        return Some(kiseki_fw_support::dma_group::dma_grouping_limits(
            &step_ring, driven, &groups, cross, edges,
        ));
    }
    let SimStepOutput::PreciseRing(_) = output else {
        return None;
    };
    let family = firmware_ring_family(device)?;
    let n = device.board.steppers().count().min(8);
    let driven = (0..n)
        .filter(|&i| unavailable & (1 << i) == 0)
        .fold(0u8, |a, i| a | (1 << i));
    if !kiseki_fw_support::motor_group::groups_valid(8, driven, &groups) {
        return None;
    }
    // The STEP ports of the driven motors (`tables::step_ports`).
    let ports: Vec<usize> = {
        let mut cs: Vec<char> = device
            .board
            .steppers()
            .enumerate()
            .filter(|(i, _)| *i < 8 && driven & (1 << i) != 0)
            .filter_map(|(_, (_, s))| s.step.pin.as_str().chars().nth(1))
            .collect();
        cs.sort_unstable();
        cs.dedup();
        (0..cs.len()).collect()
    };
    let tracks = device.board.steppers().count() as u32;
    let (chip, _) = timed::group_ring_model(family, driven, &ports, tracks);
    // Each motor's DIR port (its letter), as the image's words have it.
    let mut dir_port = [0u8; 8];
    for (p, (_, s)) in dir_port.iter_mut().zip(device.board.steppers()) {
        *p = s.dir.pin.as_str().as_bytes().get(1).copied().unwrap_or(0);
    }
    Some(timed::group_ring_limits(chip, driven, &dir_port, &groups))
}

/// The burst cost model of the STM32 firmware for `device` with the motors
/// of `unavailable` not driven, and the driven motors 0..8 (mask), as its
/// build computes them: the G0 (one STEP port) and the F103 from their
/// whole-tick models at the STEP ports of the driven motors, the H7
/// and F4 from their slot estimates; the RP2040 from its burst model.
/// `None`: a chip the firmware does not build, or a G0 board with STEP on
/// several ports (only the simulator's own mainboard; the simulated
/// printers on it keep the simulator's limit).
fn burst_model(
    device: &kiseki_board::Device<'_>,
    unavailable: u8,
    edges: StepEdges,
) -> Option<(kiseki_fw_support::burst_group::BurstModel, u8)> {
    use kiseki_board::build_target::{ChipFamily, build_target};
    use kiseki_fw_support::burst_group::BurstModel;
    let family = build_target(&device.mcu.chip)?.family;
    if family == ChipFamily::Rp2040 {
        // The RP2040's burst: one cost model for any pins (its SIO bank).
        // A precise-pio image's table is this one lowered to its cap for
        // the boards the firmware builds (a test pins it): the simulator
        // runs it burst-shaped.
        let driven = (0..device.board.steppers().count().min(8))
            .filter(|&i| unavailable & (1 << i) == 0)
            .fold(0u8, |a, i| a | (1 << i));
        return Some((
            BurstModel::Cost(kiseki_fw_support::step::RP2040_BURST_COST.with_edges(edges)),
            driven,
        ));
    }
    let mut ports: Vec<char> = Vec::new();
    let mut driven = 0u8;
    for (i, (_, s)) in device.board.steppers().enumerate() {
        if i < 8 && unavailable & (1 << i) != 0 {
            continue;
        }
        if i < 8 {
            driven |= 1 << i;
        }
        if let Some(p) = s.step.pin.as_str().chars().nth(1)
            && !ports.contains(&p)
        {
            ports.push(p);
        }
    }
    let n = ports.len() as u32;
    if n > kiseki_fw_support::step::PORTS as u32 {
        return None;
    }
    let model = match family {
        ChipFamily::H7 => {
            BurstModel::Slot(kiseki_fw_support::step::H7_SLOT_COST.limit(n.max(1), edges))
        }
        ChipFamily::F4 => {
            BurstModel::Slot(kiseki_fw_support::step::F4_SLOT_COST.limit(n.max(1), edges))
        }
        ChipFamily::G0 if n <= 1 => BurstModel::Cost(
            kiseki_fw_support::step::G0_BURST_COST
                .with_edges(edges)
                .at_ports(n),
        ),
        ChipFamily::F1 => BurstModel::Cost(
            kiseki_fw_support::step::F1_BURST_COST
                .with_edges(edges)
                .at_ports(n),
        ),
        _ => return None,
    };
    Some((model, driven))
}

/// Each motor's DIR port of a simulated device (its letter; the synthetic
/// pin map's port B for every motor), for the group limit table.
fn sim_dir_ports(res: &SimResources) -> [u8; 8] {
    let mut out = [b'B'; 8];
    for (o, p) in out.iter_mut().zip(&res.step_pins) {
        *o = p.dir.0 as u8;
    }
    out
}

/// Per motor its STEP port index for the precise-ring simulation: the
/// sorted STEP ports of the driven motors (`tables::step_ports`), an
/// unused motor 0. Empty with the synthetic pin map (one port).
fn ring_step_ports(res: &SimResources) -> Vec<usize> {
    let driven = |i: usize| i >= 8 || res.unavailable_motors & (1 << i) == 0;
    let mut ports: Vec<char> = res
        .step_pins
        .iter()
        .enumerate()
        .filter(|(i, _)| driven(*i))
        .map(|(_, p)| p.step.0)
        .collect();
    ports.sort_unstable();
    ports.dedup();
    res.step_pins
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if driven(i) {
                ports.iter().position(|c| *c == p.step.0).unwrap_or(0)
            } else {
                0
            }
        })
        .collect()
}

/// Boards whose precise-ring image the firmware's link refuses: the
/// event ring and merger do not fit their RAM beside the stack floor
/// (`fw/README.md` "On the STM32F103"; `scripts/check-fw.sh` full pins
/// the refusal). Neither the board file nor the build plan can tell
/// (only the link knows the statics), so the simulator lists them.
const RING_DOES_NOT_FIT: &[&str] = &["sovol-zero-toolhead"];

/// The precise-ring model of the firmware for `device`'s chip family
/// (`kiseki_fw_support::step_event_ring::G0_RING`, `H7_RING`, `F4_RING`
/// for the STM32F4 and the GD32F425, `F1_RING`); `None` for a chip the
/// firmware builds no precise-ring for (the RP2040) and for a board whose
/// ring image does not fit ([`RING_DOES_NOT_FIT`]): those run burst.
fn firmware_ring_family(
    device: &kiseki_board::Device<'_>,
) -> Option<kiseki_fw_support::step_event_ring::RingFamily> {
    use kiseki_board::build_target::{ChipFamily, build_target};
    use kiseki_fw_support::step_event_ring::{F1_RING, F4_RING, G0_RING, H7_RING};
    if RING_DOES_NOT_FIT.contains(&device.board.id.as_str()) {
        return None;
    }
    match build_target(&device.mcu.chip)?.family {
        ChipFamily::G0 => Some(G0_RING),
        ChipFamily::H7 => Some(H7_RING),
        ChipFamily::F4 => Some(F4_RING),
        ChipFamily::F1 => Some(F1_RING),
        ChipFamily::F0 | ChipFamily::Rp2040 => None,
    }
}

/// `Some(true)` for an STM32H7 board, `Some(false)` for an STM32G0 one,
/// `None` for a chip the firmware does not build.
fn firmware_is_h7(device: &kiseki_board::Device<'_>) -> Option<bool> {
    let chip = device.mcu.chip.to_ascii_uppercase();
    if chip.starts_with("STM32H7") {
        Some(true)
    } else if chip.starts_with("STM32G0") {
        Some(false)
    } else {
        None
    }
}

/// The device tick and motion tick of the RP-series firmware
/// (`fw/kiseki-fw-rp`) for `device`: `Some((1 MHz, 100))` on an RP2040
/// (the system timer as the device tick, a 10 kHz motion tick), `None`
/// for any other chip (the STM32 rates of [`SIM_TICK_HZ`] apply). A
/// simulated printer gives such a device the same rates, so the host runs
/// against devices of different tick rates as on a real printer.
pub fn firmware_rp_ticks(device: &kiseki_board::Device<'_>) -> Option<(u32, u32)> {
    device
        .mcu
        .chip
        .eq_ignore_ascii_case("RP2040")
        .then_some((RP_TICK_HZ, RP_TICK_HZ / 10_000))
}

/// The RP-series firmware's device tick rate (the system timer, 1 MHz).
pub const RP_TICK_HZ: u32 = 1_000_000;

/// The simulator's clock rate (Hz): [`SimConfig::default`]'s `tick_rate_hz`.
pub const SIM_TICK_HZ: u32 = 10_000_000;

/// The motion tick (in the simulator's 10 MHz device ticks) of the STM32
/// firmware's burst build for `device`: G0 and F103 10 kHz (1000; the
/// firmware's `kiseki_fw_support::step::G0_BURST_PERIOD` of 800 at 8 MHz,
/// user decision 2026-11-30), H7 20 kHz (500). `None`: a board the
/// firmware does not build for burst output, or whose limit the simulator
/// does not take ([`firmware_step_limit`] is `None`: a chip it does not
/// model, or a G0 with STEP pins on several ports, like the
/// simulator-only seven-motor board); the simulator then keeps
/// [`SimConfig::default`]'s 500.
pub fn firmware_burst_motion_tick_ticks(
    device: &kiseki_board::Device<'_>,
    unavailable: u8,
) -> Option<u32> {
    use kiseki_board::build_target::{ChipFamily, build_target};
    firmware_step_limit(device, unavailable, SimStepOutput::Burst, StepEdges::Rising)?;
    let period = match build_target(&device.mcu.chip)?.family {
        ChipFamily::H7 => kiseki_fw_support::step::H7_BURST_PERIOD,
        ChipFamily::G0 | ChipFamily::F1 => kiseki_fw_support::step::G0_BURST_PERIOD,
        _ => return None,
    };
    let hz = 8_000_000 / period;
    Some(SIM_TICK_HZ / hz)
}

/// Digital inputs (trigger sources) of the default simulated device.
pub const SIM_INPUTS: usize = 2;

/// One entry of a simulated image's driver table: the register-bus driver
/// of a motor, as the firmware's build-time table holds it
///.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimDriver {
    /// The chip.
    pub kind: kiseki_proto::DriverKind,
    /// Its address (TMC2209 0..=3; 0 for an SPI chip).
    pub address: u8,
    /// How it is reached (never [`Route::None`] in an entry).
    pub route: Route,
    /// The simulated UART bus number of a [`Route::Uart`] entry (the
    /// board bus's position among the board's buses); unused otherwise.
    pub bus: u8,
}

pub use kiseki_fw_support::driver_route::Route;
pub use kiseki_proto::DriverKind;

impl SimDriver {
    /// A TMC2209 at `address` on UART driver bus `bus`.
    pub const fn uart(bus: u8, address: u8) -> Self {
        Self {
            kind: kiseki_proto::DriverKind::Tmc2209,
            address,
            route: Route::Uart,
            bus,
        }
    }
}

/// What a simulated device has: its motors with the image's driver table,
/// the simulated driver chips, inputs, pins and the board hash it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimResources {
    /// Per motor (the motor count): the image's driver table entry, or
    /// `None` for a plain STEP/DIR driver (no register bus, not gated).
    /// Fixed for the life of the device, as a firmware image's: every
    /// entry is gated from boot until configured.
    pub motors: Vec<Option<SimDriver>>,
    /// Digital trigger inputs (the device's input table).
    pub inputs: usize,
    /// Pull resistor fitted on the board per input (missing entries: none);
    /// used by [`InputSource::Contact`].
    pub external_pulls: Vec<kiseki_board::model::Pull>,
    /// Toggle pins.
    pub pins: u8,
    /// Board hash reported at Identify.
    pub board_hash: u64,
    /// Image id reported at Identify (K-475): `ImageId::NONE` by default,
    /// as a simulated device has no image; tests set one.
    pub image_id: kiseki_proto::ImageId,
    /// Schema hash reported at Identify and Describe: this build's
    /// `SCHEMA_HASH` by default; a test sets another to stand for firmware
    /// built from other sources.
    pub schema_hash: u64,
    /// Whether the device answers the frozen `kiseki/chip-id` (K-924):
    /// `true` by default, as every image since the message; a test sets
    /// `false` to stand for older firmware, which answers the unknown-key
    /// error.
    pub chip_id: bool,
    /// Whether the device answers the frozen bootloader request (K-924):
    /// `true` by default; a test sets `false` to stand for an image older
    /// than the request (2026-12-03), which answers the unknown-key error.
    pub bootloader_request: bool,
    /// Motors that keep their index but are not driven (bit i = motor i):
    /// a firmware image built with `unused-motors`.
    pub unavailable_motors: u8,
    /// The simulated hardware, not the image: per motor (index < 8), the
    /// address of the TMC2209 on the motor's own line (bus
    /// [`socket_bus`]`(i)`), if one is fitted. Every socket with a line
    /// (board `driver "socket" { comm-pin }`) holds one, at the address
    /// of its table entry or else 0 (a module the config calls `plain`
    /// or leaves out is simulated too, never addressed); a soldered
    /// TMC2209 on its own line (board `driver "tmc2209" { comm-pin
    /// address= }`) sits at the board's address. Tests change an address
    /// or fault a chip through [`SimHooks::tmc`].
    pub line_chips: [Option<u8>; 8],
    /// The simulated hardware: motors with a TMC5160 fitted (bit i = motor
    /// i): a soldered one on SPI (board `driver "tmc5160" { spi-bus cs= }`)
    /// or a socket with a line whose board names an SPI bus. Each gets a
    /// [`SimTmc5160`], reached when the table routes the motor to SPI.
    pub spi_chips: u8,
    /// Per motor (board stepper order): its STEP and DIR pins, for the DMA
    /// playback's rings ([`SimStepOutput::PreciseDma`]). Empty: a
    /// synthetic map (STEP on port A, DIR on port B, pin = motor).
    pub step_pins: Vec<SimMotorPins>,
    /// Bit `i`: motor `i`'s DIR pin is active low, so that it is low for
    /// positive steps (what the driver chip's MSCNT counts by).
    pub dir_active_low: u8,
}

/// The simulated bus number of motor `motor`'s socket line.
pub const fn socket_bus(motor: u8) -> u8 {
    0x80 | motor
}

impl Default for SimResources {
    /// 3 motors with a TMC2209 each at address = motor on bus 0, 2 inputs,
    /// 4 pins, board hash 0.
    fn default() -> Self {
        Self {
            motors: Self::uart_motors(SIM_MOTORS),
            inputs: SIM_INPUTS,
            external_pulls: Vec::new(),
            pins: 4,
            board_hash: 0,
            image_id: kiseki_proto::ImageId::NONE,
            schema_hash: kiseki_proto::SCHEMA_HASH,
            chip_id: true,
            bootloader_request: true,
            unavailable_motors: 0,
            line_chips: [None; 8],
            spi_chips: 0,
            step_pins: Vec::new(),
            dir_active_low: 0,
        }
    }
}

impl SimResources {
    /// `n` motors, each with a TMC2209 at address = motor on UART bus 0.
    pub fn uart_motors(n: usize) -> Vec<Option<SimDriver>> {
        (0..n).map(|m| Some(SimDriver::uart(0, m as u8))).collect()
    }

    /// The resources a firmware image built from `board` with no socket
    /// modules exposes: [`SimResources::from_device`] with the default
    /// device choices.
    pub fn from_board(board: &kiseki_board::Board) -> Result<Self, String> {
        let d = board.resolve(&kiseki_board::DeviceChoices::default())?;
        Self::from_device(&d, &[], &[])
    }

    /// The resources a firmware image built for `device` exposes: motor i =
    /// i-th `stepper`; the driver table from the board's soldered drivers
    /// plus `modules` (the `socket-modules` build option), with the motors
    /// in `unused` (the `unused-motors` build option, board stepper names)
    /// inert and without an entry, as the firmware's resolver
    /// (`kiseki_fw_support::tables::driver_table`) builds them; inputs =
    /// the input table with the device's link, no toggle pins (the firmware
    /// keeps `led`s for its status patterns and exposes only build-time
    /// spare pins, which a board file does not name), and the board hash.
    ///
    /// Refused as by the firmware's resolver: a module on a motor that is
    /// no board stepper, on a soldered driver or no socket, on a socket
    /// without a line, on an unused motor, a `tmc5160` module on a socket
    /// whose board names no SPI bus, modules out of board motor order, a
    /// TMC2209 address above 3. Not checked here: the chip-family rules
    /// (lines on the STM32H7, and on PA12 on the STM32F103; a UART bus on
    /// the STM32G0 only) and
    /// the image's SPI bus selection, which simulated boards need not
    /// follow (a config's real boards are checked by `cargo fw`;
    /// `kiseki-fwbuild` tests that both tables agree on the repo's configs).
    /// Errors also when the board has more than [`MAX_SIM_MOTORS`]
    /// steppers.
    pub fn from_device(
        device: &kiseki_board::Device<'_>,
        modules: &[kiseki_board::build_options::SocketModule],
        unused: &[&str],
    ) -> Result<Self, String> {
        let board = device.board;
        let table: Vec<_> = device
            .input_table()
            .into_iter()
            .take(kiseki_board::MAX_INPUTS)
            .collect();
        let steppers: Vec<_> = board.steppers().collect();
        // 0 steppers: an eddy-probe-only device (BTT Eddy USB, ksk-aqh1).
        if steppers.len() > MAX_SIM_MOTORS {
            return Err(format!(
                "board {} has {} steppers; the simulator takes 0..={MAX_SIM_MOTORS}",
                board.id,
                steppers.len()
            ));
        }
        let mut unavailable_motors = 0u8;
        let mut is_unused = vec![false; steppers.len()];
        for name in unused {
            let i = board.motor_index(name).ok_or_else(|| {
                format!(
                    "unused motor `{name}`: no such stepper on board {}",
                    board.id
                )
            })?;
            if let Some(u) = is_unused.get_mut(usize::from(i)) {
                *u = true;
            }
            if i < 8 {
                unavailable_motors |= 1 << i;
            }
        }
        let motors = sim_driver_table(board, &steppers, modules, &is_unused)?;
        use kiseki_board::model::DriverKind;
        let mut line_chips = [None; 8];
        let mut spi_chips = 0u8;
        for (i, (_, s)) in steppers.iter().enumerate().take(8) {
            let Some(d) = s.driver.as_ref() else {
                continue;
            };
            let entry = motors.get(i).copied().flatten();
            match d.kind {
                DriverKind::Socket if d.comm_pin.is_some() => {
                    let at = entry
                        .filter(|e| e.route == Route::Line)
                        .map_or(0, |e| e.address);
                    line_chips[i] = Some(at);
                    if d.spi.is_some() {
                        spi_chips |= 1 << i;
                    }
                }
                DriverKind::Tmc2209 if d.comm_pin.is_some() => {
                    line_chips[i] = Some(d.comm_address.unwrap_or(0));
                }
                DriverKind::Tmc5160 if d.spi.is_some() => spi_chips |= 1 << i,
                _ => {}
            }
        }
        let step_pins = steppers
            .iter()
            .filter_map(|(_, s)| {
                let pin = |p: &kiseki_board::model::Pin| -> Option<(char, u8)> {
                    let t = p.as_str().strip_prefix('P')?;
                    let mut c = t.chars();
                    let port = c.next()?;
                    Some((port, c.as_str().parse().ok()?))
                };
                let (sp, sn) = pin(&s.step.pin)?;
                let (dp, dn) = pin(&s.dir.pin)?;
                Some(SimMotorPins {
                    step: (sp, sn, s.step.active_low),
                    dir: (dp, dn),
                })
            })
            .collect::<Vec<_>>();
        // A board whose pins are not all STM32 port pins: the synthetic map.
        let step_pins = if step_pins.len() == steppers.len() {
            step_pins
        } else {
            Vec::new()
        };
        Ok(Self {
            motors,
            inputs: table.len(),
            external_pulls: table.iter().map(|s| s.external_pull).collect(),
            pins: 0,
            board_hash: device.build_hash(),
            image_id: kiseki_proto::ImageId::NONE,
            schema_hash: kiseki_proto::SCHEMA_HASH,
            chip_id: true,
            bootloader_request: true,
            unavailable_motors,
            line_chips,
            spi_chips,
            step_pins,
            dir_active_low: steppers
                .iter()
                .take(8)
                .enumerate()
                .fold(0, |m, (i, (_, s))| m | (u8::from(s.dir.active_low) << i)),
        })
    }
}

/// The simulated image's driver table ([`SimResources::from_device`]):
/// per board stepper, the entry the firmware's resolver gives it.
fn sim_driver_table(
    board: &kiseki_board::Board,
    steppers: &[(
        &kiseki_board::model::Resource,
        &kiseki_board::model::Stepper,
    )],
    modules: &[kiseki_board::build_options::SocketModule],
    unused: &[bool],
) -> Result<Vec<Option<SimDriver>>, String> {
    use kiseki_board::build_options::SocketModuleKind;
    use kiseki_board::model::DriverKind;
    use kiseki_proto::DriverKind as Chip;
    let mut by_motor: Vec<Option<&kiseki_board::build_options::SocketModule>> =
        vec![None; steppers.len()];
    let mut last: Option<usize> = None;
    for m in modules {
        let what = format!("socket module `{}`", m.render());
        let i = steppers
            .iter()
            .position(|(r, _)| r.name == m.motor)
            .ok_or_else(|| format!("{what}: no stepper `{}` on board {}", m.motor, board.id))?;
        if last.is_some_and(|l| l >= i) {
            return Err(format!(
                "{what}: the modules are listed in board motor order, each motor once"
            ));
        }
        last = Some(i);
        let sock = match steppers[i].1.driver.as_ref() {
            Some(d) if d.kind == DriverKind::Socket => d,
            Some(_) => {
                return Err(format!(
                    "{what}: stepper `{}` has a soldered driver",
                    m.motor
                ));
            }
            None => {
                return Err(format!(
                    "{what}: stepper `{}` has no driver socket",
                    m.motor
                ));
            }
        };
        if sock.comm_pin.is_none() {
            return Err(format!(
                "{what}: socket `{}` has no line (`comm-pin`)",
                m.motor
            ));
        }
        if unused.get(i).copied().unwrap_or(false) {
            return Err(format!(
                "{what}: motor `{}` is left unused (`unused-motors`)",
                m.motor
            ));
        }
        match m.kind {
            SocketModuleKind::Tmc2209 if m.address > 3 => {
                return Err(format!("{what}: TMC2209 address {} above 3", m.address));
            }
            SocketModuleKind::Tmc5160 if sock.spi.is_none() => {
                return Err(format!("{what}: socket `{}` names no SPI bus", m.motor));
            }
            _ => {}
        }
        by_motor[i] = Some(m);
    }
    steppers
        .iter()
        .enumerate()
        .map(|(i, (r, s))| {
            if unused.get(i).copied().unwrap_or(false) {
                return Ok(None);
            }
            let drv = s.driver.as_ref();
            let entry = match (by_motor[i], drv) {
                (Some(m), _) => Some(match m.kind {
                    SocketModuleKind::Tmc2209 => (Chip::Tmc2209, m.address, Route::Line, 0),
                    SocketModuleKind::Tmc5160 => (Chip::Tmc5160, 0, Route::Spi, 0),
                }),
                (None, Some(d)) if d.kind == DriverKind::Tmc2209 => match (&d.uart, &d.comm_pin) {
                    (Some(u), _) => {
                        let bus = board
                            .buses
                            .iter()
                            .position(|b| b.name == u.bus)
                            .unwrap_or(0);
                        Some((Chip::Tmc2209, u.address, Route::Uart, bus as u8))
                    }
                    (None, Some(_)) => {
                        Some((Chip::Tmc2209, d.comm_address.unwrap_or(0), Route::Line, 0))
                    }
                    (None, None) => None,
                },
                (None, Some(d)) if d.kind == DriverKind::Tmc5160 && d.spi.is_some() => {
                    Some((Chip::Tmc5160, 0, Route::Spi, 0))
                }
                _ => None,
            };
            let Some((kind, address, route, bus)) = entry else {
                return Ok(None);
            };
            if kind == Chip::Tmc2209 && address > 3 {
                return Err(format!(
                    "stepper `{}`: TMC2209 address {address} above 3",
                    r.name
                ));
            }
            Ok(Some(SimDriver {
                kind,
                address,
                route,
                bus,
            }))
        })
        .collect()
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
    /// Simulated-time speed relative to real time (1.0 = real time; the
    /// host's clock estimation absorbs it like any rate error). Leave it at
    /// 1.0 in a virtual-time world, where scheduling margins do not exist.
    pub time_scale: f64,
    /// Link kind reported at Identify.
    pub link: LinkKind,
    /// Bit rate of the device's CAN bus (as the firmware's
    /// `can-bitrate`), bit/s; 0 (the default): a point-to-point
    /// link. fw-core bounds the accelerometer stream's bus share with it
    /// (`kiseki_fw_core::Accelerometers::accel_bus_bit_rate`; on a CAN link
    /// 0 refuses every rate).
    pub link_bit_rate: u32,
    /// Motors, inputs, pins and board hash.
    pub resources: SimResources,
    /// Step limit per motor per motion tick (reported and enforced).
    pub max_steps_per_tick: u8,
    /// Burst and precise-dma only: the image was built with `step-edges
    /// "both"` (reported as `Capabilities::step_both_edges`). The simulated drivers step by their
    /// own CHOPCONF.dedge whatever this is ([`SimOutputs::steps`]).
    pub step_edges: StepEdges,
    /// Segment queue depth per motor the device has and advertises:
    /// [`SIM_QUEUE`] (default) or [`SIM_QUEUE_SHALLOW`]; any other value is
    /// [`SIM_QUEUE`].
    pub queue_depth: usize,
    /// Record every step sample with its tick ([`SimOutputs::step_log`];
    /// determinism tests).
    pub record_steps: bool,
    /// Record the device tick of every message that restarted the
    /// host-loss timer ([`SimOutputs::host_heard_log`]; liveness tests).
    pub record_host_heard: bool,
    /// Device id reported at identify (default [`DEFAULT_SIM_ID`]); with
    /// [`SimConfig::chip_suffix`] the prefix.
    pub device_id: kiseki_proto::DeviceId,
    /// Behave as an image built with `device-id-suffix "chip"`: report
    /// `device_id` plus `-xxxx` from the [`kiseki_proto::identity::uid_hash`]
    /// of `unique_id` ([`SimConfig::reported_device_id`]).
    pub chip_suffix: bool,
    /// Simulated chip unique id (feeds the CAN discovery key; give two
    /// simulated devices different ones, even with the same id).
    pub unique_id: Vec<u8>,
    /// Use this CAN discovery key instead of the one derived from
    /// `unique_id` and `device_id` (tests: adversarial or colliding keys).
    pub discovery_key: Option<u64>,
    /// CAN twin-check nonce; `None`: random per boot (seeded in a virtual
    /// world).
    pub nonce: Option<u32>,
    /// Thermal hardware (ADC channels, heaters, PWM outputs, plants).
    pub thermal: SimThermalSpec,
    /// The simulated device reports a running hardware watchdog (default
    /// `true`); `false` simulates a build without one: it refuses heating.
    pub watchdog: bool,
    /// The image was built with `heat-without-watchdog`.
    pub heat_without_watchdog: bool,
    /// A simulated LDC1612 eddy-current probe (eddy probe 0), or none.
    pub eddy_probe: Option<SimEddyProbeSpec>,
    /// A simulated HX711 load cell (load cell 0, [`load_cell`]), or none.
    pub load_cell: Option<SimLoadCellSpec>,
    /// A simulated accelerometer (accelerometer 0, [`accel`]), or none: the
    /// device then reports no accelerometer and holds no stream state.
    pub accel: Option<SimAccelSpec>,
    /// The eddy probe and the accelerometer share their buses' DMA
    /// channels, one sensor at a time, as the STM32F103 image with both
    /// does (K-553, `kiseki_fw_core::EddyProbes::shares_dma_with_accel`):
    /// the eddy probe is sampled only while fw-core lets it hold them.
    pub shared_sensor_dma: bool,
    /// Latched with `MotionCtx::lock_out` right after start, in order, as
    /// the firmware does for a failed priority or boot check (the last
    /// one is the fault the device holds).
    pub boot_lock_out: Vec<kiseki_proto::Fault>,
    /// Raised right after start as ordinary faults, in order (a test of a
    /// host that finds a fault latched from before it connected: the last
    /// one is the fault the device holds, `ClearFault` clears it).
    pub boot_fault: Vec<kiseki_proto::Fault>,
    /// How the device's three cores are run (default: the firmware's order).
    pub schedule: SimSchedule,
    /// A bench measurement image (firmware feature `bench-stream`): the
    /// device reports it (`SystemInfo::bench`), driver enables are never
    /// applied (`SimOutputs::enabled` stays `false`), there is no driver
    /// bus; heater and PWM output pins are never written (fw-core refuses
    /// every heater and PWM output request); streams step as usual.
    pub bench: bool,
    /// Record every segment the device is sent ([`SimOutputs::segment_log`]).
    pub record_segments: bool,
    /// Burst output (default, as today's firmware) or precisely timed
    /// steps ([`SimOutputs::timed_log`]). With timed output the device
    /// evaluates every sample two motion ticks ahead of its instant;
    /// positions and counts are unchanged.
    pub step_output: SimStepOutput,
    /// An addressable LED chain (WS2812/SK6812 type) on the board's
    /// neopixel pin ([`SimOutputs::leds`]); `false`: none, the device is
    /// inert and reports no chain.
    pub neopixel: bool,
    /// Motor groups (`docs/config.md` "Motor groups"; motor masks, the
    /// leader the lowest bit, at most four, none sharing a motor): used
    /// with [`SimStepOutput::PreciseRing`] and [`SimStepOutput::Burst`],
    /// where the device runs them as a group image does (precise-ring: the
    /// group merger; burst: the leader's count fanned out to the members
    /// at the flush, `kiseki_fw_support::burst_group`), every group split
    /// at boot, the limit of the grouping in force reported and enforced,
    /// `Capabilities::max_steps_per_tick` the boot grouping's in place of
    /// [`SimConfig::max_steps_per_tick`]. All zero (default): none; on
    /// precise-dma the groups are ignored, as the firmware builds them for
    /// precise-ring and burst only. Groups the output refuses (a member
    /// not driven, a motor in two groups) leave the device without them.
    pub motor_groups: [u8; kiseki_proto::MAX_MOTOR_GROUPS],
    /// Burst with [`SimConfig::motor_groups`]: the limit of every grouping
    /// (entry `j`: the groups of mask `j` joined), as the firmware's build
    /// computes it ([`firmware_grouping_limits`]). `None` (default): every
    /// grouping at [`SimConfig::max_steps_per_tick`].
    pub burst_group_limits: Option<[u8; kiseki_fw_support::motor_group::GROUPINGS]>,
    /// Motors (bit i = motor i) whose electrical angle between the steps
    /// is kept for [`SimHandle::rotors`] (default none: nothing is kept).
    pub track_rotors: u8,
    /// The firmware's transmit path (a bounded queue drained at a limited
    /// rate, as USB CDC-ACM's IN endpoint drains `TX_SLOTS`), or `None`
    /// (default): everything a service produced is sent at once.
    pub tx: Option<SimTx>,
}

/// A bounded device transmit queue, as the firmware's (`fw/kiseki-fw-stm32`
/// `outbox.rs`: `TX_SLOTS` datagrams, topics refused while only the reply
/// reserve is free, the receive loop waiting for room before it handles a
/// request).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimTx {
    /// Datagrams the queue holds.
    pub slots: usize,
    /// Datagrams sent per motion tick (the link's drain rate).
    pub per_tick: usize,
    /// Slots only replies may take (topics are refused, and counted, once
    /// no more than this many are free).
    pub reply_reserve: usize,
    /// A request is handled only while a slot is free (the receive loop
    /// waits, the host's writes back up); `false`: handled on arrival and
    /// its reply dropped (counted) when the queue is full.
    pub backpressure: bool,
    /// 0: `per_tick` datagrams per motion tick. Otherwise the queue drains
    /// as the firmware's CAN transmit path does on a bus of this bit rate
    /// (`docs/protocol.md` "CAN firmware duties"): one frame in flight, so
    /// each frame of a datagram takes its own time on the bus (135 bits,
    /// the worst-case 8-byte frame, for every frame) plus one more frame
    /// time before the completion poll hands over the next. The path holds
    /// [`CAN_PATH_HELD`] datagrams outside the queue, as the firmware's
    /// does. An idle bus is assumed (no other node's traffic; a lower bit
    /// rate here than the device's own models others taking part of it).
    pub can_bit_rate: u32,
}

/// Datagrams the firmware's CAN transmit path holds outside its queue
/// (`fw/kiseki-fw-stm32/src/can_link.rs` `tx_loop`): the one the port is
/// framing and the one taken from the queue while the port is busy.
pub const CAN_PATH_HELD: usize = 2;

/// Worst-case bits of a classic 8-byte CAN frame with an 11-bit id: 44
/// fixed + 64 data + 24 stuff bits + 3 intermission (`docs/protocol.md`).
pub const CAN_FRAME_BITS_WORST: u32 = 135;

impl SimTx {
    /// The firmware's USB transmit path (`TX_SLOTS` 8, reserve
    /// [`kiseki_fw_core::REPLY_RESERVE`], the receive loop waits for room),
    /// draining one datagram per motion tick.
    pub const FIRMWARE: SimTx = SimTx {
        slots: 8,
        per_tick: 1,
        reply_reserve: kiseki_fw_core::REPLY_RESERVE,
        backpressure: true,
        can_bit_rate: 0,
    };

    /// The firmware's transmit queue (as [`SimTx::FIRMWARE`]) drained by
    /// its CAN path on a bus of `bit_rate` bit/s.
    pub const fn firmware_can(bit_rate: u32) -> SimTx {
        SimTx {
            can_bit_rate: bit_rate,
            ..SimTx::FIRMWARE
        }
    }

    /// Device ticks the CAN path needs for a datagram of `len` bytes at
    /// `tick_rate_hz` ([`SimTx::can_bit_rate`]).
    fn can_ticks(&self, len: usize, tick_rate_hz: u32) -> u64 {
        let frames = kiseki_link::can::frames_for(len) as u64;
        let bits = frames * 2 * u64::from(CAN_FRAME_BITS_WORST);
        (bits * u64::from(tick_rate_hz)).div_ceil(u64::from(self.can_bit_rate.max(1)))
    }
}

/// How the simulated device runs its cores (motion M, housekeeping H,
/// link L; `docs/dev/05-firmware-architecture.md`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SimSchedule {
    /// The firmware's fixed order: every request handled on arrival,
    /// then one motion tick (M, then H's chore), every core settled in
    /// between.
    #[default]
    Firmware,
    /// The cores one at a time in a deterministic pseudo-random order
    /// (from `seed`) a preemptive build can produce: requests land before
    /// M, between M and H, or after H; H's chore is late by up to
    /// `max_lag` motion ticks; L's transmit work is late by up to
    /// `max_lag` ticks. Nothing is settled between them.
    Interleaved {
        /// Pseudo-random seed.
        seed: u64,
        /// Longest delay of H's chores and L's transmit work, in motion
        /// ticks.
        max_lag: u32,
    },
}

/// Device id of a simulated device unless configured.
pub const DEFAULT_SIM_ID: &str = "sim";

impl SimConfig {
    /// The id the device reports: `device_id`, or with
    /// [`SimConfig::chip_suffix`] the chip-suffixed id the firmware forms
    /// (`kiseki_proto::identity::chip_suffixed_id`, the same function).
    pub fn reported_device_id(&self) -> kiseki_proto::DeviceId {
        if self.chip_suffix {
            kiseki_proto::identity::chip_suffixed_id(
                self.device_id.as_str(),
                kiseki_proto::identity::uid_hash(&self.unique_id),
            )
        } else {
            self.device_id
        }
    }
}

/// A simulated chip unique id whose chip suffix is `suffix` (4 lowercase
/// hex digits): the first of `<base>-0`, `<base>-1`, ... that gives it
/// (about 65536 hashes on average; deterministic). `None` if `suffix` is
/// not 4 lowercase hex digits. For simulated chip-suffixed devices whose
/// config names the full id.
pub fn sim_uid_for_chip_suffix(base: &str, suffix: &str) -> Option<Vec<u8>> {
    let want: [u8; 4] = suffix.as_bytes().try_into().ok()?;
    if !want
        .iter()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return None;
    }
    (0u32..=u32::MAX).find_map(|n| {
        let uid = format!("{base}-{n}").into_bytes();
        (kiseki_proto::identity::chip_suffix(kiseki_proto::identity::uid_hash(&uid)) == Some(want))
            .then_some(uid)
    })
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            tick_rate_hz: SIM_TICK_HZ,
            drift_ppm: 75.0,
            initial_tick: 0xC000_0000,
            motion_tick_ticks: 500,
            time_scale: 1.0,
            link: LinkKind::Virtual,
            link_bit_rate: 0,
            resources: SimResources::default(),
            max_steps_per_tick: SIM_MAX_STEPS_PER_TICK,
            step_edges: StepEdges::Rising,
            queue_depth: SIM_QUEUE,
            record_steps: false,
            record_host_heard: false,
            device_id: kiseki_proto::DeviceId::new(DEFAULT_SIM_ID).unwrap_or_default(),
            chip_suffix: false,
            unique_id: Vec::new(),
            discovery_key: None,
            nonce: None,
            thermal: SimThermalSpec::default(),
            watchdog: true,
            heat_without_watchdog: false,
            eddy_probe: None,
            load_cell: None,
            accel: None,
            shared_sensor_dma: false,
            boot_lock_out: Vec::new(),
            boot_fault: Vec::new(),
            schedule: SimSchedule::Firmware,
            bench: false,
            record_segments: false,
            tx: None,
            step_output: SimStepOutput::Burst,
            neopixel: false,
            motor_groups: [0; kiseki_proto::MAX_MOTOR_GROUPS],
            burst_group_limits: None,
            track_rotors: 0,
        }
    }
}

/// Simulated free-running clock: real time scaled by the drifting rate.
/// Can be frozen from a [`SimHandle`] (test hook).
#[derive(Debug, Clone)]
pub struct SimClock {
    time: kiseki_time::Clock,
    origin: Instant,
    base: u32,
    rate: f64,
    /// `NOT_FROZEN`, or the tick the clock is frozen at.
    frozen: Arc<AtomicU64>,
    /// The tick this copy reads while set (not shared with the other
    /// copies): the real-time device loop holds its HAL's clock at a
    /// missed motion tick's scheduled tick while it runs that tick
    /// (`run_with`, K-793). Below a freeze.
    held: Option<Tick>,
}

const NOT_FROZEN: u64 = u64::MAX;

impl SimClock {
    /// New clock per `cfg`, running on `time` (real or virtual) from now.
    pub fn new(cfg: &SimConfig, time: &kiseki_time::Clock) -> Self {
        Self {
            time: time.clone(),
            origin: time.now(),
            base: cfg.initial_tick,
            rate: f64::from(cfg.tick_rate_hz) * (1.0 + cfg.drift_ppm * 1e-6) * cfg.time_scale,
            frozen: Arc::new(AtomicU64::new(NOT_FROZEN)),
            held: None,
        }
    }

    fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed) != NOT_FROZEN
    }

    /// Ground truth: the real instant at which the (running, unfrozen)
    /// clock reads `tick`, taking the wrap nearest to now.
    pub fn instant_of(&self, tick: Tick) -> Instant {
        let now = self.running_now();
        let d = f64::from(tick.wrapping_sub(now) as i32) / self.rate;
        let base = self.time.now();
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

    /// The world's instant now (the time source the clock runs on): what a
    /// chip with its own oscillator, like the accelerometer, lives in.
    pub fn world_now(&self) -> Instant {
        self.time.now()
    }

    fn running_now(&self) -> Tick {
        self.running_exact().0
    }

    /// The running clock's tick and the part of the next one gone by.
    fn running_exact(&self) -> (Tick, f64) {
        let t = self.time.elapsed(self.origin).as_secs_f64() * self.rate;
        // Truncation to u64 then wrap to u32 is the intended counter model.
        (self.base.wrapping_add((t as u64) as u32), t.fract())
    }
}

impl SimClock {
    /// Device ticks since the start; the motion ticks of a virtual-time
    /// device are at its multiples of the motion tick.
    fn since_start(&self) -> u64 {
        (self.secs() * self.rate) as u64
    }

    /// Seconds of the world since the start.
    fn secs(&self) -> f64 {
        self.time.elapsed(self.origin).as_secs_f64()
    }

    /// [`Clock::now`] with the part of the next tick gone by (0 on a held
    /// or frozen clock).
    fn exact(&self) -> (Tick, f64) {
        if self.is_frozen() || self.held.is_some() {
            (self.now(), 0.0)
        } else {
            self.running_exact()
        }
    }
}

impl Clock for SimClock {
    fn now(&self) -> Tick {
        match (self.frozen.load(Ordering::Relaxed), self.held) {
            (NOT_FROZEN, Some(t)) => t,
            (NOT_FROZEN, None) => self.running_now(),
            (t, _) => t as Tick,
        }
    }
}

/// The simulated addressable LED chain: what LEDs on the data line would
/// take from the waveform the firmware's encoder produces for the G0B1's
/// timer clock (`kiseki_fw_support::neopixel`), read back against the
/// WS2812B and the SK6812 datasheet windows.
#[derive(Debug, Default, Clone)]
pub struct SimLeds {
    /// The bytes the chain shows (the last complete frame), in wire order.
    pub shown: Vec<u8>,
    /// Every frame clocked out: (start tick, end tick, bytes).
    pub frames: Vec<(Tick, Tick, Vec<u8>)>,
    /// Waveforms an LED would not read (a bit outside a datasheet window,
    /// the two parts reading different bytes), and frames started while
    /// another was on the wire or before the reset time (80 µs) after it.
    pub errors: u32,
}

/// Observable simulated outputs.
#[derive(Debug, Default, Clone)]
pub struct SimOutputs {
    /// The simulated addressable LED chain ([`SimConfig::neopixel`]).
    pub leds: SimLeds,
    /// Net microsteps per motor. With the burst output, those its driver
    /// makes of the image's STEP edges: where CHOPCONF.dedge is not the
    /// image's mode, double or half the steps emitted.
    pub steps: Vec<i64>,
    /// Pin toggles: (pin, tick).
    pub toggles: Vec<(u8, Tick)>,
    /// Driver enable state per motor (`kiseki/motor/enable`).
    pub enabled: Vec<bool>,
    /// The driver was enabled at some point since boot, per motor.
    pub ever_enabled: Vec<bool>,
    /// Driver releases (enabled -> disabled transitions) since boot, per
    /// motor.
    pub releases: Vec<u32>,
    /// The device tick at which each message restarted the host-loss
    /// timer, in order, when [`SimConfig::record_host_heard`] is on (what
    /// the firmware's `heard` word held: a restart seen once per service).
    pub host_heard_log: Vec<Tick>,
    /// Every step sample (device tick, motor, microsteps) when
    /// [`SimConfig::record_steps`] is on.
    pub step_log: Vec<(Tick, u8, i32)>,
    /// Every segment request received, in order (motor, stream start,
    /// segment) when [`SimConfig::record_segments`] is on.
    pub segment_log: Vec<(u8, bool, kiseki_proto::WireSegment)>,
    /// Every stream start received, in order: (motor, first-sample tick,
    /// `end` flag) when [`SimConfig::record_segments`] is on. One entry per
    /// `true` entry of [`SimOutputs::segment_log`], same order.
    pub stream_starts: Vec<(u8, Tick, bool)>,
    /// Timed output ([`SimConfig::step_output`]): every step on the pins
    /// as (device tick, motor, direction), in play order.
    pub timed_log: Vec<(Tick, u8, i8)>,
    /// Timed output: steps dropped by a lock-out or `Shutdown` fault
    /// before reaching the pins (the device's reported position includes
    /// them; ordinary stops let them play out).
    pub discarded_steps: u64,
    /// Timed output with [`SimConfig::record_steps`]: every stepping
    /// sample as (instant, motor, steps, evaluator state it started from):
    /// the ideal trajectory the steps are checked against.
    pub sample_log: Vec<(Tick, u8, i32, kiseki_motion_eval::State)>,
    /// Timed output: the filler's and the handler's statistics.
    pub timed_stats: Option<TimedStats>,
    /// DMA playback ([`SimStepOutput::PreciseDma`]): the renderer's and
    /// the pacer's statistics.
    pub dma_stats: Option<DmaStats>,
}

impl SimOutputs {
    /// Outputs of a device with `motors` motors.
    pub fn new(motors: usize) -> Self {
        Self {
            leds: SimLeds::default(),
            steps: vec![0; motors],
            toggles: Vec::new(),
            enabled: vec![false; motors],
            ever_enabled: vec![false; motors],
            releases: vec![0; motors],
            step_log: Vec::new(),
            host_heard_log: Vec::new(),
            segment_log: Vec::new(),
            stream_starts: Vec::new(),
            timed_log: Vec::new(),
            sample_log: Vec::new(),
            discarded_steps: 0,
            timed_stats: None,
            dma_stats: None,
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
    /// (`!above`): an endstop or eddy probe closing at a physical position.
    /// These first three are *driven* levels (a push-pull sensor): the
    /// pull configuration does not change them.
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
    /// A contact (switch, open-collector eddy probe output) between the line
    /// and GND (`to_gnd`) or V+, closed while `closed` returns true. When
    /// open the line is set by the pulls: the MCU pull configured over
    /// `kiseki/input/cfg`, else the board's external pull; with neither it
    /// floats and reads low (a real floating input reads anything).
    Contact {
        /// Contact state.
        closed: InputFn,
        /// Closes to GND (`true`) or to V+.
        to_gnd: bool,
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
    /// MCU pull as configured (`None`: released).
    pull: Option<InputPull>,
    /// Pull resistor on the board.
    external: kiseki_board::model::Pull,
}

type Inputs = Arc<Mutex<Vec<SimInput>>>;

fn new_inputs(r: &SimResources) -> Inputs {
    let v = (0..r.inputs)
        .map(|k| SimInput {
            source: InputSource::Level(false),
            truth: None,
            pull: None,
            external: r.external_pulls.get(k).copied().unwrap_or_default(),
        })
        .collect();
    Arc::new(Mutex::new(v))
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
    /// [`SimConfig::step_edges`].
    both_edges: bool,
    /// The level of each STEP pin in a both-edges image: as in the
    /// firmware, only a step changes it.
    step_high: [bool; MAX_SIM_MOTORS],
    /// First sample above `max_steps` since the last check: (motor, steps).
    overrun: Option<(u8, i32)>,
    /// Record every step sample in [`SimOutputs::step_log`].
    record_steps: bool,
    device_id: kiseki_proto::DeviceId,
    unique_id: Vec<u8>,
    thermal: Arc<Mutex<SimThermal>>,
    heat_without_watchdog: bool,
    eddy_probes: u8,
    load_cells: u8,
    accels: u8,
    /// [`SimConfig::shared_sensor_dma`].
    shared_sensor_dma: bool,
    /// fw-core's accelerometer stream state, held by the board (only with
    /// an accelerometer, as the firmware will).
    accel_port: Option<kiseki_fw_core::AccelPort>,
    /// [`SimConfig::link_bit_rate`].
    link_bit_rate: u32,
    /// Bench image ([`SimConfig::bench`]).
    bench: bool,
    therm_last: Tick,
    therm_secs: f64,
    tick_rate: f64,
    /// Timed step output, when selected.
    timed: Option<Box<timed::TimedSim>>,
    /// Burst with motor groups ([`SimConfig::motor_groups`]): the
    /// firmware's buffer and grouping; each flush fans the leader's count
    /// out to the joined members.
    burst_groups: Option<(
        kiseki_fw_support::burst_group::BurstGroups,
        kiseki_fw_support::step::StepBuffer<MAX_SIM_MOTORS>,
    )>,
    /// The timed output's lost-steps fault was latched.
    timed_latched: bool,
    /// DMA playback, when selected.
    dma: Option<Box<precise_dma::DmaSim>>,
    /// Its run-time switches ([`SimHandle::dma`]).
    dma_switches: Arc<DmaSwitches>,
    /// The addressable LED chain (buffers and transmit state in fw-core's
    /// port, the wire in [`SimChain`]).
    led: kiseki_fw_core::LedPort<SimChain>,
}

impl SimHal {
    /// `motor`'s driver steps on every STEP edge (its CHOPCONF.dedge).
    fn dedge(&self, motor: usize) -> bool {
        self.driver(motor as u8).is_some_and(|d| {
            let tmc = self.tmc.lock();
            tmc.is_ok_and(|t| t.dedge(motor, d.kind))
        })
    }

    /// The microsteps `motor`'s driver makes of `steps` steps the image
    /// put on the pins: every STEP edge with `dedge`
    /// ([`SimHal::dedge`]), else the rising ones.
    fn driver_steps(&mut self, motor: usize, steps: i32, dedge: bool) -> i64 {
        let n = i64::from(steps.unsigned_abs());
        let (rising, edges) = if self.both_edges {
            let Some(high) = self.step_high.get_mut(motor) else {
                return 0;
            };
            let first = i64::from(!*high);
            *high ^= n % 2 != 0;
            ((n + first) / 2, n)
        } else {
            (n, 2 * n)
        };
        let taken = if dedge { edges } else { rising };
        taken * i64::from(steps.signum())
    }

    /// `steps` of `motor` reached its pins (negative: backwards, or ones
    /// taken back that were played ahead of time): its driver counts them.
    /// Never with [`Self::outputs`] locked.
    fn at_driver(&self, motor: usize, steps: i64) {
        let low = motor < 8 && self.resources.dir_active_low & (1 << motor) != 0;
        if let Ok(mut t) = self.tmc.lock() {
            let up = if low { steps } else { -steps };
            t.stepped(motor, up, self.clock.world_now());
        }
    }

    /// Burst with motor groups: one burst's counts (every joined member's
    /// already fanned out) reach the pins, counted per motor as the
    /// ungrouped burst counts its samples ([`SimOutputs::steps`]). An
    /// unavailable slot gets nothing (the firmware's `emit_pending` clears
    /// it).
    fn play_burst(&mut self, p: &[i32; MAX_SIM_MOTORS]) {
        let p: [i64; MAX_SIM_MOTORS] = core::array::from_fn(|m| {
            let dedge = self.dedge(m);
            self.driver_steps(m, p[m], dedge)
        });
        if let Ok(mut o) = self.outputs.lock() {
            for (m, &c) in p.iter().enumerate() {
                if c == 0 || (m < 8 && self.resources.unavailable_motors & (1 << m) != 0) {
                    continue;
                }
                if let Some(s) = o.steps.get_mut(m) {
                    *s += c;
                }
            }
        }
        for (m, &c) in p.iter().enumerate() {
            if c != 0 && (m >= 8 || self.resources.unavailable_motors & (1 << m) == 0) {
                self.at_driver(m, c);
            }
        }
    }

    /// Timed output: run the event handler for what is due before the
    /// next motion tick (the board's tick hook; also after every fill).
    fn timed_service(&mut self) {
        let now = self.clock.now();
        let Some(t) = self.timed.as_mut() else { return };
        let mut played = Vec::new();
        t.seal_and_play(now, &mut played);
        let stats = t.stats();
        for &(_, motor, dir) in &played {
            self.at_driver(usize::from(motor), i64::from(dir));
        }
        if let Ok(mut o) = self.outputs.lock() {
            for &(_, motor, dir) in &played {
                if let Some(s) = o.steps.get_mut(usize::from(motor)) {
                    *s += i64::from(dir);
                }
            }
            o.timed_log.extend(played);
            o.timed_stats = Some(stats);
        }
    }

    /// DMA playback: steps the pacer played go to the outputs.
    fn dma_record(&mut self, played: Vec<(Tick, u8, i8)>) {
        let Some(d) = self.dma.as_ref() else { return };
        let stats = d.stats();
        let mut taken = [0i64; MAX_SIM_MOTORS];
        if !played.is_empty() {
            let dedge: [bool; MAX_SIM_MOTORS] = core::array::from_fn(|m| self.dedge(m));
            for &(_, motor, dir) in &played {
                let m = usize::from(motor);
                let n = self.driver_steps(m, i32::from(dir), dedge[m]);
                taken[m] += n;
                if n != 0 {
                    self.at_driver(m, n);
                }
            }
        }
        if let Ok(mut o) = self.outputs.lock() {
            for (s, n) in o.steps.iter_mut().zip(taken) {
                *s += n;
            }
            o.timed_log.extend(played);
            o.dma_stats = Some(stats);
        }
    }

    /// DMA playback: the pacer plays to now (every service, a skipped
    /// motion tick too).
    fn dma_play(&mut self) {
        let now = self.clock.now();
        let Some(d) = self.dma.as_mut() else { return };
        let mut played = Vec::new();
        d.play_to(now, &mut played);
        self.dma_record(played);
    }

    /// DMA playback: the motion tick begins (play to it, the gate and
    /// stream checks, clearing).
    fn dma_begin(&mut self, streaming: bool, locked: bool) -> Option<precise_dma::Begin> {
        let now = self.clock.now();
        let sw = self.dma_switches.clone();
        let d = self.dma.as_mut()?;
        let mut played = Vec::new();
        let b = d.begin(now, streaming, locked, &sw, &mut played);
        self.dma_record(played);
        if let precise_dma::Begin::LockOut { dropped, .. } = b
            && let Ok(mut o) = self.outputs.lock()
        {
            o.discarded_steps += u64::from(dropped);
        }
        Some(b)
    }

    /// The thermal hardware advanced to now.
    fn thermal_now(&mut self) -> Option<std::sync::MutexGuard<'_, SimThermal>> {
        let now = self.clock.now();
        let d = now.wrapping_sub(self.therm_last);
        self.therm_last = now;
        self.therm_secs += f64::from(d) / self.tick_rate;
        let t = self.therm_secs;
        let mut g = self.thermal.lock().ok()?;
        g.advance(t);
        Some(g)
    }
}

impl Thermal for SimHal {
    fn adc_count(&self) -> u8 {
        self.thermal
            .lock()
            .map(|t| t.spec.channels.len() as u8)
            .unwrap_or(0)
    }
    fn adc_paced(&self, ch: u8) -> bool {
        let g = self.thermal.lock();
        g.is_ok_and(|t| t.is_rtd(usize::from(ch)))
    }
    fn adc_read(&mut self, ch: u8) -> Option<u16> {
        self.thermal_now()?.convert(usize::from(ch))
    }
    fn heater_count(&self) -> u8 {
        self.thermal
            .lock()
            .map(|t| t.spec.heaters.len() as u8)
            .unwrap_or(0)
    }
    fn set_heater(&mut self, h: u8, on: bool) {
        if self.bench {
            // As the bench firmware: the pin keeps its safe level.
            return;
        }
        if let Some(mut t) = self.thermal_now()
            && let Some(x) = t.heater_on.get_mut(usize::from(h))
        {
            *x = on;
        }
    }
    fn pwm_output_count(&self) -> u8 {
        self.thermal
            .lock()
            .map(|t| t.spec.pwm_outputs.len() as u8)
            .unwrap_or(0)
    }
    fn set_pwm_output(&mut self, f: u8, on: bool) {
        if self.bench {
            return;
        }
        if let Some(mut t) = self.thermal_now()
            && let Some(x) = t.pwm_on.get_mut(usize::from(f))
        {
            *x = on;
        }
    }
    fn heat_without_watchdog(&self) -> bool {
        self.heat_without_watchdog
    }
    fn power_cutoff(&mut self) {
        if let Some(mut t) = self.thermal_now() {
            t.power_cut = true;
            t.cutoffs += 1;
        }
    }
}

/// Timer clock the simulated chain's waveform is built for (the G0B1's
/// TIM1/TIM17 clock).
const SIM_LED_TIMER_HZ: u32 = 64_000_000;

/// The simulated chain's wire, under fw-core's [`kiseki_fw_core::LedPort`].
#[derive(Debug)]
pub struct SimChain {
    clock: SimClock,
    tick_rate: f64,
    outputs: Arc<Mutex<SimOutputs>>,
    /// A neopixel chain exists.
    present: bool,
    /// The frame on the wire: (end tick, bytes).
    wire: Option<(Tick, Vec<u8>)>,
    /// End of the last frame.
    last_end: Option<Tick>,
}

impl SimChain {
    fn us_to_ticks(&self, us: f64) -> Tick {
        (us * self.tick_rate / 1e6).ceil() as Tick
    }
}

impl kiseki_fw_core::Leds for SimHal {
    const LEDS: bool = true;
    fn led_info(&mut self) -> kiseki_proto::LedInfo {
        self.led.info()
    }
    fn led_write(&mut self, w: &kiseki_proto::LedWrite, now: Tick) -> bool {
        self.led.write(w, now)
    }
    fn led_poll(&mut self, now: Tick) -> bool {
        self.led.poll(now)
    }
}

impl kiseki_fw_core::LedDriver for SimChain {
    fn chains(&self) -> u8 {
        u8::from(self.present)
    }
    fn busy(&self) -> bool {
        let now = self.clock.now();
        self.wire
            .as_ref()
            .is_some_and(|(end, _)| (now.wrapping_sub(*end) as i32) < 0)
    }
    fn send(&mut self, frame: &[u8]) {
        use kiseki_fw_support::neopixel as np;
        let now = self.clock.now();
        let mut errors = 0;
        // A frame started on a busy line, or before the LEDs latched the
        // last one (the longest datasheet reset time).
        let reset = self.us_to_ticks(f64::from(np::SK6812.reset) / 1000.0);
        if self.busy()
            || self
                .last_end
                .is_some_and(|e| (now.wrapping_sub(e.wrapping_add(reset)) as i32) < 0)
        {
            errors += 1;
        }
        // The firmware's path: colour bytes to compare words; then what
        // each part reads from them.
        match np::Timing::for_clock(SIM_LED_TIMER_HZ) {
            Some(t) => {
                let mut wave = vec![0u8; np::words(frame.len())];
                let n = np::encode(frame, &t, &mut wave);
                let wave = wave.get(..n).unwrap_or(&[]);
                let mut read = [vec![0u8; frame.len()], vec![0u8; frame.len()]];
                let mut lens = [0usize; 2];
                for ((w, out), len) in np::PARTS.iter().zip(&mut read).zip(&mut lens) {
                    match np::decode(wave, &t, w, out) {
                        Ok(k) => *len = k,
                        Err(_) => errors += 1,
                    }
                }
                let [a, b] = read;
                if a != b || lens[0] != lens[1] {
                    errors += 1;
                }
                let mut bytes = a;
                bytes.truncate(lens[0]);
                let end =
                    now.wrapping_add(self.us_to_ticks(t.frame_ns(frame.len()) as f64 / 1000.0));
                self.wire = Some((end, bytes.clone()));
                self.last_end = Some(end);
                if let Ok(mut o) = self.outputs.lock() {
                    o.leds.frames.push((now, end, bytes));
                    o.leds.errors += errors;
                }
            }
            None => {
                if let Ok(mut o) = self.outputs.lock() {
                    o.leds.errors += 1;
                }
            }
        }
    }
    fn gap_ticks(&self) -> u32 {
        self.us_to_ticks(f64::from(kiseki_fw_support::neopixel::RESET_GAP_US))
    }
}

impl SimChain {
    /// The frame on the wire ended: the chain shows it.
    fn service(&mut self) {
        use kiseki_fw_core::LedDriver;
        if self.wire.is_some()
            && !self.busy()
            && let Some((_, bytes)) = self.wire.take()
            && let Ok(mut o) = self.outputs.lock()
        {
            o.leds.shown = bytes;
        }
    }
}

impl kiseki_fw_core::EddyProbes for SimHal {
    const EDDY_PROBE: bool = true;
    fn eddy_probe_count(&self) -> u8 {
        self.eddy_probes
    }
    fn shares_dma_with_accel(&self) -> bool {
        self.shared_sensor_dma
    }
}

impl kiseki_fw_core::LoadCells for SimHal {
    const LOAD_CELL: bool = true;
    fn load_cell_count(&self) -> u8 {
        self.load_cells
    }
}

/// The simulator is one "image" for every config: the accelerometer code is
/// always in it, and the count and the stream state follow the config
/// ([`SimConfig::accel`]).
impl kiseki_fw_core::Accelerometers for SimHal {
    const ACCEL: bool = true;
    fn accel_count(&self) -> u8 {
        self.accels
    }
    fn accel_port(&mut self) -> Option<&mut kiseki_fw_core::AccelPort> {
        self.accel_port.as_mut()
    }
    fn accel_bus_bit_rate(&self) -> u32 {
        self.link_bit_rate
    }
}

impl DeviceIdentity for SimHal {
    fn unique_id(&self) -> &[u8] {
        &self.unique_id
    }
    fn device_id(&self) -> kiseki_proto::DeviceId {
        self.device_id
    }
    fn image_id(&self) -> kiseki_proto::ImageId {
        self.resources.image_id
    }
    /// As the firmware's: an image with RTD converters says so.
    fn firmware_version(&self) -> kiseki_proto::FirmwareVersion {
        let g = self.thermal.lock();
        let rtd = g.is_ok_and(|t| (0..t.spec.channels.len()).any(|c| t.is_rtd(c)));
        let suffix = if rtd {
            kiseki_board::rtd::VERSION_SUFFIX
        } else {
            ""
        };
        let v = format!("{}{suffix}", env!("CARGO_PKG_VERSION"));
        kiseki_proto::FirmwareVersion::new(&v).unwrap_or_default()
    }
    fn schema_hash(&self) -> u64 {
        self.resources.schema_hash
    }
    fn answers_chip_id(&self) -> bool {
        self.resources.chip_id
    }
    fn answers_bootloader_request(&self) -> bool {
        self.resources.bootloader_request
    }
}

impl Clock for SimHal {
    fn now(&self) -> Tick {
        self.clock.now()
    }
    /// A bench image answers with zero costs (the simulator measures no
    /// motion tick); other images: not measured.
    fn timing(&mut self, _page: u8, _reset: bool) -> Option<kiseki_proto::TickTiming> {
        self.bench.then_some(kiseki_proto::TickTiming::default())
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
            InputSource::Contact { closed, to_gnd } => {
                use kiseki_board::model::Pull;
                let v = if (closed.0)() {
                    !*to_gnd
                } else {
                    match (i.pull, i.external) {
                        (Some(InputPull::Up), _) => true,
                        (Some(InputPull::Down), _) => false,
                        (_, Pull::Up) => true,
                        // Pulled down, or floating (reads low).
                        _ => false,
                    }
                };
                (v, None)
            }
        };
        if v && i.truth.is_none() {
            i.truth = Some(InputTruth { tick: now, motor });
        }
        v
    }
    fn configure_input(&mut self, input: u8, pull: Option<InputPull>) -> bool {
        let Ok(mut inputs) = self.inputs.lock() else {
            return false;
        };
        match inputs.get_mut(usize::from(input)) {
            Some(i) => {
                i.pull = pull;
                true
            }
            None => false,
        }
    }
}
impl StepOutput for SimHal {
    fn step_lead(&self) -> u32 {
        match (&self.timed, &self.dma) {
            (Some(t), _) => t.lead,
            (None, Some(d)) => d.lead,
            (None, None) => 0,
        }
    }
    fn step_timed(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        if steps.unsigned_abs() > u32::from(self.max_steps) && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        if self.record_steps {
            let tick = self.clock.now();
            if let Ok(mut o) = self.outputs.lock() {
                o.step_log.push((tick, motor, steps));
                o.sample_log
                    .push((at, motor, steps, eval.state_before_last()));
            }
        }
        if let Some(t) = self.timed.as_mut() {
            t.push(motor, steps, at, eval);
        }
        if let Some(d) = self.dma.as_mut() {
            let mut played = Vec::new();
            d.push(motor, steps, at, eval, &mut played);
            self.dma_record(played);
        }
    }
    fn flush_steps(&mut self) {
        if let Some((g, buf)) = self.burst_groups.as_mut() {
            // The firmware's flush: at most two bursts, each fanned out to
            // the joined members before it is played.
            let mut bursts = Vec::new();
            while let Some(mut p) = buf.take() {
                g.fan_out(&mut p);
                bursts.push(p);
            }
            for p in bursts {
                self.play_burst(&p);
            }
        }
        let now = self.clock.now();
        if let Some(t) = self.timed.as_mut() {
            t.fill(now);
        }
        self.timed_service();
    }
    fn discard_steps(&mut self) {
        let now = self.clock.now();
        if let Some(d) = self.dma.as_mut() {
            let mut played = Vec::new();
            let gone = d.discard(now, &mut played);
            self.dma_record(played);
            if let Ok(mut o) = self.outputs.lock() {
                o.discarded_steps += u64::from(gone);
            }
        }
        let Some(t) = self.timed.as_mut() else { return };
        let mut gone = u64::from(t.clear());
        let mut back = Vec::new();
        if let Ok(mut o) = self.outputs.lock() {
            // Played ahead of time in the simulator: steps after now never
            // reached the pins.
            let log = std::mem::take(&mut o.timed_log);
            let mut keep = Vec::with_capacity(log.len());
            for e in log {
                if (e.0.wrapping_sub(now) as i32) > 0 {
                    if let Some(s) = o.steps.get_mut(usize::from(e.1)) {
                        *s -= i64::from(e.2);
                    }
                    back.push(e);
                    gone += 1;
                } else {
                    keep.push(e);
                }
            }
            o.timed_log = keep;
            o.discarded_steps += gone;
        }
        for (_, motor, dir) in back {
            self.at_driver(usize::from(motor), -i64::from(dir));
        }
    }
    fn step(&mut self, motor: u8, steps: i32) {
        if steps.unsigned_abs() > u32::from(self.max_steps) && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        if self.burst_groups.is_some() && self.record_steps {
            // The samples handed over (a joined group's under its leader).
            let tick = self.clock.now();
            if let Ok(mut o) = self.outputs.lock() {
                o.step_log.push((tick, motor, steps));
            }
        }
        if let Some((g, buf)) = self.burst_groups.as_mut() {
            // As the firmware's `BoardHal::step`: buffered for the flush;
            // a third direction in one poll emits the first burst now.
            if let Some(mut p) = buf.push(usize::from(motor), steps) {
                g.fan_out(&mut p);
                self.play_burst(&p);
            }
            return;
        }
        let tick = if self.record_steps {
            self.clock.now()
        } else {
            0
        };
        let dedge = self.dedge(usize::from(motor));
        let taken = self.driver_steps(usize::from(motor), steps, dedge);
        if let Ok(mut o) = self.outputs.lock() {
            if let Some(s) = o.steps.get_mut(usize::from(motor)) {
                *s += taken;
            }
            if self.record_steps {
                o.step_log.push((tick, motor, steps));
            }
        }
        if taken != 0 {
            self.at_driver(usize::from(motor), taken);
        }
    }
    fn set_enabled(&mut self, motor: u8, on: bool) {
        if self.bench {
            // As the bench firmware: the enable pin is never written.
            return;
        }
        if let Ok(mut g) = self.outputs.lock() {
            let o = &mut *g;
            let i = usize::from(motor);
            if let Some(e) = o.enabled.get_mut(i) {
                if *e
                    && !on
                    && let Some(n) = o.releases.get_mut(i)
                {
                    *n += 1;
                }
                *e = on;
                if on && let Some(v) = o.ever_enabled.get_mut(i) {
                    *v = true;
                }
            }
        }
        if let Ok(mut t) = self.tmc.lock() {
            if let Some(c) = t.chips.get_mut(usize::from(motor)) {
                c.enabled = on;
            }
            if let Some(Some(c)) = t.spi.get_mut(usize::from(motor)) {
                c.enabled = on;
            }
        }
    }
    fn step_both_edges(&self) -> bool {
        self.both_edges
    }
    /// Per [`SimResources::unavailable_motors`].
    fn motor_available(&self, motor: u8) -> bool {
        motor >= 8 || self.resources.unavailable_motors & (1 << motor) == 0
    }
    /// The simulator is one image for every config: the groups follow
    /// [`SimConfig::motor_groups`] (precise-ring and burst).
    const MOTOR_GROUPS: bool = true;
    fn motor_groups(&self) -> [u8; kiseki_proto::MAX_MOTOR_GROUPS] {
        if let Some((g, _)) = &self.burst_groups {
            return g.groups();
        }
        if let Some(g) = self.dma.as_ref().and_then(|d| d.motor_groups()) {
            return g;
        }
        self.timed
            .as_ref()
            .map_or([0; kiseki_proto::MAX_MOTOR_GROUPS], |t| t.motor_groups())
    }
    /// The group merger's rewrite, or the burst grouping's; the `Late`
    /// check follows the new grouping's limit, as a group image's board
    /// code.
    fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        if let Some((g, buf)) = self.burst_groups.as_mut() {
            let idle = *buf == kiseki_fw_support::step::StepBuffer::new();
            self.max_steps = g.switch(group, join, idle)?;
            return Ok(());
        }
        if let Some(d) = self.dma.as_mut() {
            self.max_steps = d.motor_group_switch(group, join)?;
            return Ok(());
        }
        let t = self
            .timed
            .as_mut()
            .ok_or(kiseki_proto::MotorGroupError::NoSuchGroup)?;
        self.max_steps = t.motor_group_switch(group, join)?;
        Ok(())
    }
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        if let Some((g, _)) = &self.burst_groups {
            return Some(g.grouping_limit(joined));
        }
        if let Some(d) = self.dma.as_ref() {
            return d.grouping_limit(joined);
        }
        self.timed.as_ref()?.grouping_limit(joined)
    }
    /// The driver table ([`SimResources::motors`]); none on a bench image.
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        if self.bench {
            return None;
        }
        let e = (*self.resources.motors.get(usize::from(motor))?)?;
        Some(DriverInfo {
            kind: e.kind,
            address: e.address,
            configured: false,
        })
    }
}
impl Sensors for SimHal {
    const SENSORS: bool = true;
    fn sensor_count(&self) -> u8 {
        1
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        self.sensor_phase = self.sensor_phase.wrapping_add(97);
        self.sensor_phase
    }
}

/// Outgoing messages plus one grant buffer sized to the link's MTU, at
/// most `cap` queued; topics leave the last `reserve` slots to replies; a
/// stream's batch is granted only while at most `stream` are queued (the
/// firmware's [`kiseki_fw_core::STREAM_QUEUED_MAX`] with a [`SimTx`],
/// unbounded without one).
struct VecOut(Vec<Vec<u8>>, Vec<u8>, usize, usize, usize);
impl Outbox for VecOut {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.len() >= self.2 {
            return Err(OutboxFull);
        }
        Ok(&mut self.1)
    }
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.len() + self.3 >= self.2 {
            return Err(OutboxFull);
        }
        Ok(&mut self.1)
    }
    fn grant_stream(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.len() > self.4 {
            return Err(OutboxFull);
        }
        self.grant_topic()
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

/// A fault the test hook [`SimHandle::inject_fault`] queues, and whether it
/// locks the device out.
type Injected = Arc<Mutex<Option<(kiseki_proto::Fault, bool)>>>;

/// What the test hook [`SimHandle::hook_requests`] does with one request
/// the device receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestFate {
    /// Handled as usual.
    Pass,
    /// Lost on the way: the device never sees it.
    Lose,
    /// Handled, and its reply lost on the way back (the next message the
    /// device sends with the request's key and sequence number).
    LoseReply,
    /// Not handled: the device answers this body instead (postcard bytes
    /// of the endpoint's response; [`RequestFate::answer`]), as a refusal
    /// the device chose.
    Answer(Vec<u8>),
}

impl RequestFate {
    /// [`RequestFate::Answer`] with `reply` encoded.
    pub fn answer<T: serde::Serialize>(reply: &T) -> RequestFate {
        let mut buf = [0u8; 512];
        let body = kiseki_proto::encode(&mut buf, kiseki_proto::WireKey(0), 0, reply)
            .ok()
            .and_then(|n| buf.get(..n))
            .and_then(|m| kiseki_proto::split(m).ok())
            .map(|(_, b)| b.to_vec());
        body.map_or(RequestFate::Pass, RequestFate::Answer)
    }
}

/// [`SimHandle::hook_requests`]: called with each received request's key
/// and body (not while muted).
pub type RequestHook = Box<dyn FnMut(kiseki_proto::WireKey, &[u8]) -> RequestFate + Send>;

/// [`SimHandle::fault_injector`].
#[derive(Clone, Debug)]
pub struct FaultInjector(Injected);

impl FaultInjector {
    /// As [`SimHandle::inject_fault`].
    pub fn inject(&self, f: kiseki_proto::Fault, lock_out: bool) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some((f, lock_out));
        }
    }
}

#[derive(Clone, Default)]
struct RequestHooks(Arc<Mutex<Option<RequestHook>>>);

impl RequestHooks {
    fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Option<RequestHook>>> {
        self.0.lock()
    }
}

impl std::fmt::Debug for RequestHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RequestHooks")
    }
}

/// Handle to a running simulator thread.
#[derive(Debug)]
pub struct SimHandle {
    stop: Arc<AtomicBool>,
    halt: Arc<AtomicBool>,
    reboot: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
    lose_credits: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
    overrun: Arc<AtomicBool>,
    injected: Injected,
    requests: RequestHooks,
    clock: SimClock,
    outputs: Arc<Mutex<SimOutputs>>,
    inputs: Inputs,
    tmc: Arc<Mutex<SimTmcBus>>,
    thermal: Arc<Mutex<SimThermal>>,
    eddy_probe: Arc<Mutex<SimEddyProbe>>,
    load_cell: Option<Arc<Mutex<SimLoadCell>>>,
    accel: Option<Arc<Mutex<SimAccel>>>,
    rotors: Option<RotorView>,
    dma: Arc<DmaSwitches>,
    starve: Arc<AtomicU64>,
    join: Option<kiseki_time::Joiner<Result<(), SimError>>>,
    /// Virtual-time device: set when it ended (`""`: stopped, else the
    /// link error).
    ended: Arc<Mutex<Option<String>>>,
}

impl SimHandle {
    /// The simulator thread has ended (link failure or panic).
    pub fn is_finished(&self) -> bool {
        match &self.join {
            Some(j) => j.is_finished(),
            None => self.ended.lock().map(|e| e.is_some()).unwrap_or(true),
        }
    }

    /// Device clock as the simulated device sees it (frozen or running).
    pub fn device_now(&self) -> Tick {
        self.clock.now()
    }

    /// The time source the device runs on (real or virtual).
    pub fn time(&self) -> kiseki_time::Clock {
        self.clock.time.clone()
    }

    /// Entries of [`SimOutputs::host_heard_log`] so far.
    pub fn host_heard_len(&self) -> usize {
        self.outputs.lock().map_or(0, |o| o.host_heard_log.len())
    }

    /// The longest time the device ran without its host-loss timer being
    /// restarted, measured on the device's own clock: between consecutive
    /// log entries from entry `from` on (the one before `from` is the first
    /// edge), and from the last entry to now. Needs
    /// [`SimConfig::record_host_heard`]; `None` when the log is empty.
    /// Also returns the entries counted from `from`.
    pub fn host_heard_max_gap(&self, from: usize) -> Option<(Duration, usize)> {
        let log = self.outputs.lock().ok()?.host_heard_log.clone();
        let mut prev = *log.get(from.saturating_sub(1))?;
        let mut worst = 0u32;
        for t in log.iter().skip(from) {
            worst = worst.max(t.wrapping_sub(prev));
            prev = *t;
        }
        worst = worst.max(self.clock.now().wrapping_sub(prev));
        let n = log.len().saturating_sub(from);
        Some((
            Duration::from_secs_f64(f64::from(worst) / self.clock.true_rate()),
            n,
        ))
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
            i.source = source;
            i.truth = None;
        }
    }

    /// MCU pull of `input` as the host configured it (`None`: released or
    /// no such input).
    pub fn input_pull(&self, input: usize) -> Option<InputPull> {
        self.inputs
            .lock()
            .ok()
            .and_then(|i| i.get(input).and_then(|i| i.pull))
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

    /// The simulated thermal hardware (plants, outputs, fault injection).
    pub fn thermal(&self) -> Arc<Mutex<SimThermal>> {
        self.thermal.clone()
    }

    /// The simulated eddy-current probe (fault injection, height source).
    pub fn eddy_probe(&self) -> Arc<Mutex<SimEddyProbe>> {
        self.eddy_probe.clone()
    }

    /// The simulated load cell (fault injection, gap source), if the
    /// device has one ([`SimConfig::load_cell`]).
    pub fn load_cell(&self) -> Option<Arc<Mutex<SimLoadCell>>> {
        self.load_cell.clone()
    }

    /// Test hook: the chip resets (a watchdog reset, a brown-out) and boots
    /// the same image again at its next run: every fw-core context starts
    /// afresh (streams off, configurations and queues gone, drivers off),
    /// on the same link. Simplified: the device tick counter keeps counting
    /// (a real reset restarts it), and the peripheral chips (TMC2209,
    /// accelerometer, eddy probe) keep their state, as chips with their own
    /// supply do.
    pub fn reboot(&self) {
        self.reboot.store(true, Ordering::Relaxed);
    }

    /// The electrical angles of the motors in [`SimConfig::track_rotors`]
    /// (`None`: no motor is tracked).
    pub fn rotors(&self) -> Option<RotorView> {
        self.rotors.clone()
    }

    /// The simulated accelerometer ([`SimConfig::accel`]): motion source,
    /// fault injection, truth log.
    pub fn accel(&self) -> Option<Arc<Mutex<SimAccel>>> {
        self.accel.clone()
    }

    /// Test hook: the device vanishes from the link (`true`): everything it
    /// would send and everything it receives is dropped, while it keeps
    /// running (its motors, triggers and timeouts). `false` reconnects.
    pub fn mute(&self, mute: bool) {
        self.mute.store(mute, Ordering::Relaxed);
    }

    /// Test hook: every message that only reports completed segments
    /// (`kiseki/motion/credit`) is lost from now on (`true`).
    pub fn lose_credits(&self, lose: bool) {
        self.lose_credits.store(lose, Ordering::Relaxed);
    }

    /// Test switches of the DMA step playback
    /// ([`SimStepOutput::PreciseDma`]): skipped motion ticks (the
    /// dead-man gate), a late tick, a stopped stream.
    pub fn dma(&self) -> &DmaSwitches {
        &self.dma
    }

    /// Test hook: halt the device from outside, as another client's
    /// `kiseki/halt` would.
    pub fn halt_device(&self) {
        self.halt.store(true, Ordering::Relaxed);
    }

    /// Test hook: the link reports a host disconnect (as a USB port close
    /// or DTR drop would): `LinkCtx::host_link_lost`.
    pub fn host_disconnect(&self) {
        self.disconnect.store(true, Ordering::Relaxed);
    }

    /// Test hook: the firmware's motion-interrupt overrun guard trips
    /// (`MotionCtx::tick_overrun`, as `kiseki-fw-stm32/src/motion.rs` does):
    /// `TickOverrun` latched until the simulator ends, and from then on the
    /// motion tick no longer runs `MotionCtx::tick`; requests are still
    /// answered.
    pub fn inject_tick_overrun(&self) {
        self.overrun.store(true, Ordering::Relaxed);
    }

    /// Test hook: a starved motion interrupt. In every `period` device
    /// ticks (counted from tick 0 of the device clock) the motion ticks of
    /// the first `held` ticks do not run (held off, as behind a
    /// higher-priority interrupt); the first one after runs late and
    /// catches up at most `CATCH_UP` samples per motor per tick, so the
    /// motors' steps lag the device clock (K-793). `held == 0` or
    /// `period == 0` turns it off.
    pub fn starve_motion(&self, period: u32, held: u32) {
        let v = if period == 0 || held == 0 {
            0
        } else {
            (u64::from(period) << 32) | u64::from(held.min(period))
        };
        self.starve.store(v, Ordering::Relaxed);
    }

    /// Test hook: the device raises `f` (its `tick` is set to the device's
    /// now) at its next tick: with `lock_out` as the firmware's lock-outs
    /// (`MotionCtx::lock_out`: latched until reset, `ClearFault` cannot
    /// clear it), else as an ordinary fault (`ClearFault` clears it).
    pub fn inject_fault(&self, f: kiseki_proto::Fault, lock_out: bool) {
        if let Ok(mut g) = self.injected.lock() {
            *g = Some((f, lock_out));
        }
    }

    /// [`SimHandle::inject_fault`] as a handle of its own, for a test hook
    /// that runs on the device's side ([`SimHandle::hook_requests`]).
    pub fn fault_injector(&self) -> FaultInjector {
        FaultInjector(self.injected.clone())
    }

    /// Test hook: `hook` decides the fate of every request the device
    /// receives from now on ([`RequestFate`]: lost, its reply lost, or
    /// answered with a reply of the test's choosing); `None` removes it.
    /// Deterministic: it acts on the requests in the order they arrive.
    pub fn hook_requests(&self, hook: Option<RequestHook>) {
        if let Ok(mut g) = self.requests.lock() {
            *g = hook;
        }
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

    /// Stop and join the thread. A virtual-time device ends at its next
    /// motion tick; called on a participant of its world, this waits (in
    /// virtual time) until it has, so the device is gone on return.
    pub fn stop(mut self) -> Result<(), SimError> {
        self.stop.store(true, Ordering::Relaxed);
        match self.join.take() {
            Some(j) => j.join().map_err(|_| SimError::Panicked)?,
            None => match self.wait_ended() {
                Some(e) if !e.is_empty() => Err(SimError::Link(e)),
                _ => Ok(()),
            },
        }
    }
}

impl SimHandle {
    /// The end reason of a virtual-time device, waiting for its next
    /// motion tick when called on a participant of its world.
    fn wait_ended(&self) -> Option<String> {
        let get = || self.ended.lock().ok().and_then(|e| e.clone());
        let time = &self.clock.time;
        if time.is_virtual() && time.can_block() {
            let until = time.now() + std::time::Duration::from_secs(1);
            while get().is_none() && time.now() < until {
                time.sleep(std::time::Duration::from_micros(10));
            }
        }
        get()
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
        reboot: Arc::default(),
        mute: Arc::default(),
        lose_credits: Arc::default(),
        disconnect: Arc::default(),
        overrun: Arc::default(),
        injected: Arc::default(),
        requests: RequestHooks::default(),
        clock: SimClock::new(&cfg, &link.clock()),
        inputs: new_inputs(&cfg.resources),
        tmc: new_tmc(&cfg.resources),
        // No handle, so nobody to read them.
        rotors: None,
        host_alive: Arc::default(),
        identity: Arc::default(),
        thermal: Arc::new(Mutex::new(SimThermal::new(cfg.thermal.clone()))),
        eddy_probe: new_eddy_probe(&cfg),
        load_cell: new_load_cell(&cfg),
        accel: new_accel(&cfg),
        dma: Arc::default(),
        starve: Arc::default(),
    };
    run_with(link, cfg, outputs, stop, hooks)
}

#[derive(Clone)]
struct Hooks {
    halt: Arc<AtomicBool>,
    /// [`SimHandle::reboot`]: the next run starts a fresh device core.
    reboot: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
    lose_credits: Arc<AtomicBool>,
    disconnect: Arc<AtomicBool>,
    overrun: Arc<AtomicBool>,
    injected: Injected,
    /// [`SimHandle::hook_requests`].
    requests: RequestHooks,
    clock: SimClock,
    inputs: Inputs,
    tmc: Arc<Mutex<SimTmcBus>>,
    /// `LinkCtx::host_active`, updated after every handle/service (read by
    /// the CAN side: a device with a live host refuses an unforced reset).
    host_alive: Arc<AtomicBool>,
    /// The identify reply datagram for CAN identity-by-key, from the
    /// state-free `LinkCtx::identity` (set when the device is built).
    identity: Arc<Mutex<Vec<u8>>>,
    thermal: Arc<Mutex<SimThermal>>,
    eddy_probe: Arc<Mutex<SimEddyProbe>>,
    load_cell: Option<Arc<Mutex<SimLoadCell>>>,
    accel: Option<Arc<Mutex<SimAccel>>>,
    /// [`SimHandle::rotors`].
    rotors: Option<RotorView>,
    /// [`SimHandle::dma`].
    dma: Arc<DmaSwitches>,
    /// [`SimHandle::starve_motion`]: period and held ticks packed
    /// (`period << 32 | held`), 0 = off.
    starve: Arc<AtomicU64>,
}

fn new_accel(cfg: &SimConfig) -> Option<Arc<Mutex<SimAccel>>> {
    cfg.accel.map(|s| Arc::new(Mutex::new(SimAccel::new(s))))
}

fn new_load_cell(cfg: &SimConfig) -> Option<Arc<Mutex<SimLoadCell>>> {
    cfg.load_cell
        .map(|s| Arc::new(Mutex::new(SimLoadCell::new(s))))
}

fn new_eddy_probe(cfg: &SimConfig) -> Arc<Mutex<SimEddyProbe>> {
    Arc::new(Mutex::new(SimEddyProbe::new(
        cfg.eddy_probe.unwrap_or_default(),
    )))
}

fn new_tmc(r: &SimResources) -> Arc<Mutex<SimTmcBus>> {
    // A TMC2209 per UART bus entry, at its bus and address.
    let uart: Vec<Option<(u8, u8)>> = r
        .motors
        .iter()
        .map(|m| {
            m.filter(|e| e.route == Route::Uart)
                .map(|e| (e.bus, e.address))
        })
        .collect();
    let mut b = SimTmcBus::for_motors(&uart);
    // A chip on every motor's own line (a socket's module, a soldered line
    // driver), at its address.
    for (i, c) in b.chips.iter_mut().enumerate().take(8) {
        if let Some(address) = r.line_chips[i] {
            c.bus = socket_bus(i as u8);
            c.address = address;
        }
    }
    // A TMC5160 per soldered SPI driver and per socket with an SPI bus.
    b.spi = (0..r.motors.len())
        .map(|i| (i < 8 && r.spi_chips & (1 << i) != 0).then(SimTmc5160::new))
        .collect();
    Arc::new(Mutex::new(b))
}

/// One simulated device without its transport: what the real-time thread
/// loop and the virtual-time event handler both drive.
trait Core: Send {
    /// A received datagram (dropped while muted).
    fn handle(&mut self, msg: &[u8]);
    /// Test hooks, the motion tick (`MotionCtx::tick`), step-limit fault,
    /// driver bus job; then everything to send goes to `send` (nothing
    /// while muted).
    fn service(&mut self, send: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String>;
    /// `kiseki/bootloader/enter` was accepted (and its reply sent by the
    /// last `service`): the device goes away.
    fn rebooting(&self) -> bool;
    /// The device clock now, and whether it is frozen
    /// ([`SimHandle::freeze_clock`]).
    fn clock_now(&self) -> (Tick, bool);
    /// Hold the device clock at `at` (`None`: release it) for the
    /// services that follow (see [`run_with`]).
    fn hold_clock(&mut self, at: Option<Tick>);
}

type SimM<const M: usize, const Q: usize> = kiseki_fw_core::MotionCtx<'static, M, Q, SIM_PIN_SLOTS>;
type SimL<const M: usize, const Q: usize> = kiseki_fw_core::LinkCtx<'static, M, Q, SIM_PIN_SLOTS>;

/// The simulated chip: the firmware's split contexts (`kiseki_fw_core::ctx`,
/// step 3), M and H in the motion tick, L in "thread mode" after it, one
/// board HAL for both (one thread).
struct CoreN<const M: usize, const Q: usize> {
    hal: SimHal,
    m: SimM<M, Q>,
    l: SimL<M, Q>,
    out: VecOut,
    hooks: Hooks,
    cfg: SimConfig,
    eddy_probe_last: Tick,
    eddy_probe_secs: f64,
    /// The load cell's device time base (tick wraps so far, s) and the
    /// last device time seen.
    load_cell_secs_base: f64,
    load_cell_secs_base_last: f64,
    /// The accelerometer task: the stream run it serves and the device
    /// tick of its next poll.
    accel_run: Option<u32>,
    accel_poll: Tick,
    /// [`SimSchedule::Interleaved`] state.
    inter: Option<Interleave>,
    /// Requests waiting for a free transmit slot ([`SimTx::backpressure`]).
    backlog: std::collections::VecDeque<Vec<u8>>,
    /// Device tick up to which the transmit queue's drain is accounted.
    tx_last: Tick,
    /// CAN drain ([`SimTx::can_bit_rate`]): device ticks of transmit time
    /// available to the datagram being framed.
    tx_credit: u64,
    /// CAN drain: the datagrams the firmware's CAN path holds outside the
    /// queue (`tx_loop`: the one the port frames, then the one taken next
    /// while the port is busy), at most [`CAN_PATH_HELD`].
    can_path: std::collections::VecDeque<Vec<u8>>,
    /// The firmware's `heard` count last logged ([`SimConfig::record_host_heard`]).
    heard_seen: u32,
    /// The overrun guard tripped (`tick_overrun`): as the firmware's
    /// motion interrupt, M and H no longer run. A lock-out raised by board
    /// code (`lock_out`) keeps them running.
    tripped: bool,
    /// Replies to lose ([`RequestFate::LoseReply`]): the request's header.
    lose_replies: Vec<kiseki_proto::Header>,
}

/// State of an interleaved schedule.
struct Interleave {
    rng: u64,
    max_lag: u32,
    /// Requests not yet handled by L.
    inbox: Vec<Vec<u8>>,
    /// Chores (with their due tick) H has not run yet.
    chores: Vec<(kiseki_fw_core::Chore, Tick)>,
    h_late: u32,
    l_late: u32,
}

impl Interleave {
    fn next(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }
    /// A delay in `0..=max_lag`.
    fn lag(&mut self) -> u32 {
        (self.next() % (u64::from(self.max_lag) + 1)) as u32
    }
}

/// The DMA playback of a precise-dma device. A device whose pins or
/// motion tick do not fit is refused at spawn ([`check_step_output`]);
/// reaching here with one is a caller's error, never a silent fall back
/// to burst output.
#[allow(clippy::panic)]
fn new_dma(spec: SimDmaSpec, cfg: &SimConfig, hooks: &Hooks) -> precise_dma::DmaSim {
    match precise_dma::DmaSim::new(
        spec,
        &cfg.resources.step_pins,
        cfg.resources.motors.len(),
        cfg.motion_tick_ticks,
        cfg.step_edges,
        hooks.clock.now(),
    ) {
        Some(d) => d,
        None => panic!("precise-dma: {}", step_output_refusal(cfg)),
    }
}

fn step_output_refusal(cfg: &SimConfig) -> String {
    format!(
        "the STEP/DIR pins of {} motors need more than {} ports or the motion tick of {} \
         device ticks does not fit the ring",
        cfg.resources.motors.len(),
        kiseki_fw_support::step_ring::MAX_RINGS,
        cfg.motion_tick_ticks
    )
}

/// The device's step output can be built (the firmware's refusals the
/// simulator models): precise-dma needs its STEP and DIR pins on at most
/// five ports and a motion tick that fits the ring. Call before spawning;
/// the spawn functions panic on a refused config.
pub fn check_step_output(cfg: &SimConfig) -> Result<(), String> {
    match cfg.step_output {
        SimStepOutput::PreciseDma(_)
            if !precise_dma::fits(
                &cfg.resources.step_pins,
                cfg.resources.motors.len(),
                cfg.motion_tick_ticks,
            ) =>
        {
            Err(format!("precise-dma: {}", step_output_refusal(cfg)))
        }
        _ => Ok(()),
    }
}

fn make_core(
    cfg: SimConfig,
    outputs: Arc<Mutex<SimOutputs>>,
    hooks: Hooks,
    mtu: usize,
) -> Box<dyn Core> {
    if let Some(r) = &hooks.rotors {
        r.reset();
    }
    // The motor count and the queue depth are const generics of the
    // device core.
    macro_rules! with_depth {
        ($q:expr) => {
            match cfg.resources.motors.len() {
                0 => Box::new(CoreN::<0, { $q }>::new(cfg, outputs, hooks, mtu)),
                1 => Box::new(CoreN::<1, { $q }>::new(cfg, outputs, hooks, mtu)),
                2 => Box::new(CoreN::<2, { $q }>::new(cfg, outputs, hooks, mtu)),
                3 => Box::new(CoreN::<3, { $q }>::new(cfg, outputs, hooks, mtu)),
                4 => Box::new(CoreN::<4, { $q }>::new(cfg, outputs, hooks, mtu)),
                5 => Box::new(CoreN::<5, { $q }>::new(cfg, outputs, hooks, mtu)),
                6 => Box::new(CoreN::<6, { $q }>::new(cfg, outputs, hooks, mtu)),
                7 => Box::new(CoreN::<7, { $q }>::new(cfg, outputs, hooks, mtu)),
                _ => Box::new(CoreN::<MAX_SIM_MOTORS, { $q }>::new(
                    cfg, outputs, hooks, mtu,
                )),
            }
        };
    }
    if cfg.queue_depth == SIM_QUEUE_SHALLOW {
        with_depth!(SIM_QUEUE_SHALLOW)
    } else {
        with_depth!(SIM_QUEUE)
    }
}

/// Append the segment of a stream request in `msg` (start, enqueue,
/// end) to the segment log; anything else is ignored. Recorded as sent,
/// accepted or not.
fn record_segment(outputs: &Arc<Mutex<SimOutputs>>, msg: &[u8]) {
    use kiseki_proto::{EndpointId, Enqueue, EnqueueEnd, EnqueueSegment, StartStream, StreamStart};
    let Ok((h, body)) = kiseki_proto::split(msg) else {
        return;
    };
    let mut start = None;
    let rec = if h.key == StartStream::REQ_ID {
        kiseki_proto::decode::<StreamStart>(body).ok().map(|r| {
            start = Some((r.motor, r.start, r.end));
            (r.motor, true, r.segment)
        })
    } else if h.key == Enqueue::REQ_ID || h.key == EnqueueEnd::REQ_ID {
        kiseki_proto::decode::<EnqueueSegment>(body)
            .ok()
            .map(|r| (r.motor, false, r.segment))
    } else {
        None
    };
    if let Some(r) = rec
        && let Ok(mut o) = outputs.lock()
    {
        o.segment_log.push(r);
        if let Some(s) = start {
            o.stream_starts.push(s);
        }
    }
}

impl<const M: usize, const Q: usize> CoreN<M, Q> {
    fn new(cfg: SimConfig, outputs: Arc<Mutex<SimOutputs>>, hooks: Hooks, mtu: usize) -> Self {
        if let Ok(mut o) = outputs.lock() {
            let n = cfg.resources.motors.len();
            o.steps.resize(n, 0);
            o.enabled.resize(n, false);
        }
        let hal = SimHal {
            clock: hooks.clock.clone(),
            outputs: outputs.clone(),
            inputs: hooks.inputs.clone(),
            sensor_phase: 0,
            tmc: hooks.tmc.clone(),
            resources: cfg.resources.clone(),
            max_steps: cfg.max_steps_per_tick,
            both_edges: cfg.step_edges == StepEdges::Both,
            step_high: [false; MAX_SIM_MOTORS],
            overrun: None,
            record_steps: cfg.record_steps,
            device_id: cfg.reported_device_id(),
            unique_id: cfg.unique_id.clone(),
            thermal: hooks.thermal.clone(),
            heat_without_watchdog: cfg.heat_without_watchdog,
            eddy_probes: u8::from(cfg.eddy_probe.is_some()),
            load_cells: u8::from(cfg.load_cell.is_some()),
            accels: u8::from(cfg.accel.is_some()),
            shared_sensor_dma: cfg.shared_sensor_dma,
            accel_port: cfg.accel.map(|_| kiseki_fw_core::AccelPort::new()),
            link_bit_rate: cfg.link_bit_rate,
            bench: cfg.bench,
            therm_last: hooks.clock.now(),
            therm_secs: 0.0,
            tick_rate: f64::from(cfg.tick_rate_hz.max(1)),
            timed_latched: false,
            dma: match cfg.step_output {
                SimStepOutput::PreciseDma(spec) => Some(Box::new(new_dma(spec, &cfg, &hooks))),
                _ => None,
            },
            dma_switches: hooks.dma.clone(),
            led: kiseki_fw_core::LedPort::new(SimChain {
                clock: hooks.clock.clone(),
                tick_rate: f64::from(cfg.tick_rate_hz.max(1)),
                outputs: outputs.clone(),
                present: cfg.neopixel,
                wire: None,
                last_end: None,
            }),
            burst_groups: None,
            timed: match cfg.step_output {
                SimStepOutput::Burst | SimStepOutput::PreciseDma(_) => None,
                SimStepOutput::PreciseRing(spec) if cfg.motor_groups != [0; 4] => {
                    timed::TimedSim::new_group_ring(
                        spec,
                        cfg.motion_tick_ticks,
                        sim_driven_mask(&cfg.resources),
                        &ring_step_ports(&cfg.resources),
                        cfg.resources.motors.len() as u32,
                        &sim_dir_ports(&cfg.resources),
                        cfg.motor_groups,
                        hooks.clock.now(),
                    )
                    .map(Box::new)
                }
                SimStepOutput::PreciseRing(spec) => {
                    // The event budget of the firmware's model for the
                    // driven motors (as `firmware_step_limit`).
                    let driven = (0..cfg.resources.motors.len())
                        .filter(|&i| i >= 8 || cfg.resources.unavailable_motors & (1 << i) == 0)
                        .count() as u32;
                    timed::TimedSim::new_ring(
                        spec,
                        cfg.motion_tick_ticks,
                        driven,
                        &ring_step_ports(&cfg.resources),
                        hooks.clock.now(),
                    )
                    .map(Box::new)
                }
            },
        };
        let mut hal = hal;
        // A group image advertises its boot grouping's limit and enforces
        // the limit of the grouping in force.
        let max_steps = match hal.timed.as_ref().and_then(|t| t.grouping_limit(0)) {
            Some(l) => l,
            None => cfg.max_steps_per_tick,
        };
        hal.max_steps = max_steps;
        if let (SimStepOutput::Burst, true) = (cfg.step_output, cfg.motor_groups != [0; 4])
            && kiseki_fw_support::motor_group::groups_valid(
                8,
                sim_driven_mask(&cfg.resources),
                &cfg.motor_groups,
            )
        {
            let limits = cfg
                .burst_group_limits
                .unwrap_or([cfg.max_steps_per_tick; kiseki_fw_support::motor_group::GROUPINGS]);
            let g = kiseki_fw_support::burst_group::BurstGroups::new(cfg.motor_groups, limits);
            hal.max_steps = g.limit();
            hal.burst_groups = Some((g, kiseki_fw_support::step::StepBuffer::new()));
        }
        // precise-dma with groups: the firmware's group render and table.
        if let (SimStepOutput::PreciseDma(_), true, Some(d)) = (
            cfg.step_output,
            cfg.motor_groups != [0; 4],
            hal.dma.as_mut(),
        ) && let Some(l) = d.set_groups(cfg.motor_groups, sim_driven_mask(&cfg.resources))
        {
            hal.max_steps = l;
        }
        let max_steps = hal.max_steps;
        // One `Shared` and one store of M's core per simulated device, split
        // once as the firmware does at boot (leaked: a device lives for its
        // thread).
        let sh: &'static mut kiseki_fw_core::Shared<M, Q> = Box::leak(Box::default());
        let m_core = Box::leak(Box::new(core::mem::MaybeUninit::uninit()));
        let (mut m, l): (SimM<M, Q>, SimL<M, Q>) = kiseki_fw_core::ctx::split(
            sh,
            m_core,
            &hal,
            Config {
                board_hash: cfg.resources.board_hash,
                link: cfg.link,
                tick_rate_hz: cfg.tick_rate_hz,
                motion_tick_ticks: cfg.motion_tick_ticks,
                max_segment_order: 3,
                // The receive limit is the link's: 255 on CAN, more elsewhere.
                max_message: u16::try_from(mtu).unwrap_or(u16::MAX),
                max_steps_per_tick: max_steps,
                // Entering the bootloader makes the simulated device go away
                // (its loop ends and drops the link).
                bootloader: kiseki_proto::BootloaderKind::Simulated,
                reset_cause: kiseki_proto::ResetCause::default(),
                watchdog: cfg.watchdog,
                bench: cfg.bench,
            },
        );
        for f in &cfg.boot_fault {
            m.raise_fault(&mut hal, *f);
        }
        for f in &cfg.boot_lock_out {
            m.lock_out(&mut hal, *f);
        }
        if let Ok(mut id) = hooks.identity.lock() {
            let mut b = [0u8; 64];
            let n = kiseki_fw_core::can_node::identity_reply(&l.identity(&hal), &mut b);
            *id = b[..n].to_vec();
        }
        let eddy_probe_last = hooks.clock.now();
        Self {
            hal,
            m,
            l,
            out: match cfg.tx {
                Some(t) => VecOut(
                    Vec::new(),
                    vec![0; mtu],
                    t.slots,
                    t.reply_reserve,
                    kiseki_fw_core::STREAM_QUEUED_MAX,
                ),
                None => VecOut(Vec::new(), vec![0; mtu], 64, 0, usize::MAX),
            },
            backlog: std::collections::VecDeque::new(),
            tx_last: hooks.clock.now(),
            tx_credit: 0,
            can_path: std::collections::VecDeque::new(),
            heard_seen: 0,
            tripped: false,
            lose_replies: Vec::new(),
            hooks,
            eddy_probe_last,
            eddy_probe_secs: 0.0,
            load_cell_secs_base: 0.0,
            load_cell_secs_base_last: 0.0,
            accel_run: None,
            accel_poll: 0,
            inter: match cfg.schedule {
                SimSchedule::Firmware => None,
                SimSchedule::Interleaved { seed, max_lag } => Some(Interleave {
                    rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
                    max_lag,
                    inbox: Vec::new(),
                    chores: Vec::new(),
                    h_late: 0,
                    l_late: 0,
                }),
            },
            cfg,
        }
    }
}

impl<const M: usize, const Q: usize> Core for CoreN<M, Q> {
    fn clock_now(&self) -> (Tick, bool) {
        (self.hal.clock.now(), self.hal.clock.is_frozen())
    }

    fn hold_clock(&mut self, at: Option<Tick>) {
        self.hal.clock.held = at;
    }

    fn handle(&mut self, msg: &[u8]) {
        if !self.hooks.mute.load(Ordering::Relaxed) {
            if !self.request_hook(msg) {
                return;
            }
            if self.cfg.record_segments {
                record_segment(&self.hal.outputs, msg);
            }
            if let Some(i) = self.inter.as_mut() {
                // L handles it during the next service, at a point the
                // schedule picks.
                i.inbox.push(msg.to_vec());
                return;
            }
            // The firmware's receive loop handles a request once M and
            // H took in what L forwarded (`LinkCtx::ready`) and, with
            // backpressure, once a transmit slot is free.
            if !self.l.ready() {
                self.l.pump(&mut self.out);
            }
            if !self.backlog.is_empty() || !self.room() {
                self.backlog.push_back(msg.to_vec());
                return;
            }
            self.handle_now(msg);
        }
    }

    fn service(&mut self, send: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        let (m, l, hal, out, hooks) = (
            &mut self.m,
            &mut self.l,
            &mut self.hal,
            &mut self.out,
            &self.hooks,
        );
        if hooks.halt.swap(false, Ordering::Relaxed) {
            m.halt(hal);
        }
        if hooks.disconnect.swap(false, Ordering::Relaxed) {
            l.host_link_lost(hal);
        }
        let injected = hooks.injected.lock().ok().and_then(|mut g| g.take());
        if let Some((mut f, lock)) = injected {
            f.tick = hal.clock.now();
            if lock {
                m.lock_out(hal, f);
            } else {
                m.raise_fault(hal, f);
            }
        }
        if hooks.overrun.swap(false, Ordering::Relaxed) {
            // Detail as the firmware's: the last tick's cost (here two
            // motion periods).
            let cost = self.cfg.motion_tick_ticks.saturating_mul(2);
            m.tick_overrun(hal, cost);
            self.tripped = true;
        }
        // Tripped: the firmware's motion interrupt no longer runs the
        // device (it only counts and re-forces the safe levels).
        // DMA playback: a motion tick the switches skip does not run at all
        // (a hung motion interrupt); the pacer plays on to the gate.
        let dma_skip = hal.dma.is_some() && hal.dma_switches.take_skip();
        // A starved motion interrupt (`SimHandle::starve_motion`): this
        // motion tick does not run at all.
        let starved = match hooks.starve.load(Ordering::Relaxed) {
            0 => false,
            v => {
                let (period, held) = ((v >> 32) as u32, v as u32);
                hal.clock.now() % period.max(1) < held
            }
        };
        if dma_skip {
            hal.dma_play();
            if let Some(d) = hal.dma.as_mut() {
                d.count_skip();
            }
        }
        if !self.tripped && !dma_skip && !starved {
            // DMA playback: the board's part at the start of the tick
            // (play to it, gate and stream checks, clearing); a closed gate
            // with steps pending, or a stopped stream, latches the lock-out
            // with the steps dropped.
            let streaming = m.motion_hint();
            if let Some(precise_dma::Begin::LockOut { code, detail, .. }) =
                hal.dma_begin(streaming, m.locked_out())
            {
                let tick = hal.clock.now();
                m.lock_out(
                    hal,
                    kiseki_proto::Fault {
                        source: kiseki_proto::FaultSource::System,
                        code,
                        severity: kiseki_proto::Severity::Shutdown,
                        tick,
                        detail,
                    },
                );
            }
            // One motion tick as the firmware's interrupt runs it: the fast
            // path and one housekeeping item of the rotation (ksk-2v2n).
            // `Chore::Board` has nothing to do here (no supervisor task).
            match self.inter.as_mut() {
                None => {
                    let done = m.tick(hal);
                    if done.chore == kiseki_fw_core::Chore::EddyProbeFlush {
                        l.flush_eddy_probe_batches(done.now, out);
                        l.flush_load_cell_batches(done.now, out);
                        if hal.accels > 0 {
                            l.flush_accel_batches(hal, done.now, out);
                        }
                    }
                }
                Some(i) => interleaved_tick(m, l, hal, out, i),
            }
            // The board's tick hook of a timed back end: the handler runs.
            hal.timed_service();
            // DMA playback: the gate's retrigger, last in the tick.
            if let Some(d) = hal.dma.as_mut() {
                d.end();
            }
        } else if self.tripped {
            // The tripped firmware's motion interrupt: intake only, so
            // forwarded requests are still answered.
            m.intake_only(hal);
        }
        if let Some(r) = &hooks.rotors {
            r.record(hal.clock.now(), |i| m.motor_motion::<SimHal>(i));
        }
        if let Some((motor, steps)) = hal.overrun.take() {
            // As the firmware: all steps were emitted, then the fault.
            let tick = hal.clock.now();
            m.raise_fault(
                hal,
                kiseki_proto::Fault {
                    source: kiseki_proto::FaultSource::Motor(motor),
                    code: kiseki_proto::FaultCode::Late,
                    severity: kiseki_proto::Severity::StopMotion,
                    tick,
                    detail: steps.unsigned_abs(),
                },
            );
        }
        // Timed output lost steps (a full queue behind a reversal): the firmware
        // latches InternalError as for a refused tick (the count on the
        // pins would be wrong), once. DMA playback: steps it could not
        // place latch its own lock-out, `StepRingOverflow`.
        if let Some(lost) = hal
            .timed
            .as_ref()
            .map(|t| t.lost())
            .or_else(|| hal.dma.as_ref().map(|d| d.lost()))
            && lost > 0
            && !hal.timed_latched
        {
            hal.timed_latched = true;
            let tick = hal.clock.now();
            m.lock_out(
                hal,
                kiseki_proto::Fault {
                    source: kiseki_proto::FaultSource::System,
                    code: if hal.timed.is_some() {
                        kiseki_proto::FaultCode::InternalError
                    } else {
                        kiseki_proto::FaultCode::StepRingOverflow
                    },
                    severity: kiseki_proto::Severity::Shutdown,
                    tick,
                    detail: if hal.timed.is_some() {
                        kiseki_proto::INTERNAL_STEPS_LOST | lost.min(0xFFFF)
                    } else {
                        lost
                    },
                },
            );
        }
        // Thread mode after the interrupt: L's transmit path (woken by the
        // motion interrupt, which a locked-out device no longer runs: then
        // L sends from its receive loop only, as before the split).
        if self.inter.is_none() || self.tripped {
            l.pump(out);
        }
        // The firmware's LED task (thread mode): the chain's transmit state.
        if hal.led.drv().present {
            hal.led.drv_mut().service();
            let now = hal.clock.now();
            l.led_poll(hal, now);
        }
        hooks.host_alive.store(l.host_active(), Ordering::Relaxed);
        if self.cfg.record_host_heard {
            let (count, tick) = l.host_heard();
            if count != self.heard_seen {
                self.heard_seen = count;
                if let Ok(mut o) = hal.outputs.lock() {
                    o.host_heard_log.push(tick);
                }
            }
        }
        // The driver task runs outside `handle`, as on hardware: one job
        // at a time, on the transport the table's route names (the
        // firmware's `job_route`).
        if let Some(job) = l.take_driver_job() {
            let m = usize::from(job.motor);
            let entry = self.cfg.resources.motors.get(m).copied().flatten();
            let routes: Vec<Route> = self
                .cfg
                .resources
                .motors
                .iter()
                .map(|e| e.map_or(Route::None, |e| e.route))
                .collect();
            let route = kiseki_fw_support::driver_route::job_route(
                &routes,
                job.motor,
                job.driver.kind.spi(),
            );
            if let Ok(mut b) = hooks.tmc.lock() {
                b.at(hal.clock.world_now());
            }
            let r = match (hooks.tmc.lock(), route) {
                (Err(_), _) => Err(kiseki_proto::DriverError::Bus),
                (Ok(mut b), Some(Route::Spi)) => match b.spi.get_mut(m) {
                    Some(Some(c)) => c.job(job.spi_op()),
                    _ => Err(kiseki_proto::DriverError::NoReply),
                },
                (Ok(mut b), Some(Route::Uart)) => {
                    let bus = entry.map_or(0, |e| e.bus);
                    b.transact_on(bus, job.driver.address, job.op())
                }
                (Ok(mut b), Some(Route::Line)) => {
                    b.transact_on(socket_bus(job.motor), job.driver.address, job.op())
                }
                (Ok(_), Some(Route::None) | None) => Err(kiseki_proto::DriverError::NoBus),
            };
            l.finish_driver_job(hal, r, out);
        }
        // The eddy probe's sampling task, outside `handle` as on hardware.
        if self.cfg.eddy_probe.is_some() {
            let now = hal.clock.now();
            self.eddy_probe_secs += f64::from(now.wrapping_sub(self.eddy_probe_last))
                / f64::from(self.cfg.tick_rate_hz.max(1));
            self.eddy_probe_last = now;
            if let Ok(mut p) = hooks.eddy_probe.lock() {
                if let Some(job) = l.take_eddy_probe_job() {
                    let r = p.configure(job.cfg, self.eddy_probe_secs);
                    l.finish_eddy_probe_job(r, out);
                }
                // With the DMA channels shared (K-553) the firmware reads
                // the chip only while the eddy probe holds them: the
                // conversions in between are never read.
                let read = l.eddy_probe_holds_dma(&*hal);
                // Polls run up to 9 % late on a board (2.18 ms at 100 kHz).
                let poll_us = (p.poll_s() * 1e6) as u32;
                for (_, reading) in p.advance(self.eddy_probe_secs) {
                    if read {
                        l.eddy_probe_poll_time(0, poll_us / 2, poll_us * 109 / 100);
                        l.eddy_probe_sample(0, now, reading);
                    }
                }
            }
        }
        // The load cell's reader task (thread mode, outside `handle`).
        if let Some(c) = &hooks.load_cell
            && let Ok(mut c) = c.lock()
        {
            let now = hal.clock.now();
            let secs = f64::from(now) / f64::from(self.cfg.tick_rate_hz.max(1));
            // Device seconds unwrapped across tick wrap.
            if secs < self.load_cell_secs_base_last {
                self.load_cell_secs_base +=
                    4_294_967_296.0 / f64::from(self.cfg.tick_rate_hz.max(1));
            }
            self.load_cell_secs_base_last = secs;
            let cfg = l.load_cell_config(0);
            let generation = cfg.map_or(0, |c| c.1);
            for (_, reading) in c.advance(self.load_cell_secs_base + secs, cfg) {
                l.load_cell_sample(0, generation, now, reading);
            }
        }
        // The accelerometer task (thread mode, outside `handle`).
        if let Some(a) = &hooks.accel
            && let Ok(mut a) = a.lock()
        {
            accel_task(
                l,
                hal,
                out,
                &mut a,
                &mut self.accel_run,
                &mut self.accel_poll,
            );
        }
        // Replies the request hook loses (each the first message with its
        // request's header).
        if !self.lose_replies.is_empty() {
            let lose = &mut self.lose_replies;
            out.0.retain(|m| {
                let h = kiseki_proto::split(m).ok().map(|(h, _)| h);
                match lose.iter().position(|l| Some(*l) == h) {
                    Some(k) => {
                        lose.remove(k);
                        false
                    }
                    None => true,
                }
            });
        }
        if hooks.lose_credits.load(Ordering::Relaxed) {
            use kiseki_proto::{CreditTopic, TopicId, split};
            out.0
                .retain(|m| split(m).map_or(true, |(h, _)| h.key != CreditTopic::TOPIC_ID));
        }
        if hooks.mute.load(Ordering::Relaxed) {
            out.0.clear();
            self.can_path.clear();
            self.backlog.clear();
        }
        match self.cfg.tx {
            None => {
                for m in out.0.drain(..) {
                    send(&m)?;
                }
                self.drain_backlog();
            }
            Some(t) if t.can_bit_rate > 0 => {
                // The CAN path: the head datagram leaves once its frames'
                // time has passed; time with nothing queued is not banked.
                let now = self.hal.clock.now();
                self.tx_credit = self
                    .tx_credit
                    .saturating_add(u64::from(now.wrapping_sub(self.tx_last)));
                self.tx_last = now;
                let rate = self.cfg.tick_rate_hz;
                loop {
                    // The CAN path takes datagrams out of the queue as soon
                    // as it has room for them (D2 of the ksk-qrcv delta
                    // review: the firmware holds two outside the queue).
                    while self.can_path.len() < CAN_PATH_HELD && !self.out.0.is_empty() {
                        self.can_path.push_back(self.out.0.remove(0));
                    }
                    let Some(m) = self.can_path.front() else {
                        break;
                    };
                    let cost = t.can_ticks(m.len(), rate);
                    if self.tx_credit < cost {
                        break;
                    }
                    self.tx_credit -= cost;
                    if let Some(m) = self.can_path.pop_front() {
                        send(&m)?;
                    }
                }
                if self.can_path.is_empty() {
                    self.tx_credit = 0;
                }
                self.drain_backlog();
            }
            Some(t) => {
                // `per_tick` datagrams per motion tick of device time
                // (services also run on deliveries, between ticks).
                let mt = self.cfg.motion_tick_ticks.max(1);
                let ticks = self.hal.clock.now().wrapping_sub(self.tx_last) / mt;
                self.tx_last = self.tx_last.wrapping_add(ticks.wrapping_mul(mt));
                let n = (ticks as usize).saturating_mul(t.per_tick).min(out.0.len());
                for m in self.out.0.drain(..n) {
                    send(&m)?;
                }
                // The receive loop resumes once a slot is free.
                self.drain_backlog();
            }
        }
        Ok(())
    }

    fn rebooting(&self) -> bool {
        self.l.bootloader_pending()
    }
}

impl<const M: usize, const Q: usize> CoreN<M, Q> {
    /// The receive loop may take the next request: M and H took in what
    /// L forwarded (`LinkCtx::ready`) and, with backpressure, a transmit
    /// slot is free.
    fn room(&self) -> bool {
        self.l.ready()
            && !(self.cfg.tx.is_some_and(|t| t.backpressure) && self.out.0.len() >= self.out.2)
    }

    /// [`SimHandle::hook_requests`]: `false` when the request is not
    /// handled (lost, or answered by the hook).
    fn request_hook(&mut self, msg: &[u8]) -> bool {
        let Ok((h, body)) = kiseki_proto::split(msg) else {
            return true;
        };
        let fate = match self.hooks.requests.lock() {
            Ok(mut g) => g.as_mut().map_or(RequestFate::Pass, |f| f(h.key, body)),
            Err(_) => RequestFate::Pass,
        };
        match fate {
            RequestFate::Pass => true,
            RequestFate::Lose => false,
            RequestFate::LoseReply => {
                self.lose_replies.push(h);
                true
            }
            RequestFate::Answer(b) => {
                let mut m = vec![0u8; 8 + b.len()];
                if let Some(n) = h.write_to_slice(&mut m) {
                    m.truncate(n);
                    m.extend_from_slice(&b);
                    self.out.0.push(m);
                }
                false
            }
        }
    }

    fn handle_now(&mut self, msg: &[u8]) {
        let now = self.hal.clock.now();
        self.l.handle(&mut self.hal, msg, now, &mut self.out);
        // Thread mode goes on to the transmit path (fault records, H's
        // messages) after the request, as the firmware's link task does.
        self.l.pump(&mut self.out);
        self.hooks
            .host_alive
            .store(self.l.host_active(), Ordering::Relaxed);
    }

    /// Requests that waited, while the receive loop may take them.
    fn drain_backlog(&mut self) {
        while !self.backlog.is_empty() {
            if !self.l.ready() {
                self.l.pump(&mut self.out);
            }
            if !self.room() {
                break;
            }
            let Some(m) = self.backlog.pop_front() else {
                break;
            };
            self.handle_now(&m);
        }
    }
}

/// The accelerometer task, as the firmware's will run it: a configuration
/// job on the bus; while the stream runs, the FIFO emptied at every new run
/// and then read every `poll_samples` nominal periods, each entry pushed
/// with its read tick and the entries left; an overflow or a bus error
/// reported.
fn accel_task<const M: usize, const Q: usize>(
    l: &mut SimL<M, Q>,
    hal: &mut SimHal,
    out: &mut VecOut,
    a: &mut SimAccel,
    seen: &mut Option<u32>,
    next_poll: &mut Tick,
) {
    let world = hal.clock.world_now();
    if let Some(job) = l.take_accel_job(hal) {
        let r = a.configure(job.cfg, world);
        l.finish_accel_job(hal, r, out);
    }
    let Some(run) = l.accel_run(hal, 0) else {
        *seen = None;
        return;
    };
    let now = hal.clock.now();
    let poll_ticks = (f64::from(a.spec.poll_samples.max(1)) * hal.tick_rate
        / f64::from(run.cfg.rate.hz().max(1)))
    .round() as u32;
    if *seen != Some(run.run) {
        *seen = Some(run.run);
        a.start_run(world);
        *next_poll = now.wrapping_add(poll_ticks);
        return;
    }
    if kiseki_proto::tick_diff(now, *next_poll) < 0 || a.stall_until.is_some_and(|t| world < t) {
        return;
    }
    *next_poll = now.wrapping_add(poll_ticks);
    match a.poll(world) {
        Ok((entries, overflow)) => {
            if overflow {
                l.accel_event(hal, 0, kiseki_proto::AccelStatus::Overflow);
            }
            let read = (a.spec.read_us * 1e-6 * hal.tick_rate).round() as u32;
            let first = now.wrapping_add((a.spec.count_us * 1e-6 * hal.tick_rate).round() as u32);
            for (i, (raw, left)) in entries.into_iter().enumerate() {
                let t = first.wrapping_add(read.wrapping_mul(i as u32));
                l.accel_push(hal, 0, t, left, raw);
            }
        }
        Err(_) => l.accel_event(hal, 0, kiseki_proto::AccelStatus::Bus),
    }
}

/// One motion tick of [`SimSchedule::Interleaved`]: M runs on time; L's
/// requests land before M, between M and H, or after H (each once L is
/// ready for it, as the firmware's receive loop); H's chores and L's
/// transmit work run late by up to `max_lag` ticks, in order.
fn interleaved_tick<const M: usize, const Q: usize>(
    m: &mut SimM<M, Q>,
    l: &mut SimL<M, Q>,
    hal: &mut SimHal,
    out: &mut VecOut,
    i: &mut Interleave,
) {
    let at = i.next() % 3;
    let handle = |l: &mut SimL<M, Q>, hal: &mut SimHal, out: &mut VecOut, i: &mut Interleave| {
        while !i.inbox.is_empty() && l.ready() {
            let msg = i.inbox.remove(0);
            let now = hal.clock.now();
            l.handle(hal, &msg, now, out);
        }
    };
    if at == 0 {
        handle(l, hal, out, i);
    }
    let now = m.fast_path(hal);
    if at == 1 {
        handle(l, hal, out, i);
    }
    let c = m.next_chore();
    i.chores.push((c, now));
    if i.h_late == 0 {
        for (c, t) in i.chores.drain(..) {
            m.chore(hal, c, t);
            if c == kiseki_fw_core::Chore::EddyProbeFlush {
                l.flush_eddy_probe_batches(t, out);
                l.flush_load_cell_batches(t, out);
                if hal.accels > 0 {
                    l.flush_accel_batches(hal, t, out);
                }
            }
        }
        i.h_late = i.lag();
    } else {
        i.h_late -= 1;
    }
    if at == 2 {
        handle(l, hal, out, i);
    }
    if i.l_late == 0 {
        l.pump(out);
        i.l_late = i.lag();
    } else {
        i.l_late -= 1;
    }
}

fn run_with<L: BlockingLink>(
    mut link: L,
    cfg: SimConfig,
    outputs: Arc<Mutex<SimOutputs>>,
    stop: &AtomicBool,
    hooks: Hooks,
) -> Result<(), SimError>
where
    L::Error: std::fmt::Debug,
{
    let remake = (cfg.clone(), outputs.clone(), hooks.clone(), link.mtu());
    let mt = cfg.motion_tick_ticks.max(1);
    let mut core = make_core(cfg, outputs, hooks, link.mtu());
    let mut buf = vec![0u8; link.mtu()];
    // Device tick of the last service (`None`: none yet, or the clock was
    // frozen).
    let mut last: Option<Tick> = None;
    while !stop.load(Ordering::Relaxed) {
        if remake.2.reboot.swap(false, Ordering::Relaxed) {
            let (c, o, h, mtu) = remake.clone();
            core = make_core(c, o, h, mtu);
        }
        let msg = match link.recv_timeout(&mut buf, Duration::from_micros(20)) {
            Ok(m) => m,
            Err(e) => return Err(SimError::Link(format!("{e:?}"))),
        };
        // Missed motion ticks first (the thread was starved), each at its
        // scheduled tick with the device clock held there, as the
        // virtual-time device runs every motion tick (K-793): a late pass
        // would hit the catch-up cap and leave the steps behind the clock
        // the inputs are read on. Then the datagram, at real time (the
        // firmware's interrupt runs its due ticks before the thread code
        // goes on), and the ordinary service at real time.
        if let Some(l) = last
            && catch_up(core.as_mut(), l, mt, &mut |m| {
                link.send(m).map_err(|e| format!("{e:?}"))
            })?
        {
            break;
        }
        if let Some(n) = msg {
            core.handle(buf.get(..n).unwrap_or(&[]));
        }
        let (now, frozen) = core.clock_now();
        core.service(&mut |m| link.send(m).map_err(|e| format!("{e:?}")))
            .map_err(SimError::Link)?;
        last = (!frozen).then_some(now);
        if core.rebooting() {
            // "Reset into the bootloader": the device leaves the link.
            break;
        }
    }
    Ok(())
}

/// Most missed motion ticks [`catch_up`] runs in one go (a bounded loop:
/// 0.2 s at the default 50 us motion tick); a longer gap is left to the
/// device's own bounded catch-up.
const CATCH_UP_TICKS: u32 = 4_000;

/// Run the motion ticks due after `last` and before now, each with the
/// device clock held at its scheduled tick (`last + k * mt`). Not while
/// the clock is frozen ([`SimHandle::freeze_clock`]: it jumps when let go,
/// a stalled timer, not a starved thread), checked again after every tick
/// since a test may freeze it during the pass. `true`: the device is
/// rebooting.
fn catch_up(
    core: &mut dyn Core,
    last: Tick,
    mt: u32,
    send: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<bool, SimError> {
    let (now, frozen) = core.clock_now();
    if frozen {
        return Ok(false);
    }
    let mut t = last.wrapping_add(mt);
    let mut n = 0;
    while kiseki_proto::tick_diff(now, t) > 0 && n < CATCH_UP_TICKS {
        core.hold_clock(Some(t));
        let r = core.service(send);
        core.hold_clock(None);
        r.map_err(SimError::Link)?;
        if core.rebooting() {
            return Ok(true);
        }
        if core.clock_now().1 {
            break;
        }
        t = t.wrapping_add(mt);
        n += 1;
    }
    Ok(false)
}

struct Parts {
    handle: SimHandle,
    hooks: Hooks,
    stop: Arc<AtomicBool>,
}

fn parts(cfg: &SimConfig, time: &kiseki_time::Clock) -> Parts {
    let stop = Arc::new(AtomicBool::new(false));
    let outputs = Arc::new(Mutex::new(SimOutputs::new(cfg.resources.motors.len())));
    let clock = SimClock::new(cfg, time);
    let halt = Arc::new(AtomicBool::new(false));
    let reboot = Arc::new(AtomicBool::new(false));
    let mute = Arc::new(AtomicBool::new(false));
    let lose_credits = Arc::new(AtomicBool::new(false));
    let disconnect = Arc::new(AtomicBool::new(false));
    let overrun = Arc::new(AtomicBool::new(false));
    let injected = Injected::default();
    let requests = RequestHooks::default();
    let inputs = new_inputs(&cfg.resources);
    let tmc = new_tmc(&cfg.resources);
    let thermal = Arc::new(Mutex::new(SimThermal::new(cfg.thermal.clone())));
    let eddy_probe = new_eddy_probe(cfg);
    let load_cell = new_load_cell(cfg);
    let accel = new_accel(cfg);
    let dma: Arc<DmaSwitches> = Arc::default();
    let starve: Arc<AtomicU64> = Arc::default();
    let rotors = RotorView::new(cfg, &clock, &outputs, &tmc);
    let hooks = Hooks {
        halt: halt.clone(),
        rotors: rotors.clone(),
        reboot: reboot.clone(),
        mute: mute.clone(),
        lose_credits: lose_credits.clone(),
        disconnect: disconnect.clone(),
        overrun: overrun.clone(),
        injected: injected.clone(),
        requests: requests.clone(),
        clock: clock.clone(),
        inputs: inputs.clone(),
        tmc: tmc.clone(),
        host_alive: Arc::default(),
        identity: Arc::default(),
        thermal: thermal.clone(),
        eddy_probe: eddy_probe.clone(),
        load_cell: load_cell.clone(),
        accel: accel.clone(),
        dma: dma.clone(),
        starve: starve.clone(),
    };
    Parts {
        handle: SimHandle {
            stop: stop.clone(),
            halt,
            reboot,
            mute,
            lose_credits,
            disconnect,
            overrun,
            injected,
            requests,
            clock,
            outputs,
            inputs,
            tmc,
            thermal,
            eddy_probe,
            load_cell,
            accel,
            rotors,
            dma,
            starve,
            join: None,
            ended: Arc::default(),
        },
        hooks,
        stop,
    }
}

/// Spawn the simulator on its own thread (real time, or a participant of
/// the link's virtual world; for virtual time prefer [`spawn_virtual`]).
#[allow(clippy::panic)]
pub fn spawn<L>(link: L, cfg: SimConfig) -> SimHandle
where
    L: BlockingLink + Send + 'static,
    L::Error: std::fmt::Debug,
{
    let time = link.clock();
    let Parts {
        mut handle,
        hooks,
        stop,
    } = parts(&cfg, &time);
    let o2 = handle.outputs.clone();
    let join = time
        .spawn("kiseki-sim", move || run_with(link, cfg, o2, &stop, hooks))
        .unwrap_or_else(|e| panic!("cannot spawn the simulator thread: {e}"));
    handle.join = Some(join);
    handle
}

fn can_link<IO>(
    io: IO,
    cfg: &SimConfig,
    hooks: &Hooks,
    time: &kiseki_time::Clock,
) -> can::CanDeviceLink<IO>
where
    IO: kiseki_link::mem::BlockingCanIo,
    IO::Error: std::fmt::Debug,
{
    let key = cfg.discovery_key.unwrap_or_else(|| {
        kiseki_proto::identity::discovery_key(&cfg.unique_id, &cfg.reported_device_id())
    });
    // Per boot random, as firmware takes it from entropy (seeded in a
    // virtual world).
    let nonce = cfg.nonce.unwrap_or_else(|| time.random_u64() as u32);
    can::CanDeviceLink::new(
        io,
        key,
        nonce,
        can::DeviceState {
            forgotten: hooks.disconnect.clone(),
            host_alive: hooks.host_alive.clone(),
            identity: hooks.identity.clone(),
        },
        time.clone(),
    )
}

/// Spawn a simulated CAN device on its own thread on frame I/O `io` (a
/// bus endpoint or SocketCAN), real time: it boots unassigned and answers
/// discovery (key from [`SimConfig::unique_id`] and
/// [`SimConfig::device_id`]); a reset or forget is a host disconnect.
#[allow(clippy::panic)]
pub fn spawn_can<IO>(io: IO, cfg: SimConfig) -> SimHandle
where
    IO: kiseki_link::mem::BlockingCanIo + Send + 'static,
    IO::Error: std::fmt::Debug,
{
    let time = kiseki_time::Clock::real();
    let Parts {
        mut handle,
        hooks,
        stop,
    } = parts(&cfg, &time);
    let link = can_link(io, &cfg, &hooks, &time);
    let o2 = handle.outputs.clone();
    let join = time
        .spawn("kiseki-sim-can", move || {
            run_with(link, cfg, o2, &stop, hooks)
        })
        .unwrap_or_else(|e| panic!("cannot spawn the simulator thread: {e}"));
    handle.join = Some(join);
    handle
}

/// [`spawn_can`] on an endpoint of a virtual-time bus
/// (`kiseki_link::membus::MemCanBus` in a world): the device is an event
/// handler of `clock`'s world, like [`spawn_virtual`]. With a real clock
/// it falls back to [`spawn_can`].
pub fn spawn_can_virtual<IO>(io: IO, clock: &kiseki_time::Clock, cfg: SimConfig) -> SimHandle
where
    IO: kiseki_link::mem::BlockingCanIo + kiseki_link::vlink::VirtualIo + Send + 'static,
    IO::Error: std::fmt::Debug,
{
    if !clock.is_virtual() {
        return spawn_can(io, cfg);
    }
    // The link is built with the device's own hooks, so a reset reaches it.
    spawn_virtual_with(cfg, clock, |cfg, hooks, time| {
        can_link(io, cfg, hooks, time)
    })
}

/// A device driven by virtual-time events instead of a thread.
struct Virt<L> {
    core: Box<dyn Core>,
    /// What a fresh core is built from ([`SimHandle::reboot`]).
    remake: (SimConfig, Arc<Mutex<SimOutputs>>, Hooks, usize),
    link: L,
    buf: Vec<u8>,
    /// Device ticks since boot of the next motion-tick poll.
    next: u64,
    origin_ns: u64,
    rate: f64,
    mt: u64,
    stop: Arc<AtomicBool>,
    ended: Arc<Mutex<Option<String>>>,
}

impl<L: BlockingLink> Virt<L>
where
    L::Error: std::fmt::Debug,
{
    /// Handle every datagram that arrived, then service the device.
    /// `false`: the device ended (stop or link failure).
    fn run(&mut self) -> bool {
        if self.stop.load(Ordering::Relaxed) {
            return self.end(None);
        }
        if self.remake.2.reboot.swap(false, Ordering::Relaxed) {
            let (c, o, h, mtu) = self.remake.clone();
            self.core = make_core(c, o, h, mtu);
        }
        loop {
            match kiseki_link::Link::try_recv(&mut self.link, &mut self.buf) {
                Ok(Some(n)) => {
                    let m = self.buf.get(..n).unwrap_or(&[]);
                    self.core.handle(m);
                }
                Ok(None) => break,
                Err(e) => return self.end(Some(format!("{e:?}"))),
            }
        }
        let link = &mut self.link;
        let r = self
            .core
            .service(&mut |m| kiseki_link::Link::send(link, m).map_err(|e| format!("{e:?}")));
        match r {
            // "Reset into the bootloader": a clean end (as a stop), the
            // link is dropped with the device.
            Ok(()) if self.core.rebooting() => self.end(None),
            Ok(()) => true,
            Err(e) => self.end(Some(e)),
        }
    }

    fn end(&mut self, why: Option<String>) -> bool {
        if let Ok(mut e) = self.ended.lock()
            && e.is_none()
        {
            *e = Some(why.unwrap_or_default());
        }
        false
    }

    /// Virtual time (ns) at which the device clock reaches `ticks` since
    /// boot: the first nanosecond whose truncated tick count is there.
    fn ns_of_ticks(&self, ticks: u64) -> u64 {
        let mut t = self.origin_ns + ((ticks as f64) * 1e9 / self.rate).ceil() as u64;
        while (((t - self.origin_ns) as f64 * 1e-9 * self.rate) as u64) < ticks {
            t += 1;
        }
        t
    }
}

/// Spawn the simulator in `link`'s virtual-time world: no thread. The
/// device runs `MotionCtx::tick` at every motion tick of its own (drifting)
/// clock, as the firmware's motion-tick interrupt does, and handles each
/// datagram the moment it is delivered. Ends (and closes its link) when
/// stopped or when the link fails.
pub fn spawn_virtual<L>(link: L, cfg: SimConfig) -> SimHandle
where
    L: BlockingLink + kiseki_link::vlink::VirtualIo + Send + 'static,
    L::Error: std::fmt::Debug,
{
    let time = link.clock();
    if !time.is_virtual() {
        return spawn(link, cfg);
    }
    spawn_virtual_with(cfg, &time, |_, _, _| link)
}

/// [`spawn_virtual`] with the link built from the device's config and
/// hooks (`clock` must be virtual).
fn spawn_virtual_with<L>(
    cfg: SimConfig,
    clock: &kiseki_time::Clock,
    make: impl FnOnce(&SimConfig, &Hooks, &kiseki_time::Clock) -> L,
) -> SimHandle
where
    L: BlockingLink + kiseki_link::vlink::VirtualIo + Send + 'static,
    L::Error: std::fmt::Debug,
{
    let time = clock.clone();
    let Some(world) = time.world().cloned() else {
        // Callers check; a handle without a device is all that is left.
        return parts(&cfg, &time).handle;
    };
    let Parts {
        mut handle,
        hooks,
        stop,
    } = parts(&cfg, &time);
    let link = make(&cfg, &hooks, &time);
    let mtu = kiseki_link::Link::mtu(&link);
    let mt = u64::from(cfg.motion_tick_ticks.max(1));
    let rate = handle.clock.true_rate().max(1.0);
    let ended: Arc<Mutex<Option<String>>> = Arc::default();
    handle.ended = ended.clone();
    let origin_ns = world.ns_of(handle.clock.origin);
    let remake = (cfg.clone(), handle.outputs.clone(), hooks.clone(), mtu);
    let core = make_core(cfg, handle.outputs.clone(), hooks, mtu);
    let v = Arc::new(Mutex::new(Virt {
        core,
        remake,
        link,
        buf: vec![0; mtu],
        next: mt,
        origin_ns,
        rate,
        mt,
        stop,
        ended,
    }));
    // Datagrams are handled when they arrive.
    let weak = Arc::downgrade(&v);
    let hook: kiseki_link::vlink::DeliveryHook = Arc::new(move || {
        if let Some(v) = weak.upgrade()
            && let Ok(mut d) = v.lock()
            && d.core_alive()
        {
            d.run();
        }
    });
    if let Ok(d) = v.lock() {
        kiseki_link::vlink::VirtualIo::set_delivery_hook(&d.link, hook);
    }
    schedule_poll(world, v, None);
    handle
}

impl<L> Virt<L> {
    fn core_alive(&self) -> bool {
        self.ended.lock().map(|e| e.is_none()).unwrap_or(false)
    }
}

/// Poll at the device's next motion tick, then schedule the one after.
fn schedule_poll<L>(world: Arc<kiseki_time::World>, v: Arc<Mutex<Virt<L>>>, at: Option<u64>)
where
    L: BlockingLink + Send + 'static,
    L::Error: std::fmt::Debug,
{
    let at = match at {
        Some(a) => a,
        None => match v.lock() {
            Ok(d) => d.ns_of_ticks(d.next),
            Err(_) => return,
        },
    };
    let w2 = world.clone();
    world.schedule(at, move || {
        let next = {
            let Ok(mut d) = v.lock() else { return };
            if !d.core_alive() || !d.run() {
                // Ended: drop the device and its link (the host sees the
                // link close).
                drop(d);
                drop(v);
                return;
            }
            d.next += d.mt;
            d.ns_of_ticks(d.next)
        };
        schedule_poll(w2, v, Some(next));
    });
}

/// A simulated device behind a pty: the device side runs the stream framing
/// (`kiseki_link::serial`) on the pty master; a client opens [`PtySim::path`]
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
        kiseki_link::serial::SerialLink::new(master).map_err(|e| SimError::Link(e.to_string()))?;
    Ok(PtySim {
        handle: spawn(link, cfg),
        path,
        _slave: slave,
    })
}

#[cfg(test)]
mod tests_motor_groups;

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn virtual_stop_waits_for_the_device_to_end() {
        let c = kiseki_time::World::new(1);
        let w = c.world().cloned().unwrap();
        let (a, b) = kiseki_link::vlink::link_pair(&c, 255, 1);
        let h = spawn_virtual(b, SimConfig::default());
        c.sleep(std::time::Duration::from_millis(1));
        assert!(w.pending_events() > 0);
        let t0 = c.now();
        h.stop().unwrap();
        // Ended at its next motion tick; nothing of it is left queued.
        assert!(c.now() - t0 < std::time::Duration::from_millis(1));
        assert_eq!(w.pending_events(), 0);
        drop(a);
    }

    #[test]
    fn world_is_freed_when_its_creator_ends() {
        let weak = std::thread::spawn(|| {
            let c = kiseki_time::World::new(1);
            let (a, b) = kiseki_link::vlink::link_pair(&c, 255, 1);
            // Running device: its next poll is queued in the world and
            // holds the world through its link (dropping the handle only
            // asks it to stop at that poll, which never runs).
            let _h = spawn_virtual(b, SimConfig::default());
            c.sleep(std::time::Duration::from_millis(1));
            drop(a);
            std::sync::Arc::downgrade(c.world().unwrap())
        })
        .join()
        .unwrap();
        assert!(weak.upgrade().is_none(), "world leaked");
    }

    #[test]
    fn freeze_is_idempotent() {
        let (a, _b) = kiseki_link::mem::link_pair(255);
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

    /// The firmware keeps `led`s for status patterns: a board-derived
    /// simulated device has no toggle pins, like a firmware image built
    /// without `spare-pins`.
    #[test]
    fn board_leds_are_not_host_pins() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
        );
        let b = kiseki_board::Board::load(p).unwrap();
        let r = SimResources::from_board(&b).unwrap();
        assert_eq!(r.pins, 0);
        assert_eq!(r.motors.len(), 4);
    }

    /// The simulated device takes the firmware's burst step limit of its
    /// board: SKR 12 with its four motors (24 with three), EBB36 and the
    /// Zero tool stand-in 40 (one motor), Octopus H723 16 (four STEP ports,
    /// estimate), the Zero main stand-in H723 20 (one port, estimate); the
    /// simulator-only seven-motor G0 board has its STEP pins on three
    /// ports (the firmware's limit for all seven is 0, a build it
    /// refuses): the simulator keeps its default. And its motion tick: G0
    /// 10 kHz, H7 20 kHz.
    /// Precise-dma pins on more ports than the pacer has requests, or a
    /// motion tick too long for the ring: refused at spawn, never a silent
    /// burst device (review finding 6).
    #[test]
    fn precise_dma_refuses_what_does_not_fit() {
        let mk = |ports: &[char], motion_tick_ticks: u32| {
            let mut c = SimConfig {
                step_output: SimStepOutput::PreciseDma(SimDmaSpec::H7),
                motion_tick_ticks,
                ..SimConfig::default()
            };
            c.resources.motors = vec![None; ports.len()];
            c.resources.step_pins = ports
                .iter()
                .map(|p| SimMotorPins {
                    step: (*p, 1, false),
                    dir: (*p, 2),
                })
                .collect();
            c
        };
        assert!(check_step_output(&mk(&['A', 'B', 'C', 'D', 'E'], 500)).is_ok());
        let six = check_step_output(&mk(&['A', 'B', 'C', 'D', 'E', 'F'], 500));
        assert!(six.unwrap_err().contains("5 ports"));
        assert!(check_step_output(&mk(&['A'], 1000)).is_err());
        // Burst output needs none of it.
        let mut burst = mk(&['A', 'B', 'C', 'D', 'E', 'F'], 500);
        burst.step_output = SimStepOutput::Burst;
        assert!(check_step_output(&burst).is_ok());
    }

    #[test]
    fn firmware_step_limit_per_board() {
        let lim = |file: &str, unused: u8| {
            let p = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            firmware_step_limit(&d, unused, SimStepOutput::Burst, StepEdges::Rising)
        };
        // Precise-dma: the H7 boards only, the cost model (25 up to seven
        // motors, 21 for eight) lowered to the reversal rule: 21 when a
        // driven motor has DIR on another port than STEP, else 24.
        let dma = |file: &str, unused: u8| {
            let p = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            firmware_step_limit(
                &d,
                unused,
                SimStepOutput::PreciseDma(SimDmaSpec::H7),
                StepEdges::Rising,
            )
        };
        assert_eq!(dma("configs/boards/sovol-zero-main.board.kdl", 0), Some(21));
        // RP2040: burst only, the cap, 40, for the SKR Pico
        // whatever the driven motors; the Eddy USB (no motor) 0; a
        // precise output asked for runs as burst.
        let pico = "configs/boards/btt-skr-pico-v1.0.board.kdl";
        assert_eq!(lim(pico, 0), Some(40));
        assert_eq!(lim(pico, 0b1110), Some(40));
        // A precise-pio printer runs burst-shaped here: its firmware
        // limit must be burst's lowered to its cap, or the simulator would
        // advertise another limit than the device.
        for m in 1..=4 {
            assert_eq!(
                kiseki_fw_support::step::rp2040_pio_max_steps_per_tick(m),
                kiseki_fw_support::step::rp2040_max_steps_per_tick(m, StepEdges::Rising)
                    .min(kiseki_fw_support::step::PIO_STEP_CAP),
            );
        }
        assert_eq!(dma(pico, 0), None);
        // A motor group on the SKR Pico: burst's table (the simulator's,
        // for both RP2040 outputs), lowered to its cap, equals the
        // precise-pio image's (`pio_group::pio_grouping_limits`) for every
        // grouping.
        {
            let p = format!("{}/../../{pico}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            for (groups, unused) in [
                ([0b1100u8, 0, 0, 0], 0u8),
                ([0b0011, 0b1100, 0, 0], 0),
                ([0b0110, 0, 0, 0], 0b1001),
                ([0b1111, 0, 0, 0], 0),
            ] {
                let t = firmware_grouping_limits(
                    &d,
                    unused,
                    SimStepOutput::Burst,
                    StepEdges::Rising,
                    groups,
                )
                .unwrap();
                let driven = 0b1111 & !unused;
                assert_eq!(
                    t.map(|n| n.min(PIO_STEP_CAP)),
                    kiseki_fw_support::pio_group::pio_grouping_limits(driven, &groups),
                    "{groups:?}"
                );
                assert_eq!(t[0], 40);
            }
        }
        assert_eq!(lim("configs/boards/btt-eddy-usb.board.kdl", 0), Some(0));
        {
            let p = format!("{}/../../{pico}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            for o in [
                SimStepOutput::PreciseDma(SimDmaSpec::H7),
                SimStepOutput::PreciseRing(SimTimedSpec::G0),
            ] {
                assert!(matches!(firmware_step_output(&d, o), SimStepOutput::Burst));
            }
            assert_eq!(firmware_rp_ticks(&d), Some((1_000_000, 100)));
        }
        // Precise-ring: the G0 boards only, `step_event_ring::g0_ring` for
        // the driven motors.
        let ring = |file: &str, unused: u8| {
            let p = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            let o = SimStepOutput::PreciseRing(SimTimedSpec::G0);
            (
                firmware_step_limit(&d, unused, o, StepEdges::Rising),
                firmware_step_output(&d, o),
            )
        };
        let skr = ring("configs/boards/btt-skr-mini-e3-v3.0.board.kdl", 0);
        assert_eq!(skr.0, Some(5));
        assert!(matches!(skr.1, SimStepOutput::PreciseRing(_)));
        // The H7: `step_event_ring::h7_ring`, the Zero's three motors on
        // three STEP ports 14, without X (two ports) 16 (hwtest 394 refit);
        // the H7 model.
        let zero = ring("configs/boards/sovol-zero-main.board.kdl", 0);
        assert_eq!(
            zero,
            (Some(14), SimStepOutput::PreciseRing(SimTimedSpec::H7))
        );
        let zero = ring("configs/boards/sovol-zero-main.board.kdl", 1);
        assert_eq!(zero.0, Some(16));
        assert_eq!(
            ring("configs/boards/btt-manta-m8p-v2.0.board.kdl", 0).0,
            Some(1)
        );
        // The F103: the SV08 toolhead's ring image fits (F1 model); the
        // Sovol Zero toolhead's does not (the link refuses it), so it runs
        // burst and has no ring limit.
        let sv08 = ring("configs/boards/sovol-sv08-toolhead.board.kdl", 0);
        assert_eq!(sv08.1, SimStepOutput::PreciseRing(SimTimedSpec::F1));
        assert!(sv08.0.is_some());
        assert_eq!(
            ring("configs/boards/sovol-zero-toolhead.board.kdl", 0),
            (None, SimStepOutput::Burst)
        );
        assert_eq!(
            dma("configs/boards/btt-octopus-v1.1-h723.board.kdl", 0),
            Some(21)
        );
        assert_eq!(
            dma(
                "configs/boards/btt-octopus-v1.1-h723.board.kdl",
                0b1111_0000
            ),
            Some(21)
        );
        // Only MOTOR0, 1, 4 and 6 (DIR on the STEP's port).
        assert_eq!(
            dma(
                "configs/boards/btt-octopus-v1.1-h723.board.kdl",
                0b1010_1100
            ),
            Some(24)
        );
        // Manta M8P V2.0: M6 (STEP PG9, DIR PD7) cross-port.
        assert_eq!(
            dma("configs/boards/btt-manta-m8p-v2.0.board.kdl", 0),
            Some(21)
        );
        assert_eq!(
            dma("configs/boards/btt-manta-m8p-v2.0.board.kdl", 1 << 5),
            Some(24)
        );
        // The Zero without X: 24.
        assert_eq!(dma("configs/boards/sovol-zero-main.board.kdl", 1), Some(24));
        assert_eq!(
            dma("configs/boards/btt-skr-mini-e3-v3.0.board.kdl", 0),
            None
        );
        assert_eq!(
            lim("configs/boards/btt-skr-mini-e3-v3.0.board.kdl", 0),
            Some(12)
        );
        assert_eq!(
            lim("configs/boards/btt-skr-mini-e3-v3.0.board.kdl", 0b1000),
            Some(24)
        );
        assert_eq!(lim("configs/boards/btt-ebb36-v1.2.board.kdl", 0), Some(40));
        assert_eq!(
            lim("configs/sim/sovol-zero-sim-tool.board.kdl", 0),
            Some(40)
        );
        assert_eq!(
            lim("configs/boards/btt-octopus-v1.1-h723.board.kdl", 0),
            Some(16)
        );
        assert_eq!(
            lim("configs/sim/sovol-zero-sim-main.board.kdl", 0),
            Some(20)
        );
        assert_eq!(lim("configs/sim/kiseki-sim-mainboard.board.kdl", 0), None);
        let mt = |file: &str| {
            let p = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
            let b = kiseki_board::Board::load(&p).unwrap();
            let d = b.resolve(&Default::default()).unwrap();
            firmware_burst_motion_tick_ticks(&d, 0)
        };
        assert_eq!(
            mt("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
            Some(1000)
        );
        assert_eq!(mt("configs/boards/btt-ebb36-v1.2.board.kdl"), Some(1000));
        assert_eq!(
            mt("configs/boards/btt-octopus-v1.1-h723.board.kdl"),
            Some(500)
        );
        assert_eq!(mt("configs/sim/kiseki-sim-mainboard.board.kdl"), None);
        // The STM32F103's burst tick is the G0's 10 kHz, the rate its
        // limit is modelled at (the SV08 main board's six motors: 2).
        assert_eq!(mt("configs/boards/sovol-sv08-main.board.kdl"), Some(1000));
        assert_eq!(lim("configs/boards/sovol-sv08-main.board.kdl", 0), Some(2));
        assert_eq!(
            mt("configs/boards/sovol-sv08-toolhead.board.kdl"),
            Some(1000)
        );
    }

    /// Send `kiseki/bootloader/enter` on `b` and check the reply.
    fn enter_bootloader(b: &mut impl BlockingLink<Error = impl std::fmt::Debug>) {
        use kiseki_proto::{
            BOOTLOADER_MAGIC, BootloaderEnter, BootloaderEnterEp, BootloaderKind, BootloaderResult,
            EndpointId,
        };
        let mut buf = [0u8; 64];
        let n = kiseki_proto::encode(
            &mut buf,
            BootloaderEnterEp::REQ_ID,
            7,
            &BootloaderEnter {
                magic: BOOTLOADER_MAGIC,
            },
        )
        .unwrap();
        b.send(&buf[..n]).unwrap();
        let mut rx = [0u8; 255];
        let n = b
            .recv_timeout(&mut rx, Duration::from_secs(5))
            .unwrap()
            .expect("reply");
        let (hdr, body) = kiseki_proto::split(&rx[..n]).unwrap();
        assert_eq!(hdr.key, BootloaderEnterEp::RESP_ID);
        let r: BootloaderResult = kiseki_proto::decode(body).unwrap();
        assert_eq!(r.unwrap().kind, BootloaderKind::Simulated);
    }

    /// `kiseki/bootloader/enter` on the event-driven virtual-time device:
    /// the reply arrives, then the device ends cleanly at once and its
    /// queued events are gone.
    #[test]
    fn bootloader_enter_virtual_device_goes_away() {
        let c = kiseki_time::World::new(3);
        let w = c.world().unwrap().clone();
        let (mut a, b) = kiseki_link::vlink::link_pair(&c, 255, 1);
        let h = spawn_virtual(b, SimConfig::default());
        enter_bootloader(&mut a);
        c.sleep(Duration::from_millis(1));
        assert!(h.is_finished(), "device still there");
        assert_eq!(w.pending_events(), 0);
        assert!(h.stop().is_ok());
    }

    /// The same on the real-time (thread) device: its loop ends and drops
    /// the link.
    #[test]
    fn bootloader_enter_thread_device_goes_away() {
        let (a, mut b) = kiseki_link::mem::link_pair(255);
        let h = spawn(a, SimConfig::default());
        enter_bootloader(&mut b);
        let t0 = Instant::now();
        while !h.is_finished() {
            assert!(t0.elapsed() < Duration::from_secs(5), "device still there");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(h.stop().is_ok());
    }
}
