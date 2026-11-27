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
    let text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("thermal-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap()
}

const HOTEND: usize = 1; // board heater index of HE0 (HB is 0)
const HOTEND_PLANT: usize = 0; // first config heater

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        start: Some([100.0, 100.0, 60.0]),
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
        "above max-temp - 5"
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
    let c = m.calibrate_heater("hotend", 220.0, Some("part")).unwrap();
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
fn inject(test: &str, f: impl Fn(&mut kiseki_sim::SimThermal)) -> (Duration, String, f64) {
    let cfg = config(test, |t| t);
    let (m, sim) = up(&cfg);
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
    let (dt, why, _) = inject("open", |t| t.channel_fault[0] = Some(ChannelFault::Open));
    println!("sensor open: fault after {dt:?}: {why}");
    assert!(dt <= Duration::from_millis(600));
    assert!(
        why.contains("SensorRange") || why.contains("SensorJump"),
        "{why}"
    );

    let (dt, why, _) = inject("short", |t| t.channel_fault[0] = Some(ChannelFault::Short));
    println!("sensor short: fault after {dt:?}: {why}");
    assert!(dt <= Duration::from_millis(600));

    let (dt, why, block) = inject("detached", |t| t.plants[HOTEND_PLANT].detached = true);
    println!("sensor detached at 200 °C: fault after {dt:?} (block {block:.0} °C): {why}");
    // Host "temperature lost" (30 s below target - 15 °C) or "not heating"
    // (20 s at full power), device backstop 30 s.
    assert!(dt <= Duration::from_secs(40));
    assert!(block < 275.0 + 10.0);

    let (dt, why, _) = inject("disconnected", |t| t.disconnected[HOTEND] = true);
    println!("heater disconnected: fault after {dt:?}: {why}");
    assert!(dt <= Duration::from_secs(60));

    let (dt, why, block) = inject("stuck", |t| t.stuck_on[HOTEND] = true);
    println!("heater stuck on at 200 °C: fault after {dt:?} (block {block:.0} °C): {why}");
    assert!(dt <= Duration::from_secs(60));
}

#[test]
fn stuck_heater_without_target_trips_host_and_device() {
    let cfg = config("stuck-cold", |t| t);
    let (m, sim) = up(&cfg);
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
    let cfg = PrinterConfig::load(
        root().join("printers/corexy-4z-ebb36.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap();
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
