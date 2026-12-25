// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Heaters and fans through the whole stack on the simulator, in virtual
//! time: control, waits, calibration, fault injection with stated time
//! bounds, heaters off on machine faults, thermal control during homing.
//! `--nocapture` prints the numbers quoted in docs/thermal.md.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example, with `edit` applied to its text.
fn config(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("thermal-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    // What an earlier run of the test saved.
    let _ = std::fs::remove_file(dir.join("p.saved-data.kdl"));
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

const HOTEND: usize = 1; // board heater index of HE0 (HB is 0)
const HOTEND_PLANT: usize = 0; // first config heater

/// Sensor lags every detection / no-false-trip test runs at: the
/// simulator's default and a realistic thermistor (bead in a bore, or in
/// air when detached).
const LAGS: [f64; 2] = [2.0, 15.0];

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    up_lag(cfg, 2.0)
}

/// The printer with every plant's sensor lag set to `lag` s.
fn up_lag(cfg: &PrinterConfig, lag: f64) -> (Machine, SimPrinter) {
    use kiseki_thermal::plant::PlantParams;
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        start: Some([100.0, 100.0, 60.0]),
        plants: vec![
            (
                "hotend".into(),
                PlantParams {
                    sensor_tau: lag,
                    ..PlantParams::hotend()
                },
            ),
            (
                "bed".into(),
                PlantParams {
                    sensor_tau: lag,
                    ..PlantParams::bed()
                },
            ),
        ],
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    (m, sim)
}

fn temp(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .temp
        .unwrap()
}

/// Sample the hotend every 250 ms for `secs`: (max, min after `from` s).
fn watch(m: &Machine, secs: f64, from: f64) -> (f64, f64, f64) {
    let clk = m.clock().clone();
    let t0 = clk.now();
    let (mut max, mut lo, mut hi) = (f64::MIN, f64::MAX, f64::MIN);
    while clk.elapsed(t0).as_secs_f64() < secs {
        clk.sleep(Duration::from_millis(250));
        let t = temp(m, "hotend");
        max = max.max(t);
        if clk.elapsed(t0).as_secs_f64() >= from {
            lo = lo.min(t);
            hi = hi.max(t);
        }
    }
    (max, lo, hi)
}

fn faulted_within(m: &Machine, limit: Duration) -> (Duration, String) {
    let clk = m.clock().clone();
    let t0 = clk.now();
    loop {
        if let State::Faulted(r) = m.state() {
            return (clk.elapsed(t0), r);
        }
        assert!(clk.elapsed(t0) < limit, "no fault within {limit:?}");
        clk.sleep(Duration::from_millis(10));
    }
}

fn heater_on(sim: &SimPrinter, h: usize) -> bool {
    sim.device(0).thermal().lock().unwrap().heater_on[h]
}

#[test]
fn heats_waits_and_links_the_heatsink_fan() {
    let cfg = config("wait", |t| t);
    let (m, sim) = up(&cfg);
    let hs = |m: &Machine| {
        m.fans()
            .into_iter()
            .find(|f| f.name == "hotend-fan")
            .unwrap()
    };
    assert!(!hs(&m).forced);
    m.set_temperature("hotend", 200.0).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    assert!(
        m.set_temperature("hotend", 271.0).is_err(),
        "above max-target"
    );
    let s = m
        .wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    let truth = sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT].sensor;
    println!("hotend 200 °C reached in {s:.0} s (plant sensor {truth:.1} °C)");
    assert!((truth - 200.0).abs() < 4.0);
    assert!(hs(&m).forced);
    assert!(sim.device(0).thermal().lock().unwrap().pwm_on[1]);
    assert!(!m.can_extrude("bed").unwrap());
    assert!(m.can_extrude("hotend").unwrap());
    let b = m
        .wait_temperature("bed", TempWait::for_heater(true))
        .unwrap();
    println!("bed 60 °C reached {b:.0} s later");
    let st = m.status();
    assert_eq!(st.heaters.len(), 2);
    m.set_temperature("hotend", 0.0).unwrap();
    m.set_temperature("bed", 0.0).unwrap();
    let w = m.wait_temperature("hotend", TempWait::for_heater(false));
    assert!(w.is_err(), "no target to wait for");
    m.shutdown().unwrap();
}

#[test]
fn model_controller_on_the_machine() {
    // Bang-bang first.
    let cfg = config("bb", |t| t);
    let (m, _sim) = up(&cfg);
    m.set_temperature("hotend", 210.0).unwrap();
    let (bmax, blo, bhi) = watch(&m, 300.0, 200.0);
    m.shutdown().unwrap();
    // The model controller with the simulated plant's true parameters
    // (40 W, 15 J/K, 0.067 W/K: gain 597 °C, tau 224 s, 2 s sensor lag).
    let cfg = config("model", |t| {
        t.replace(
            "control \"bang-bang\" { hysteresis 2; }",
            "control \"model\" { gain 597; time-constant 224; dead-time 2; fan-loss 0.5; fan \"part\"; response 10; }",
        )
    });
    let (m, _sim) = up(&cfg);
    m.set_temperature("hotend", 210.0).unwrap();
    let (mmax, mlo, mhi) = watch(&m, 300.0, 200.0);
    // Part fan on: the model's fan term compensates.
    m.set_fan("part", 1.0).unwrap();
    let (_, flo, fhi) = watch(&m, 120.0, 0.0);
    println!(
        "machine hotend 210 °C: bang-bang max {bmax:.1}, band {blo:.1}..{bhi:.1}; model max {mmax:.1}, band {mlo:.2}..{mhi:.2}; part fan on: {flo:.2}..{fhi:.2}"
    );
    assert!(mmax < 212.0 && mhi - mlo < 1.0);
    assert!(bhi - blo > 3.0 * (mhi - mlo));
    assert!(flo > 208.5, "{flo}");
    m.shutdown().unwrap();
}

#[test]
fn calibration_identifies_the_hotend() {
    let cfg = config("calib", |t| t);
    let (m, _sim) = up(&cfg);
    // The fan's duty before the calibration is restored afterwards
    // (review finding 10).
    m.set_fan("part", 0.4).unwrap();
    let c = m.calibrate_heater("hotend", 220.0, Some("part")).unwrap();
    let part = m.fans().into_iter().find(|f| f.name == "part").unwrap();
    assert!((part.duty - 0.4).abs() < 1e-9, "{part:?}");
    println!(
        "calibration ({:.0} s, {} samples): {} (rms {:.3} °C/s)",
        c.seconds,
        c.samples,
        c.config_text(),
        c.rms
    );
    assert!((c.model.gain / 597.0 - 1.0).abs() < 0.05);
    assert!((c.model.time_constant / 224.0 - 1.0).abs() < 0.08);
    assert!((c.model.fan_loss - 0.5).abs() < 0.05);
    assert!(c.seconds < 600.0);
    assert!(m.temperatures()[0].target == 0.0);
    m.shutdown().unwrap();
}

/// The PID calibration on both heaters, through the machine and its
/// safety rules, and its result as the config takes it: almost no
/// overshoot, a close hold.
#[test]
fn pid_calibration_gives_a_config_that_holds() {
    let cfg = config("pid-calib", |t| t);
    let (m, _sim) = up(&cfg);
    let mut text = Vec::new();
    for (name, target) in [("hotend", 210.0), ("bed", 60.0)] {
        let mut lines = 0;
        let c = m
            .calibrate_heater_pid(name, target, &mut |_| lines += 1, &|| false)
            .unwrap();
        println!("{name}: {:?} in {:.0} s", c.relay, c.seconds);
        // The start and at least four cycles.
        assert!(lines >= 5, "{lines}");
        let h = m
            .temperatures()
            .into_iter()
            .find(|h| h.name == name)
            .unwrap();
        assert_eq!((h.target, h.control), (0.0, "pid"), "off, in force");
        text.push(kiseki_machine::pid_config_text(&c.relay.tyreus_luyben()));
    }
    m.shutdown().unwrap();

    let cfg = config("pid", |t| {
        t.replace("control \"bang-bang\" { hysteresis 2; }", &text[0])
            .replace("control \"bang-bang\" { hysteresis 1; }", &text[1])
    });
    let (m, _sim) = up(&cfg);
    assert!(m.temperatures().iter().all(|h| h.control == "pid"));
    m.set_temperature("hotend", 210.0).unwrap();
    let (max, lo, hi) = watch(&m, 300.0, 200.0);
    m.set_fan("part", 1.0).unwrap();
    let (_, flo, fhi) = watch(&m, 120.0, 0.0);
    println!(
        "machine hotend 210 °C, PID: max {max:.2}, band {lo:.2}..{hi:.2}; part fan on: {flo:.2}..{fhi:.2}"
    );
    assert!(max < 211.0, "{max}");
    assert!(lo > 209.0 && hi < 211.0, "{lo} {hi}");
    assert!(flo > 208.0, "{flo}");
    m.shutdown().unwrap();
}

