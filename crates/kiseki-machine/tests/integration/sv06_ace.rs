// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Sovol SV06 ACE example (`configs/printers/sovol-sv06-ace.kdl`, K-903)
//! on the simulator, in virtual time: X and Y home sensorless, Z homes on
//! the toolhead's probe trigger with both Z motors, and the toolhead ends
//! where the config says. Z tilt with its two Z motors: a tilted gantry
//! converges, a tilt past the bounds is refused, swapped pivots are undone,
//! and one Z motor is refused at load.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;

fn sv06() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap(),
    )
}

#[test]
fn sv06_ace_homes_xy_sensorless_and_z_on_the_probe() {
    let cfg = sv06();
    let (m, sim) = bring_up(&cfg, &sim_opts([60.0, 80.0, 20.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.home(&[Axis::Z]).unwrap();
    let p = m.position().toolhead;
    let (x, y, z) = (p[0].unwrap(), p[1].unwrap(), p[2].unwrap());
    println!(
        "after homing: host {x} {y} {z}, physical {:?}",
        sim.toolhead()
    );
    // X homes at 0 and Y at -5; Z homing then takes the nozzle to the
    // `xy-position` (110, 110) and ends at the probe's 0 + the 2 mm retract.
    assert!((x - 110.0).abs() < 0.02, "X {x}");
    assert!((y - 110.0).abs() < 0.02, "Y {y}");
    assert!((z - 2.0).abs() < 0.02, "Z {z}");
    // Host and simulated toolhead agree.
    let t = sim.toolhead();
    for (i, h) in [x, y, z].iter().enumerate() {
        assert!((h - t[i]).abs() < 0.02, "axis {i}: host {h}, sim {}", t[i]);
    }
    drop(m);
    sim.stop();
}

/// The config's own `resonance-test` runs as it stands: Y, on the bed's
/// sensor.
#[test]
fn sv06_ace_measures_y_with_the_beds_accelerometer() {
    let cfg = sv06();
    let (m, sim) = bring_up(&cfg, &sim_opts([60.0, 80.0, 20.0]));
    m.home(&[]).unwrap();
    m.resonance_check(&MeasureRequest {
        axis: Some(Axis::Y),
        accel: None,
        f_min: None,
        f_max: None,
        max_accel: None,
        accel_per_hz: None,
        glide_distance: None,
        glide_accel: None,
        test_time_shift: 0.0,
    })
    .unwrap();
    drop(m);
    sim.stop();
}

fn sv06_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/sovol-sv06-ace.kdl")).unwrap()
}

/// The SV06 ACE with `edit` applied (which must change it).
fn sv06_with(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let t = sv06_text();
    let e = edit(t.clone());
    assert_ne!(e, t, "the edit changed nothing");
    config_text(test, &e)
}

/// A gantry tilted along X by `slope` (mm of gap per mm of X).
fn gantry(slope: f64) -> SimOptions {
    SimOptions {
        bed_tilt: [0.0, slope, 0.0],
        ..sim_opts([60.0, 80.0, 20.0])
    }
}

fn run(m: &Machine) -> (Result<ZTiltReport, MachineError>, Vec<ZTiltEvent>) {
    let mut ev = Vec::new();
    let r = m.z_tilt_adjust(&mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    (r, ev)
}

fn gap_at(m: &Machine, sim: &SimPrinter, x: f64, y: f64, z: f64) -> f64 {
    m.move_to([Some(x), Some(y), Some(z)], 100.0).unwrap();
    sim.bed_gap().unwrap()
}

/// Z motor travel of `stepper-z` minus `stepper-z1`, mm.
fn rack(sim: &SimPrinter) -> f64 {
    let mm = sim.motor_mm();
    mm[2] - mm[3]
}

#[test]
fn sv06_ace_z_tilt_levels_a_tilted_gantry() {
    let cfg = sv06();
    let t = cfg.z_tilt.clone().unwrap();
    assert_eq!(t.pivots.len(), 2);
    // 0.8 mm over the 200 mm between the probe points: a correction of
    // about 0.52 mm at each screw, within max-correction.
    let (m, sim) = bring_up(&cfg, &gantry(0.004));
    m.home(&[]).unwrap();
    let before = gap_at(&m, &sim, 210.0, 110.0, 5.0) - gap_at(&m, &sim, 10.0, 110.0, 5.0);
    assert!((before - 0.8).abs() < 0.01, "tilted start: {before}");
    let rack0 = rack(&sim);
    let (r, ev) = run(&m);
    let r = r.unwrap();
    println!("{r:?}");
    assert!(r.rounds >= 1 && r.rehome.is_some(), "{r:?}");
    assert_eq!(r.coarse_steps, 0);
    assert!(*r.spreads.last().unwrap() <= t.tolerance, "{r:?}");
    assert!(
        ev.iter()
            .any(|e| matches!(e, ZTiltEvent::Corrected { round: 1, .. }))
    );
    assert_eq!(m.homed(), [true, true, true]);
    // The gap grew toward +X (bed tilt +0.004 per mm), so the left screw
    // (`stepper-z`) moved the gantry away from the bed relative to the
    // right one, by the slope over the pivots' 260 mm (`motor_mm`: + is
    // away from the bed).
    let moved = rack(&sim) - rack0;
    assert!((moved - 0.004 * 260.0).abs() < 0.03, "{moved}");
    let c = ev.iter().find_map(|e| match e {
        ZTiltEvent::Corrected {
            round: 1,
            corrections,
        } => Some(corrections.clone()),
        _ => None,
    });
    let c = c.unwrap();
    assert_eq!(c[0].0, "stepper-z");
    assert!(c[0].1 > 0.5 && c[1].1 < -0.5, "{c:?}");
    // Logical Z is the gap along the whole gantry now.
    let us = 1.0 / spm(&cfg, Axis::Z);
    for x in [10.0, 60.0, 110.0, 160.0, 210.0] {
        for z in [2.0, 0.5] {
            let g = gap_at(&m, &sim, x, 110.0, z);
            assert!((g - z).abs() <= t.tolerance + us, "X{x} Z{z}: gap {g}");
        }
    }
    // A second run finds it level and moves nothing.
    let (r, _) = run(&m);
    let r = r.unwrap();
    assert_eq!(r.rounds, 0, "{r:?}");
    drop(m);
    sim.stop();
}

#[test]
fn sv06_ace_z_tilt_coarse_steps_with_two_motors() {
    // With max-skew 2 (the config) two motors can never need more than
    // max-correction each (their corrections are +c and -c); a larger
    // max-skew lets a tilt need more, and the coarse steps take it.
    let cfg = sv06_with("sv06-coarse", |t| {
        t.replace("max-skew 2 ", "max-skew 3 ")
            .replace("max-total-correction 2 ", "max-total-correction 2.5 ")
    });
    let t = cfg.z_tilt.clone().unwrap();
    // About 1.1 mm at each screw.
    let (m, sim) = bring_up(&cfg, &gantry(0.0085));
    m.home(&[]).unwrap();
    let (r, ev) = run(&m);
    let r = r.unwrap();
    println!("{r:?}");
    assert!(r.coarse_steps >= 1, "{r:?}");
    assert!(
        ev.iter()
            .any(|e| matches!(e, ZTiltEvent::CoarseHandover { .. }))
    );
    assert!(*r.spreads.last().unwrap() <= t.tolerance, "{r:?}");
    assert_eq!(m.homed(), [true, true, true]);
    drop(m);
    sim.stop();
}

#[test]
fn sv06_ace_z_tilt_past_the_bounds_is_refused() {
    let cfg = sv06();
    // 2.4 mm over the 200 mm between the points: about 1.56 mm at each
    // screw, so the motors would differ by 3.1 mm, past max-skew 2.
    let (m, sim) = bring_up(&cfg, &gantry(0.012));
    m.home(&[]).unwrap();
    let rack0 = rack(&sim);
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("refused before moving"), "{s}");
    assert!(s.contains("more than max-skew 2"), "{s}");
    assert!(s.contains("turn the screws by hand"), "{s}");
    // Review finding 6 of K-917: the screws carry the gantry; the advice
    // is the gap at each screw (the gap is larger toward +X, so smaller
    // at the right screw).
    assert!(
        s.contains("`stepper-z` make the nozzle-to-bed gap there about 1.56 mm larger")
            && s.contains("`stepper-z1` make the nozzle-to-bed gap there about 1.56 mm smaller"),
        "{s}"
    );
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert!(!ev.iter().any(|e| matches!(
        e,
        ZTiltEvent::Corrected { .. } | ZTiltEvent::CoarseCorrected { .. }
    )));
    assert!((rack(&sim) - rack0).abs() < 1e-9);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn sv06_ace_z_tilt_swapped_pivots_are_undone() {
    // The machine has the two screws the wrong way round; the simulated
    // printer the config's geometry.
    let real = sv06();
    let wrong = sv06_with("sv06-swap", |t| {
        t.replace("pivot \"stepper-z\" -20 110", "pivot \"stepper-z\" 240 110")
            .replace(
                "pivot \"stepper-z1\" 240 110",
                "pivot \"stepper-z1\" -20 110",
            )
    });
    let (sim, links) = SimPrinter::spawn(&real, &gantry(0.004)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let rack0 = rack(&sim);
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("diverging") && s.contains("undone"), "{s}");
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, ZTiltEvent::Corrected { .. }))
            .count(),
        1
    );
    let us = 1.0 / spm(&real, Axis::Z);
    assert!((rack(&sim) - rack0).abs() < us / 2.0);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn sv06_ace_z_tilt_with_one_z_motor_is_refused() {
    let t = sv06_text();
    let one = t
        .replace("z \"stepper-z\" \"stepper-z1\"", "z \"stepper-z\"")
        .replace(
            "    pivot \"stepper-z1\" 240 110      // UNVERIFIED: right lead screw\n",
            "",
        );
    let one = match one.split_once("stepper \"stepper-z1\"") {
        Some((a, b)) => format!("{a}{}", &b[b.find("}\n").unwrap() + 2..]),
        None => panic!("no stepper-z1"),
    };
    assert!(!one.contains("stepper-z1"), "{one}");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("machine-sv06-one-z-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, &one).unwrap();
    let e = PrinterConfig::load(&f, &opts()).unwrap_err().to_string();
    println!("{e}");
    assert!(e.contains("z-tilt needs at least two Z motors"), "{e}");
    assert!(e.contains("this config has 1"), "{e}");
}

/// The gap along the gantry at `y`: right end (X210) minus left (X10).
fn along(m: &Machine, sim: &SimPrinter, y: f64) -> f64 {
    gap_at(m, sim, 210.0, y, 5.0) - gap_at(m, sim, 10.0, y, 5.0)
}

/// Review findings 1 and 3 of K-917: a bed sloped across the gantry (along
/// Y), which the two motors cannot change. With the points on one line
/// along the gantry (the config) the slope does not reach the fit; with
/// points that span a plane the plane fit keeps only the slope along the
/// gantry and the spread is judged without the slope across it.
fn slope_across_the_gantry_stays(name: &str, cfg: &PrinterConfig, along_too: bool) {
    let cfg = cfg.clone();
    let t = cfg.z_tilt.clone().unwrap();
    let us = 1.0 / spm(&cfg, Axis::Z);
    if !along_too {
        // Only across: nothing to do, nothing moves.
        let so = SimOptions {
            bed_tilt: [0.0, 0.0, 0.004],
            ..sim_opts([60.0, 80.0, 20.0])
        };
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[]).unwrap();
        let rack0 = rack(&sim);
        let (r, ev) = run(&m);
        let r = r.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(r.rounds, 0, "{name}: {r:?}");
        assert!(r.rehome.is_none(), "{name}: {r:?}");
        assert!(
            !ev.iter().any(|e| matches!(e, ZTiltEvent::Corrected { .. })),
            "{name}"
        );
        assert!((rack(&sim) - rack0).abs() < 1e-9, "{name}");
        assert!(along(&m, &sim, 110.0).abs() < 1e-6, "{name}");
        drop(m);
        sim.stop();
    } else {
        // Along and across: the gantry is levelled along X at every Y,
        // and the slope across stays.
        let so = SimOptions {
            bed_tilt: [0.0, 0.004, 0.003],
            ..sim_opts([60.0, 80.0, 20.0])
        };
        let (m, sim) = bring_up(&cfg, &so);
        m.home(&[]).unwrap();
        let (r, _) = run(&m);
        let r = r.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(r.rounds >= 1, "{name}: {r:?}");
        assert!(*r.spreads.last().unwrap() <= t.tolerance, "{name}: {r:?}");
        for y in [20.0, 110.0, 200.0] {
            let a = along(&m, &sim, y);
            assert!(a.abs() <= t.tolerance + us, "{name}: Y{y}: {a}");
        }
        let across = gap_at(&m, &sim, 110.0, 200.0, 5.0) - gap_at(&m, &sim, 110.0, 20.0, 5.0);
        assert!((across - 0.003 * 180.0).abs() < 0.01, "{name}: {across}");
        drop(m);
        sim.stop();
    }
}

fn sv06_plane_points() -> PrinterConfig {
    sv06_with("sv06-plane", |t| {
        t.replace(
            "    point 10 110\n    point 210 110\n",
            "    point 10 20\n    point 210 20\n    point 110 200\n",
        )
    })
}

#[test]
fn sv06_ace_z_tilt_slope_only_across_line_points() {
    slope_across_the_gantry_stays("line", &sv06(), false);
}

#[test]
fn sv06_ace_z_tilt_slope_along_and_across_line_points() {
    slope_across_the_gantry_stays("line", &sv06(), true);
}

#[test]
fn sv06_ace_z_tilt_slope_only_across_plane_points() {
    slope_across_the_gantry_stays("plane", &sv06_plane_points(), false);
}

#[test]
fn sv06_ace_z_tilt_slope_along_and_across_plane_points() {
    slope_across_the_gantry_stays("plane", &sv06_plane_points(), true);
}

/// Review finding 4 of K-917: a two-motor coarse step whose prediction
/// check fails. The machine's pivots are declared far beyond the real
/// screws, so a step moves the bed at the points more than they predict;
/// the step is undone, parked, and Z stays homed.
#[test]
fn sv06_ace_z_tilt_coarse_step_with_wrong_pivots_is_undone() {
    let wide = |t: String| {
        t.replace("max-skew 2 ", "max-skew 3 ")
            .replace("max-total-correction 2 ", "max-total-correction 2.5 ")
    };
    let real = sv06_with("sv06-coarse-real", wide);
    let wrong = sv06_with("sv06-coarse-wrong", |t| {
        wide(t)
            .replace(
                "pivot \"stepper-z\" -20 110",
                "pivot \"stepper-z\" -200 110",
            )
            .replace(
                "pivot \"stepper-z1\" 240 110",
                "pivot \"stepper-z1\" 420 110",
            )
    });
    assert_eq!(wrong.z_tilt.as_ref().unwrap().coarse_off, None);
    // 0.004 per mm: 1.24 mm at the declared screws, past max-correction 1.
    let (sim, links) = SimPrinter::spawn(&real, &gantry(0.004)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let rack0 = rack(&sim);
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("coarse step 1:") && s.contains("undone"), "{s}");
    assert!(s.contains("Z stays homed"), "{s}");
    assert!(ev.iter().any(
        |e| matches!(e, ZTiltEvent::CoarseChecked { residual, limit, .. } if residual > limit)
    ));
    assert!(!ev.iter().any(|e| matches!(
        e,
        ZTiltEvent::CoarseHandover { .. } | ZTiltEvent::Corrected { .. }
    )));
    let us = 1.0 / spm(&real, Axis::Z);
    assert!((rack(&sim) - rack0).abs() < us / 2.0);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Review finding 3 of K-917: a run that cannot finish says why. Three
/// points along the gantry over a bed that is not flat (a bowl, 0.08 mm
/// deeper at the ends than in the middle): the fit is level, the rounds
/// move no motor, and the run ends naming the bed, not the pivots.
#[test]
fn sv06_ace_z_tilt_on_a_bed_that_is_not_flat_says_so() {
    let cfg = sv06_with("sv06-bowl", |t| {
        t.replace(
            "    point 210 110\n",
            "    point 210 110\n    point 110 110\n",
        )
        .replace("max-iterations 5\n", "max-iterations 2\n")
    });
    let so = SimOptions {
        bed_surface: kiseki_machine::sim::BedSurface {
            centre: (110.0, 110.0),
            radius: 100.0,
            bowl: 0.08,
            ..Default::default()
        },
        ..sim_opts([60.0, 80.0, 20.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    let rack0 = rack(&sim);
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("could not reach the tolerance in 2 rounds"),
        "{s}"
    );
    assert!(
        s.contains("the last round moved no Z motor by a whole microstep, so what is left is no tilt the motors can correct: a bed that is not flat"),
        "{s}"
    );
    assert!(!s.contains("pivot coordinates"), "{s}");
    assert!(!s.contains("diverging"), "{s}");
    assert!((rack(&sim) - rack0).abs() < 1e-9);
    assert_eq!(m.homed(), [true, true, true]);
    drop(m);
    sim.stop();
}

/// A daemon killed and started again on a UART device (no session signal
/// on a UART): the new host stays silent on the port for the quiet period
/// (`devices::wait_out_uart_hosts`, what `open_links_with` runs after
/// opening the ports), so it meets a device whose old session the
/// host-loss timer ended: drivers released, the `HostLost` fault latched
/// and reported at the new bring-up. Without the wait, a host starting at
/// once would meet the old session still running (drivers enabled).
#[test]
fn a_restarted_host_waits_out_the_old_session_on_the_uart_device() {
    use kiseki_machine::sim::Reattach;
    use std::time::Duration;
    let cfg = sv06();
    let main = cfg.devices.iter().position(|d| d.name == "main").unwrap();
    assert_eq!(cfg.devices[main].link.kind, kiseki_config::LinkClass::Uart);
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([60.0, 80.0, 20.0])).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).expect("a virtual link"))
        .collect();
    let links = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let on = |sim: &SimPrinter| sim.device(main).outputs().enabled.iter().any(|e| *e);
    assert!(on(&sim), "the old session energised the motors");
    // `kill -9`: the links die with the process, nothing is made safe.
    for p in &ports {
        p.sever();
    }
    let clk = sim.clock().clone();
    let _ = clk.spawn_daemon("killed-host", move || drop(m));
    // The restarted daemon opens the ports a second later. Had it started
    // its bring-up now, the old session would still be running.
    clk.sleep(Duration::from_secs(1));
    assert!(
        on(&sim),
        "the old session is still up a second after the kill"
    );
    let quiet = kiseki_machine::devices::uart_quiet_period(&cfg, None).unwrap();
    assert_eq!(quiet, Duration::from_secs(7));
    let said = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let s2 = said.clone();
    let progress = kiseki_host::can_discovery::Progress::new(move |m| {
        *s2.lock().unwrap() = m.to_string();
    });
    let waited = kiseki_machine::devices::wait_out_uart_hosts(&cfg, None, &clk, Some(&progress));
    assert_eq!(waited, quiet);
    assert!(
        said.lock().unwrap().contains("UART device `main`"),
        "{said:?}"
    );
    assert!(!on(&sim), "the old session ended within the quiet period");
    // The new bring-up finds the old session's end as a held `HostLost`.
    let links = ports.iter_mut().map(Reattach::link).collect();
    let mut held = Vec::new();
    let m = Machine::start_with(cfg.clone(), links, MachineOptions::default(), &mut |f| {
        held.push(f.clone())
    })
    .unwrap();
    assert!(
        held.iter()
            .any(|f| f.device == "main" && f.fault.code == kiseki_proto::FaultCode::HostLost),
        "{held:?}"
    );
    drop(m);
    sim.stop();
}

/// The quiet period covers the longest host-loss timeout the UART devices
/// may run: the previous session's (a reload), this config's, at least the
/// default; plus 2 s. No UART device, no wait.
#[test]
fn the_uart_quiet_period_covers_the_previous_sessions_timeout() {
    use kiseki_machine::devices::{longest_uart_host_loss, uart_quiet_period};
    use std::time::Duration;
    let s = Duration::from_secs;
    let cfg = sv06();
    assert_eq!(longest_uart_host_loss(&cfg), Some(s(5)));
    assert_eq!(uart_quiet_period(&cfg, None), Some(s(7)));
    assert_eq!(uart_quiet_period(&cfg, Some(s(10))), Some(s(12)));
    let long = sv06_with("uart-loss-12", |t| {
        t.replace(
            r#"link "uart" path="/dev/ttyS1" id="sv06-main""#,
            "link \"uart\" path=\"/dev/ttyS1\" id=\"sv06-main\"\n    host-loss-timeout 12",
        )
    });
    assert_eq!(longest_uart_host_loss(&long), Some(s(12)));
    assert_eq!(uart_quiet_period(&long, Some(s(3))), Some(s(14)));
    let usb = config("corexy-4z-ebb36.kdl");
    assert_eq!(uart_quiet_period(&usb, Some(s(10))), None);
}
