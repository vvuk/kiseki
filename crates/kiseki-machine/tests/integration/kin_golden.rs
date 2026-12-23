// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Golden output of the kinematics, recorded on `main` before the
//! kinematics seam. Six fixed simulator jobs in virtual time (on four
//! configs; the Trident's split in three to keep each test short) and
//! every segment request each simulated device receives is pinned per
//! motor (stream start flag, with a stream start's tick and end flag,
//! duration, d1, d2, d3: FNV-1a over the
//! debug text, with the count), so are the TMC2209 register writes per
//! device (`<device>/tmc`, one entry per chip), and so are the homing, probing, Z tilt,
//! mesh, guard stop and resonance reports and the final positions (f64 as
//! `to_bits`; the machine's, the status's and the telemetry's toolhead
//! position), as one more stream per fixture (`events`):
//!
//! - `ender3`: cartesian (`ender3-skr-mini-test-fixture.kdl`): switch X/Y
//!   and eddy Z homing (guarded travel to the `xy-position`), `move_to`,
//!   `force_move` and Z homed again, a print with X/Y shapers and pressure
//!   advance;
//! - `trident_ztilt`, `trident_mesh_print`: CoreXY with three Z motors
//!   (`trident-manta-ebb36.kdl`, fewer and faster probe touches): sensorless
//!   X/Y and switch Z homing on a tilted, warped bed, then Z tilt; or a bed
//!   mesh and a print with different X and Y shapers and pressure advance
//!   under the mesh;
//! - `trident_bind`: the Trident again, with limits that bind (3 steps per
//!   tick, `max-accel` on the belts: diagonal moves are capped by the
//!   belts' shares), Y homed first from its far end (the sensorless
//!   back-off on both belts) and a CoreXY `force_move`; no other fixture
//!   makes a per-motor limit bind or reaches those two;
//! - `trident_eddy`: CoreXY, eddy Z (`configs/sim/trident-eddy.kdl`): eddy
//!   Z homing, a guarded probe, a probe the travel guard stops, X/Y homed
//!   again;
//! - `corexy_accel`: CoreXY with four Z motors
//!   (`configs/sim/corexy-accel-ebb36.kdl`): homing, a resonance
//!   excitation on X.
//!
//! Each fixture runs twice in the test, the second time with random
//! real-time yields at every thread hand-off (`World::set_perturbation`),
//! and the two records must be equal: the digests do not depend on thread
//! timing, hash-map order or wall time.
//!
//! A table test pins both position maps and the per-motor shares bit for
//! bit for cartesian, CoreXY and several-Z layouts.
//!
//! A failure names the fixture, the device, the motor and the first
//! divergence: for a short stream (`events`, `tmc`, up to 48 entries: a
//! checkpoint digest per entry) the exact entry, with both prefix digests
//! and the entry's text; for a segment stream the window of 16 entries
//! ([`CHUNK`]) holding it. The full text of
//! every stream is written under `$CARGO_TARGET_TMPDIR/kin-golden/` for a
//! diff against the same dump on the recorded base.
//!
//! **Re-recording.** `KISEKI_GOLDEN_PRINT=1 cargo test-quick -E
//! 'test(/kin_golden::/)' --no-capture` prints the constants to paste.
//! Re-record ONLY for an intended change of motion output, giving the
//! reason in the commit; never to make a kinematics slice pass: those must
//! produce exactly this output (proposal section 4, "Guarantee").
//! The fixtures read `trident-manta-ebb36.kdl`,
//! `ender3-skr-mini-test-fixture.kdl` and the `configs/sim/` files: a change
//! to one of those configs (a threshold, a current, a speed) moves the
//! digests too; it re-records on `main`, in the commit that changes the
//! config, with that reason. A kinematics slice never re-records.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, KinematicsKind, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_machine::kinematics::{Kinematics, KinematicsModel};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

/// Per stream ("device/motor" or "events"): the entries' debug text.
type Rec = BTreeMap<String, Vec<String>>;

/// Segments per checkpoint (a prefix digest every this many entries).
const CHUNK: usize = 16;