/// A PID calibration ends as the model's does: refused above the cap,
/// aborted with the heater off, faulted by the safety rules when the
/// sensor falls off.
#[test]
fn pid_calibration_refuses_aborts_and_faults() {
    let cfg = config("pid-calib-ends", |t| t);
    let (m, sim) = up(&cfg);
    let run = |target, stop: &dyn Fn() -> bool| {
        m.calibrate_heater_pid("hotend", target, &mut |_| {}, stop)
            .map(|c| c.relay)
    };
    assert!(run(261.0, &|| false).is_err());
    let clk = m.clock().clone();
    let t0 = clk.now();
    let e = run(200.0, &|| clk.elapsed(t0) > Duration::from_secs(30)).unwrap_err();
    assert!(e.to_string().contains("aborted"), "{e}");
    clk.sleep(Duration::from_secs(1));
    let h = &m.temperatures()[0];
    assert_eq!((h.target, h.duty), (0.0, 0.0));
    assert!(!matches!(m.state(), State::Faulted(_)));
    // At temperature the sensor falls off: full power on a cooling
    // reading.
    let detached = std::cell::Cell::new(false);
    let e = run(200.0, &|| {
        if !detached.get() && temp(&m, "hotend") > 199.0 {
            detached.set(true);
            sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT].detached = true;
        }
        false
    })
    .unwrap_err();
    println!("sensor off: {e}");
    assert!(matches!(m.state(), State::Faulted(_)), "{e}");
    m.shutdown().unwrap();
}

/// The config again, as the next start loads it.
fn again(cfg: &PrinterConfig) -> PrinterConfig {
    PrinterConfig::load(
        &cfg.file,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap()
}

fn control_of(cfg: &PrinterConfig, heater: &str) -> kiseki_config::ControlConfig {
    let h = cfg.heaters.iter().find(|h| h.name == heater).unwrap();
    h.control.clone()
}

fn running(m: &Machine, heater: &str) -> &'static str {
    let t = m.temperatures();
    t.iter().find(|h| h.name == heater).unwrap().control
}

/// A model calibration saves its result and the heater runs with it at
/// once: from the still warm block it holds 200 °C as a model does, its
/// monitor quiet. The next start has the same control.
#[test]
fn a_calibrated_model_is_saved_and_in_force() {
    let cfg = config("saved-model", |t| t);
    let (m, _sim) = up(&cfg);
    let c = m.calibrate_heater("hotend", 220.0, Some("part")).unwrap();
    assert_eq!(c.saved.as_ref(), Ok(&cfg.saved_data));
    let text = std::fs::read_to_string(&cfg.saved_data).unwrap();
    assert!(
        text.ends_with(&format!(
            "\nheater \"hotend\" {{\n    depends-on heater \"hotend\"\n    depends-on fan \"part\"\n    {}\n}}\n",
            c.config_text()
        )),
        "{text}"
    );
    assert_eq!(
        (running(&m, "hotend"), running(&m, "bed")),
        ("model", "bang-bang")
    );
    let h = &m.temperatures()[0];
    assert_eq!(h.target, 0.0);
    let new = control_of(&m.config(), "hotend");
    assert!(matches!(new, kiseki_config::ControlConfig::Model { .. }));
    m.set_temperature("hotend", 200.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    let (_, lo, hi) = watch(&m, 200.0, 100.0);
    assert!(lo > 199.0 && hi < 201.0, "{lo} {hi}");
    // Its fan is compensated too.
    m.set_fan("part", 1.0).unwrap();
    let (_, lo, _) = watch(&m, 60.0, 0.0);
    assert!(lo > 198.5, "{lo}");
    m.shutdown().unwrap();

    let next = again(&cfg);
    assert_eq!(control_of(&next, "hotend"), new);
    let (m, _sim) = up(&next);
    assert_eq!(running(&m, "hotend"), "model");
    m.shutdown().unwrap();
}

/// The gains of a PID run: the standard ones are saved, the aggressive
/// ones and the standard ones again on request; refused while the heater
/// is on, and nothing changes when the file cannot be written.
#[test]
fn pid_gains_are_saved_and_switched() {
    let cfg = config("saved-pid", |t| t);
    let (m, _sim) = up(&cfg);
    let c = m
        .calibrate_heater_pid("hotend", 210.0, &mut |_| {}, &|| false)
        .unwrap();
    assert_eq!(c.saved.as_ref(), Ok(&cfg.saved_data));
    let (tl, zn) = (c.relay.tyreus_luyben(), c.relay.ziegler_nichols());
    let standard = control_of(&m.config(), "hotend");
    assert_eq!(control_of(&again(&cfg), "hotend"), standard);
    for (gains, other) in [(&zn, false), (&tl, true)] {
        m.save_heater_pid("hotend", gains).unwrap();
        let now = control_of(&m.config(), "hotend");
        assert_eq!(now == standard, other);
        assert_eq!(control_of(&again(&cfg), "hotend"), now);
        let text = std::fs::read_to_string(&cfg.saved_data).unwrap();
        assert!(text.contains(&kiseki_machine::pid_config_text(gains)));
        assert_eq!(text.matches("control").count(), 1, "{text}");
    }
    m.save_heater_pid("hotend", &zn).unwrap();
    m.set_temperature("hotend", 210.0).unwrap();
    let e = m.save_heater_pid("hotend", &tl).unwrap_err().to_string();
    assert!(e.contains("turn it off first"), "{e}");
    let (max, lo, hi) = watch(&m, 300.0, 200.0);
    println!("aggressive: max {max:.2}, band {lo:.2}..{hi:.2}");
    assert!(max < 214.0 && lo > 209.0 && hi < 211.0, "{max} {lo} {hi}");
    m.set_temperature("hotend", 0.0).unwrap();
    // Gains the config refuses.
    let weak = kiseki_machine::PidGains { kp: 0.01, ..tl };
    let e = m.save_heater_pid("hotend", &weak).unwrap_err().to_string();
    assert!(e.contains("max-power"), "{e}");
    let before = control_of(&m.config(), "hotend");
    std::fs::remove_file(&cfg.saved_data).unwrap();
    std::fs::create_dir(&cfg.saved_data).unwrap();
    assert!(m.save_heater_pid("hotend", &tl).is_err());
    std::fs::remove_dir(&cfg.saved_data).unwrap();
    assert_eq!(control_of(&m.config(), "hotend"), before);
    // The heater is free again.
    m.set_temperature("hotend", 30.0).unwrap();
    m.shutdown().unwrap();
}

/// A calibration that cannot save its result does not start; one whose
/// save fails at the end gives the result, says why, and leaves the
/// heater's control as it was.
#[test]
fn a_calibration_that_cannot_save_changes_nothing() {
    let cfg = config("saved-fails", |t| t);
    let (m, _sim) = up(&cfg);
    let old = control_of(&cfg, "hotend");
    std::fs::write(&cfg.saved_data, "heater \"hotend\" {").unwrap();
    for pid in [false, true] {
        let mut lines = 0;
        let mut progress = |_: &str| lines += 1;
        let e = if pid {
            m.calibrate_heater_pid("hotend", 200.0, &mut progress, &|| false)
                .map(|_| ())
        } else {
            m.calibrate_heater_with("hotend", 200.0, None, &mut progress, &|| false)
                .map(|_| ())
        }
        .unwrap_err()
        .to_string();
        assert!(e.contains("not valid KDL"), "{e}");
        assert_eq!(lines, 0, "nothing started");
    }
    m.clock().sleep(Duration::from_secs(5));
    assert!(temp(&m, "hotend") < 25.0, "nothing heated");
    std::fs::remove_file(&cfg.saved_data).unwrap();
    // The file's place is taken while it runs.
    let c = m
        .calibrate_heater_pid("hotend", 200.0, &mut |_| {}, &|| {
            let _ = std::fs::create_dir(&cfg.saved_data);
            false
        })
        .unwrap();
    let why = c.saved.unwrap_err();
    assert!(why.contains("cannot read the saved data"), "{why}");
    assert_eq!(running(&m, "hotend"), "bang-bang");
    assert_eq!(control_of(&m.config(), "hotend"), old);
    assert_eq!(m.temperatures()[0].target, 0.0);
    std::fs::remove_dir(&cfg.saved_data).unwrap();
    m.shutdown().unwrap();
}

/// An abort, a halt and a fault in a run, by either method, save nothing
/// and leave the control as it was.
#[test]
fn an_ended_calibration_saves_nothing() {
    for pid in [false, true] {
        let cfg = config(&format!("saved-ended-{pid}"), |t| t);
        let old = control_of(&cfg, "hotend");
        for end in ["abort", "halt", "sensor"] {
            let (m, sim) = up(&cfg);
            let clk = m.clock().clone();
            let t0 = clk.now();
            let done = std::cell::Cell::new(false);
            let stop = || {
                if !done.get() && clk.elapsed(t0) > Duration::from_secs(20) {
                    done.set(true);
                    match end {
                        "abort" => m.abort(),
                        "halt" => m.halt("test"),
                        _ => {
                            sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT].detached =
                                true;
                        }
                    }
                }
                false
            };
            let r = if pid {
                m.calibrate_heater_pid("hotend", 200.0, &mut |_| {}, &stop)
                    .map(|_| ())
            } else {
                m.calibrate_heater_with("hotend", 200.0, None, &mut |_| {}, &stop)
                    .map(|_| ())
            };
            println!("{end}: {}", r.unwrap_err());
            assert_eq!(matches!(m.state(), State::Faulted(_)), end != "abort");
            assert!(!cfg.saved_data.exists(), "{end}");
            assert_eq!(control_of(&m.config(), "hotend"), old);
            assert_eq!(running(&m, "hotend"), "bang-bang");
            clk.sleep(Duration::from_millis(2100));
            assert!(!heater_on(&sim, HOTEND), "{end}");
            let _ = m.shutdown();
        }
    }
}

