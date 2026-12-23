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

/// The Trident printer config with its simulator-only extras layer
/// (`configs/sim/trident-manta-extras.kdl`: bound fans, standalone sensors,
/// the case light) flattened into one text, so a test can edit it and load
/// it from a temporary directory.
fn trident_sim_text() -> String {
    let printer =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let extras =
        std::fs::read_to_string(root().join("configs/sim/trident-manta-extras.kdl")).unwrap();
    let extras: String = extras
        .lines()
        .filter(|l| !l.starts_with("format-version") && !l.starts_with("include "))
        .map(|l| format!("{l}\n"))
        .collect();
    printer + "\n" + &extras
}

/// The Ender 3 example with `extra` appended.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("periph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    let _ = std::fs::remove_file(dir.join("p.saved-data.kdl"));
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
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
    sim.device(0).thermal().lock().unwrap().pwm_on[FAN2]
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
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { steppers \"stepper-x\" \"stepper-y\"; duty 1; idle-duty 0; off-delay 600; } }\n",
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

/// The fan follows what the drivers are, not what this session did: drivers
/// the device already holds energised when the host (re)connects keep the
/// fan on (regression: a restarted host used to switch the fan off under
/// energised drivers), and a configure that releases them lets it run down.
#[test]
fn motor_fan_follows_drivers_energised_before_the_session() {
    let cfg = config(
        "motor-fan-restart",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 5; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    assert!(!fan_pin(&sim));
    // What a host that restarted inside the device's host-loss timeout
    // finds: drivers energised that this session did not enable.
    m.with_devices(|devs, _| {
        for s in &cfg.steppers {
            devs[s.motor.device]
                .client
                .enable_motor(s.motor.index, true)
                .unwrap();
        }
    });
    m.resync_motor_state();
    clk.sleep(Duration::from_secs(10));
    assert!(sim.device(0).outputs().enabled.iter().any(|e| *e));
    assert_eq!(fan(&m, "bay"), 1.0, "past off-delay, drivers still on");
    assert!(fan_pin(&sim));
    // Configure releases them (every stepper, with or without a driver
    // node) and the fan runs down after off-delay.
    m.configure().unwrap();
    assert!(!sim.device(0).outputs().enabled.iter().any(|e| *e));
    clk.sleep(Duration::from_secs(3));
    assert!(fan_pin(&sim), "inside off-delay");
    clk.sleep(Duration::from_secs(4));
    assert!(!fan_pin(&sim));
    m.shutdown().unwrap();
}

/// A motor whose state cannot be read counts as energised: the fan runs
/// (fail safe) until a confirmed release.
#[test]
fn motor_fan_runs_when_the_driver_state_is_unknown() {
    let cfg = config(
        "motor-fan-unknown",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 1; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    assert!(!fan_pin(&sim));
    sim.device(0).mute(true);
    m.resync_motor_state();
    sim.device(0).mute(false);
    clk.sleep(Duration::from_secs(5));
    assert!(fan_pin(&sim), "unknown state: fan on");
    // A confirmed release ends it.
    m.enable().unwrap();
    m.disable().unwrap();
    clk.sleep(Duration::from_secs(3));
    assert!(!fan_pin(&sim));
    m.shutdown().unwrap();
}

/// Re-enabling inside the off-delay restarts it; after a halt and recover
/// the fan matches the drivers; a faulted release then off-delay stops it.
#[test]
fn motor_fan_off_delay_restart_recover_and_faulted_release() {
    let cfg = config(
        "motor-fan-paths",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 5; } }\nmachine {\n    faulted-release-timeout 5\n}\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    let drivers = |sim: &SimPrinter| sim.device(0).outputs().enabled.iter().any(|e| *e);
    clk.sleep(Duration::from_secs(1));
    // The pin is on when enable() returns (the settle wait runs reports).
    m.enable().unwrap();
    assert!(fan_pin(&sim));
    // Off-delay restarts at the last disable.
    m.disable().unwrap();
    clk.sleep(Duration::from_secs(3));
    m.enable().unwrap();
    m.disable().unwrap();
    clk.sleep(Duration::from_secs(4));
    assert!(fan_pin(&sim), "4 s after the second disable: inside 5 s");
    clk.sleep(Duration::from_millis(1600));
    assert!(!fan_pin(&sim), "5.6 s after the second disable");
    // Halt and recover: the fan matches the drivers.
    m.enable().unwrap();
    clk.sleep(Duration::from_millis(600));
    m.halt("test");
    clk.sleep(Duration::from_secs(1));
    assert!(
        drivers(&sim) && fan_pin(&sim),
        "faulted: drivers hold, fan on"
    );
    m.recover().unwrap();
    clk.sleep(Duration::from_secs(2));
    assert_eq!(drivers(&sim), fan_pin(&sim));
    // Fault again: the faulted release (5 s) releases the drivers, the
    // fan stops off-delay (5 s) after the confirmation.
    m.halt("test");
    clk.sleep(Duration::from_secs(4));
    assert!(drivers(&sim) && fan_pin(&sim));
    clk.sleep(Duration::from_secs(3));
    assert!(!drivers(&sim), "released");
    assert!(fan_pin(&sim), "inside off-delay after the release");
    clk.sleep(Duration::from_secs(6));
    assert!(!fan_pin(&sim), "off-delay over");
    m.shutdown().unwrap();
}

/// A fan's duty is sent again every few seconds: a device that lost it
/// (the topic has no acknowledgement) is repaired without a state change.
#[test]
fn fan_duty_is_refreshed() {
    let cfg = config(
        "fan-refresh",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 600; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    m.enable().unwrap();
    clk.sleep(Duration::from_secs(1));
    assert!(fan_pin(&sim));
    // Behind the host's back the device is told the fan is off.
    m.with_devices(|devs, _| devs[0].client.set_pwm(FAN2 as u8, 0).unwrap());
    clk.sleep(Duration::from_millis(500));
    assert!(!fan_pin(&sim), "the test did switch it off");
    clk.sleep(Duration::from_secs(6));
    assert!(fan_pin(&sim), "refreshed within FAN_REFRESH_S");
    m.shutdown().unwrap();
}

#[test]
fn calibration_refuses_a_bound_fan() {
    let cfg = config(
        "calib-bound",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors }\n",
    );
    let (m, _sim) = up(&cfg);
    let e = m
        .calibrate_heater("hotend", 60.0, Some("bay"))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("`with-motors`") && e.contains("manual fan"),
        "{e}"
    );
    m.shutdown().unwrap();
}

/// Review finding 10: a heater-linked fan is forced full while its heater
/// is hot, so the calibration's fan-off phase would not be off: refused.
#[test]
fn calibration_refuses_a_heater_linked_fan() {
    let cfg = config("calib-linked", "");
    let (m, _sim) = up(&cfg);
    let e = m
        .calibrate_heater("hotend", 60.0, Some("hotend-fan"))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("linked to heater `hotend`") && e.contains("manual fan"),
        "{e}"
    );
    m.shutdown().unwrap();
}

