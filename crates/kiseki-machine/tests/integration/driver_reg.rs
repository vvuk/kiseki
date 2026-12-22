// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver registers from outside, the simulated MSCNT, and the motors'
//! position references (`docs/host-architecture.md`, "Driver registers" and
//! "Motor references"), on the simulator in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_host::tmc5160::reg;
use kiseki_machine::offset::{MotorOffset, OffsetBounds};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use kiseki_sim::{InputFn, InputSource, SpiFault, TmcFault};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn ender() -> PrinterConfig {
    config("ender3-skr-mini-test-fixture.kdl")
}

/// The Sovol Zero on its simulation board: soldered TMC5160s on the belts.
fn zero() -> PrinterConfig {
    config("../sim/sovol-zero-sim.kdl")
}

/// Up, the drivers set up, the motors released.
fn released(cfg: &PrinterConfig, at: [f64; 3]) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, &sim_opts(at)).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    (m, sim)
}

/// A stepper with a TMC5160.
fn spi_stepper(cfg: &PrinterConfig) -> (usize, String) {
    let i = cfg
        .steppers
        .iter()
        .position(|s| {
            s.driver
                .as_ref()
                .is_some_and(|d| d.kind == kiseki_config::ModuleKind::Tmc5160)
        })
        .unwrap();
    (i, cfg.steppers[i].name.clone())
}

fn epochs(m: &Machine) -> Vec<u64> {
    let of = |v: Vec<MotorPosition>| v.iter().map(|p| p.reference_epoch).collect::<Vec<_>>();
    let e = of(m.status().motors);
    assert_eq!(e, of(m.position().motors));
    e
}

/// What one step up adds to MSCNT, from the config and the board file.
fn mscnt_step(cfg: &PrinterConfig, i: usize) -> i64 {
    let s = &cfg.steppers[i];
    let board = &cfg.devices[s.motor.device].board;
    let (_, port) = board
        .steppers()
        .find(|(r, _)| r.name == s.motor.name)
        .unwrap();
    let w = 256 / i64::from(s.microsteps);
    if port.dir.active_low { w } else { -w }
}

/// Every motor's MSCNT follows the steps on its pins: both chips, every
/// step output the configs use, both directions, cut moves included.
#[test]
fn mscnt_follows_the_steps_of_every_motor() {
    let ring = "trident-manta-ebb36-precise-ring.kdl";
    let mut all: Vec<_> = [
        "ender3-skr-mini-test-fixture.kdl",
        ring,
        "trident-manta-ebb36.kdl",
        "../sim/sovol-zero-sim.kdl",
        "../sim/cartesian-skr-pico-precise-pio.kdl",
    ]
    .map(|name| (name, config(name)))
    .into();
    // A group with a member that turns against its leader.
    let base = root().join("configs/printers/trident-manta-ebb36.kdl");
    let mut t = std::fs::read_to_string(base).unwrap();
    let at = t.find("stepper \"z-rear\" motor=").unwrap();
    let at = at + t[at..].find("invert-direction #false").unwrap();
    t.replace_range(at..at + 23, "invert-direction #true");
    let at = t.find("device \"main\"").unwrap();
    let at = at + t[at..].find('{').unwrap() + 1;
    t.insert_str(
        at,
        "\n    firmware {\n        step-output \"precise-ring\"\n    }\n",
    );
    all.push(("an inverted follower", config_text("mscnt-inverted", &t)));
    for (name, cfg) in all {
        let ring = name == ring || name.contains("follower");
        let so = kiseki_machine::sim::SimOptions {
            motor_groups: ring,
            ..sim_opts([80.0, 80.0, 20.0])
        };
        let (m, sim) = bring_up(&cfg, &so);
        let groups = m.motor_groups();
        assert!(!ring || groups.iter().any(|g| g.joined), "{groups:?}");
        let with_driver: Vec<usize> = (0..cfg.steppers.len())
            .filter(|&i| m.read_driver_register(&cfg.steppers[i].name, 0x6A).is_ok())
            .collect();
        assert!(with_driver.len() >= 3, "{name}: {with_driver:?}");
        let look = || -> Vec<(i64, i64)> {
            let pins = sim.motor_steps();
            with_driver
                .iter()
                .map(|&i| {
                    let r = m
                        .read_driver_register(&cfg.steppers[i].name, reg::MSCNT)
                        .unwrap();
                    (pins[i], i64::from(r.value))
                })
                .collect()
        };
        let check = |what: &str, a: &[(i64, i64)], b: &[(i64, i64)]| {
            for (k, &i) in with_driver.iter().enumerate() {
                let want = (a[k].1 + mscnt_step(&cfg, i) * (b[k].0 - a[k].0)).rem_euclid(1024);
                assert_eq!(b[k].1, want, "{name} {what}: {}", cfg.steppers[i].name);
            }
        };
        let start = look();
        for (axis, d) in [
            (Axis::X, 3.7),
            (Axis::X, -5.1),
            (Axis::Y, 7.3),
            (Axis::Z, 1.1),
        ] {
            let mut by = [None; 3];
            by[axis.index()] = Some(d);
            m.force_move(by, Some(5.0)).unwrap();
            check("moved", &start, &look());
        }
        assert_ne!(start, look(), "{name}");
        // Cut by a halt: the steps that reached the pins count.
        std::thread::scope(|s| {
            let c = m.clock().clone();
            let t = c
                .spawn_scoped(s, "halt", || {
                    m.clock().sleep(Duration::from_millis(400));
                    m.halt("test");
                })
                .unwrap();
            m.force_move([Some(20.0), None, None], Some(20.0))
                .unwrap_err();
            t.join().unwrap();
        });
        m.recover().unwrap();
        check("cut", &start, &look());
        drop(m);
        sim.stop();
    }
}

