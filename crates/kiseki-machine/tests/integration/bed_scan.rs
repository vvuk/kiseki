// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bed mesh by scanning (`docs/eddy-probe.md`, "Bed mesh by
//! scanning") on the simulator, in virtual time: against the simulated bed
//! and the static mesh, on the Ender 3 test fixture (coil at the nozzle, on
//! the motors' board) and the eddy Trident (CoreXY, coil 20 mm behind the
//! nozzle, on the toolhead board); and every way a row is refused.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::PrinterConfig;
use kiseki_config::mesh::BedMeshConfig;
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

const ENDER_START: [f64; 3] = [30.0, 25.0, 12.0];
const TRIDENT_START: [f64; 3] = [150.0, 150.0, 30.0];

fn ender() -> PrinterConfig {
    config("ender3-skr-mini-test-fixture.kdl")
}

fn trident() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/sim/trident-eddy.kdl"), &opts()).unwrap(),
    )
}

fn mesh_cfg(cfg: &mut PrinterConfig) -> &mut BedMeshConfig {
    cfg.bed_mesh.as_mut().unwrap()
}

/// A bowl, a twist and bumps on a tilted bed.
fn curved(start: [f64; 3], c: f64) -> SimOptions {
    SimOptions {
        bed_tilt: [0.0, 0.0004, -0.0003],
        bed_surface: BedSurface {
            centre: (c, c),
            radius: c,
            bowl: 0.3,
            twist: 0.1,
            bumps: 0.03,
            bump_count: 6,
            bump_width: c / 4.0,
            bump_seed: 7,
        },
        ..sim_opts(start)
    }
}

fn tilted(start: [f64; 3], tilt: [f64; 3]) -> SimOptions {
    SimOptions {
        bed_tilt: tilt,
        ..sim_opts(start)
    }
}

fn up(cfg: &PrinterConfig, o: &SimOptions) -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(cfg, o);
    m.home(&[]).unwrap();
    (m, sim)
}

fn run(
    m: &Machine,
    area: Option<MeshArea>,
    how: MeshMethod,
) -> (Result<BedMesh, MachineError>, Vec<MeshEvent>) {
    let mut ev = Vec::new();
    let r = m.bed_mesh_calibrate_with(area, Some(how), &mut |e| ev.push(e.clone()));
    (r, ev)
}

fn scan(m: &Machine) -> Result<BedMesh, MachineError> {
    run(m, None, MeshMethod::Scan).0
}

/// Mesh value plus the injected gap at every grid point, less their mean:
/// the mesh's error in shape, row by row.
fn errors(mesh: &BedMesh, o: &SimOptions) -> Vec<Vec<f64>> {
    let mut v: Vec<Vec<f64>> = (0..mesh.count.1)
        .map(|j| {
            (0..mesh.count.0)
                .map(|i| {
                    let (x, y) = mesh.point(i, j);
                    let gap = o.bed_tilt[0]
                        + o.bed_tilt[1] * x
                        + o.bed_tilt[2] * y
                        + o.bed_surface.gap(x, y);
                    mesh.z[j * mesh.count.0 + i] + gap
                })
                .collect()
        })
        .collect();
    let n = (mesh.count.0 * mesh.count.1) as f64;
    let mean = v.iter().flatten().sum::<f64>() / n;
    v.iter_mut().flatten().for_each(|e| *e -= mean);
    v
}

fn worst(e: &[Vec<f64>]) -> f64 {
    e.iter().flatten().fold(0.0, |a, v| a.max(v.abs()))
}

/// The time error of the samples' placing that the difference between
/// forward and backward rows shows, s: a sample taken `dt` later than
/// thought is read `v dt` further along its row, higher in one direction
/// and lower in the other on a bed sloping along X. Inner columns (the
/// rows' ends are slower).
fn row_time_error(e: &[Vec<f64>], slope: f64, v: f64) -> f64 {
    let nx = e[0].len();
    let side = |odd: usize| {
        let r: Vec<f64> = e
            .iter()
            .skip(odd)
            .step_by(2)
            .flat_map(|r| r[1..nx - 1].iter().copied())
            .collect();
        r.iter().sum::<f64>() / r.len() as f64
    };
    (side(0) - side(1)) / (2.0 * v * slope)
}