/// A target queued before a calibration does not heat after it, whether it
/// comes due in the run (a 20 s dwell) or after it, and whether the run is
/// aborted, not saved or saved. One set after the run does.
#[test]
fn a_target_queued_before_a_calibration_does_not_outlive_it() {
    for (how, dwell) in [
        ("abort", 20),
        ("abort", 60),
        ("unsaved", 20),
        ("saved", 250),
    ] {
        let cfg = config(&format!("queued-{how}-{dwell}"), |t| t);
        let _ = std::fs::remove_dir(&cfg.saved_data);
        let (m, sim) = up(&cfg);
        m.enable().unwrap();
        m.queue_dwell(Duration::from_secs(dwell)).unwrap();
        m.queue_temperature("hotend", 180.0).unwrap();
        let clk = m.clock().clone();
        let t0 = clk.now();
        let r = m.calibrate_heater_pid("hotend", 200.0, &mut |_| {}, &|| {
            if how == "unsaved" {
                let _ = std::fs::create_dir(&cfg.saved_data);
            }
            how == "abort" && clk.elapsed(t0) > Duration::from_secs(40)
        });
        let ran = clk.elapsed(t0).as_secs();
        assert_eq!(ran > dwell, dwell == 20, "{how} {dwell}: ran {ran} s");
        match (how, r) {
            ("abort", Err(e)) => assert!(e.to_string().contains("the heater is off"), "{e}"),
            ("unsaved", Ok(c)) => assert!(c.saved.is_err()),
            ("saved", Ok(c)) => assert!(c.saved.is_ok()),
            (_, r) => panic!("{how}: {r:?}"),
        }
        assert_eq!(m.temperatures()[0].target, 0.0, "{how} {dwell}");
        clk.sleep(Duration::from_secs(3));
        // Past the point where the queued target comes due.
        while clk.elapsed(t0) < Duration::from_secs(dwell + 30) {
            assert_eq!(m.temperatures()[0].target, 0.0, "{how} {dwell}");
            assert!(!heater_on(&sim, HOTEND), "{how} {dwell}");
            clk.sleep(Duration::from_secs(1));
        }
        assert_eq!(m.state(), State::Ready);
        m.queue_temperature("hotend", 100.0).unwrap();
        clk.sleep(Duration::from_secs(5));
        assert_eq!(m.temperatures()[0].target, 100.0, "{how} {dwell}");
        m.shutdown().unwrap();
        let _ = std::fs::remove_dir(&cfg.saved_data);
    }
}