fn fnv(h: u64, s: &str) -> u64 {
    s.bytes().fold(h, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Checkpoint spacing for a stream of `n` entries: every entry for a short
/// stream (the reports, the TMC writes), so a failure names the entry;
/// every [`CHUNK`] entries for a segment stream.
fn chunk_for(n: usize) -> usize {
    if n <= 3 * CHUNK { 1 } else { CHUNK }
}

/// (count, digest, checkpoints): the checkpoints are the low 16 bits of
/// the prefix digest after every `chunk` entries, as hex.
fn digest_with(v: &[String], chunk: usize) -> (usize, u64, String) {
    let mut h = 0xcbf2_9ce4_8422_2325;
    let mut cp = String::new();
    for (i, s) in v.iter().enumerate() {
        h = fnv(h, s);
        if (i + 1) % chunk == 0 {
            write!(cp, "{:04x}", h & 0xffff).unwrap();
        }
    }
    (v.len(), h, cp)
}

fn digest(v: &[String]) -> (usize, u64, String) {
    digest_with(v, chunk_for(v.len()))
}

fn shaper(kind: ShaperKind, frequency: f64) -> ShaperConfig {
    ShaperConfig {
        kind,
        frequency,
        damping: 0.1,
    }
}

fn bits(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}

/// The machine's position (toolhead and motors bit for bit) and the
/// simulated motors' steps.
fn position(m: &Machine, sim: &SimPrinter) -> String {
    let p = m.position();
    let mut s = format!(
        "position homed {:?} toolhead {:?} motors",
        p.homed,
        p.toolhead.map(|v| v.map(bits))
    );
    for mp in &p.motors {
        write!(
            s,
            " {}:{}:{} {} {}",
            mp.stepper,
            mp.device,
            mp.index,
            mp.usteps,
            bits(mp.mm)
        )
        .unwrap();
    }
    write!(s, " sim {:?}", sim.motor_steps()).unwrap();
    // The status's and the telemetry's toolhead positions (their own
    // motors -> toolhead calls).
    let st = m.status().position;
    let tel = m.telemetry_snapshot().1;
    write!(
        s,
        " status {:?} telemetry {:?}",
        st.map(|v| v.map(bits)),
        tel.map(|v| v.map(bits))
    )
    .unwrap();
    s
}

fn moved(r: &MoveReport) -> String {
    format!("move {} {} {:?}", r.distance, r.duration, r.motors)
}

/// A small print around `c`: travel, unretract, a circle perimeter, a
/// zig-zag infill, retraction, per layer.
fn print(m: &Machine, c: [f64; 2], r: f64, chords: usize, layers: usize) {
    let mut e = m.queued_pose().unwrap()[3];
    for layer in 0..layers {
        let z = 0.3 + 0.2 * layer as f64;
        m.queue_move([Some(c[0] + r), Some(c[1]), Some(z + 0.4)], None, 150.0)
            .unwrap();
        m.queue_move([None, None, Some(z)], None, 10.0).unwrap();
        e += 0.8;
        m.queue_move([None, None, None], Some(e), 30.0).unwrap();
        let mut p = [c[0] + r, c[1]];
        for i in 1..=chords {
            let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
            let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
            e += 0.033 * ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 80.0)
                .unwrap();
            p = q;
        }
        for k in 0..8 {
            let y = c[1] - r * 0.6 + 0.15 * r * k as f64;
            let (x0, x1) = (c[0] - r * 0.6, c[0] + r * 0.6);
            let (a, b) = if k % 2 == 0 { (x0, x1) } else { (x1, x0) };
            m.queue_move([Some(a), Some(y), None], None, 150.0).unwrap();
            e += 0.033 * (b - a).abs();
            m.queue_move([Some(b), Some(y), None], Some(e), 100.0)
                .unwrap();
        }
        e -= 0.8;
        m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    }
    m.wait_idle().unwrap();
}

/// Bring up `cfg` with segment recording on (`perturb`: random real-time
/// yields at every hand-off), run `job`, return everything recorded.
fn record(
    cfg: &PrinterConfig,
    mut so: SimOptions,
    perturb: Option<u64>,
    job: impl FnOnce(&Machine, &SimPrinter, &mut Vec<String>),
) -> Rec {
    so.record_segments = true;
    so.clock
        .as_ref()
        .unwrap()
        .world()
        .unwrap()
        .set_perturbation(perturb);
    let (m, sim) = bring_up(cfg, &so);
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    let mut ev = Vec::new();
    job(&m, &sim, &mut ev);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    ev.push(position(&m, &sim));
    let mut rec = Rec::new();
    for (i, d) in cfg.devices.iter().enumerate() {
        let out = sim.device(i).outputs();
        let mut starts = out.stream_starts.iter();
        for (motor, start, s) in out.segment_log {
            let text = if start {
                // The tick the stream starts on and its end flag (not in
                // `WireSegment`), from the simulator's stream-start log.
                let &(m2, tick, end) = starts.next().unwrap();
                assert_eq!(m2, motor);
                format!("{start} @{tick} end={end} {s:?}")
            } else {
                format!("{start} {s:?}")
            };
            rec.entry(format!("{}/{motor}", d.name))
                .or_default()
                .push(text);
        }
        assert!(starts.next().is_none());
        // The TMC2209 register writes per chip (TCOOLTHRS from the
        // homing speed's motor share, stall homing currents).
        let tmc = sim.device(i).tmc();
        for c in &tmc.lock().unwrap().chips {
            rec.entry(format!("{}/tmc", d.name))
                .or_default()
                .push(format!("{} {} {:x?}", c.bus, c.address, c.writes));
        }
    }
    rec.insert("events".into(), ev);
    m.shutdown().unwrap();
    sim.stop();
    rec
}

fn ender3(perturb: Option<u64>) -> Rec {
    let cfg = config_without_neopixels("kin-golden-ender3", "ender3-skr-mini-test-fixture.kdl");
    record(
        &cfg,
        sim_opts([100.0, 100.0, 20.0]),
        perturb,
        |m, sim, ev| {
            for r in m.home(&[]).unwrap() {
                ev.push(format!("home {r:?}"));
            }
            ev.push(moved(
                &m.move_to([Some(150.0), Some(120.0), Some(10.0)], 120.0)
                    .unwrap(),
            ));
            ev.push(moved(
                &m.force_move([Some(-3.0), Some(4.0), Some(2.0)], Some(20.0))
                    .unwrap(),
            ));
            ev.push(position(m, sim));
            for r in m.home(&[]).unwrap() {
                ev.push(format!("home {r:?}"));
            }
            m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 47.0)))
                .unwrap();
            m.set_input_shaper(Axis::Y, Some(shaper(ShaperKind::Zvd, 38.0)))
                .unwrap();
            m.set_pressure_advance(Some(0.04), Some(0.02)).unwrap();
            print(m, [110.0, 110.0], 15.0, 60, 2);
        },
    )
}