/// The eddy stream is off: nothing arrives any more.
fn assert_stream_idle(m: &Machine, cfg: &PrinterConfig) {
    let d = cfg.eddy_probe.as_ref().unwrap().device;
    m.clock().sleep(Duration::from_millis(50));
    let mut got = 0;
    for k in 0..2 {
        got = m.with_devices(|devs, _| {
            let _ = devs[d].client.pump(Duration::from_millis(1));
            devs[d].client.take_eddy_probe().len()
        });
        if k == 0 {
            m.clock().sleep(Duration::from_millis(100));
        }
    }
    assert_eq!(got, 0, "the eddy stream still runs");
}

fn refused(r: &Result<BedMesh, MachineError>, what: &str) {
    println!("{r:?}");
    assert!(
        matches!(r, Err(MachineError::Mesh(s)) if s.contains(what) && s.contains("no mesh applied")),
        "want `{what}`: {r:?}"
    );
}

/// Static and scanned mesh of the same bed on `cfg`: both the bed's shape,
/// the scan sooner.
fn compare(name: &str, cfg: &PrinterConfig, o: &SimOptions) {
    let (m, sim) = up(cfg, o);
    let clk = m.clock();
    let t0 = clk.now();
    let (st, ev_static) = run(&m, None, MeshMethod::Static);
    let t_static = clk.elapsed(t0);
    let st = st.unwrap();
    let t0 = clk.now();
    let (sc, ev) = run(&m, None, MeshMethod::Scan);
    let t_scan = clk.elapsed(t0);
    let sc = sc.unwrap();
    assert!(m.guard_stop().is_none());
    let (e_static, e_scan) = (worst(&errors(&st, o)), worst(&errors(&sc, o)));
    let apart =
        st.z.iter()
            .zip(&sc.z)
            .fold(0.0f64, |a, (x, y)| a.max((x - y).abs()));
    println!(
        "{name} {}x{}: static {:.2} s, scan {:.2} s; error static {e_static:.4}, scan {e_scan:.4} mm, apart {apart:.4} mm",
        st.count.0,
        st.count.1,
        t_static.as_secs_f64(),
        t_scan.as_secs_f64()
    );
    assert!(e_scan <= 0.005 && apart <= 0.005, "{e_scan} {apart}");
    assert!(t_scan < t_static, "{t_scan:?} {t_static:?}");
    // The same progress events, in the same order.
    let at = |ev: &[MeshEvent]| -> Vec<Option<(usize, usize)>> {
        ev.iter()
            .map(|e| match e {
                MeshEvent::Point { n, total, .. } => Some((*n, *total)),
                MeshEvent::Reference { .. } => None,
            })
            .collect()
    };
    assert_eq!(at(&ev), at(&ev_static));
    assert_eq!((sc.min, sc.max, sc.count), (st.min, st.max, st.count));
    assert_eq!(m.bed_mesh().unwrap(), (sc, true));
    assert_stream_idle(&m, cfg);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn ender_scan_matches_the_bed_and_the_static_mesh() {
    let cfg = ender();
    compare("ender", &cfg, &curved(ENDER_START, 117.5));
}

#[test]
fn ender_fine_grid_scan() {
    let mut cfg = ender();
    mesh_cfg(&mut cfg).count = (15, 15);
    compare("ender", &cfg, &curved(ENDER_START, 117.5));
}

/// The coil 20 mm behind the nozzle and on another device than the motors,
/// whose clocks drift apart.
#[test]
fn trident_scan_matches_the_bed_and_the_static_mesh() {
    let mut cfg = trident();
    // Its static travels run at 200 mm/s: at the default scan speed a grid
    // this coarse (70 mm between points) takes longer to scan.
    mesh_cfg(&mut cfg).scan_speed = 120.0;
    assert_eq!(cfg.probe_xy_offset(), (0.0, 20.0));
    let sensor = cfg.eddy_probe.as_ref().unwrap().device;
    assert!(cfg.steppers.iter().any(|s| s.motor.device != sensor));
    let mut o = curved(TRIDENT_START, 150.0);
    o.drift_ppm = vec![40.0, -30.0];
    compare("trident", &cfg, &o);
}

/// The simulated chip averages the height over a window that ends when it
/// delivers the sample, half a poll (0.5 ms) after the conversion the
/// sample's tick is the middle of.
const SIM_LATE: f64 = 0.5e-3;

/// Samples are placed at the right time: on a bed sloping along X, forward
/// and backward rows agree (no comb) but for what the simulated chip adds
/// ([`SIM_LATE`]), to 0.2 ms of the 4 ms conversion.
#[test]
fn forward_and_backward_rows_agree() {
    let v = 100.0;
    let slope = 0.003;
    for (name, mut cfg, start) in [
        ("ender", ender(), ENDER_START),
        ("trident", trident(), TRIDENT_START),
    ] {
        let mc = mesh_cfg(&mut cfg);
        (mc.count, mc.scan_speed) = ((6, 8), v);
        let mut o = tilted(start, [0.0, slope, 0.0]);
        o.drift_ppm = vec![40.0, -30.0];
        let (m, sim) = up(&cfg, &o);
        let e = errors(&scan(&m).unwrap(), &o);
        let dt = row_time_error(&e, slope, v);
        println!(
            "{name}: time error {:.3} ms, worst {:.4} mm",
            dt * 1e3,
            worst(&e)
        );
        assert!((dt + SIM_LATE).abs() < 0.2e-3, "{name}: {dt}");
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Runs a scan and, in the middle of a forward row past Y `y_min`, `act`.
/// The result and the X where it acted.
fn act_in_a_row(
    m: &Machine,
    sim: &SimPrinter,
    y_min: f64,
    act: &(dyn Fn() + Sync),
) -> (Result<BedMesh, MachineError>, f64) {
    std::thread::scope(|s| {
        let h = m.clock().spawn_scoped(s, "scan", || scan(m)).unwrap();
        let (mut x, mut last) = (f64::NAN, sim.toolhead());
        for _ in 0..60_000 {
            m.clock().sleep(Duration::from_millis(1));
            let t = sim.toolhead();
            let along = t[0] - last[0] > 0.02 && (t[1] - last[1]).abs() < 1e-9;
            if along && t[1] > y_min && (100.0..150.0).contains(&t[0]) {
                x = t[0];
                break;
            }
            last = t;
        }
        assert!(x.is_finite(), "never in a row");
        act();
        (h.join().unwrap(), x)
    })
}

/// Between a row's acceleration and deceleration the toolhead never slows.
#[test]
fn no_stop_inside_a_row() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &curved(ENDER_START, 117.5));
    let done = std::sync::atomic::AtomicBool::new(false);
    let track = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "scan", || {
                let r = scan(&m);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                r
            })
            .unwrap();
        let mut track = Vec::new();
        for _ in 0..20_000 {
            if done.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            track.push(sim.toolhead());
            m.clock().sleep(Duration::from_millis(10));
        }
        h.join().unwrap().unwrap();
        track
    });
    let mc = cfg.bed_mesh.as_ref().unwrap();
    let mut n = 0;
    for w in track.windows(2) {
        let in_row = w.iter().all(|t| {
            (mc.min.0 + 10.0..mc.max.0 - 10.0).contains(&t[0])
                && (0..5).any(|j| (t[1] - (mc.min.1 + 48.75 * f64::from(j))).abs() < 0.02)
        });
        // The Z descent before the first row and the zero reading after the
        // last stand at the homing point.
        let homing_point = w.iter().all(|t| (t[0] - 117.5).abs() < 0.02);
        if in_row && !homing_point && w[0][1] == w[1][1] {
            n += 1;
            let v = (w[1][0] - w[0][0]).abs() / 0.010;
            assert!(v > 0.9 * mc.scan_speed, "{v} mm/s at {:?}", w[0]);
        }
    }
    println!("{n} stretches of 10 ms");
    assert!(n > 5 * 300, "{n}");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn scan_of_a_sub_region() {
    let cfg = ender();
    let o = curved(ENDER_START, 117.5);
    let (m, sim) = up(&cfg, &o);
    let (r, ev) = run(&m, Some(((150.0, 150.0), (200.0, 200.0))), MeshMethod::Scan);
    let mesh = r.unwrap();
    assert_eq!((mesh.count, ev.len()), ((3, 3), 10));
    let e = worst(&errors(&mesh, &o));
    assert!(e <= 0.005, "{e}");
    m.shutdown().unwrap();
    sim.stop();
}