/// A fan whose name needs escapes in KDL is the fan of the saved model.
#[test]
fn a_model_is_saved_with_a_fan_name_that_needs_escapes() {
    let cfg = config("fan-name", |t| t.replace("\"part\"", r#""a\\b""#));
    let (m, _sim) = up(&cfg);
    let c = m.calibrate_heater("hotend", 220.0, Some("a\\b")).unwrap();
    assert_eq!(c.saved.as_ref(), Ok(&cfg.saved_data));
    assert!(
        c.config_text().contains(r#" fan "a\\b";"#),
        "{}",
        c.config_text()
    );
    assert_eq!(
        control_of(&again(&cfg), "hotend"),
        control_of(&m.config(), "hotend")
    );
    m.shutdown().unwrap();
}

/// A saved shaper is in force and is what the next start has; a write that
/// fails leaves the one before.
#[test]
fn a_saved_shaper_is_in_force_after_a_restart() {
    use kiseki_config::{Axis, ShaperConfig, ShaperKind};
    let cfg = config("saved-shaper", |t| t);
    let (m, _sim) = up(&cfg);
    let s = |frequency| ShaperConfig {
        kind: ShaperKind::Mzv,
        frequency,
        damping: 0.0812,
    };
    let file = m.save_input_shaper(Axis::X, &s(47.93)).unwrap();
    assert_eq!(file, cfg.saved_data);
    let now = m.shaping().x.unwrap();
    // As the config line has it.
    assert_eq!((now.frequency, now.damping), (47.9, 0.08));
    assert_eq!(m.config().axis(Axis::X).input_shaper, Some(now));
    assert_eq!(again(&cfg).axis(Axis::X).input_shaper, Some(now));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(m.save_input_shaper(Axis::X, &s(60.0)).is_err());
    std::fs::remove_dir(&file).unwrap();
    // The write itself fails: the temporary file's place is taken.
    let tmp = file.with_file_name("p.saved-data.kdl.tmp");
    std::fs::create_dir(&tmp).unwrap();
    let e = m.save_input_shaper(Axis::X, &s(60.0)).unwrap_err();
    std::fs::remove_dir(&tmp).unwrap();
    assert!(e.to_string().contains("the shaper is as before"), "{e}");
    assert_eq!(m.shaping().x, Some(now));
    assert_eq!(m.config().axis(Axis::X).input_shaper, Some(now));
    m.shutdown().unwrap();
}

/// Heat the hotend to 200 °C, then inject `f`; returns the time to the
/// machine fault and its reason, with the heater off afterwards.
fn inject(
    test: &str,
    lag: f64,
    f: impl Fn(&mut kiseki_sim::SimThermal),
) -> (Duration, String, f64) {
    let cfg = config(&format!("{test}-{lag}"), |t| t);
    let (m, sim) = up_lag(&cfg, lag);
    m.set_temperature("hotend", 200.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    f(&mut sim.device(0).thermal().lock().unwrap());
    let (dt, why) = faulted_within(&m, Duration::from_secs(120));
    // Heaters off: give the last command's deadline its 2 s.
    m.clock().sleep(Duration::from_millis(2100));
    let th = sim.device(0).thermal();
    let g = th.lock().unwrap();
    assert!(!g.heater_on[HOTEND], "{test}: heater still driven");
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    let block = g.plants[HOTEND_PLANT].block;
    (dt, why, block)
}

#[test]
fn fault_injection_ends_with_heaters_off() {
    for lag in LAGS {
        let (dt, why, _) = inject("open", lag, |t| {
            t.channel_fault[0] = Some(ChannelFault::Open)
        });
        println!("lag {lag}: sensor open: fault after {dt:?}: {why}");
        assert!(dt <= Duration::from_millis(600));
        assert!(
            why.contains("SensorRange") || why.contains("SensorJump"),
            "{why}"
        );

        let (dt, why, _) = inject("short", lag, |t| {
            t.channel_fault[0] = Some(ChannelFault::Short)
        });
        println!("lag {lag}: sensor short: fault after {dt:?}: {why}");
        assert!(dt <= Duration::from_millis(600));

        let (dt, why, block) = inject("detached", lag, |t| t.plants[HOTEND_PLANT].detached = true);
        println!(
            "lag {lag}: sensor detached at 200 °C: fault after {dt:?} (block {block:.0} °C): {why}"
        );
        assert!(dt <= Duration::from_secs(40));
        assert!(block < 275.0 + 10.0);

        let (dt, why, _) = inject("disconnected", lag, |t| t.disconnected[HOTEND] = true);
        println!("lag {lag}: heater disconnected: fault after {dt:?}: {why}");
        assert!(dt <= Duration::from_secs(60));

        let (dt, why, block) = inject("stuck", lag, |t| t.stuck_on[HOTEND] = true);
        println!(
            "lag {lag}: heater stuck on at 200 °C: fault after {dt:?} (block {block:.0} °C): {why}"
        );
        assert!(dt <= Duration::from_secs(60));
    }
}

#[test]
fn stuck_heater_without_target_trips_host_and_device() {
    for lag in LAGS {
        let cfg = config(&format!("stuck-cold-{lag}"), |t| t);
        let (m, sim) = up_lag(&cfg, lag);
        sim.device(0).thermal().lock().unwrap().stuck_on[HOTEND] = true;
        let (dt, why) = faulted_within(&m, Duration::from_secs(120));
        println!("stuck-on heater from cold: machine fault after {dt:?}: {why}");
        assert!(why.contains("stuck on"), "{why}");
        // The device's hot limit follows if it keeps heating, then the power
        // cut-off hook (the sim models a bound PS-ON relay).
        m.clock().sleep(Duration::from_secs(200));
        let th = sim.device(0).thermal();
        let g = th.lock().unwrap();
        println!(
            "  then: power cut {}, block {:.0} °C",
            g.power_cut, g.plants[HOTEND_PLANT].block
        );
        assert!(g.power_cut);
        assert!(g.plants[HOTEND_PLANT].block < 290.0);
    }
}

/// ksk-mxbp: a 20 min bed heat soak at 110 °C with the hotend off. The
/// hotend sits in air the bed warms: its plant's ambient follows the bed
/// (35 % of the bed's rise above 22 °C, about 53 °C at 110 °C), so the
/// idle hotend drifts up by some 30 °C, to about 52 °C, under the 75 °C
/// passive ceiling. That is no "stuck on" fault (the old rule, a rise of
/// 10 °C above the minimum anywhere, faulted it), and the real
/// short (the tests above) is still caught. One sensor lag: the drift is
/// minutes long, the lag seconds. On the slow list (15 s in the parallel
/// run).
#[test]
fn bed_heat_soak_does_not_fault_the_idle_hotend() {
    for lag in [LAGS[0]] {
        let cfg = config(&format!("soak-{lag}"), |t| t);
        let (m, sim) = up_lag(&cfg, lag);
        let th = sim.device(0).thermal();
        let clk = m.clock().clone();
        clk.sleep(Duration::from_secs(2));
        let start = temp(&m, "hotend");
        m.set_temperature("bed", 110.0).unwrap();
        let t0 = clk.now();
        let mut peak: f64 = start;
        while clk.elapsed(t0) < Duration::from_secs(20 * 60) {
            clk.sleep(Duration::from_secs(1));
            {
                let mut g = th.lock().unwrap();
                let bed = g.plants[1].sensor;
                g.plants[HOTEND_PLANT].p.ambient = 22.0 + 0.35 * (bed - 22.0);
            }
            peak = peak.max(temp(&m, "hotend"));
            assert!(
                !matches!(m.state(), State::Faulted(_)),
                "lag {lag}: {:?} after {:?}",
                m.state(),
                clk.elapsed(t0)
            );
        }
        let bed = temp(&m, "bed");
        println!(
            "lag {lag}: bed soak at {bed:.1} °C for 20 min: idle hotend {start:.1} -> {peak:.1} °C, no fault"
        );
        assert!((bed - 110.0).abs() < 3.0, "{bed}");
        assert!(
            peak - start > 20.0,
            "the hotend did warm: {start} -> {peak}"
        );
        m.shutdown().unwrap();
    }
}

#[test]
fn failed_fan_is_compensated_and_lost_link_stops_heating() {
    let cfg = config("fan-fail", |t| t);
    let (m, sim) = up(&cfg);
    sim.device(0).thermal().lock().unwrap().fan_failed[0] = true;
    m.set_fan("part", 1.0).unwrap();
    m.set_temperature("hotend", 200.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    // Not detectable without a tachometer; control still holds.
    assert!(matches!(m.state(), State::Configured));
    // The device vanishes: its deadline turns the heater off.
    let clk = m.clock().clone();
    sim.device(0).mute(true);
    let t0 = clk.now();
    while heater_on(&sim, HOTEND) || clk.elapsed(t0) < Duration::from_millis(50) {
        if clk.elapsed(t0) > Duration::from_secs(3) {
            panic!("heater still on 3 s after the host went silent");
        }
        clk.sleep(Duration::from_millis(5));
    }
    // It may have been in an off phase: wait out the deadline and check.
    clk.sleep(Duration::from_millis(2100));
    assert!(!heater_on(&sim, HOTEND));
    println!(
        "lost link: heater off by {:?} at the latest",
        clk.elapsed(t0)
    );
}

#[test]
fn machine_fault_turns_heaters_off_and_homing_keeps_control() {
    let cfg = config("homing", |t| t);
    let (m, sim) = up(&cfg);
    m.enable().unwrap();
    m.set_temperature("hotend", 200.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    // Z homes from 60 mm at 5 mm/s: a 12 s approach with the machine busy.
    let clk = m.clock().clone();
    let t0 = clk.now();
    m.home(&[]).unwrap();
    let busy = clk.elapsed(t0);
    let t = temp(&m, "hotend");
    println!("homing took {busy:?}; hotend {t:.1} °C after it");
    assert!(busy > Duration::from_secs(10));
    assert!((t - 200.0).abs() < 4.0);
    assert!(matches!(m.state(), State::Ready));
    // A host-side machine fault (an aborted move): heaters off.
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(200.0), None, None], 20.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(500));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    let (_, why) = faulted_within(&m, Duration::from_secs(5));
    println!("machine fault: {why}");
    clk.sleep(Duration::from_millis(2100));
    assert!(!heater_on(&sim, HOTEND));
    assert!(m.set_temperature("hotend", 200.0).is_err());
    m.recover().unwrap();
    m.set_temperature("hotend", 100.0).unwrap();
}

#[test]
fn heaters_stay_off_while_faulted_through_liveness_and_release() {
    let cfg = config("faulted-liveness", |t| t);
    let (m, sim) = up(&cfg);
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.set_temperature("hotend", 200.0).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    // Host-side machine fault: an aborted move.
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(200.0), None, None], 20.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    let (_, why) = faulted_within(&m, Duration::from_secs(5));
    println!("faulted: {why}");
    // Through the liveness service and past the 10 min faulted release of
    // the drivers: no heater output is ever on again, no device host-loss
    // fault (liveness keeps the devices alive).
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut on_after = None;
    while clk.elapsed(t0) < Duration::from_secs(660) {
        clk.sleep(Duration::from_millis(50));
        let g = sim.device(0).thermal();
        let g = g.lock().unwrap();
        if (g.heater_on[0] || g.heater_on[HOTEND]) && clk.elapsed(t0) > Duration::from_millis(5) {
            on_after.get_or_insert(clk.elapsed(t0));
        }
    }
    assert_eq!(on_after, None, "a heater came back on while Faulted");
    assert!(matches!(m.state(), State::Faulted(_)));
    let st = m.status();
    assert!(st.fault_released, "drivers released by the faulted release");
    let t = temp(&m, "hotend");
    println!("after 11 min Faulted: hotend {t:.0} °C, every heater off, drivers released");
    assert!(t < 120.0);
    assert!(
        m.temperatures()
            .iter()
            .all(|h| h.target == 0.0 && h.duty == 0.0)
    );
    // A heater command is refused until recover.
    assert!(m.set_temperature("hotend", 100.0).is_err());
}

#[test]
fn corexy_hotend_heats_on_the_simulated_can_toolhead() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/corexy-4z-ebb36.kdl"),
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(6)),
        can_bus: true,
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    assert!(sim.can_bus().is_some(), "toolhead on the simulated CAN bus");
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.set_fan("part", 0.5).unwrap();
    m.set_temperature("hotend", 200.0).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    let s = m
        .wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    m.wait_temperature("bed", TempWait::for_heater(true))
        .unwrap();
    let tool = cfg.device_index("tool").unwrap();
    let th = sim.device(tool).thermal();
    let g = th.lock().unwrap();
    println!(
        "CAN toolhead hotend at 200 °C after {s:.0} s (plant sensor {:.1} °C)",
        g.plants[0].sensor
    );
    assert!((g.plants[0].sensor - 200.0).abs() < 4.0);
    drop(g);
    m.shutdown().unwrap();
    m.clock().sleep(Duration::from_millis(50));
    assert!(!sim.device(tool).thermal().lock().unwrap().heater_on[0]);
}

/// The model block for the simulated hotend at sensor lag `lag`.
fn model_for(lag: f64) -> String {
    format!(
        "control \"model\" {{ gain 597; time-constant 224; dead-time {lag}; fan-loss 0.5; fan \"part\"; response {}; }}",
        (224.0f64 / 20.0).max(3.0 * lag)
    )
}

/// Heat `heater` to `target`, hold 60 s, detach its sensor; returns the
/// time to the machine fault, the reason, and the block maximum.
fn detach(test: &str, heater: &str, target: f64, model: bool, lag: f64) -> (Duration, String, f64) {
    let cfg = config(test, |t| {
        if model {
            t.replacen(
                "control \"bang-bang\" { hysteresis 2; }",
                &model_for(lag),
                1,
            )
        } else {
            t
        }
    });
    let (m, sim) = up_lag(&cfg, lag);
    let bed = heater == "bed";
    let plant = if bed { 1 } else { HOTEND_PLANT };
    m.set_temperature(heater, target).unwrap();
    m.wait_temperature(heater, TempWait::for_heater(bed))
        .unwrap();
    m.clock().sleep(Duration::from_secs(60));
    sim.device(0).thermal().lock().unwrap().plants[plant].detached = true;
    let clk = m.clock().clone();
    let t0 = clk.now();
    let mut max: f64 = 0.0;
    let mut fault = None;
    while clk.elapsed(t0) < Duration::from_secs(400) {
        clk.sleep(Duration::from_millis(50));
        max = max.max(sim.device(0).thermal().lock().unwrap().plants[plant].block);
        if fault.is_none()
            && let State::Faulted(r) = m.state()
        {
            fault = Some((clk.elapsed(t0), r));
        }
        // After the fault, follow the block until it cools.
        if let Some((t, _)) = &fault
            && clk.elapsed(t0) > *t + Duration::from_secs(60)
        {
            break;
        }
    }
    let (t, r) = fault.expect("no fault");
    (t, r, max)
}

#[test]
fn detachment_worst_cases() {
    let mut rows = Vec::new();
    for lag in LAGS {
        for (heater, target, model, limit) in [
            ("hotend", 200.0, false, 225.0),
            ("hotend", 260.0, false, 285.0),
            ("hotend", 260.0, true, 285.0),
            ("bed", 60.0, false, 68.0),
            ("bed", 110.0, false, 118.0),
        ] {
            let (t, why, max) = detach(
                &format!("detach-{heater}-{target}-{model}-{lag}"),
                heater,
                target,
                model,
                lag,
            );
            rows.push(format!(
            "lag {lag} {heater} target {target} ({}): fault after {:.1} s, block max {max:.1} °C: {why}",
            if model { "model" } else { "bang-bang" },
            t.as_secs_f64()
        ));
            rows.push(format!(
                "  limit {limit}: {}",
                if max <= limit { "ok" } else { "EXCEEDED" }
            ));
        }
    }
    for r in &rows {
        println!("detached: {r}");
    }
    assert!(!rows.iter().any(|r| r.contains("EXCEEDED")));
}

#[test]
fn sensor_reading_low_is_caught_by_the_model() {
    // The board's pull-up is 2130 Ω (1200 Ω) but the config (board file)
    // says 4700 Ω: the reading is too low at temperature, by 50 °C a
    // warning, by more a fault.
    for (lag, model, pullup) in [
        (2.0, true, 2130.0),
        (2.0, true, 1200.0),
        (2.0, false, 1200.0),
        (15.0, true, 2130.0),
        (15.0, true, 1200.0),
        (15.0, false, 1200.0),
    ] {
        let cfg = config(&format!("reads-low-{model}-{lag}-{pullup}"), |t| {
            if model {
                t.replacen(
                    "control \"bang-bang\" { hysteresis 2; }",
                    // Cold, 1200 Ω reads below 0 °C.
                    &format!("min-temp -40; {}", model_for(lag)),
                    1,
                )
            } else {
                t.replacen(
                    "control \"bang-bang\"",
                    "min-temp -40; control \"bang-bang\"",
                    1,
                )
            }
        });
        let (m, sim) = up_lag(&cfg, lag);
        sim.device(0).thermal().lock().unwrap().spec.channels[0]
            .divider
            .pullup = pullup;
        m.set_temperature("hotend", 200.0).unwrap();
        let clk = m.clock().clone();
        let t0 = clk.now();
        let mut max: f64 = 0.0;
        let mut fault = None;
        while clk.elapsed(t0) < Duration::from_secs(900) && fault.is_none() {
            clk.sleep(Duration::from_millis(100));
            max = max.max(sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT].block);
            if let State::Faulted(r) = m.state() {
                fault = Some((clk.elapsed(t0), r));
            }
        }
        println!(
            "reads low (lag {lag}, {pullup} Ω, {}): block max {max:.0} °C, {}",
            if model { "model" } else { "bang-bang" },
            fault
                .as_ref()
                .map_or("NO FAULT (residual)".into(), |(t, r)| format!(
                    "fault after {:.0} s: {r}",
                    t.as_secs_f64()
                ))
        );
        let warned = m
            .take_thermal_warnings()
            .iter()
            .filter(|w| w.contains("calibrated model"))
            .count();
        if model && pullup < 2000.0 {
            let (t, r) = fault.expect("model fault");
            // With the slow sensor the climb already gives it away.
            let rule = if lag > 10.0 {
                "model divergence"
            } else {
                "the calibrated model predicts"
            };
            assert!(r.contains(rule), "{r}");
            // The climb, 300 s of settling and one or two windows of 60 s.
            assert!(t < secs(630), "{t:?}");
        } else {
            assert!(fault.is_none(), "{fault:?}");
            assert_eq!(warned, usize::from(model));
        }
    }
}

