// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer peripherals through the whole stack on the simulator, in
//! virtual time: fans that follow the motors' enable state, temperature
//! sensors and fans that keep one cool.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example with `extra` appended.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let mut text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("periph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap()
}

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

fn fan(m: &Machine, name: &str) -> f64 {
    m.fans().into_iter().find(|f| f.name == name).unwrap().duty
}

/// Board fan index of FAN2 on the SKR.
const FAN2: usize = 2;

fn fan_pin(sim: &SimPrinter) -> bool {
    sim.device(0).thermal().lock().unwrap().fan_on[FAN2]
}

/// A `with-motors` fan runs while the steppers are enabled (outside any
/// print), keeps running for `off-delay` after the release, then idles;
/// it cannot be set by hand.
#[test]
fn motor_fan_follows_enable_with_off_delay() {
    let cfg = config(
        "motor-fan",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 5; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    assert_eq!(fan(&m, "bay"), 0.0);
    assert!(!fan_pin(&sim));
    assert!(m.set_fan("bay", 0.5).is_err(), "a bound fan is not manual");

    m.enable().unwrap();
    clk.sleep(Duration::from_millis(600));
    assert_eq!(fan(&m, "bay"), 1.0, "on within two reports of the enable");
    assert!(fan_pin(&sim));

    m.disable().unwrap();
    clk.sleep(Duration::from_secs(4));
    assert_eq!(fan(&m, "bay"), 1.0, "still inside off-delay");
    assert!(fan_pin(&sim));
    clk.sleep(Duration::from_millis(1600));
    assert_eq!(fan(&m, "bay"), 0.0, "off-delay over");
    assert!(!fan_pin(&sim));
    m.shutdown().unwrap();
}

/// A machine fault keeps the drivers enabled (Z holds), so the fan keeps
/// running; shutdown releases the motors and idles the fan at once.
#[test]
fn motor_fan_runs_while_faulted_and_idles_at_shutdown() {
    let cfg = config(
        "motor-fan-fault",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { steppers \"x\" \"y\"; duty 1; idle-duty 0; off-delay 600; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    m.enable().unwrap();
    clk.sleep(Duration::from_millis(600));
    assert!(fan_pin(&sim));
    m.halt("test fault");
    assert!(matches!(m.state(), State::Faulted(_)));
    clk.sleep(Duration::from_secs(20));
    assert_eq!(fan(&m, "bay"), 1.0, "drivers still enabled while Faulted");
    assert!(fan_pin(&sim));
    m.shutdown().unwrap();
    // The idle duty was sent at shutdown, without the 600 s delay.
    clk.sleep(Duration::from_millis(100));
    assert!(!fan_pin(&sim));
}

#[test]
fn motor_fan_config_errors() {
    let load = |extra: &str| {
        let mut text =
            std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
        text.push_str(extra);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("p{}.kdl", extra.len()));
        std::fs::write(&p, text).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![root().join("boards")],
            },
        )
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    };
    let e = load("\nfan \"bay\" output=\"main:FAN2\" { with-motors { steppers \"zz\"; } }\n")
        .unwrap_err();
    assert!(e.contains("names stepper `zz`"), "{e}");
    let e = load(
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors; heater \"hotend\"; on-above 50; }\n",
    )
    .unwrap_err();
    assert!(e.contains("cannot both set one fan"), "{e}");
    let e = load("\nfan \"bay\" output=\"main:FAN2\" { with-motors { duty 2; } }\n").unwrap_err();
    assert!(e.contains("outside 0..=1"), "{e}");
}

// ------------------------------------------------- temperature-controlled

/// The Trident example (Octopus `main` with the `bay` sensor on T2 and
/// `bay-fan` on FAN1, `cool "bay" { target 45; min-temp 35; min-duty 0.3 }`)
/// with `edit` applied, the bay plant ten times faster than the default.
fn trident(test: &str, edit: impl Fn(String) -> String) -> (Machine, SimPrinter) {
    let text = std::fs::read_to_string(root().join("printers/trident-octopus-ebb36.kdl")).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("periph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    let cfg = PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![root().join("boards")],
        },
    )
    .unwrap();
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        plants: vec![(
            "bay".into(),
            kiseki_thermal::plant::PlantParams {
                capacity: 5.0,
                ..kiseki_machine::sim::ELECTRONICS_PLANT
            },
        )],
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    (m, sim)
}

/// Board indices on the Octopus: FAN1, thermistor T2 (TB, T0, T1, T2).
const BAY_FAN: usize = 1;
const BAY_CH: usize = 3;