#[test]
fn a_register_is_read_only_at_rest_and_only_if_it_can_be() {
    let cfg = ender();
    let (m, sim) = released(&cfg, [100.0, 100.0, 10.0]);
    // The motors released, then enabled.
    let ioin = |m: &Machine| m.read_driver_register("stepper-x", 0x06).unwrap().value;
    assert_eq!(ioin(&m), 0x2100_0001);
    m.enable().unwrap();
    assert_eq!(ioin(&m), 0x2100_0000);
    let err = |s: &str, r: u8| match m.read_driver_register(s, r).unwrap_err() {
        MachineError::Refused(e) => e,
        e => panic!("{e}"),
    };
    assert!(err("stepper-x", 0x10).contains("0x10 of a TMC2209 cannot be read"));
    assert!(err("stepper-x", 0xEA).contains("cannot be read"));
    assert!(err("nobody", 0x6A).contains("no stepper `nobody`"));
    m.home(&[]).unwrap();
    m.queue_move([Some(60.0), None, None], None, 50.0).unwrap();
    assert!(err("stepper-x", 0x6A).contains("queued or running"));
    m.wait_idle().unwrap();
    let r = m.read_driver_register("stepper-x", 0x6A).unwrap();
    let at = &m.position().motors[0];
    assert_eq!(
        (r.usteps, r.reference_epoch),
        (at.usteps, at.reference_epoch)
    );
    // A chip that does not answer is an error and changes nothing.
    sim.device(0).tmc().lock().unwrap().chips[0].fault = TmcFault::NoReply;
    assert!(m.read_driver_register("stepper-x", 0x6A).is_err());
    assert_eq!(m.state(), State::Ready);
    sim.device(0).tmc().lock().unwrap().chips[0].fault = TmcFault::None;
    m.halt("test");
    assert!(matches!(
        m.read_driver_register("stepper-x", 0x6A),
        Err(MachineError::Faulted(_))
    ));
    drop(m);
    sim.stop();
}