#[test]
fn no_watchdog_refuses_bring_up_with_heaters_and_recover_rearms() {
    let cfg = config("no-wdg", |t| t);
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        watchdog: vec![false],
        ..SimOptions::default()
    };
    let (_sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let e = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap_err();
    let msg = e.to_string();
    println!("no watchdog: {msg}");
    assert!(
        msg.contains("watchdog #false") && !msg.contains("KISEKI_"),
        "{msg}"
    );
    // The build-time override: refused unless the device node accepts it,
    // then a warning.
    let so2 = SimOptions {
        clock: Some(kiseki_time::World::new(5)),
        watchdog: vec![false],
        heat_without_watchdog: vec![true],
        ..SimOptions::default()
    };
    let (_s2, links) = SimPrinter::spawn(&cfg, &so2).unwrap();
    let e = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap_err();
    assert!(e.to_string().contains("heat-without-watchdog #true"), "{e}");
    let cfg_ok = config("no-wdg-accepted", |t| {
        t.replacen(
            "jumper \"X-DIAG\" off",
            "jumper \"X-DIAG\" off\n    heat-without-watchdog #true",
            1,
        )
    });
    let (_s3, links) = SimPrinter::spawn(&cfg_ok, &so2).unwrap();
    let m2 = Machine::start(cfg_ok.clone(), links, MachineOptions::default()).unwrap();
    assert!(m2.thermal_notices()[0].contains("without a hardware watchdog"));
    m2.set_temperature("hotend", 50.0).unwrap();
    m2.shutdown().unwrap();
    // A thermal fault, then recover: heaters re-armed and usable.
    let (m, sim) = up(&cfg);
    m.set_temperature("hotend", 100.0).unwrap();
    m.clock().sleep(Duration::from_secs(10));
    sim.device(0).thermal().lock().unwrap().channel_fault[0] = Some(ChannelFault::Open);
    faulted_within(&m, Duration::from_secs(2));
    sim.device(0).thermal().lock().unwrap().channel_fault[0] = None;
    m.clock().sleep(Duration::from_secs(1));
    m.recover().unwrap();
    m.set_temperature("hotend", 100.0).unwrap();
    m.clock().sleep(Duration::from_secs(5));
    assert!(m.temperatures()[0].duty > 0.0, "re-armed after recover");
}

/// Audit finding 16: a target set whose re-arm (`configure_heater`) fails
/// leaves the target as it was: the caller gets the device error, the
/// heater is not left wanting heat it was never re-armed for, and no
/// later "disarmed by the device while heating" fault hides the link
/// error.
#[test]
fn failed_rearm_keeps_the_previous_target() {
    let cfg = config("failed-rearm", |t| t);
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    let hotend = |m: &Machine| m.temperatures()[0].target;
    clk.sleep(Duration::from_secs(1));
    // The device drops its heaters (a host disconnect) while none heats:
    // no fault, the next positive target must re-arm.
    sim.device(0).host_disconnect();
    clk.sleep(Duration::from_secs(2));
    println!("after the disconnect: {}", m.state());
    // The device stops answering: the re-arm times out.
    sim.device(0).mute(true);
    let e = m.set_temperature("hotend", 200.0).unwrap_err();
    sim.device(0).mute(false);
    println!("re-arm failed: {e}");
    assert!(matches!(e, MachineError::Device { .. }), "{e:?}");
    assert_eq!(hotend(&m), 0.0, "the target before the failed set stays");
    clk.sleep(Duration::from_secs(3));
    println!("later: {}", m.state());
    if let State::Faulted(r) = m.state() {
        assert!(!r.contains("disarmed by the device while heating"), "{r}");
    }
    m.shutdown().unwrap();
}

/// `max-target` is the cap (hotend 260, bed 110 in the example config),
/// with no relation to `max-temp` (275 / 120): equal is accepted.
#[test]
fn target_cap_is_max_target() {
    let cfg = config("max-target", |t| t);
    let (m, _sim) = up(&cfg);
    m.set_temperature("hotend", 260.0).unwrap();
    m.set_temperature("bed", 110.0).unwrap();
    assert!(m.set_temperature("hotend", 260.5).is_err());
    assert!(m.set_temperature("bed", 110.5).is_err());
    assert!(m.calibrate_heater("hotend", 261.0, None).is_err());
}

// ------------------------------------------ range waits and all heaters off

/// The shared heater-command fixture (`configs/sim/trident-chamber-heat.kdl`:
/// the Trident example plus `chamber_heat` on main:HE1/main:TH0), `edit`
/// applied to the loaded config, on the simulator in virtual time.
fn chamber(edit: impl Fn(&mut PrinterConfig)) -> (Machine, SimPrinter) {
    let mut cfg = PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    edit(&mut cfg);
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    (m, sim)
}

/// On the Manta (`main`, device 0): thermistor channels TB, TH0, TH1, TH2;
/// TH1 is the standalone `chamber` sensor.
const T1_CH: usize = 2;

fn heater(m: &Machine, name: &str) -> HeaterStatus {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
}

fn sensor(m: &Machine, name: &str) -> SensorStatus {
    m.sensors().into_iter().find(|s| s.name == name).unwrap()
}

fn targets(m: &Machine) -> Vec<f64> {
    m.temperatures().iter().map(|h| h.target).collect()
}