fn bay_plant(sim: &SimPrinter) -> usize {
    sim.device(0).thermal().lock().unwrap().spec.channels[BAY_CH]
        .plant
        .unwrap()
}

fn heat_bay(sim: &SimPrinter, u: f64) {
    let p = bay_plant(sim);
    sim.device(0).thermal().lock().unwrap().ext_heat[p] = u;
}

fn sensor(m: &Machine, name: &str) -> SensorStatus {
    m.sensors().into_iter().find(|s| s.name == name).unwrap()
}

/// Mean and range of the bay reading and the fan duty over `secs`.
fn watch(m: &Machine, secs: u64) -> (f64, f64, f64, f64) {
    let clk = m.clock().clone();
    let (mut lo, mut hi, mut sum, mut duty) = (f64::MAX, f64::MIN, 0.0, 0.0);
    let n = secs * 2;
    for _ in 0..n {
        clk.sleep(Duration::from_millis(500));
        let t = sensor(m, "bay").temp.unwrap();
        lo = lo.min(t);
        hi = hi.max(t);
        sum += t;
        duty += fan(m, "bay-fan");
    }
    (lo, hi, sum / n as f64, duty / n as f64)
}

/// The fan is off while the bay is cool, holds a warm bay inside the
/// band at a partial duty, and with more heat than it can remove runs at
/// full and the temperature simply stays where it settles: no fault,
/// however long. The chamber sensor only reads.
#[test]
fn cooling_fan_holds_the_sensor_and_never_faults_when_it_cannot() {
    let (m, sim) = trident("cool", |t| t);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(5));
    let c = sensor(&m, "chamber");
    assert!((c.temp.unwrap() - 22.0).abs() < 1.5, "{c:?}");
    assert!((sensor(&m, "bay").temp.unwrap() - 22.0).abs() < 1.5);
    assert_eq!(fan(&m, "bay-fan"), 0.0);
    assert!(
        m.set_fan("bay-fan", 1.0).is_err(),
        "a bound fan is not manual"
    );

    // 6 W into the bay: 52 °C without a fan, 29.5 °C at full fan. The law
    // settles in between, inside min-temp..target, at a partial duty.
    heat_bay(&sim, 0.6);
    clk.sleep(Duration::from_secs(150));
    let (lo, hi, mean, duty) = watch(&m, 60);
    println!(
        "bay at 6 W: {lo:.1}..{hi:.1} °C (mean {mean:.1}), fan {:.0} %",
        duty * 100.0
    );
    assert!(lo >= 33.0 && hi <= 45.0, "{lo} {hi}");
    assert!(duty > 0.05 && duty < 0.9, "{duty}");

    // 10 W and a dead fan: 72 °C, far above the target, for five minutes
    // (the law itself has no state that time could change: its unit test
    // holds it for hours).
    // The fan is commanded full, the device backstop forces it too, and
    // nothing faults.
    sim.device(0).thermal().lock().unwrap().fan_failed[BAY_FAN] = true;
    heat_bay(&sim, 1.0);
    clk.sleep(Duration::from_secs(150));
    let (lo, hi, _, duty) = watch(&m, 300);
    println!(
        "bay at 10 W, fan dead: {lo:.1}..{hi:.1} °C, fan commanded {:.0} %",
        duty * 100.0
    );
    assert!(lo > 65.0, "{lo}");
    assert_eq!(duty, 1.0);
    let f = m.fans().into_iter().find(|f| f.name == "bay-fan").unwrap();
    assert!(f.forced, "device backstop above target + 5 °C");
    assert!(sim.device(0).thermal().lock().unwrap().fan_on[BAY_FAN]);
    assert!(!matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert!(m.take_thermal_warnings().is_empty());

    // Heat gone: the bay cools and the fan stops below min-temp - hysteresis.
    heat_bay(&sim, 0.0);
    clk.sleep(Duration::from_secs(150));
    assert_eq!(fan(&m, "bay-fan"), 0.0);
    assert!(!sim.device(0).thermal().lock().unwrap().fan_on[BAY_FAN]);
    m.shutdown().unwrap();
}