/// The Trident (CoreXY, three Z motors, sensorless X/Y, switch Z probe)
/// on a warped bed tilted by `tilt`, `samples` per probe point, homed: fewer probe touches than its config
/// (run time; the geometry is what these pin).
fn trident(
    test: &str,
    tilt: [f64; 3],
    samples: u32,
    perturb: Option<u64>,
    job: impl FnOnce(&Machine, &mut Vec<String>),
) -> Rec {
    let mut cfg = config_without_neopixels(test, "trident-manta-ebb36.kdl");
    cfg.probing.samples = samples;
    cfg.probing.height = kiseki_config::probing::ProbeHeight::Lift(3.0);
    cfg.probing.probe_speed = 10.0;
    cfg.bed_mesh.as_mut().unwrap().count = (3, 3);
    let so = SimOptions {
        bed_tilt: tilt,
        bed_surface: BedSurface {
            centre: (150.0, 150.0),
            radius: 150.0,
            bowl: 0.2,
            twist: 0.1,
            bumps: 0.02,
            bump_count: 6,
            bump_width: 37.5,
            bump_seed: 7,
        },
        ..sim_opts([150.0, 150.0, 8.0])
    };
    record(&cfg, so, perturb, |m, _, ev| {
        for r in m.home(&[]).unwrap() {
            ev.push(format!("home {r:?}"));
        }
        job(m, ev);
    })
}

fn trident_ztilt(perturb: Option<u64>) -> Rec {
    trident(
        "kin-golden-trident-ztilt",
        [0.0, 0.004, -0.003],
        2,
        perturb,
        |m, ev| {
            let r = m.z_tilt_adjust(&mut |_| {}).unwrap();
            ev.push(format!("z tilt {r:?}"));
        },
    )
}

fn trident_mesh_print(perturb: Option<u64>) -> Rec {
    // A tilt within the mesh range (no Z tilt before it).
    trident(
        "kin-golden-trident-mesh",
        [0.0, 0.0004, -0.0003],
        1,
        perturb,
        |m, ev| {
            let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
            ev.push(format!("mesh {mesh:?}"));
            m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 52.0)))
                .unwrap();
            m.set_input_shaper(Axis::Y, Some(shaper(ShaperKind::Zvd, 41.0)))
                .unwrap();
            m.set_pressure_advance(Some(0.03), Some(0.03)).unwrap();
            print(m, [120.0, 170.0], 25.0, 48, 1);
        },
    )
}

fn trident_eddy(perturb: Option<u64>) -> Rec {
    let mut o = opts();
    o.board_dirs.push(root().join("configs/sim"));
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/sim/trident-eddy.kdl"), &o).unwrap(),
    );
    record(
        &cfg,
        sim_opts([150.0, 150.0, 10.0]),
        perturb,
        |m, sim, ev| {
            for r in m.home(&[]).unwrap() {
                ev.push(format!("home {r:?}"));
            }
            ev.push(format!("probe {:?}", m.probe_point(80.0, 200.0).unwrap()));
            // A bed rising 3.5 % toward -Y from the coil's homing point (Y100):
            // the travel to Y0 is stopped by the guard.
            sim.set_bed_tilt([-0.035 * 100.0, 0.0, 0.035]);
            let e = m.probe_point(150.0, 0.0).unwrap_err();
            ev.push(format!("guarded {e}"));
            ev.push(format!("guard stop {:?}", m.guard_stop().unwrap()));
            ev.push(position(m, sim));
            for r in m.home(&[Axis::X, Axis::Y]).unwrap() {
                ev.push(format!("home {r:?}"));
            }
        },
    )
}

fn corexy_accel(perturb: Option<u64>) -> Rec {
    let cfg = config("corexy-accel-ebb36.kdl");
    let so = SimOptions {
        plant: Some(Default::default()),
        accel_spec: Some(Default::default()),
        ..sim_opts([150.0, 150.0, 20.0])
    };
    record(&cfg, so, perturb, |m, _, ev| {
        for r in m.home(&[]).unwrap() {
            ev.push(format!("home {r:?}"));
        }
        ev.push(moved(
            &m.move_to([Some(150.0), Some(150.0), Some(20.0)], 100.0)
                .unwrap(),
        ));
        let q = MeasureRequest {
            axis: Some(Axis::X),
            f_min: Some(30.0),
            f_max: Some(60.0),
            glide_distance: Some(0.0),
            ..MeasureRequest::default()
        };
        let r = m.resonance_measure(&q, &mut |_| {}).unwrap();
        ev.push(format!("measure {r:?}"));
    })
}