/// Every address of both chips: only the TMC5160's microstep table is
/// written, nothing else reaches a chip.
#[test]
fn only_the_microstep_table_is_written() {
    let cfg = zero();
    let (m, sim) = released(&cfg, [80.0, 80.0, 20.0]);
    let (i, name) = spi_stepper(&cfg);
    let uart = cfg
        .steppers
        .iter()
        .find(|s| {
            s.driver
                .as_ref()
                .is_some_and(|d| d.kind == kiseki_config::ModuleKind::Tmc2209)
        })
        .map(|s| s.name.clone());
    let tmc = sim.device(0).tmc();
    let slot = usize::from(cfg.steppers[i].motor.index);
    let writes = || {
        tmc.lock().unwrap().spi[slot]
            .as_ref()
            .unwrap()
            .log
            .iter()
            .filter(|(a, _)| a & 0x80 != 0)
            .map(|(a, _)| a & 0x7F)
            .collect::<Vec<_>>()
    };
    let before = writes().len();
    for r in 0..=255u8 {
        let ok = m.write_driver_register(&name, r, 0x0055_0000).is_ok();
        assert_eq!(ok, (0x60..=0x69).contains(&r), "{r:#x}");
        if let Some(u) = &uart {
            assert!(m.write_driver_register(u, r, 0).is_err(), "{u} {r:#x}");
        }
    }
    let mut sent = writes()[before..].to_vec();
    sent.dedup();
    assert_eq!(sent, (0x60..=0x69).collect::<Vec<u8>>());
    let e = m.write_driver_register(&name, reg::MSLUTSTART, 0x00F7_0100);
    assert!(e.unwrap_err().to_string().contains("only bits"));
    // The table is in the chip, the setup is what it was, and the motor
    // still counts as set up: it can be enabled and moved.
    m.write_driver_register(&name, reg::MSLUTSTART, 0x00F7_0000)
        .unwrap();
    m.enable().unwrap();
    m.force_move([Some(2.0), None, None], Some(10.0)).unwrap();
    assert_eq!(
        tmc.lock().unwrap().spi[slot].as_ref().unwrap().raw(0x69),
        0x00F7_0000
    );
    // Not with the motors enabled.
    let e = m.write_driver_register(&name, reg::MSLUT0, 1).unwrap_err();
    assert!(e.to_string().contains("release them first"), "{e}");
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn a_write_never_leaves_a_driver_wrongly_set_up() {
    let cfg = zero();
    let (m, sim) = released(&cfg, [80.0, 80.0, 20.0]);
    let (i, name) = spi_stepper(&cfg);
    let slot = usize::from(cfg.steppers[i].motor.index);
    let tmc = sim.device(0).tmc();
    // The chip lost its supply since the setup: it is not marked as set up
    // by the write.
    tmc.lock().unwrap().spi[slot]
        .as_mut()
        .unwrap()
        .power_cycle();
    let e = m.write_driver_register(&name, reg::MSLUT0, 1).unwrap_err();
    assert!(e.to_string().contains("reset since its setup"), "{e}");
    assert_eq!(m.state(), State::Configured);
    m.configure().unwrap();
    // A write corrupted on the wire: a fault, and the way back sets the
    // drivers up again before anything is energised.
    let set_fault = |f| tmc.lock().unwrap().spi[slot].as_mut().unwrap().fault = f;
    set_fault(SpiFault::CorruptWrites);
    let e = m.write_driver_register(&name, reg::MSLUT0, 1).unwrap_err();
    assert!(
        matches!(&e, MachineError::Faulted(t) if t.contains("0x60") && t.contains("supply off")),
        "{e}"
    );
    set_fault(SpiFault::None);
    assert_eq!(m.recover().unwrap(), State::Connected);
    assert!(m.enable().is_err());
    m.configure().unwrap();
    m.enable().unwrap();
    drop(m);
    sim.stop();
}

fn changes(m: &Machine) -> Vec<(MotorChange, Option<Axis>, Vec<String>)> {
    m.take_motor_events()
        .into_iter()
        .map(|e| {
            for mark in &e.motors {
                let known = e.change != MotorChange::Faulted;
                assert_eq!(mark.usteps.is_some(), known, "{e:?}");
            }
            let names = e.motors.into_iter().map(|m| m.stepper).collect();
            (e.change, e.axis, names)
        })
        .collect()
}

/// Each change of a reference gives its motors a new epoch and one event,
/// and nothing else does.
#[test]
fn every_lost_reference_has_a_new_epoch_and_one_event() {
    let cfg = ender();
    let (m, sim) = released(&cfg, [100.0, 100.0, 10.0]);
    let all: Vec<String> = cfg.steppers.iter().map(|s| s.name.clone()).collect();
    let only = |c, names: &[String]| vec![(c, None, names.to_vec())];
    let axis = |c, a, n: &str| vec![(c, Some(a), vec![n.to_string()])];
    let x = cfg.steppers.iter().position(|s| s.name == "stepper-x");
    let x = x.unwrap();
    let mut last = epochs(&m);
    // Which motors' epochs changed.
    let mut moved = |m: &Machine| -> Vec<bool> {
        let now = epochs(m);
        let r = now.iter().zip(&last).map(|(a, b)| a != b).collect();
        last = now;
        r
    };
    let just_x: Vec<bool> = (0..all.len()).map(|i| i == x).collect();
    let every = vec![true; all.len()];
    let none = vec![false; all.len()];
    assert_eq!(changes(&m), only(MotorChange::DriverSetup, &all));
    m.enable().unwrap();
    assert_eq!(moved(&m), every);
    assert_eq!(changes(&m), only(MotorChange::Enabled, &all));
    // Again, with every motor on: nothing is lost.
    m.enable().unwrap();
    assert_eq!((moved(&m), changes(&m)), (none.clone(), vec![]));
    // The first homing, and one of a homed axis.
    for _ in 0..2 {
        m.home(&[Axis::X]).unwrap();
        assert_eq!(moved(&m), just_x);
        let e = m.take_motor_events();
        assert_eq!(e.len(), 1);
        let mark = &e[0].motors[0];
        assert_eq!(
            (e[0].change, e[0].axis),
            (MotorChange::Homed, Some(Axis::X))
        );
        let at = &m.position().motors[x];
        assert_eq!(mark.usteps, Some(at.usteps));
        assert_eq!(mark.reference_epoch, at.reference_epoch);
    }
    // Moves change nothing.
    m.queue_move([Some(60.0), None, None], None, 50.0).unwrap();
    m.wait_idle().unwrap();
    assert_eq!((moved(&m), changes(&m)), (none.clone(), vec![]));
    // A driver powered up again: its own event, and its axis unhomed.
    m.set_tmc_field("stepper-x", TmcField::Toff, 0).unwrap();
    assert_eq!((moved(&m), changes(&m)), (none, vec![]));
    m.set_tmc_field("stepper-x", TmcField::Toff, 3).unwrap();
    assert_eq!(moved(&m), just_x);
    let mut want = only(MotorChange::DriverSetup, &["stepper-x".into()]);
    want.extend(axis(MotorChange::Unhomed, Axis::X, "stepper-x"));
    assert_eq!(changes(&m), want);
    m.home(&[Axis::X]).unwrap();
    moved(&m);
    changes(&m);
    m.disable().unwrap();
    assert_eq!(moved(&m), every);
    assert_eq!(changes(&m), only(MotorChange::Disabled, &all));
    m.enable().unwrap();
    m.home(&[Axis::X]).unwrap();
    moved(&m);
    changes(&m);
    m.halt("test");
    assert_eq!(moved(&m), every);
    assert_eq!(changes(&m), only(MotorChange::Faulted, &all));
    drop(m);
    sim.stop();
}

/// X and Y with switches that close at the axis end they home to, unless
/// `dead`: on the Ender 3 or on the Sovol Zero's CoreXY.
pub fn switches(cfg: &PrinterConfig, sim: &SimPrinter, dead: &Arc<[AtomicBool; 2]>, at: [f64; 3]) {
    for (k, a) in [Axis::X, Axis::Y].into_iter().enumerate() {
        let es = cfg.axis(a).endstop.as_ref().unwrap();
        let corexy = cfg.steppers[0].name != "stepper-x";
        // Millimetres of motor `i` since the start.
        let mm = |i: usize| {
            let (m, spm) = (&cfg.steppers[i].motor, spm_of(cfg, i));
            let (outs, i) = (sim.device(m.device).outputs_handle(), usize::from(m.index));
            move || outs.lock().unwrap().steps[i] as f64 / spm
        };
        let (one, two, own) = (mm(0), mm(1), mm(k));
        let (dead, high) = (dead.clone(), es.active_high);
        let level = move || {
            let hit = match (corexy, k) {
                (false, _) => at[k] + own() <= 0.0,
                (true, 0) => at[k] + (one() + two()) / 2.0 >= 152.0,
                (true, _) => at[k] + (one() - two()) / 2.0 >= 152.0,
            };
            (hit && !dead[k].load(Ordering::Relaxed)) == high
        };
        sim.device(es.device).set_input(
            usize::from(es.index),
            InputSource::Custom(InputFn(Arc::new(level))),
        );
    }
}

/// Run `op` with a halt `ms` after its start.
fn with_halt<T>(m: &Machine, ms: u64, op: impl FnOnce() -> T) -> T {
    std::thread::scope(|s| {
        let halt = || {
            m.clock().sleep(Duration::from_millis(ms));
            m.halt("test");
        };
        let t = m.clock().clone().spawn_scoped(s, "halt", halt).unwrap();
        let r = op();
        t.join().unwrap();
        r
    })
}

/// The whole list of what a homing that ends early gives, with no look at
/// the machine on the way.
#[test]
fn a_homing_that_fails_gives_one_event_for_each_change() {
    let cfg = ender();
    let at = [100.0, 100.0, 10.0];
    let dead: Arc<[AtomicBool; 2]> = Arc::default();
    let up = |k: Option<usize>| {
        let (m, sim) = released(&cfg, at);
        for (i, d) in dead.iter().enumerate() {
            d.store(k == Some(i), Ordering::Relaxed);
        }
        switches(&cfg, &sim, &dead, at);
        m.enable().unwrap();
        m.take_motor_events();
        (m, sim)
    };
    let list = |m: &Machine| -> Vec<_> {
        let e = m.take_motor_events().into_iter();
        e.map(|e| (e.change, e.axis, e.motors[0].usteps)).collect()
    };
    use MotorChange::{Faulted, Homed, Recovered, Unhomed};
    // X homes, Y's switch never closes: X is not homed any more either.
    let (m, sim) = up(Some(1));
    m.home(&[]).unwrap_err();
    let got = m.take_motor_events();
    let of = |e: &MotorEvent| (e.change, e.axis);
    assert_eq!(
        got.iter().map(of).collect::<Vec<_>>(),
        [
            (Homed, Some(Axis::X)),
            (Unhomed, Some(Axis::Y)),
            (Unhomed, Some(Axis::X))
        ]
    );
    let x = m.position().motors[0].reference_epoch;
    assert!(got[0].motors[0].reference_epoch < x);
    assert_eq!(got[2].motors[0].reference_epoch, x);
    // The same axis again, homed before and not: one event each time.
    dead[1].store(false, Ordering::Relaxed);
    m.home(&[Axis::X]).unwrap();
    dead[0].store(true, Ordering::Relaxed);
    m.home(&[Axis::X]).unwrap_err();
    m.home(&[Axis::X]).unwrap_err();
    let got: Vec<_> = m.take_motor_events().iter().map(of).collect();
    let x = Some(Axis::X);
    assert_eq!(got, [(Homed, x), (Unhomed, x), (Unhomed, x)]);
    drop(m);
    sim.stop();
    // Homed, then moved without its reference.
    let (m, sim) = up(None);
    m.home(&[Axis::X]).unwrap();
    m.force_move([Some(5.0), None, None], Some(5.0)).unwrap();
    let got = m.take_motor_events();
    assert_eq!(
        got.iter().map(of).collect::<Vec<_>>(),
        [(Homed, x), (Unhomed, x)]
    );
    assert_ne!(
        got[0].motors[0].reference_epoch,
        m.position().motors[0].reference_epoch
    );
    drop(m);
    sim.stop();
    // A halt before the first approach has ended, and after it.
    for ms in [500, 3000] {
        let (m, sim) = up(None);
        with_halt(&m, ms, || m.home(&[Axis::X])).unwrap_err();
        assert_eq!(list(&m), [(Faulted, None, None)], "{ms}");
        m.recover().unwrap();
        let pins = sim.motor_steps()[0];
        assert_eq!(list(&m), [(Recovered, None, Some(pins))], "{ms}");
        assert_eq!(m.position().motors[0].usteps, pins, "{ms}");
        drop(m);
        sim.stop();
    }
}

/// Enabled again with every motor on: nothing is lost, unless a driver lost
/// its supply since its setup or cannot say.
#[test]
fn an_enable_again_sees_a_driver_that_was_reset() {
    for (cfg, i) in [(ender(), 0), (zero(), spi_stepper(&zero()).0)] {
        let (m, sim) = bring_up(&cfg, &sim_opts([80.0, 80.0, 20.0]));
        let motor = &cfg.steppers[i].motor;
        let (tmc, slot) = (sim.device(motor.device).tmc(), usize::from(motor.index));
        let spi = tmc.lock().unwrap().spi[slot].is_some();
        m.take_motor_events();
        let again = |lost: bool, what: &str| {
            m.motor_offset_install(i, Arc::new(Still), &[]).unwrap();
            let before = epochs(&m);
            m.enable().unwrap();
            let e: Vec<_> = m.take_motor_events().iter().map(|e| e.change).collect();
            let want: &[_] = if lost { &[MotorChange::Enabled] } else { &[] };
            assert_eq!(e, want, "{what}");
            assert_eq!(epochs(&m) != before, lost, "{what}");
            let muted = m.motor_offset_status(i).unwrap().muted;
            assert_eq!(muted.is_some(), lost, "{what}");
        };
        again(false, "all on");
        // It does not answer.
        let silent = |on: bool| {
            let mut t = tmc.lock().unwrap();
            match t.spi[slot].as_mut() {
                Some(c) if on => c.fault = SpiFault::MisoLow,
                Some(c) => c.fault = SpiFault::None,
                None if on => t.chips[slot].fault = TmcFault::NoReply,
                None => t.chips[slot].fault = TmcFault::None,
            }
        };
        silent(true);
        again(true, "no answer");
        silent(false);
        again(false, "answers again");
        {
            let mut t = tmc.lock().unwrap();
            match t.spi[slot].as_mut() {
                Some(c) => c.power_cycle(),
                None => t.chips[slot].power_cycle(),
            }
        }
        again(true, if spi { "TMC5160 dip" } else { "TMC2209 dip" });
        drop(m);
        sim.stop();
    }
}

/// An offset of nothing.
struct Still;
impl MotorOffset for Still {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
        out.fill(0.0);
    }
}