/// The config's `method "scan"` is what a run without one uses.
#[test]
fn the_configs_method_is_the_default() {
    let mut cfg = ender();
    mesh_cfg(&mut cfg).method = MeshMethod::Scan;
    let (m, sim) = up(&cfg, &curved(ENDER_START, 117.5));
    let clk = m.clock();
    let t0 = clk.now();
    m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    let by_default = clk.elapsed(t0);
    let t0 = clk.now();
    run(&m, None, MeshMethod::Static).0.unwrap();
    assert!(by_default < clk.elapsed(t0));
    m.shutdown().unwrap();
    sim.stop();
}

/// The bed rises in mid-row beyond what the guard allows: the row stops
/// there, the mesh held stays, the stream is off, and the machine goes on.
#[test]
fn a_bump_in_a_row_stops_the_scan() {
    for (cfg, start) in [(ender(), ENDER_START), (trident(), TRIDENT_START)] {
        let (m, sim) = up(&cfg, &tilted(start, [0.0; 3]));
        let old = scan(&m).unwrap();
        sim.reset_min_nozzle_gap();
        // The bed climbs 2 % along X from X120 on, at once.
        let (r, x) = act_in_a_row(&m, &sim, 60.0, &|| {
            sim.set_bed_tilt([0.02 * 120.0, -0.02, 0.0]);
        });
        refused(&r, "travel stopped by the eddy travel guard");
        let gs = m.guard_stop().unwrap();
        println!(
            "from X{x:.1}: {gs:?}, nozzle gap {:.3}",
            sim.min_nozzle_gap()
        );
        assert!(sim.min_nozzle_gap() > 0.5);
        assert!(
            !gs.at_start && gs.stop_speed <= KEEP_HOMED_SPEED + 1e-9,
            "{gs:?}"
        );
        assert_eq!(m.bed_mesh().unwrap().0, old, "the earlier mesh stays");
        assert_stream_idle(&m, &cfg);
        assert_eq!(m.state(), State::Ready);
        assert_eq!(m.homed(), [true; 3], "stopped at scan speed");
        sim.set_bed_tilt([0.0; 3]);
        scan(&m).unwrap();
        m.shutdown().unwrap();
        sim.stop();
    }
}