/// The Trident with limits that bind: 3 steps per tick on the devices (one
/// axis at 300 mm/s fits, a CoreXY diagonal at a belt share of 1.41 does
/// not), a per-stepper `max-accel` on the two belts, diagonal `move_to`
/// and `queue_move` at 500 mm/s, Y homed first from its far end (the
/// sensorless back-off on both belts) and a CoreXY `force_move`. Pins the
/// per-motor limit sites (`limits`, `move_spec`), the coupled `axis_move`
/// back-off and CoreXY `force_move`, which no other fixture reaches.
fn trident_bind(perturb: Option<u64>) -> Rec {
    let mut cfg = config_without_neopixels("kin-golden-trident-bind", "trident-manta-ebb36.kdl");
    for s in cfg
        .steppers
        .iter_mut()
        .filter(|s| crate::common::role_moves(s.drives, Axis::X))
    {
        s.max_accel = Some(1500.0);
    }
    let mut so = sim_opts([150.0, 299.8, 20.0]);
    so.max_steps_per_tick = Some(3);
    record(&cfg, so, perturb, |m, sim, ev| {
        for r in m.home(&[Axis::Y, Axis::X]).unwrap() {
            ev.push(format!("home {r:?}"));
        }
        for r in m.home(&[Axis::Z]).unwrap() {
            ev.push(format!("home {r:?}"));
        }
        ev.push(moved(
            &m.move_to([Some(60.0), Some(40.0), Some(10.0)], 500.0)
                .unwrap(),
        ));
        ev.push(moved(
            &m.move_to([Some(200.0), Some(220.0), Some(10.0)], 500.0)
                .unwrap(),
        ));
        m.queue_move([Some(120.0), Some(100.0), None], None, 500.0)
            .unwrap();
        m.queue_move([Some(180.0), Some(100.0), None], None, 500.0)
            .unwrap();
        m.queue_move([Some(150.0), Some(160.0), None], None, 500.0)
            .unwrap();
        m.wait_idle().unwrap();
        ev.push(position(m, sim));
        // `force_move` unhomes X and Y: after the queued moves.
        ev.push(moved(
            &m.force_move([Some(5.0), Some(-3.0), None], Some(20.0))
                .unwrap(),
        ));
        ev.push(position(m, sim));
    })
}