/// Per motor and epoch: `usteps` less the true steps, and `mm` less what
/// `usteps` says.
type Relations = std::collections::HashMap<(usize, u64), (i64, i64)>;

/// Random sequences of everything that touches a reference, with a look at
/// the machine only after each. A `usteps` under one epoch always means one
/// place, on the pins and in mm; an axis that was homed under the
/// epoch still is; and a stage is muted exactly when the epoch is another.
#[test]
fn one_epoch_is_one_relation_whatever_happened() {
    sequences(&ender(), 0..8);
}

/// The same where each motor moves both axes.
#[test]
fn one_epoch_is_one_relation_on_a_corexy() {
    sequences(&zero(), 108..112);
}

fn sequences(cfg: &PrinterConfig, seeds: std::ops::Range<u64>) {
    let at = [100.0, 100.0, 10.0];
    let n = cfg.steppers.len();
    let one_axis = cfg.steppers[0].name == "stepper-x";
    let rounds = 7 * (seeds.end - seeds.start) as usize;
    let (mut looks, mut mutes, mut stale) = (0, 0, 0);
    let mut rel = Relations::new();
    let mut homed_under: std::collections::HashMap<(usize, u64), Axis> = Default::default();
    let mut above = 0;
    for seed in seeds {
        // A small generator: the same sequences in every run.
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rand = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 33) % n
        };
        let (sim, links) = SimPrinter::spawn(cfg, &sim_opts(at)).unwrap();
        let mo = MachineOptions {
            epochs_above: above,
            ..Default::default()
        };
        let m = Machine::start(cfg.clone(), links, mo).unwrap();
        let dead: Arc<[AtomicBool; 2]> = Arc::default();
        switches(cfg, &sim, &dead, at);
        m.enable().unwrap();
        let mut stage: [Option<u64>; 2] = [None; 2];
        for round in 0..7 {
            let mut did = Vec::new();
            // After a look at a faulted machine often a recover alone.
            let alone = matches!(m.state(), State::Faulted(_)) && rand(3) != 0;
            for _ in 0..if alone { 1 } else { 1 + rand(4) } {
                let op = match rand(12) {
                    _ if alone => 8,
                    // Every sequence starts with an axis homed and lost.
                    _ if round == 0 && did.is_empty() => 4,
                    op => op,
                };
                let axis = [Axis::X, Axis::Y][rand(2) as usize];
                let k = axis.index();
                let far = 4.0 + rand(20) as f64;
                let run = || -> Result<(), MachineError> {
                    match op {
                        0 | 1 => m.home(&[axis]).map(drop),
                        2 => m.home(&[Axis::X, Axis::Y]).map(drop),
                        3 => {
                            dead[k].store(true, Ordering::Relaxed);
                            let r = m.home(&[Axis::X, Axis::Y]).map(drop);
                            dead[k].store(false, Ordering::Relaxed);
                            r
                        }
                        4 => {
                            let mut by = [None; 3];
                            // Away from the end the axis homes to.
                            by[k] = Some(if one_axis { far } else { -far });
                            // Homed and lost again with no look between.
                            if round == 0 || far > 12.0 {
                                m.home(&[axis])?;
                            }
                            m.force_move(by, Some(20.0)).map(drop)
                        }
                        5 => m.disable(),
                        6 | 7 => m.enable(),
                        8 | 9 => m.recover().map(drop),
                        _ => {
                            let mut to = [None; 3];
                            to[k] = Some(20.0 + 3.0 * far);
                            m.queue_move(to, None, 40.0)?;
                            m.wait_idle()
                        }
                    }
                };
                // Refusals and failures are part of it.
                // Most of them within the operation.
                let halt = (!alone && rand(3) == 0).then(|| {
                    20 + rand(match op {
                        0..=3 => 6000,
                        4 => 100 * (far as u64 / 2),
                        _ => 1000,
                    })
                });
                let r = match halt {
                    Some(ms) => with_halt(&m, ms, run),
                    None => run(),
                };
                did.push(format!("{op} {axis} {halt:?} {}", r.is_ok()));
                if halt.is_some() && rand(2) != 0 {
                    m.recover().unwrap();
                    did.push("recover".into());
                }
            }
            let what = format!("seed {seed} round {round}: {did:?}");
            let p = m.position();
            let pins = sim.motor_steps();
            let faulted = matches!(m.state(), State::Faulted(_));
            looks += 1;
            // The case the epoch of a recover is for.
            stale +=
                usize::from(faulted && p.motors.iter().zip(&pins).any(|(q, p)| q.usteps != *p));
            for e in m.take_motor_events() {
                // An axis event is about a place the host knows: a homing
                // that a fault ended is no `unhomed` besides.
                let known = e.motors.iter().all(|m| m.usteps.is_some());
                assert!(e.axis.is_none() || known, "{e:?}: {what}");
                for mark in &e.motors {
                    let i = cfg.steppers.iter().position(|s| s.name == mark.stepper);
                    if e.change == MotorChange::Homed {
                        homed_under.insert((i.unwrap(), mark.reference_epoch), e.axis.unwrap());
                    }
                }
            }
            for (i, q) in p.motors.iter().enumerate() {
                let key = (i, q.reference_epoch);
                // Faulted, the machine still has the place from before: that
                // one must not be under the epoch of the place read later.
                let um = (q.mm - q.usteps as f64 / spm_of(cfg, i)) * 1000.0;
                let now = (q.usteps - pins[i], (um / 20.0).round() as i64);
                let was = *rel.entry(key).or_insert(now);
                assert_eq!(was, now, "{}: {what}", q.stepper);
                if i < 2 {
                    let homed = homed_under.get(&key);
                    // The axis homed last, where a motor moves two.
                    assert!(homed.is_none_or(|a| p.homed[a.index()]), "{i}: {what}");
                    assert!(!one_axis || homed.is_some() == p.homed[i], "{i}: {what}");
                    let muted = m.motor_offset_status(i).unwrap().muted.is_some();
                    if let Some(e) = stage[i] {
                        assert_eq!(muted, e != q.reference_epoch, "{i}: {what}");
                        mutes += usize::from(muted);
                    }
                    if m.state() == State::Ready && (stage[i].is_none() || muted) {
                        m.motor_offset_install(i, Arc::new(Still), &[]).unwrap();
                        stage[i] = Some(q.reference_epoch);
                    }
                }
            }
            above = above.max((0..n).map(|i| p.motors[i].reference_epoch).max().unwrap());
        }
        drop(m);
        sim.stop();
    }
    assert!(
        looks == rounds && mutes > rounds / 2 && stale > 1,
        "{looks} {mutes} {stale}"
    );
}