const S: fn(&str) -> TemperatureSource = |n| TemperatureSource::Sensor(n.into());
const H: fn(&str) -> TemperatureSource = |n| TemperatureSource::Heater(n.into());

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// Heat `chamber_heat` and wait on its own thermistor, then on the
/// independent standalone `chamber` sensor: virtual time passes in the
/// first, the second is in range at once; no target changes.
#[test]
fn range_wait_on_a_heater_and_on_a_standalone_sensor() {
    let (m, _sim) = chamber(|_| {});
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    m.set_temperature("chamber_heat", 45.0).unwrap();
    let before = targets(&m);
    let s = m
        .wait_temperature_range(H("chamber_heat"), 35.0, Some(46.0), secs(300))
        .unwrap();
    let t = heater(&m, "chamber_heat").temp.unwrap();
    println!("chamber_heat in 35..=46 after {s:.1} s (now {t:.1} °C)");
    assert!(s > 1.0, "virtual time passed while heating: {s}");
    assert!((35.0..=46.5).contains(&t), "{t}");
    assert_eq!(targets(&m), before, "a range wait sets no target");
    // The standalone sensor at ambient (~22 °C): in range at once.
    let c = sensor(&m, "chamber").temp.unwrap();
    assert!((c - 22.0).abs() < 1.5, "{c}");
    let s = m
        .wait_temperature_range(S("chamber"), 20.0, Some(30.0), secs(5))
        .unwrap();
    assert!(s < 0.05, "immediate: {s}");
    assert_eq!(targets(&m), before);
    // Without an upper bound.
    m.wait_temperature_range(S("chamber"), 0.0, None, secs(5))
        .unwrap();
    m.shutdown().unwrap();
}

/// The range is closed: a steady reading equal to both bounds satisfies
/// it; a minimum just above it does not (timeout, the last reading named).
#[test]
fn range_wait_is_inclusive_at_the_observed_endpoints() {
    let (m, _sim) = chamber(|_| {});
    m.clock().sleep(Duration::from_secs(1));
    let v = sensor(&m, "chamber").temp.unwrap();
    assert_eq!(v, sensor(&m, "chamber").temp.unwrap());
    m.wait_temperature_range(S("chamber"), v, Some(v), secs(2))
        .unwrap();
    m.wait_temperature_range(S("chamber"), v - 10.0, Some(v), secs(2))
        .unwrap();
    m.wait_temperature_range(S("chamber"), v, None, secs(2))
        .unwrap();
    let t0 = m.clock().now();
    let e = m
        .wait_temperature_range(S("chamber"), v + 1.0, None, Duration::from_millis(700))
        .unwrap_err()
        .to_string();
    let waited = m.clock().elapsed(t0);
    assert!(
        e.contains("sensor `chamber` did not read at least")
            && e.contains("within 0.7 s")
            && e.contains("last "),
        "{e}"
    );
    assert!(
        waited >= Duration::from_millis(700) && waited < Duration::from_millis(800),
        "{waited:?}"
    );
    let e = m
        .wait_temperature_range(
            S("chamber"),
            -40.0,
            Some(v - 1.0),
            Duration::from_millis(300),
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("to "), "{e}");
}

/// A heater with target 0 cooling down: a wait with only a maximum ends
/// once it reads below; its target stays 0.
#[test]
fn range_wait_for_a_heater_to_cool_with_zero_target() {
    let (m, _sim) = chamber(|_| {});
    m.set_temperature("chamber_heat", 70.0).unwrap();
    m.wait_temperature_range(H("chamber_heat"), 60.0, None, secs(300))
        .unwrap();
    m.set_temperature("chamber_heat", 0.0).unwrap();
    let s = m
        .wait_temperature_range(H("chamber_heat"), -273.0, Some(40.0), secs(1800))
        .unwrap();
    println!("chamber_heat cooled to 40 °C in {s:.0} s");
    assert!(heater(&m, "chamber_heat").temp.unwrap() <= 40.0);
    assert_eq!(heater(&m, "chamber_heat").target, 0.0);
}

/// Arguments are checked before anything starts; a source is looked up in
/// its own kind only, the error listing that kind.
#[test]
fn range_wait_arguments_and_wrong_kind_lookups() {
    let (m, _sim) = chamber(|_| {});
    let bad = |src, lo, hi, t| {
        m.wait_temperature_range(src, lo, hi, t)
            .unwrap_err()
            .to_string()
    };
    assert!(bad(S("chamber"), 30.0, Some(20.0), secs(1)).contains("above maximum"));
    assert!(bad(S("chamber"), f64::NAN, None, secs(1)).contains("finite"));
    assert!(bad(S("chamber"), 0.0, Some(f64::INFINITY), secs(1)).contains("finite"));
    assert!(bad(S("chamber"), 0.0, None, Duration::ZERO).contains("timeout"));
    assert!(bad(S("chamber"), 0.0, None, secs(1801)).contains("at most 1800 s"));
    m.wait_temperature_range(S("chamber"), 0.0, None, secs(1800))
        .unwrap();
    let e = bad(S("chamber_heat"), 0.0, None, secs(1));
    assert_eq!(e, "no sensor `chamber_heat` (sensors: chamber, bay)", "{e}");
    let e = bad(H("chamber"), 0.0, None, secs(1));
    assert_eq!(
        e, "no heater `chamber` (heaters: hotend, bed, chamber_heat)",
        "{e}"
    );
    let (m2, _sim2) = chamber(|c| {
        c.sensors.clear();
        c.fans.retain(|f| f.cool.is_none());
    });
    let e = m2
        .wait_temperature_range(S("chamber"), 0.0, None, secs(1))
        .unwrap_err()
        .to_string();
    assert!(e.ends_with("(sensors: none)"), "{e}");
}

