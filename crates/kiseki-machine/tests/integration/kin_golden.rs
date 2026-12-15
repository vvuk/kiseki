// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Golden output of the kinematics, recorded on `main` before the
//! kinematics seam (`docs/kinematics-trait-proposal.md` section 4, slice 0,
//! Lific K-588). Six fixed simulator jobs in virtual time (on four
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
        .filter(|s| crate::common::role_moves(s.role, Axis::X))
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
/// after it by a few µsteps. See the module docs before changing a line.
const GOLDEN: &[(&str, &str, usize, u64, &str)] = &[
    (
        "corexy_accel",
        "events",
        6,
        0xa6b53c41a3e9d2c5,
        "f8b1c02a5800b29b7608d2c5",
    ),
    (
        "corexy_accel",
        "main/0",
        1387,
        0x3aed89f3552bbb15,
        "7a8cb1a85b491849fe4806b50a4fd8b22af1dfaa75bc7e6a615c47838449382fc5fe6281fea4b492a77b9b35867c9f70b52c5f9ed2123ac8c4c0a44635dcc855c7e8a3b9f27fa6e89c48182f26210df33ed5f0f7d67731763a2a347bdbc91c2b5391865c3c1163abce2a66c84cbd07fccafc21925d325436b769016606a6142c0f0debed5b6128aef4c768d81218573573a17e0b999f8b142030dbfb8ccd4108d4439da8c607642149be3e9d",
    ),
    (
        "corexy_accel",
        "main/1",
        1384,
        0x37bee447dcec58a3,
        "10bb2f749724d091224b29f6500f1aff26c8695076af761dbc2f8a581da4c1f4250c873c0d71cd14b5b1f7e505ba9f7c3b252c2b5a07df69323da63cea1470d1a9115c66d1c7ce3e0e30210bc5b352d76284dc69a638b2d013a4672e08ee84738db86b7c57417f7fa9c74f94f6c929ccc1e0df599e196796530d311bf49677e50d855b0535fc2371a7f0ae0d22617b01579ceef9e98330a25b365c5a1d48c7bf26fd3b671104ce67c9667b8f",
    ),
    (
        "corexy_accel",
        "main/2",
        159,
        0xcd293c6156a94517,
        "864709dc3369d0eb1248d2676a880bccf8b6",
    ),
    (
        "corexy_accel",
        "main/3",
        159,
        0x253e4f43deda4ec5,
        "12d920b2cdeb904105723be54422f84203d4",
    ),
    (
        "corexy_accel",
        "main/4",
        159,
        0xcd293c6156a94517,
        "864709dc3369d0eb1248d2676a880bccf8b6",
    ),
    (
        "corexy_accel",
        "main/5",
        159,
        0x253e4f43deda4ec5,
        "12d920b2cdeb904105723be54422f84203d4",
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
        0x36b39773ad1a5e85,
        "fc2e77a240ac80ccbbd205cd8b86f9545e85",
    ),
    ("corexy_accel", "tool/tmc", 1, 0x3564831b55ef9509, "9509"),
    (
        "ender3",
        "events",
        10,
        0x9c9fe594fba3a1fa,
        "50fcdf2824013ae40f114b7ee6ab524a8480a1fa",
    ),
    (
        "ender3",
        "main/0",
        396,
        0x49fe0d6b7a00262d,
        "1ba63dc817e5edcdee1a9470c5aa27af2f78b3b82a080dfd8309c415cca6587a6e6c2f7f61e6d6a95505ac421aa2095f",
    ),
    (
        "ender3",
        "main/1",
        378,
        0x0a313208bb89940e,
        "34bd0fe32069fa87c86f29d189d62e8f1ecca2859f4f5123134c436cf524f6ea853e1b2a7415dbbba5dc99e505d0",
    ),
    (
        "ender3",
        "main/2",
        92,
        0x527d0958439240b2,
        "f5fdce708f10a082fde9",
    ),
    (
        "ender3",
        "main/3",
        176,
        0xbf80fc2d1adfa6c9,
        "bf76b546ad491846febccc0664a720e0407e7427a6c9",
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
        0xbeca92f06e8c85b4,
        "b877824833d22f35b98431dcedce053185b4",
    ),
    (
        "trident_bind",
        "main/0",
        39,
        0xcd152b073da74875,
        "5e4e1727ca3cc69cb3e28e24d866363003b00db64a2f8a5a26c3206b1373afcff3bea2d5a4ef0e631aac446b0a46ea438a9f405268fddd19001e993701b28f9c687ed4118391187c36425fdf4875",
    ),
    (
        "trident_bind",
        "main/1",
        40,
        0xaddc2efc768df720,
        "5e4e1727ca3cc69cb3e28e24d866363005801bfd678e2787341df15d941d7c1c4b7b86b4b28cda004e883a046b737ba9d3b6b7f137ce68f79a1eb2c6479945e6dae5f4ca325a948da1f21768a320f720",
    ),
    (
        "trident_bind",
        "main/2",
        21,
        0x231437a844d2146a,
        "5e4e17279e6c892cf08ce9814725fce04517043746895219805fb6240cee0ff767aa4f5be8763184146a",
    ),
    (
        "trident_bind",
        "main/3",
        21,
        0x231437a844d2146a,
        "5e4e17279e6c892cf08ce9814725fce04517043746895219805fb6240cee0ff767aa4f5be8763184146a",
    ),
    (
        "trident_bind",
        "main/4",
        21,
        0x231437a844d2146a,
        "5e4e17279e6c892cf08ce9814725fce04517043746895219805fb6240cee0ff767aa4f5be8763184146a",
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
        0x06817dc1fbdcac1a,
        "4cba2afcd3632ce8d678ac1a",
    ),
    ("trident_bind", "tool/tmc", 1, 0x3d4d6c6d8f13db2f, "db2f"),
    (
        "trident_eddy",
        "events",
        10,
        0x54413492340d28a4,
        "b87789306f0df9e7a708bbff1917b507913e28a4",
    ),
    (
        "trident_eddy",
        "main/0",
        35,
        0x1a1fbad0ca698514,
        "cecadffb6ee463c4470aab1fae73e5ad26e9758d0788f08d21c2ee7290a89e43f79d004776b9210cec8904e96e271bcd99750763932586e673ad2153002f219e9fe01c1f8514",
    ),
    (
        "trident_eddy",
        "main/1",
        35,
        0x458533fa7b8ab8a4,
        "cecadffb6ee463c4470aab1fae73e5adaca90e86f42739ae6d12e3f6d77d4cae3e5e00a9f0352eef026267534efd192b4cd720d57e487fb5fd77c2edc62c014b90197f23b8a4",
    ),
    (
        "trident_eddy",
        "main/2",
        23,
        0x172799e685b84f2d,
        "cecadffbef81bfe5207338105bd3cdb51d5559040da056368591737f648c700fc9aeb2fa04c83e0b2857abea4f2d",
    ),
    (
        "trident_eddy",
        "main/3",
        23,
        0x172799e685b84f2d,
        "cecadffbef81bfe5207338105bd3cdb51d5559040da056368591737f648c700fc9aeb2fa04c83e0b2857abea4f2d",
    ),
    (
        "trident_eddy",
        "main/4",
        23,
        0x172799e685b84f2d,
        "cecadffbef81bfe5207338105bd3cdb51d5559040da056368591737f648c700fc9aeb2fa04c83e0b2857abea4f2d",
    ),
    (
        "trident_eddy",
        "main/tmc",
        8,
        0xbd47c6132fb58533,
        "a677c2fe26024f155615de16c56e8533",
    ),
    ("trident_eddy", "tool/0", 2, 0x6a2e5a5a6b42c434, "e582c434"),
    ("trident_eddy", "tool/tmc", 1, 0x3d4d6c6d8f13db2f, "db2f"),
    (
        "trident_mesh_print",
        "events",
        5,
        0xd22a069b6e0239ac,
        "b8778930a57370d839ac",
    ),
    (
        "trident_mesh_print",
        "main/0",
        508,
        0x6bacae703151dbac,
        "b0f9f666d283136922187945c253945c4edbf900c9a4bde896c6f4c5efc4a8a3ca00748c7a23b9f6aac81020bf2420e164eb31ba555a2ec20eef97010d65",
    ),
    (
        "trident_mesh_print",
        "main/1",
        499,
        0xb810d168ebd9e4e2,
        "3172f9ea07fbc40de605cb04454d65e453afb6c9b8e4338c76d4db2ddcf0c3f6e255bd3bce0aff7f1d0ebbaa411f674587b9863fa722c97f7d5452b1a63d",
    ),
    (
        "trident_mesh_print",
        "main/2",
        146,
        0x78b6ddab582c925f,
        "7752fda3c92a1bbb40bf6cdc69a47cb9cd22",
    ),
    (
        "trident_mesh_print",
        "main/3",
        146,
        0x78b6ddab582c925f,
        "7752fda3c92a1bbb40bf6cdc69a47cb9cd22",
    ),
    (
        "trident_mesh_print",
        "main/4",
        146,
        0x78b6ddab582c925f,
        "7752fda3c92a1bbb40bf6cdc69a47cb9cd22",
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
        179,
        0x32b5b962d2a1589a,
        "247a02c50cff43b09428f4e0ccdc5b0980e7e344f915",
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
        0xdf4eb81efd4f0093,
        "b8778930ad88dcf20093",
    ),
    (
        "trident_ztilt",
        "main/0",
        38,
        0x8da3d9ce5f4b6cc0,
        "5e4e1727ca3cc69cb3e28e24d866363003b00db64a2fe25efe1483dba54bb0f927e28f1b028f57483c95d4c11be1587cb63666f78b225a756c1ed719b14d4afd1ab0a8e139a060b6087f6cc0",
    ),
    (
        "trident_ztilt",
        "main/1",
        38,
        0x7c8487179cbf8c6a,
        "5e4e1727ca3cc69cb3e28e24d866363005801bfd678e9bd7034c1d0b36da3172f92051602eb970643200b5316cf00d766f0a0a3ee7957b40973fe36f64f50da4812a0a36755a27fe02ca8c6a",
    ),
    (
        "trident_ztilt",
        "main/2",
        104,
        0xd1e8188650d5d564,
        "c26ed13d9afa3fbffcf37f15",
    ),
    (
        "trident_ztilt",
        "main/3",
        104,
        0x64b6bc2bbc0381f0,
        "c26ed13d9afaec0b7994e2d1",
    ),
    (
        "trident_ztilt",
        "main/4",
        104,
        0x36b48154b8eb5e60,
        "c26ed13d9afaac8b2d374701",
    ),
    (
        "trident_ztilt",
        "main/tmc",
        8,
        0x945f85c836e9908b,
        "b3495396a4faf1cd978d350ef006908b",
    ),
    ("trident_ztilt", "tool/0", 2, 0x785896a421f02afc, "4cba2afc"),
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