#[test]
fn a_far_sample_in_a_row_refuses() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    let old = scan(&m).unwrap();
    let p = sim.eddy_probe().unwrap();
    // Far for 10 ms: two or three samples, between two grid points.
    let (r, x) = act_in_a_row(&m, &sim, 60.0, &|| {
        p.lock().unwrap().fault = SimEddyProbeFault::Far;
        m.clock().sleep(Duration::from_millis(10));
        p.lock().unwrap().fault = SimEddyProbeFault::None;
    });
    println!("at X{x:.1}");
    refused(&r, "the probe reads far");
    let msg = r.unwrap_err().to_string();
    let at: f64 = msg
        .split("reading at X")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .unwrap();
    assert!((at - x).abs() < 2.0, "names X{at}, was at X{x}");
    assert_eq!(m.bed_mesh().unwrap().0, old);
    assert_stream_idle(&m, &cfg);
    assert_eq!(m.state(), State::Ready);
    scan(&m).unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// An erroring coil in a row stops the motors on the device and faults the
/// machine, as in every guarded travel.
#[test]
fn an_error_sample_in_a_row_faults() {
    let cfg = trident();
    let (m, sim) = up(&cfg, &tilted(TRIDENT_START, [0.0; 3]));
    let p = sim.eddy_probe().unwrap();
    let (r, _) = act_in_a_row(&m, &sim, 60.0, &|| {
        p.lock().unwrap().fault = SimEddyProbeFault::Amplitude;
    });
    println!("{r:?}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("amplitude too low") && s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!(m.bed_mesh().is_none());
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(200));
    assert_eq!(a, sim.motor_steps(), "still moving");
    let _ = m.shutdown();
    sim.stop();
}