/// Review finding 9: the caller's `stop` is asked with the machine lock
/// released, so it may look at the machine (here `state()`, which takes
/// the machine lock; asked under it, this would deadlock).
#[test]
fn calibration_asks_stop_outside_the_machine_lock() {
    let cfg = config("calib-stop", "");
    let (m, _sim) = up(&cfg);
    let e = m
        .calibrate_heater_with("hotend", 60.0, None, &mut |_| {}, &|| {
            let _ = m.state();
            true
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("aborted"), "{e}");
    assert_eq!(m.temperatures()[0].target, 0.0);
    m.shutdown().unwrap();
}

#[test]
fn motor_fan_config_errors() {
    let load = |extra: &str| {
        let mut text = std::fs::read_to_string(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        )
        .unwrap();
        text.push_str(extra);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("p{}.kdl", extra.len()));
        std::fs::write(&p, text).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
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

/// `max-power 0` is an error on a fan, a heater and an LED alike (it used
/// to drop the node silently); a PWM output beyond the wire's four is
/// a config error naming the usable ones.
#[test]
fn zero_max_power_and_too_many_outputs_are_config_errors() {
    let load = |tag: &str, from: &str, to: &str| {
        let text = trident_sim_text();
        assert!(text.contains(from), "{from}");
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-zero-power");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{tag}.kdl"));
        std::fs::write(&p, text.replace(from, to)).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
            },
        )
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    };
    for (tag, from, to) in [
        (
            "fan",
            "fan \"exhaust\" output=\"main:FAN3\"",
            "fan \"exhaust\" output=\"main:FAN3\" { max-power 0; }",
        ),
        (
            "led",
            "led \"case\" output=\"main:FAN0\" {",
            "led \"case\" output=\"main:FAN0\" {\n    max-power 0",
        ),
        (
            "heater",
            "heater \"hotend\" output=\"tool:HE0\" sensor=\"tool:TH0\" {",
            "heater \"hotend\" output=\"tool:HE0\" sensor=\"tool:TH0\" {\n    max-power 0",
        ),
    ] {
        let e = load(tag, from, to).unwrap_err();
        assert!(
            e.contains("`max-power` 0") && e.contains("remove the node"),
            "{tag}: {e}"
        );
    }
    let e = load(
        "fan4",
        "led \"case\" output=\"main:FAN0\"",
        "led \"case\" output=\"main:FAN4\"",
    )
    .unwrap_err();
    assert!(e.contains("is PWM output 4") && e.contains("FAN0"), "{e}");
    let e = load(
        "fan5",
        "fan \"exhaust\" output=\"main:FAN3\"",
        "fan \"exhaust\" output=\"main:FAN5\"",
    )
    .unwrap_err();
    assert!(e.contains("is PWM output 5"), "{e}");
}