/// (fixture, stream, count, digest, checkpoints). Recorded on `main`
/// 2d3c2c31 (K-588); the stream start ticks, the status and telemetry
/// positions and the `trident_bind` fixture added in the fix round (the
/// segments themselves unchanged). Re-recorded for K-355 (`ender3` and
/// `trident_eddy` only): a triggered move that ends with no trigger now
/// asks the sensor device for its group list before the disarm (one round
/// trip); that shifts the eddy probe's sampling against the later
/// approaches, so the eddy Z homing result moved by about 10 nm and the
/// `trident_eddy` guard stop's trigger point by about 0.4 mm along the
/// 200 mm/s travel (about 2 ms); segment counts unchanged. Re-recorded
/// in the K-355 fix round (`trident_ztilt` only): the lifelines the
/// disarm now sends once the wait loop's last ones are a
/// `HOST_ALIVE_INTERVAL` old went out once there, so two stream start
/// ticks moved (0.27 and 0.6 ms) and the Z re-home's slow approach
/// measured 0.1 µm more overshoot; segments, shifts, travels and final
/// positions unchanged. Re-recorded in the K-355 second fix round
/// (`trident_ztilt`, `trident_mesh_print`, `trident_eddy`): lifelines now
/// also go out before the clock syncs and read-backs after a disarm once
/// due, which moved later requests in virtual time; segment counts are
/// unchanged, the switch-probe stops moved by one Z µstep (mesh points by
/// up to 0.7 µm, the print's final Z by one µstep), the eddy guard's
/// trigger point by 0.016 mm along its 200 mm/s travel and the X/Y re-home
/// after it by a few µsteps. Re-recorded for K-841 (every fixture):
/// bring-up reads each device's motor groups (`kiseki/motor-group/get`,
/// one round trip per device, after the clock sync; no group is in use on
/// these configs: their devices run burst), which shifts every later
/// request in virtual time, as K-355 did: the stream start ticks moved and
/// with them the homing results by fractions of a microstep; segment
/// counts are unchanged except `trident_mesh_print` belt `main/0` (508 ->
/// 507, a merge boundary of the print). Re-recorded for K-1203 (every
/// fixture with a Z homing `xy-position`): Z homing's move there runs at
/// the X/Y homing speed and acceleration instead of the kinematics'
/// limits, which changes that move and shifts everything after it in
/// virtual time; a few streams gained or lost one merged segment
/// (`ender3` `main/0` 396 -> 397 and `main/1` 378 -> 377,
/// `trident_mesh_print` `main/0` 507 -> 506, one 179 -> 180).
/// Re-recorded for K-1215 (`corexy_accel` events only): the simulated
/// devices advertise a queue depth of 127 instead of 64, so the resonance
/// check's reported queue segment rate (`QUEUE_FILL x depth /
/// min_queue_time`) is 762 per second where it was 384; the excitation,
/// its segments and every other stream are unchanged.
/// Re-recorded for the sample times fitted to every read of the
/// accelerometer (K-752; `corexy_accel` events only): the measured mode and
/// its alignment changed with the times, and its bound has the time of the
/// first read; every segment is unchanged.
/// Re-recorded for sample times that follow a wandering rate and clocks
/// taken with hindsight (K-1319, K-1322;
/// `corexy_accel` events only): the same two changed again; every segment is
/// unchanged. See the module docs before changing a line.
///
/// Re-recorded for K-1392 (`corexy_accel` events only): the measurement's
/// report has its timing's terms and moments; for K-1397: and `accel_per_hz`;
/// for K-1401: and the glide's settings (off here: the streams are those of
/// the shaking alone).
const GOLDEN: &[(&str, &str, usize, u64, &str)] = &[
    (
        "corexy_accel",
        "events",
        6,
        0x899fb1a05b56441a,
        "f8b1c02ad11b578ea19f441a",
    ),
    (
        "corexy_accel",
        "main/0",
        1387,
        0x5557c23fc17702dc,
        "e15ab5213e227a884e4c37afa9a80a590559a61c84133136c683d7910c6602cbcdb4ac58593040c8b4d48962d4b581fffb7e54f9c74922807b6b3c5b86883179a66c6935fb5c46721694c7ea6816357935965848c107e5736cc4bc9954830f9ca0d794e5c9ff1cbe34faf0340ed736ed56a338a13314dd5ea046da53d4daed6f3089362954dc85224d796974de45cb5dd48503c0daddcf6b97d6a680894caf9c1f52c822be413d0573b0bbd9",
    ),
    (
        "corexy_accel",
        "main/1",
        1384,
        0x0bc7e1092ed42a0f,
        "303df10178069e94dd9e82a70e4a2e8159dc6efb5dc48540ace19ac5f3b8ca4c68a8ae1f40c924f91e0cc918a05548ca2ebe145e323c19b47480552adf7b3eb833280144399935fec45acbffcb4c1d1ceeeb81476a283af55febe141da60b6c7774438c0fbf428a49e976d9aa951554a535aca33ccd2d4650066ffc2b4f666e715ba9a73a224f5c5c85760fd4aecebb3b7582fe508d1a8583663bc5b28bcb82be6b0e7bd21eff6cca6008e4d",
    ),
    (
        "corexy_accel",
        "main/2",
        159,
        0x3ce19288665c2316,
        "1829b3392728071a041d9c86d767e2746245",
    ),
    (
        "corexy_accel",
        "main/3",
        159,
        0x97c184d9416419c3,
        "97c4bc68effdaebf77d4e54756c2938d9ea0",
    ),
    (
        "corexy_accel",
        "main/4",
        159,
        0x3ce19288665c2316,
        "1829b3392728071a041d9c86d767e2746245",
    ),
    (
        "corexy_accel",
        "main/5",
        159,
        0x97c184d9416419c3,
        "97c4bc68effdaebf77d4e54756c2938d9ea0",
    ),
    (
        "corexy_accel",
        "main/tmc",
        7,
        0x2ec09ffba1b674dc,
        "c2393f9a1efa3aad8386840074dc",
    ),
    (
        "corexy_accel",
        "tool/0",
        144,
        0x75a316a62cea933b,
        "b4182224b732565622f020b86f94e4b5933b",
    ),
    ("corexy_accel", "tool/tmc", 1, 0x3564831b55ef9509, "9509"),
    (
        "ender3",
        "events",
        10,
        0xb0390cd88802dd00,
        "50fcdf280c41c0a4cf377615e3a001358b3cdd00",
    ),
    (
        "ender3",
        "main/0",
        397,
        0xd9b8f280c8aa5e7c,
        "b2043cebc8c301eb631f61e2dfa507db176e57045ddf0c1e58554f2f91e0e28fc860096b845fce2bc9a8f34369bfbd53",
    ),
    (
        "ender3",
        "main/1",
        377,
        0xc481d7d8d47a52d0,
        "faf54ed62a20538693c88e717f31944ff73511489e9e283e197186428dcd327165f878fde187ac5fd862386260dd",
    ),
    (
        "ender3",
        "main/2",
        92,
        0x7848b7278c702927,
        "d12fef9b71dd09d9686c",
    ),
    (
        "ender3",
        "main/3",
        176,
        0x15ad16e176df0b2d,
        "a280382977634a2ffaeb636c8b177ff2d9605ac20b2d",
    ),
    (
        "ender3",
        "main/tmc",
        4,
        0xee57d11c0dd9045f,
        "ceaf90e7130e045f",
    ),
    (
        "trident_bind",
        "events",
        9,
        0x3dae9c0f38bea203,
        "b8778248df9803cdf1c9a7dfea493e7ca203",
    ),
    (
        "trident_bind",
        "main/0",
        39,
        0xa77c22971efcbfbe,
        "af35049c19eab356f32c226b0c2f6f795fe408dae5db682c32bd602d7b228eb88f0de09897781a2cf371c315326910ec536200174a0288f27a49c7299f51fe856774ceef1c0cefa3ff987320bfbe",
    ),
    (
        "trident_bind",
        "main/1",
        40,
        0xc5301d2cd94d1aa0,
        "af35049c19eab356f32c226b0c2f6f799ee44a212deaed35b57f8c9f0e10560b7622d8cf426adc60fb0255b9ece354075438adeb8b2c5d210e5cb2a9b392f78ff9a44e9fbcc2ecc536030ee88da01aa0",
    ),
    (
        "trident_bind",
        "main/2",
        21,
        0x863fb6a105762d50,
        "af35049c5f36bf5a14c2d06742894da8d3698a5554fbd7202b377290b2185d690104f62f979a65ae2d50",
    ),
    (
        "trident_bind",
        "main/3",
        21,
        0x863fb6a105762d50,
        "af35049c5f36bf5a14c2d06742894da8d3698a5554fbd7202b377290b2185d690104f62f979a65ae2d50",
    ),
    (
        "trident_bind",
        "main/4",
        21,
        0x863fb6a105762d50,
        "af35049c5f36bf5a14c2d06742894da8d3698a5554fbd7202b377290b2185d690104f62f979a65ae2d50",
    ),
    (
        "trident_bind",
        "main/tmc",
        8,
        0x945f85c836e9908b,
        "b3495396a4faf1cd978d350ef006908b",
    ),
    (
        "trident_bind",
        "tool/0",
        6,
        0xc5b6c9f14ea9f6de,
        "fc90d45eb4b73a447d64f6de",
    ),
    ("trident_bind", "tool/tmc", 1, 0x3d4d6c6d8f13db2f, "db2f"),
    (
        "trident_eddy",
        "events",
        10,
        0x0c8ca82736eb98dd,
        "b877893018469a229f90ee107bc4a1eecc1798dd",
    ),
    (
        "trident_eddy",
        "main/0",
        35,
        0x0309ffdf2452bb6e,
        "b355cfbc13d269be1f743a8cc23eb398507b24071ce6b69b91d1dfe6b274b5059bbe497ad41ed2bf9324fc99d017591888f0510e2b1275665633fb0bd95b0b5e949d9240bb6e",
    ),
    (
        "trident_eddy",
        "main/1",
        35,
        0x91f98dc76aaf103e,
        "b355cfbc13d269be1f743a8cc23eb398682b10a2fd3d74fcd0e5adc68c988ddc7fc08e1b7d3373d5df8ec9783bd2801d85459b731dc9b201b4fb834b182857c1c51acbc4103e",
    ),
    (
        "trident_eddy",
        "main/2",
        23,
        0xb326e82a6f93db4b,
        "b355cfbcd89700dbaed16e67c646ab5eae3c9cc71bc91a670a46f75ea963615873ec0a8705e4ee4746452570db4b",
    ),
    (
        "trident_eddy",
        "main/3",
        23,
        0xb326e82a6f93db4b,
        "b355cfbcd89700dbaed16e67c646ab5eae3c9cc71bc91a670a46f75ea963615873ec0a8705e4ee4746452570db4b",
    ),
    (
        "trident_eddy",
        "main/4",
        23,
        0xb326e82a6f93db4b,
        "b355cfbcd89700dbaed16e67c646ab5eae3c9cc71bc91a670a46f75ea963615873ec0a8705e4ee4746452570db4b",
    ),
    (
        "trident_eddy",
        "main/tmc",
        8,
        0xbd47c6132fb58533,
        "a677c2fe26024f155615de16c56e8533",
    ),
    ("trident_eddy", "tool/0", 2, 0xf8d152f9e2c83de3, "d5613de3"),
    ("trident_eddy", "tool/tmc", 1, 0x3d4d6c6d8f13db2f, "db2f"),
    (
        "trident_mesh_print",
        "events",
        5,
        0x47e02c56c32d7f9c,
        "b8778930b63705fc7f9c",
    ),
    (
        "trident_mesh_print",
        "main/0",
        506,
        0xcacbedf3e83df478,
        "8eb4e50e01ee5dd3931d773d5a0829ad900cb144cedd585027ff6d799b950a9c84326f8add081fbb341518559b9b97cf24dc234c1e4c4b35748a176a7248",
    ),
    (
        "trident_mesh_print",
        "main/1",
        499,
        0xfdf694afaeb2a8d3,
        "6ed95f3c2f2f80b2dc5d0aacc6e66ab7e2d51f1cdd1f923c365f4f58784fcafb0691bf2af5d0c6f494fbc18f81735e7ed396053cd26c297d5b29baef225f",
    ),
    (
        "trident_mesh_print",
        "main/2",
        146,
        0x10de9ab7e0d731f3,
        "e4102d82e18dbe7fdc3e7e28c4b351e0c8ce",
    ),
    (
        "trident_mesh_print",
        "main/3",
        146,
        0x10de9ab7e0d731f3,
        "e4102d82e18dbe7fdc3e7e28c4b351e0c8ce",
    ),
    (
        "trident_mesh_print",
        "main/4",
        146,
        0x10de9ab7e0d731f3,
        "e4102d82e18dbe7fdc3e7e28c4b351e0c8ce",
    ),
    (
        "trident_mesh_print",
        "main/tmc",
        8,
        0x945f85c836e9908b,
        "b3495396a4faf1cd978d350ef006908b",
    ),
    (
        "trident_mesh_print",
        "tool/0",
        180,
        0xa2c055eb713b7bc3,
        "f4a5f08d31e3668aab30e1ba9560e434fecd313fb9e8",
    ),
    (
        "trident_mesh_print",
        "tool/tmc",
        1,
        0x3d4d6c6d8f13db2f,
        "db2f",
    ),
    (
        "trident_ztilt",
        "events",
        5,
        0xdab0270883c4f54e,
        "b8778930002f7773f54e",
    ),
    (
        "trident_ztilt",
        "main/0",
        38,
        0x5c5726ff8c3a429b,
        "af35049c19eab356f32c226b0c2f6f795fe408dae5db4bcfa85d63b202838eb43a3e3475ee95a87a1d759a21a64179251304fe7d9a8d2458a1b79a35dc547c0cbf972c5ecfcf706d19da429b",
    ),
    (
        "trident_ztilt",
        "main/1",
        38,
        0x23967f516858c030,
        "af35049c19eab356f32c226b0c2f6f799ee44a212deab896b02f9c90cc226ed99a833bed421f57fe5f98eafaa60be5c2f18e83825108bfd35da01835b794d38d57cd5419910924d2f47ec030",
    ),
    (
        "trident_ztilt",
        "main/2",
        104,
        0x303363f1c2b17b66,
        "e6df3cdc2d2e9410b2abf949",
    ),
    (
        "trident_ztilt",
        "main/3",
        104,
        0xf4ae478a4043f4a4,
        "e6df3cdc2d2e5fa403dec072",
    ),
    (
        "trident_ztilt",
        "main/4",
        104,
        0xc6107696bc60034b,
        "e6df3cdc2d2eb740a47b1b19",
    ),
    (
        "trident_ztilt",
        "main/tmc",
        8,
        0x945f85c836e9908b,
        "b3495396a4faf1cd978d350ef006908b",
    ),
    ("trident_ztilt", "tool/0", 2, 0x5d78e65bf32ad45e, "fc90d45e"),
    ("trident_ztilt", "tool/tmc", 1, 0x3d4d6c6d8f13db2f, "db2f"),
];