/// A chip clock 7 % fast (an internal oscillator's) gives more samples
/// than the device may send: static readings work, a scan is refused and
/// says what to do. (The coil's frequencies are scaled with the clock, so
/// every reading stays right.)
#[test]
fn samples_the_device_drops_refuse() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    let p = sim.eddy_probe().unwrap();
    {
        let s = &mut p.lock().unwrap().spec;
        s.external_hz *= 1.07;
        s.f_far *= 1.07;
        s.delta *= 1.07;
    }
    run(&m, None, MeshMethod::Static).0.unwrap();
    let old = m.bed_mesh().unwrap();
    let r = scan(&m);
    refused(&r, "faster than the device can send");
    refused(&r, "lower `sample-rate` or use METHOD=static");
    assert_eq!(m.bed_mesh().unwrap(), old);
    assert_stream_idle(&m, &cfg);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Batches lost on the link are counted by nobody: the hole in the ticks
/// shows them.
#[test]
fn samples_lost_on_the_link_refuse() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    let (r, x) = act_in_a_row(&m, &sim, 60.0, &|| {
        sim.device(0).mute(true);
        m.clock().sleep(Duration::from_millis(40));
        sim.device(0).mute(false);
    });
    println!("at X{x:.1}");
    refused(&r, "no samples with the nozzle between");
    assert_stream_idle(&m, &cfg);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn a_noisy_probe_is_refused() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    // About +-0.09 mm at the scan height.
    sim.eddy_probe().unwrap().lock().unwrap().spec.noise_hz = 1000.0;
    refused(&scan(&m), "sample-tolerance");
    assert!(m.bed_mesh().is_none());
    assert_stream_idle(&m, &cfg);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn abort_in_a_row_stops_it() {
    let cfg = ender();
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    let (r, x) = act_in_a_row(&m, &sim, 60.0, &|| m.abort());
    let stopped = sim.toolhead();
    println!("{r:?} at X{x:.1}, stopped at {stopped:?}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("abort") && s.contains("no mesh applied")),
        "{r:?}"
    );
    assert!((stopped[0] - x).abs() < 5.0, "{x} {stopped:?}");
    assert!(m.bed_mesh().is_none());
    assert_stream_idle(&m, &cfg);
    let _ = m.shutdown();
    sim.stop();
}