/// A diagnosed standalone sensor fault ends a wait at once (no machine
/// fault). Waiting through no valid reading, and a stale one, is
/// `usable_readings_are_finite_and_fresh` (unit): in the simulator a
/// stalled heater thermistor faults its device and a silent device the
/// machine, so neither leaves a healthy machine without a reading.
#[test]
fn range_wait_sensor_fault_is_an_error_at_once() {
    let (m, sim) = chamber(|_| {});
    let th = sim.device(0).thermal();
    let clk = m.clock().clone();
    th.lock().unwrap().channel_fault[T1_CH] = Some(kiseki_sim::ChannelFault::Open);
    clk.sleep(Duration::from_secs(1));
    assert!(sensor(&m, "chamber").fault.is_some());
    let t0 = clk.now();
    let e = m
        .wait_temperature_range(S("chamber"), -300.0, None, secs(10))
        .unwrap_err()
        .to_string();
    assert!(clk.elapsed(t0) < Duration::from_millis(50));
    assert!(
        e.contains("temperature-sensor `chamber`: reads below"),
        "{e}"
    );
    assert!(
        matches!(m.state(), State::Configured),
        "a sensor fault is not a machine fault"
    );
    // A wait already running ends at the fault.
    th.lock().unwrap().channel_fault[T1_CH] = None;
    clk.sleep(Duration::from_secs(1));
    let r = std::thread::scope(|sc| {
        let h = clk
            .spawn_scoped(sc, "wait", || {
                m.wait_temperature_range(S("chamber"), 100.0, None, secs(10))
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        th.lock().unwrap().channel_fault[T1_CH] = Some(kiseki_sim::ChannelFault::Short);
        h.join().unwrap()
    });
    let e = r.unwrap_err().to_string();
    assert!(
        e.contains("temperature-sensor `chamber`: reads above"),
        "{e}"
    );
}

/// A device that stops reporting: no wait of either kind succeeds on its
/// last (in-range) reading; the machine faults (the device is lost) and
/// that is the error.
#[test]
fn range_wait_ignores_stale_readings() {
    let (m, sim) = chamber(|_| {});
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    sim.device(0).mute(true);
    clk.sleep(Duration::from_millis(1100));
    for src in [S("chamber"), H("chamber_heat")] {
        let r = m.wait_temperature_range(src.clone(), -300.0, None, Duration::from_millis(500));
        let e = r.unwrap_err().to_string();
        println!("{src:?}: {e}");
        assert!(e.contains("stopped answering"), "{e}");
    }
}

/// An abort before the first poll or during the wait ends it: an error,
/// every heater off, the flag cleared, no fault.
#[test]
fn range_wait_abort_before_and_after_the_first_poll() {
    let (m, _sim) = chamber(|_| {});
    let clk = m.clock().clone();
    m.set_temperature("chamber_heat", 40.0).unwrap();
    m.abort();
    let e = m
        .wait_temperature_range(S("chamber"), 100.0, None, secs(10))
        .unwrap_err()
        .to_string();
    assert!(e.contains("aborted; every heater turned off"), "{e}");
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    assert!(!m.abort_raised());
    m.set_temperature("chamber_heat", 40.0).unwrap();
    let (r, dt) = std::thread::scope(|sc| {
        let h = clk
            .spawn_scoped(sc, "wait", || {
                m.wait_temperature_range(S("chamber"), 100.0, None, secs(10))
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        let t0 = clk.now();
        m.abort();
        let r = h.join().unwrap();
        (r, clk.elapsed(t0))
    });
    assert!(r.unwrap_err().to_string().contains("aborted"));
    assert!(dt <= Duration::from_millis(150), "{dt:?}");
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    assert!(matches!(m.state(), State::Configured));
    // The poll alone reports an abort and consumes the flag (the wait it
    // was meant for ends on it; review finding 1): a later wait is not
    // aborted by it.
    m.abort();
    let mut w = m
        .begin_temperature_range(S("chamber"), 0.0, None, secs(10))
        .unwrap();
    assert!(m.poll_temperature_range(&mut w).is_err());
    assert!(w.aborted());
    assert!(!m.abort_raised());
    let mut w = m
        .begin_temperature_range(S("chamber"), 0.0, None, secs(10))
        .unwrap();
    assert!(m.poll_temperature_range(&mut w).unwrap().is_some());
    assert!(!w.aborted());
}

/// An abort while the wait drains a queued dwell: the dwell's queue stop
/// is consumed with the wait (review finding 2), so the next drain (a
/// wait, M400) is not failed by it; the machine stays Ready, no fault.
#[test]
fn range_wait_abort_during_the_drain_consumes_the_queue_stop() {
    let (m, _sim) = chamber(|_| {});
    m.enable().unwrap();
    let clk = m.clock().clone();
    m.queue_dwell(secs(5)).unwrap();
    let mut w = m
        .begin_temperature_range(S("chamber"), 0.0, None, secs(30))
        .unwrap();
    clk.sleep(Duration::from_secs(1));
    m.abort();
    let t0 = clk.now();
    let e = loop {
        match m.poll_temperature_range(&mut w) {
            Ok(None) => clk.sleep(w.sleep_for(clk.now())),
            Ok(Some(_)) => panic!("in range during an aborted drain"),
            Err(e) => break e.to_string(),
        }
        assert!(clk.elapsed(t0) < secs(3), "aborted drain did not settle");
    };
    assert!(e.contains("aborted"), "{e}");
    assert!(w.aborted());
    assert!(!m.abort_raised());
    assert_eq!(m.state(), State::Ready);
    // The abort ended the dwell (the flag was not cleared before the
    // motion thread saw it), and its stop is not left for the next drain.
    let t1 = clk.now();
    m.wait_idle().unwrap();
    assert!(
        clk.elapsed(t1) < Duration::from_millis(500),
        "the dwell ran on"
    );
    let mut w = m
        .begin_temperature_range(S("chamber"), 0.0, None, secs(10))
        .unwrap();
    assert!(m.poll_temperature_range(&mut w).unwrap().is_some());
}

/// The wait starts after the work queued before it: a queued dwell is
/// drained first, and the drain counts in the timeout.
#[test]
fn range_wait_drains_queued_work_first() {
    let (m, _sim) = chamber(|_| {});
    m.enable().unwrap();
    m.queue_dwell(Duration::from_secs(2)).unwrap();
    let s = m
        .wait_temperature_range(S("chamber"), 0.0, None, secs(10))
        .unwrap();
    assert!((2.0..2.5).contains(&s), "after the dwell: {s}");
    m.queue_dwell(Duration::from_secs(3)).unwrap();
    let e = m
        .wait_temperature_range(S("chamber"), 0.0, None, secs(1))
        .unwrap_err()
        .to_string();
    assert!(e.contains("within 1 s"), "{e}");
    // A queue stop during the drain is the error, not success.
    m.queue_dwell(Duration::from_secs(3)).unwrap();
    let mut w = m
        .begin_temperature_range(S("chamber"), 0.0, None, secs(10))
        .unwrap();
    assert_eq!(m.poll_temperature_range(&mut w).unwrap(), None);
    m.stop_motion("test stop").unwrap();
    let clk = m.clock().clone();
    let mut r = Ok(None);
    for _ in 0..50 {
        r = m.poll_temperature_range(&mut w);
        if !matches!(r, Ok(None)) {
            break;
        }
        clk.sleep(w.sleep_for(clk.now()));
    }
    assert!(r.is_err(), "{r:?}");
}

/// A reading reported before the drain completed never satisfies the
/// wait: the source reads inside the range during a queued dwell and is
/// out of range from the moment the dwell has run; the wait must not
/// succeed on the last report from before that moment (it times out).
#[test]
fn range_wait_ignores_reports_from_before_the_drain_completed() {
    let (m, sim) = chamber(|_| {});
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    let v = sensor(&m, "chamber").temp.unwrap();
    m.enable().unwrap();
    m.queue_dwell(Duration::from_secs(2)).unwrap();
    let mut w = m
        .begin_temperature_range(S("chamber"), v - 5.0, Some(v + 5.0), secs(3))
        .unwrap();
    assert_eq!(m.poll_temperature_range(&mut w).unwrap(), None, "draining");
    // A second ticket behind the wait's own: done when the dwell has run.
    let probe = m.begin_drain().unwrap();
    let mut done = false;
    for _ in 0..1000 {
        if m.poll_drain(&probe).unwrap() {
            done = true;
            break;
        }
        clk.sleep(Duration::from_millis(5));
    }
    assert!(done, "the dwell ran");
    let th = sim.device(0).thermal();
    {
        let mut t = th.lock().unwrap();
        let p = t.spec.channels[T1_CH].plant.expect("chamber has a plant");
        t.plants[p].sensor = v + 40.0;
        t.plants[p].block = v + 40.0;
    }
    // The last report (in range, under 1 s old) is from before the drain.
    let r = loop {
        match m.poll_temperature_range(&mut w) {
            Ok(None) => clk.sleep(w.sleep_for(clk.now())),
            r => break r,
        }
    };
    let e = r.expect_err("no success on a pre-drain report").to_string();
    assert!(
        e.contains("did not read") && e.contains("within 3 s"),
        "{e}"
    );
}

/// Right after connect, before any thermal report has been processed, a
/// very short wait times out with no valid reading.
#[test]
fn range_wait_with_no_reading_yet_names_it() {
    let (m, _sim) = chamber(|_| {});
    let e = m
        .wait_temperature_range(S("chamber"), -300.0, None, Duration::from_millis(1))
        .unwrap_err()
        .to_string();
    assert!(e.contains("(no valid reading)"), "{e}");
}

/// A target above `max-target` is refused and the earlier one kept.
#[test]
fn named_target_above_max_keeps_the_previous_one() {
    let (m, _sim) = chamber(|_| {});
    m.set_temperature("chamber_heat", 40.0).unwrap();
    assert!(m.set_temperature("chamber_heat", 80.5).is_err());
    assert!(m.set_temperature("chamber_heat", -1.0).is_err());
    assert_eq!(heater(&m, "chamber_heat").target, 40.0);
    m.set_temperature("chamber_heat", 80.0).unwrap();
    assert_eq!(heater(&m, "chamber_heat").target, 80.0);
}

/// All heaters off across both devices: targets 0, the duties reported
/// afterwards 0, the outputs off; fans untouched; idempotent.
#[test]
fn turn_off_heaters_across_devices_leaves_fans() {
    let (m, sim) = chamber(|_| {});
    let clk = m.clock().clone();
    m.set_temperature("hotend", 150.0).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    m.set_temperature("chamber_heat", 60.0).unwrap();
    m.set_fan("part", 0.5).unwrap();
    m.set_fan("exhaust", 0.3).unwrap();
    clk.sleep(Duration::from_secs(3));
    assert!(m.temperatures().iter().all(|h| h.duty > 0.0), "heating");
    let fans = m.fans();
    m.turn_off_heaters().unwrap();
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    clk.sleep(Duration::from_millis(600));
    assert!(m.temperatures().iter().all(|h| h.duty == 0.0));
    let tool = m.config().device_index("tool").unwrap();
    for d in [0, tool] {
        assert!(
            sim.device(d)
                .thermal()
                .lock()
                .unwrap()
                .heater_on
                .iter()
                .all(|on| !on)
        );
    }
    let after = m.fans();
    for (a, b) in fans.iter().zip(&after) {
        assert_eq!((&a.name, a.duty), (&b.name, b.duty));
    }
    m.turn_off_heaters().unwrap();
    assert!(matches!(m.state(), State::Configured));
    // No heaters at all: success.
    let (m2, _sim2) = chamber(|c| {
        c.heaters.clear();
        c.fans.retain(|f| f.heater.is_none());
    });
    m2.turn_off_heaters().unwrap();
}

/// A real link failure (the `tool` link severed): the machine faults on
/// it and the fault, naming the device, is the error; every heater on the
/// other device is still turned off. (The per-heater "zero duty not sent"
/// list is only seen in the window between a failed send and the fault.)
#[test]
fn turn_off_heaters_after_a_real_link_failure_turns_off_the_rest() {
    use kiseki_machine::sim::Reattach;
    let cfg = PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let clk = m.clock().clone();
    m.set_temperature("hotend", 150.0).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    m.set_temperature("chamber_heat", 60.0).unwrap();
    clk.sleep(Duration::from_secs(2));
    assert!(
        sim.device(0)
            .thermal()
            .lock()
            .unwrap()
            .heater_on
            .iter()
            .any(|on| *on)
    );
    let tool = m.config().device_index("tool").unwrap();
    ports[tool].sever();
    let mut e = None;
    for _ in 0..100 {
        if let Err(x) = m.turn_off_heaters() {
            e = Some(x.to_string());
            break;
        }
        clk.sleep(Duration::from_millis(20));
    }
    let e = e.expect("the severed link is seen within 2 s");
    assert!(e.contains("device `tool`"), "{e}");
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    clk.sleep(Duration::from_millis(600));
    assert!(
        sim.device(0)
            .thermal()
            .lock()
            .unwrap()
            .heater_on
            .iter()
            .all(|on| !on)
    );
}

/// A target queued before an all-off does not reheat when its point comes;
/// other queued work still runs; a set after the cutoff heats again.
#[test]
fn turn_off_heaters_cuts_off_queued_targets() {
    let (m, _sim) = chamber(|_| {});
    m.enable().unwrap();
    m.queue_dwell(Duration::from_secs(1)).unwrap();
    m.queue_temperature("chamber_heat", 50.0).unwrap();
    m.queue_temperature("bed", 50.0).unwrap();
    m.queue_fan("exhaust", 0.4).unwrap();
    m.turn_off_heaters().unwrap();
    m.wait_idle().unwrap();
    assert!(targets(&m).iter().all(|&t| t == 0.0), "{:?}", targets(&m));
    let ex = m.fans().into_iter().find(|f| f.name == "exhaust").unwrap();
    assert_eq!(ex.duty, 0.4, "nonthermal queued work runs");
    m.queue_dwell(Duration::from_millis(200)).unwrap();
    m.queue_temperature("chamber_heat", 50.0).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(heater(&m, "chamber_heat").target, 50.0);
}

/// K-640: a heater-linked fan with `max-power 0.5` and `on-duty 0.6` is
/// held at 0.6 of its max-power (0.3 of full) while its heater is hot, on
/// the host rule and the device link alike; it reports 0.6.
#[test]
fn held_fan_runs_at_on_duty_of_max_power() {
    let cfg = config("on-duty", |t| {
        t.replace(
            "    on-above 50 ",
            "    on-above 50\n    on-duty 0.6\n    max-power 0.5 ",
        )
    });
    let i = cfg
        .fans
        .iter()
        .position(|f| f.name == "hotend-fan")
        .unwrap();
    assert_eq!((cfg.fans[i].on_duty, cfg.fans[i].max_power), (0.6, 0.5));
    let out = usize::from(cfg.fans[i].output.index);
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    m.set_temperature("hotend", 200.0).unwrap();
    m.wait_temperature("hotend", TempWait::for_heater(false))
        .unwrap();
    let f = m
        .fans()
        .into_iter()
        .find(|f| f.name == "hotend-fan")
        .unwrap();
    assert!(f.forced);
    assert_eq!((f.duty, f.actual_duty()), (0.0, 0.6));
    // The pin's on-share, sampled over 2 s.
    let mut on = 0;
    let n = 2000;
    for _ in 0..n {
        clk.sleep(Duration::from_micros(997));
        on += usize::from(sim.device(0).thermal().lock().unwrap().pwm_on[out]);
    }
    let share = on as f64 / f64::from(n);
    assert!((share - 0.3).abs() < 0.05, "on-share {share}");
    m.shutdown().unwrap();
}

/// Hold 210 °C while melting 15 mm³/s of filament (the plant loses that
/// heat); `feed`: the extruder really feeds it. Whether it faulted.
fn melting(feed: bool) -> Option<String> {
    let flow = 15.0;
    let cfg = config(&format!("melting-{feed}"), |t| {
        t.replacen(
            "control \"bang-bang\" { hysteresis 2; }",
            &format!("wattage 40; {}", model_for(2.0)),
            1,
        )
    });
    let (m, sim) = up(&cfg);
    m.enable().unwrap();
    m.set_temperature("hotend", 210.0).unwrap();
    let clk = m.clock().clone();
    clk.sleep(secs(300));
    assert_eq!(m.state(), State::Ready);
    {
        let th = sim.device(0).thermal();
        let mut th = th.lock().unwrap();
        th.plants[HOTEND_PLANT].p.loss += flow * kiseki_thermal::monitor::FILAMENT_HEAT;
    }
    let d = cfg.extruder().unwrap().filament_diameter;
    let speed = flow / (std::f64::consts::PI * d * d / 4.0);
    let mut e = 0.0;
    for _ in 0..250 {
        if feed && !matches!(m.state(), State::Faulted(_)) {
            // 2 s of filament, then a retraction and its return.
            for to in [e + 2.0 * speed, e + 2.0 * speed - 1.0, e + 2.0 * speed] {
                m.queue_move([None, None, None], Some(to), speed).unwrap();
            }
            e += 2.0 * speed;
            m.wait_idle().unwrap();
        } else {
            clk.sleep(secs(2));
        }
    }
    match m.state() {
        State::Faulted(r) => Some(r),
        _ => None,
    }
}

#[test]
fn filament_fed_explains_a_higher_duty() {
    assert_eq!(melting(true), None);
    let r = melting(false).expect("heat lost without filament is a fault");
    assert!(r.contains("model"), "{r}");
}

/// Filament fed while no model is in force is no burst of heat for the
/// model a calibration puts in force.
#[test]
fn filament_fed_before_a_calibration_does_not_fault_after_it() {
    // At 10 W, 20 m of filament weigh as much as 100 m at 50 W.
    let cfg = config("fed-before", |t| {
        t.replacen("control \"bang", "wattage 10; control \"bang", 1)
    });
    let (m, sim) = up(&cfg);
    m.enable().unwrap();
    m.set_temperature("hotend", 210.0).unwrap();
    let clk = m.clock().clone();
    clk.sleep(secs(100));
    for k in 1..=200 {
        m.queue_move([None, None, None], Some(100.0 * f64::from(k)), 60.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    m.set_temperature("hotend", 0.0).unwrap();
    // Cool it down fast.
    let loss = |x: f64| {
        sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT]
            .p
            .loss *= x;
    };
    loss(10.0);
    clk.sleep(secs(250));
    loss(0.1);
    m.calibrate_heater("hotend", 220.0, None).unwrap();
    clk.sleep(secs(120));
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
}

/// A fast hotend that soaks up heat, with a strong part fan and a model far
/// off (one that would fault it): it is calibrated again, then preheats at
/// 150 °C, goes to 235 °C and prints with the fan at 69 %, all without a
/// fault or a warning.
#[test]
fn a_fast_hotend_is_calibrated_and_prints() {
    use kiseki_thermal::plant::{Plant, PlantParams};
    let cfg = config("fast-hotend", |t| {
        t.replacen(
            "control \"bang-bang\" { hysteresis 2; }",
            "control \"model\" { gain 820; time-constant 92; dead-time 0.5; fan \"part\"; }",
            1,
        )
    });
    let (m, sim) = up(&cfg);
    let p = PlantParams::fast_hotend();
    sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT] = Plant::new(p);
    let clk = m.clock().clone();
    clk.sleep(secs(10));
    let mut lines = Vec::new();
    let mut say = |l: &str| lines.push(l.to_string());
    let c = m
        .calibrate_heater_with("hotend", 235.0, Some("part"), &mut say, &|| false)
        .unwrap();
    println!(
        "{}\n{:.0} s: {}",
        lines.join("\n"),
        c.seconds,
        c.config_text()
    );
    assert!(c.saved.is_ok());
    assert!((c.model.gain / p.gain() - 1.0).abs() < 0.05);
    assert!((c.model.time_constant / p.time_constant() - 1.0).abs() < 0.08);
    assert!((c.model.fan_loss - p.fan_loss).abs() < 0.08);
    clk.sleep(secs(60));
    m.enable().unwrap();
    m.set_temperature("hotend", 150.0).unwrap();
    clk.sleep(secs(420));
    m.set_temperature("hotend", 235.0).unwrap();
    clk.sleep(secs(60));
    m.set_fan("part", 0.69).unwrap();
    let flow = 5.0;
    sim.device(0).thermal().lock().unwrap().plants[HOTEND_PLANT]
        .p
        .loss += flow * kiseki_thermal::monitor::FILAMENT_HEAT / (1.0 + 0.69 * p.fan_loss);
    let d = cfg.extruder().unwrap().filament_diameter;
    let speed = flow / (std::f64::consts::PI * d * d / 4.0);
    for k in 1..=45 {
        m.queue_move([None, None, None], Some(f64::from(k) * 10.0 * speed), speed)
            .unwrap();
        m.wait_idle().unwrap();
        assert_eq!(m.state(), State::Ready, "after {k} x 10 s");
    }
    let t = temp(&m, "hotend");
    assert!((t - 235.0).abs() < 2.0, "{t}");
    let w = m.take_thermal_warnings();
    assert!(w.is_empty(), "{w:?}");
    m.shutdown().unwrap();
}