/// Run `f` twice (plain, then perturbed), check the two runs agree, and
/// compare with [`GOLDEN`].
fn check(fixture: &str, f: fn(Option<u64>) -> Rec) {
    let a = f(None);
    let b = f(Some(0x6b69_6e65));
    assert_eq!(
        a.keys().collect::<Vec<_>>(),
        b.keys().collect::<Vec<_>>(),
        "{fixture}: the two runs have different streams"
    );
    for (k, va) in &a {
        let vb = &b[k];
        if let Some(i) = (0..va.len().max(vb.len())).find(|&i| va.get(i) != vb.get(i)) {
            panic!(
                "{fixture} {k}: not deterministic: entry {i} differs between two runs:\n  {:?}\n  {:?}",
                va.get(i),
                vb.get(i)
            );
        }
    }
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("kin-golden")
        .join(fixture);
    std::fs::create_dir_all(&dir).unwrap();
    let mut print = String::new();
    let mut bad = Vec::new();
    for (k, v) in &a {
        let mut text = String::new();
        for (i, s) in v.iter().enumerate() {
            writeln!(text, "{i} {s}").unwrap();
        }
        std::fs::write(dir.join(k.replace('/', "-") + ".txt"), text).unwrap();
        let (n, h, cp) = digest(v);
        writeln!(
            print,
            "    (\"{fixture}\", \"{k}\", {n}, {h:#018x}, \"{cp}\"),"
        )
        .unwrap();
        match GOLDEN.iter().find(|g| g.0 == fixture && g.1 == k) {
            None => bad.push(format!("{fixture} {k}: no recorded digest ({n} entries)")),
            Some(&(_, _, gn, gh, gcp)) if (gn, gh) != (n, h) => {
                // The first checkpoint that differs bounds the first
                // diverging entry: exactly for a short stream (a
                // checkpoint per entry), to a window of CHUNK for a long
                // one. Both prefix digests are printed.
                let ch = chunk_for(gn);
                let (_, _, mine) = digest_with(v, ch);
                let c = (0..gcp.len().min(mine.len()) / 4)
                    .find(|&j| gcp[4 * j..4 * j + 4] != mine[4 * j..4 * j + 4]);
                let at = match c {
                    Some(j) if ch == 1 => format!(
                        "entry {j}: prefix digest {} (recorded {}); the entry is\n    {}",
                        &mine[4 * j..4 * j + 4],
                        &gcp[4 * j..4 * j + 4],
                        v[j]
                    ),
                    Some(j) => format!(
                        "entries {}..{} (prefix digest {} recorded {})",
                        j * ch,
                        (j + 1) * ch,
                        &mine[4 * j..4 * j + 4],
                        &gcp[4 * j..4 * j + 4]
                    ),
                    None if ch == 1 && n > gn => {
                        format!(
                            "entry {gn}: an extra entry (recorded {gn} entries):\n    {}",
                            v[gn]
                        )
                    }
                    None if ch == 1 && n < gn => {
                        format!("entry {n}: missing (recorded {gn} entries, got {n})")
                    }
                    None => format!("after entry {}", gn.min(n) / ch * ch),
                };
                bad.push(format!(
                    "{fixture} {}: first divergence at {at}; {n} entries (recorded {gn}), digest {h:#018x} (recorded {gh:#018x})",
                    if k == "events" { "events (reports and positions)".to_string() } else { format!("device/motor {k}") },
                ));
            }
            Some(_) => {}
        }
    }
    for g in GOLDEN.iter().filter(|g| g.0 == fixture) {
        if !a.contains_key(g.1) {
            bad.push(format!("{fixture} {}: stream missing", g.1));
        }
    }
    if std::env::var_os("KISEKI_GOLDEN_PRINT").is_some() {
        println!("{print}");
    }
    assert!(
        bad.is_empty(),
        "kinematics golden output differs (streams dumped to {}):\n{}",
        dir.display(),
        bad.join("\n")
    );
}