// ------------------------------------------------- temperature-controlled

/// The Trident example with its simulator-only extras (Manta `main` with
/// the `bay` sensor on TH2 and
/// `bay-fan` on FAN1, `cool "bay" { target 45; min-temp 35; min-duty 0.3 }`)
/// with `edit` applied, the bay plant ten times faster than the default.
fn trident(test: &str, edit: impl Fn(String) -> String) -> (Machine, SimPrinter) {
    let text = trident_sim_text();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("periph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    let cfg = PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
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

/// Board indices on the Manta: FAN1, thermistor TH2 (TB, TH0, TH1, TH2).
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
    assert!(sim.device(0).thermal().lock().unwrap().pwm_on[BAY_FAN]);
    assert!(!matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert!(m.take_thermal_warnings().is_empty());

    // Heat gone: the bay cools and the fan stops below min-temp - hysteresis.
    heat_bay(&sim, 0.0);
    clk.sleep(Duration::from_secs(150));
    assert_eq!(fan(&m, "bay-fan"), 0.0);
    assert!(!sim.device(0).thermal().lock().unwrap().pwm_on[BAY_FAN]);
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
        assert!(sim.device(0).thermal().lock().unwrap().pwm_on[BAY_FAN]);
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
        let text = trident_sim_text();
        assert!(text.contains(from), "{from}");
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-cool-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("p{}.kdl", to.len()));
        std::fs::write(&p, text.replace(from, to)).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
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
        "temperature-sensor \"bay\" sensor=\"main:TH2\"",
        "temperature-sensor \"bed\" sensor=\"main:TH2\"",
    )
    .unwrap_err();
    assert!(e.contains("a heater has this name already"), "{e}");
    let e = load(
        "temperature-sensor \"bay\" sensor=\"main:TH2\"",
        "temperature-sensor \"bay\" sensor=\"main:TB\"",
    )
    .unwrap_err();
    assert!(e.contains("TB") || e.contains("PB1"), "{e}");
    // A heater's own sensor can be the one kept cool.
    load("cool \"bay\"", "cool \"bed\"").unwrap();
}

/// A fan capped below full duty gets no device backstop (the backstop has
/// no hysteresis and ignores the cap): the host's cap holds, the reading
/// settles where the capped fan balances, and nothing hunts.
#[test]
fn cooling_fan_with_a_duty_cap_does_not_hunt() {
    let (m, sim) = trident("cool-cap", |t| {
        t.replace(
            "        target 45\n",
            "        target 33\n        max-duty 0.5\n",
        )
        .replace("        min-temp 35\n", "        min-temp 28\n")
    });
    let clk = m.clock().clone();
    heat_bay(&sim, 1.0);
    clk.sleep(Duration::from_secs(120));
    let (mut toggles, mut was, mut hi) = (0, false, f64::MIN);
    for _ in 0..240 {
        clk.sleep(Duration::from_millis(250));
        let f = m.fans().into_iter().find(|f| f.name == "bay-fan").unwrap();
        toggles += usize::from(f.forced != was);
        was = f.forced;
        assert_eq!(f.duty, 0.5, "the cap holds");
        hi = hi.max(sensor(&m, "bay").temp.unwrap());
    }
    assert_eq!(toggles, 0, "no device backstop to fight the cap");
    assert!(!was);
    // More than the capped fan can remove: the reading rises past the
    // old threshold (target + 5 = 38) instead of hunting around it.
    assert!(hi > 38.0, "{hi}");
    assert!(!matches!(m.state(), State::Faulted(_)));
    m.shutdown().unwrap();
}

/// A `cool` fan whose sensor is on another device waits for that device's
/// first report: no warning, no burst at full speed at start. A sensor
/// device that goes silent is a failed sensor (fault duty, a warning).
#[test]
fn cooling_fan_with_a_sensor_on_another_device() {
    let (m, sim) = trident("cool-cross", |t| {
        t.replace("cool \"bay\"", "cool \"hotend\"")
    });
    let clk = m.clock().clone();
    let mut seen_on = false;
    for _ in 0..300 {
        clk.sleep(Duration::from_millis(10));
        seen_on |= sim.device(0).thermal().lock().unwrap().pwm_on[BAY_FAN];
    }
    assert!(!seen_on, "no full-speed burst at start");
    assert!(m.take_thermal_warnings().is_empty());
    assert_eq!(fan(&m, "bay-fan"), 0.0);
    // The tool device goes silent: its reading is no longer current.
    sim.device(1).mute(true);
    clk.sleep(Duration::from_secs(3));
    let w = m.take_thermal_warnings();
    assert!(
        w.iter()
            .any(|w| w.contains("fan `bay-fan`") && w.contains("fault duty")),
        "{w:?}"
    );
    assert_eq!(fan(&m, "bay-fan"), 1.0);
    sim.device(1).mute(false);
    m.shutdown().ok();
}