/// A toolhead whose eddy probe shares its DMA with the accelerometer: the
/// scan holds the probe, gives it back, and is refused while the
/// accelerometer runs.
#[test]
fn a_shared_dma_probe_is_held_and_given_back() {
    use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate};
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/sim/ender3-zero-toolhead.kdl"), &opts()).unwrap(),
    );
    cfg.bed_mesh = Some(BedMeshConfig {
        min: (60.0, 60.0),
        max: (150.0, 150.0),
        count: (3, 3),
        ..ender().bed_mesh.unwrap()
    });
    let o = tilted([100.0, 100.0, 30.0], [0.0, 0.0004, 0.0]);
    let (m, sim) = up(&cfg, &o);
    let e = worst(&errors(&scan(&m).unwrap(), &o));
    assert!(e <= 0.005, "{e}");
    assert_stream_idle(&m, &cfg);
    let dev = cfg.eddy_probe.as_ref().unwrap().device;
    m.with_devices(|d, _| {
        d[dev]
            .client
            .configure_accel(&AccelConfig {
                accel: 0,
                kind: AccelKind::Lis2dw12,
                rate: AccelRate::Hz1600,
                range: AccelRange::G16,
            })
            .unwrap();
        d[dev].client.accel_start(0, 60).unwrap();
    });
    let r = scan(&m);
    refused(&r, "accelerometer");
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Refused before anything moves: a probe that must touch, and a scan the
/// config does not allow although it loads for static readings.
#[test]
fn refused_before_moving() {
    let cases: [(PrinterConfig, [f64; 3], &str); 3] = [
        (
            config("trident-manta-ebb36.kdl"),
            [150.0, 150.0, 50.0],
            "METHOD=scan needs the eddy probe",
        ),
        (
            {
                let mut c = ender();
                c.probing.guard.off = true;
                c
            },
            ENDER_START,
            "a scan needs the eddy travel guard",
        ),
        (
            {
                let mut c = ender();
                mesh_cfg(&mut c).scan_speed = 200.0;
                c
            },
            ENDER_START,
            "scan-speed 200 mm/s gives a grid point at a row end only",
        ),
    ];
    for (cfg, start, want) in cases {
        let (m, sim) = up(&cfg, &sim_opts(start));
        let before = sim.motor_steps();
        let r = scan(&m);
        println!("{r:?}");
        assert!(
            matches!(&r, Err(MachineError::Refused(s)) if s.contains(want) && s.contains("nothing moved")),
            "{r:?}"
        );
        assert_eq!(sim.motor_steps(), before);
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// The guard height on a row is the one `scan-speed` needs: here the slope
/// rule outweighs `guard-height`, and the probing speed would give less.
#[test]
fn the_guard_height_on_a_row_follows_scan_speed() {
    let mut cfg = trident();
    cfg.probing.speed = 20.0;
    cfg.probing.guard.slope_pct = 5.0;
    mesh_cfg(&mut cfg).scan_speed = 120.0;
    let (m, sim) = up(&cfg, &tilted(TRIDENT_START, [0.0; 3]));
    let (r, _) = act_in_a_row(&m, &sim, 60.0, &|| {
        sim.set_bed_tilt([0.02 * 120.0, -0.02, 0.0]);
    });
    refused(&r, "travel stopped by the eddy travel guard");
    // 0.05 x (20 mm probe offset + 120 mm/s x 11 ms) + 0.1 mm.
    let h = m.guard_stop().unwrap().guard_height;
    assert!((h - 1.166).abs() < 1e-6, "{h}");
    m.shutdown().unwrap();
    sim.stop();
}

/// A motor device whose motion interrupt is held off for `held_ms` during a
/// row: below one conversion late the mesh is as good, beyond it the row is
/// refused.
fn late_motor_in_a_row(held_ms: u32) {
    for (cfg, start) in [(ender(), ENDER_START), (trident(), TRIDENT_START)] {
        let main = cfg.steppers[0].motor.device;
        let o = tilted(start, [0.0, 0.0004, 0.0]);
        let (m, sim) = up(&cfg, &o);
        let hz = m.with_devices(|d, _| d[main].info.caps.tick_rate_hz);
        let (r, _) = act_in_a_row(&m, &sim, 60.0, &|| {
            sim.device(main).starve_motion(hz / 5, hz / 1000 * held_ms);
            m.clock().sleep(Duration::from_millis(450));
            sim.device(main).starve_motion(0, 0);
        });
        if held_ms < 6 {
            let e = worst(&errors(&r.unwrap(), &o));
            assert!(e <= 0.005, "{held_ms} ms: {e}");
        } else {
            refused(&r, "late during the row");
            assert!(m.bed_mesh().is_none());
            assert_eq!(m.state(), State::Ready);
        }
        assert_stream_idle(&m, &cfg);
        m.shutdown().unwrap();
        sim.stop();
    }
}

#[test]
fn a_motor_1_ms_late_in_a_row_is_within_a_sample() {
    late_motor_in_a_row(1);
}

#[test]
fn a_motor_3_ms_late_in_a_row_is_within_a_sample() {
    late_motor_in_a_row(3);
}

#[test]
fn a_motor_6_ms_late_in_a_row_refuses() {
    late_motor_in_a_row(6);
}

/// An abort 10 ms after a forward row's end, while the host still waits
/// for the row's last samples or has moved on.
#[test]
fn abort_just_after_a_rows_end() {
    let mut cfg = ender();
    let end = mesh_cfg(&mut cfg).max.0;
    let (m, sim) = up(&cfg, &tilted(ENDER_START, [0.0; 3]));
    let old = scan(&m).unwrap();
    let clk = m.clock();
    let r = std::thread::scope(|s| {
        let h = clk.spawn_scoped(s, "scan", || scan(&m)).unwrap();
        let mut hit = false;
        for _ in 0..200_000 {
            clk.sleep(Duration::from_micros(500));
            let t = sim.toolhead();
            if t[1] > 60.0 && (end - t[0]).abs() < 0.004 {
                hit = true;
                break;
            }
        }
        assert!(hit, "never at a row's end");
        clk.sleep(Duration::from_millis(10));
        m.abort();
        h.join().unwrap()
    });
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("abort")),
        "{r:?}"
    );
    assert_eq!(m.bed_mesh().unwrap().0, old, "the earlier mesh stays");
    assert_stream_idle(&m, &cfg);
    let _ = m.shutdown();
    sim.stop();
}