fn spm_of(cfg: &PrinterConfig, i: usize) -> f64 {
    let s = &cfg.steppers[i];
    s.steps_per_mm() * if s.invert { -1.0 } else { 1.0 }
}

/// With interpolation the chip's counter comes after the motion: the first
/// read already gives the place where the motor stands, or none.
#[test]
fn the_microstep_position_is_read_at_standstill() {
    for cfg in [ender(), zero()] {
        let (m, sim) = bring_up(&cfg, &sim_opts([80.0, 80.0, 20.0]));
        let name = cfg.steppers[0].name.clone();
        let read = || m.read_driver_register(&name, reg::MSCNT);
        m.force_move([Some(3.0), None, None], Some(20.0)).unwrap();
        let first = read().unwrap();
        m.clock().sleep(Duration::from_millis(200));
        assert_eq!(first, read().unwrap());
        // It never says so: no doubtful value, and other registers read on.
        let tmc = sim.device(cfg.steppers[0].motor.device).tmc();
        tmc.lock().unwrap().never_stands = true;
        let t0 = m.clock().now();
        let e = read().unwrap_err();
        assert!(e.to_string().contains("standstill"), "{e}");
        assert!(m.clock().elapsed(t0) < Duration::from_millis(500));
        assert!(m.read_driver_register(&name, reg::GSTAT).is_ok());
        // The wait leaves the machine to an emergency stop.
        std::thread::scope(|s| {
            let r = m.clock().clone().spawn_scoped(s, "read", read).unwrap();
            m.clock().sleep(Duration::from_millis(100));
            let t0 = m.clock().now();
            m.halt("test");
            let took = m.clock().elapsed(t0);
            assert!(took < Duration::from_millis(30), "{took:?}");
            assert!(r.join().unwrap().is_err());
        });
        drop(m);
        sim.stop();
    }
}

