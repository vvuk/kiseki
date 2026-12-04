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
    assert!(sim.device(0).thermal().lock().unwrap().fan_on[1]);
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
        c.config_text(Some("part")),
        c.rms
    );
    assert!((c.model.gain / 597.0 - 1.0).abs() < 0.2);
    assert!((c.model.time_constant / 224.0 - 1.0).abs() < 0.25);
    assert!((c.model.fan_loss - 0.5).abs() < 0.25);
    assert!(m.temperatures()[0].target == 0.0);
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
    // The board's pull-up is 2130 Ω but the config (board file) says
    // 4700 Ω: the reading is far too low at temperature.
    for (lag, model) in [(2.0, true), (2.0, false), (15.0, true), (15.0, false)] {
        let cfg = config(&format!("reads-low-{model}-{lag}"), |t| {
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
        sim.device(0).thermal().lock().unwrap().spec.channels[0]
            .divider
            .pullup = 2130.0;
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
            "reads low (lag {lag}, {}): block max {max:.0} °C, {}",
            if model { "model" } else { "bang-bang" },
            fault
                .as_ref()
                .map_or("NO FAULT (residual)".into(), |(t, r)| format!(
                    "fault after {:.0} s: {r}",
                    t.as_secs_f64()
                ))
        );
        if model {
            let (_, r) = fault.expect("model consistency fault");
            assert!(r.contains("calibrated model"), "{r}");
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
        msg.contains("KISEKI_WATCHDOG=off") && msg.contains("watchdog #false"),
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
    assert!(m2.thermal_notices()[0].contains("WITHOUT a hardware watchdog"));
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