/// A failed sensor (open, then shorted, then a stalled ADC) puts the fan
/// at its fault duty (full) with a warning and no machine fault; the
/// reading coming back returns it to control.
#[test]
fn cooling_fan_sensor_fault_is_full_fan_and_a_warning() {
    use kiseki_sim::ChannelFault;
    let (m, sim) = trident("cool-sensor", |t| t);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(3));
    assert_eq!(fan(&m, "bay-fan"), 0.0);
    for fault in [
        ChannelFault::Open,
        ChannelFault::Short,
        ChannelFault::Stalled,
    ] {
        sim.device(0).thermal().lock().unwrap().channel_fault[BAY_CH] = Some(fault);
        clk.sleep(Duration::from_secs(2));
        let s = sensor(&m, "bay");
        assert!(s.temp.is_none() && s.fault.is_some(), "{fault:?}: {s:?}");
        assert_eq!(fan(&m, "bay-fan"), 1.0, "{fault:?}");
        assert!(sim.device(0).thermal().lock().unwrap().fan_on[BAY_FAN]);
        let w = m.take_thermal_warnings();
        assert!(
            w.iter().any(|w| w.contains("temperature-sensor `bay`"))
                && w.iter()
                    .any(|w| w.contains("fan `bay-fan`") && w.contains("fault duty")),
            "{fault:?}: {w:?}"
        );
        assert!(!matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
        sim.device(0).thermal().lock().unwrap().channel_fault[BAY_CH] = None;
        clk.sleep(Duration::from_secs(3));
        assert!(sensor(&m, "bay").temp.is_some());
        assert_eq!(fan(&m, "bay-fan"), 0.0);
        assert_eq!(m.take_thermal_warnings().len(), 2, "reading again, twice");
    }
    m.shutdown().unwrap();
}

/// `max-temp` on the fan is the explicit protection: at or above it for
/// a second the machine faults (heaters off, motion stopped).
#[test]
fn cooling_fan_max_temp_faults_only_when_configured() {
    let (m, sim) = trident("cool-max", |t| {
        t.replace(
            "        min-duty 0.3\n",
            "        min-duty 0.3\n        max-temp 60\n",
        )
    });
    let clk = m.clock().clone();
    sim.device(0).thermal().lock().unwrap().fan_failed[BAY_FAN] = true;
    heat_bay(&sim, 1.0);
    let mut faulted = None;
    for _ in 0..600 {
        clk.sleep(Duration::from_millis(500));
        if let State::Faulted(r) = m.state() {
            faulted = Some(r);
            break;
        }
    }
    let r = faulted.expect("no fault at max-temp");
    assert!(r.contains("bay-fan") && r.contains("max-temp 60"), "{r}");
    let p = bay_plant(&sim);
    let t = sim.device(0).thermal().lock().unwrap().plants[p].sensor;
    assert!((60.0..63.0).contains(&t), "faulted at {t:.1} °C");
    // The fan keeps running at full while Faulted.
    clk.sleep(Duration::from_secs(5));
    assert_eq!(fan(&m, "bay-fan"), 1.0);
    m.shutdown().unwrap();
}

#[test]
fn cooling_fan_and_sensor_config_errors() {
    let load = |from: &str, to: &str| {
        let text =
            std::fs::read_to_string(root().join("printers/trident-octopus-ebb36.kdl")).unwrap();
        assert!(text.contains(from), "{from}");
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-cool-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("p{}.kdl", to.len()));
        std::fs::write(&p, text.replace(from, to)).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![root().join("boards")],
            },
        )
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    };
    let e = load("cool \"bay\"", "cool \"bey\"").unwrap_err();
    assert!(
        e.contains("no temperature-sensor or heater") && e.contains("bay"),
        "{e}"
    );
    let e = load("        target 45\n", "").unwrap_err();
    assert!(e.contains("`cool` needs `target`"), "{e}");
    let e = load("        min-temp 35\n", "        min-temp 50\n").unwrap_err();
    assert!(e.contains("must be below target"), "{e}");
    let e = load(
        "        target 45\n",
        "        target 45\n        max-temp 40\n",
    )
    .unwrap_err();
    assert!(e.contains("must be above target"), "{e}");
    let e = load(
        "        target 45\n",
        "        target 45\n        max-temp 200\n",
    )
    .unwrap_err();
    assert!(e.contains("outside what `bay` can report"), "{e}");
    let e = load("    cool \"bay\" {", "    with-motors\n    cool \"bay\" {").unwrap_err();
    assert!(e.contains("cannot both set one fan"), "{e}");
    let e = load(
        "temperature-sensor \"bay\" sensor=\"main:T2\"",
        "temperature-sensor \"bed\" sensor=\"main:T2\"",
    )
    .unwrap_err();
    assert!(e.contains("a heater has this name already"), "{e}");
    let e = load(
        "temperature-sensor \"bay\" sensor=\"main:T2\"",
        "temperature-sensor \"bay\" sensor=\"main:TB\"",
    )
    .unwrap_err();
    assert!(e.contains("TB") || e.contains("PF3"), "{e}");
    // A heater's own sensor can be the one kept cool.
    load("cool \"bay\"", "cool \"bed\"").unwrap();
}