/// A stop in a write waits for one request, not for all of them.
#[test]
fn an_emergency_stop_waits_for_one_request_of_a_write() {
    let cfg = zero();
    let (i, name) = spi_stepper(&cfg);
    // Within each of the first requests, and none after the write is sent.
    for ms in [50, 350, 650, 950, 1250] {
        let (m, sim) = released(&cfg, [80.0, 80.0, 20.0]);
        let up = &sim.delay(cfg.steppers[i].motor.device).unwrap().1;
        up.set(Duration::from_millis(300));
        std::thread::scope(|s| {
            let write = || m.write_driver_register(&name, reg::MSLUT0, 1);
            let w = m.clock().clone().spawn_scoped(s, "write", write).unwrap();
            m.clock().sleep(Duration::from_millis(ms));
            let t0 = m.clock().now();
            m.halt("test");
            let took = m.clock().elapsed(t0);
            // One request, and the halt's own (200 ms each at most).
            let most = 310 + 200 * cfg.devices.len() as u64 + 300;
            assert!(took < Duration::from_millis(most), "{ms}: {took:?}");
            assert!(w.join().unwrap().is_err(), "{ms}");
        });
        assert!(matches!(m.state(), State::Faulted(_)));
        drop(m);
        sim.stop();
    }
}

/// A supply dip and a setup that fails part way: GSTAT is clear, the
/// registers are not, and a table write does not call that set up.
#[test]
fn a_write_never_marks_a_half_set_up_driver() {
    let cfg = zero();
    let (m, sim) = released(&cfg, [80.0, 80.0, 20.0]);
    let (i, name) = spi_stepper(&cfg);
    let slot = usize::from(cfg.steppers[i].motor.index);
    let tmc = sim.device(0).tmc();
    {
        let mut t = tmc.lock().unwrap();
        let c = t.spi[slot].as_mut().unwrap();
        c.power_cycle();
        c.fault = SpiFault::CorruptWriteOnly;
    }
    m.configure().unwrap_err();
    let raw = |r| tmc.lock().unwrap().spi[slot].as_ref().unwrap().raw(r);
    tmc.lock().unwrap().spi[slot].as_mut().unwrap().fault = SpiFault::None;
    assert_eq!(raw(reg::GSTAT), 0);
    let e = m.write_driver_register(&name, reg::MSLUT0, 1).unwrap_err();
    assert!(e.to_string().contains("not set up"), "{e}");
    assert_eq!(raw(reg::MSLUT0), 0);
    assert!(m.enable().is_err());
    drop(m);
    sim.stop();
}

/// The reply line held low: every register would read 0, and a written 0
/// would come back as sent.
#[test]
fn a_chip_that_does_not_answer_is_no_value_and_no_write() {
    let cfg = zero();
    let (m, sim) = released(&cfg, [80.0, 80.0, 20.0]);
    let (i, name) = spi_stepper(&cfg);
    let slot = usize::from(cfg.steppers[i].motor.index);
    let tmc = sim.device(0).tmc();
    tmc.lock().unwrap().spi[slot].as_mut().unwrap().fault = SpiFault::MisoLow;
    for r in [
        m.read_driver_register(&name, reg::MSCNT),
        m.read_driver_register(&name, reg::GCONF),
        m.write_driver_register(&name, reg::MSLUT0, 0),
    ] {
        let e = r.unwrap_err().to_string();
        assert!(e.contains("does not answer as a TMC5160"), "{e}");
    }
    assert_eq!(m.state(), State::Configured);
    drop(m);
    sim.stop();
}