#[test]
fn ender3_cartesian() {
    check("ender3", ender3);
}

#[test]
fn trident_corexy_three_z_tilt() {
    check("trident_ztilt", trident_ztilt);
}

#[test]
fn trident_corexy_mesh_and_print() {
    check("trident_mesh_print", trident_mesh_print);
}

#[test]
fn trident_corexy_binding_limits_and_backoff() {
    check("trident_bind", trident_bind);
}

#[test]
fn trident_eddy_guard() {
    check("trident_eddy", trident_eddy);
}

#[test]
fn corexy_four_z_resonance() {
    check("corexy_accel", corexy_accel);
}

/// Both maps and the shares, bit for bit, per layout: the rows from the
/// configs (cartesian with the extruder, CoreXY with three and with four Z
/// motors) and explicit rows (cartesian with two Z motors).
#[test]
fn position_maps_and_shares_bit_for_bit() {
    let layouts = [
        (
            "ender3",
            Kinematics::from_config(&config("ender3-skr-mini-test-fixture.kdl")).unwrap(),
        ),
        (
            "trident",
            Kinematics::from_config(&config("trident-manta-ebb36.kdl")).unwrap(),
        ),
        (
            "corexy4z",
            Kinematics::from_config(&config("corexy-4z-ebb36.kdl")).unwrap(),
        ),
        (
            "cartesian2z",
            Kinematics::new(
                KinematicsKind::Cartesian,
                vec![
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 0.0, 1.0],
                ],
            )
            .unwrap(),
        ),
    ];
    let points = [
        [0.0, 0.0, 0.0],
        [10.0, 20.0, 5.0],
        [117.5, 117.5, 2.5],
        [-3.25, 299.875, 0.2],
        [0.1, 0.2, 0.3],
        [123.456_789, 98.765_432_1, 1.234_567_8],
        [1e-9, -1e-9, 250.0],
    ];
    let dirs = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [
            std::f64::consts::FRAC_1_SQRT_2,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
        ],
        [0.6, -0.8, 0.0],
        [0.48, 0.6, 0.64],
    ];
    // Explicit values: CoreXY a = x + y, b = x - y, each Z = z, E = 0.
    let k = &layouts[2].1;
    let m = k.motors_from_toolhead([10.0, 20.0, 5.0], None).unwrap();
    assert_eq!(
        m.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        [30.0, -10.0, 5.0, 5.0, 5.0, 5.0, 0.0].map(f64::to_bits)
    );
    assert_eq!(
        k.toolhead_from_motors(&m).unwrap().map(f64::to_bits),
        [10.0, 20.0, 5.0].map(f64::to_bits)
    );
    let mut got = Vec::new();
    let mut print = String::new();
    for (name, k) in &layouts {
        let mut t = format!("{name} {:?} motors {}\n", k.kind(), k.motors());
        for a in Axis::ALL {
            writeln!(t, "axis {a:?} motors {:?}", k.axis_motors(a)).unwrap();
        }
        for i in 0..k.motors() {
            let r = k.linear().unwrap().row(i);
            writeln!(t, "row {i} {:?}", r.map(bits)).unwrap();
            for u in dirs {
                // The shares as `limits` and `move_spec` form them.
                writeln!(
                    t,
                    "share {i} {}",
                    bits(r[0] * u[0] + r[1] * u[1] + r[2] * u[2])
                )
                .unwrap();
            }
        }
        for p in points {
            let m = k.motors_from_toolhead(p, None).unwrap();
            let back = k.toolhead_from_motors(&m).unwrap();
            writeln!(
                t,
                "{:?} -> {:?} -> {:?}",
                p.map(bits),
                m.iter().map(|v| bits(*v)).collect::<Vec<_>>(),
                back.map(bits)
            )
            .unwrap();
            // Motors that disagree (Z motors at different heights): the
            // least-squares toolhead.
            let skew: Vec<f64> = m
                .iter()
                .enumerate()
                .map(|(i, v)| v + 0.01 * i as f64)
                .collect();
            writeln!(
                t,
                "skewed -> {:?}",
                k.toolhead_from_motors(&skew).unwrap().map(bits)
            )
            .unwrap();
        }
        let (n, h, _) = digest(&t.lines().map(String::from).collect::<Vec<_>>());
        writeln!(print, "    (\"{name}\", {n}, {h:#018x}),").unwrap();
        got.push((*name, n, h));
    }
    if std::env::var_os("KISEKI_GOLDEN_PRINT").is_some() {
        println!("{print}");
    }
    for ((name, n, h), g) in got.iter().zip(MAPS_GOLDEN) {
        assert_eq!(
            (*name, *n, *h),
            *g,
            "{name}: the position maps or shares differ (lines, digest)"
        );
    }
    assert_eq!(got.len(), MAPS_GOLDEN.len());
}

/// (layout, lines, digest) of the maps table. See the module docs before
/// changing it.
const MAPS_GOLDEN: &[(&str, usize, u64)] = &[
    ("ender3", 46, 0x470a_24c9_d8a6_bb29),
    ("trident", 60, 0x7552_dcb8_8fed_342f),
    ("corexy4z", 67, 0x7f0f_d198_b654_cc58),
    ("cartesian2z", 46, 0x2e80_bca0_9e6c_1d96),
];
