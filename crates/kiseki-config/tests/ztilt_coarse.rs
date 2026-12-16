// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt coarse steps, the config side (ksk-kejx): `D_cap` against a
//! brute force over the gradient, the table of caps, `coarse #false`, the pivots' centre out of reach,
//! and the load note for a config whose caps reach past what a pass reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::ztilt::cap_depth;
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
        include_dirs: vec![root(), root().join("configs/sim")],
        ..Default::default()
    }
}

/// `file` (under the repo root) edited, loaded from a fresh directory.
fn load_edited(
    test: &str,
    file: &str,
    edit: impl Fn(String) -> String,
) -> Result<PrinterConfig, Error> {
    let out = edit(std::fs::read_to_string(root().join(file)).unwrap());
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("coarse-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("printer.kdl");
    // An include resolves through `--include-dir configs/sim` too.
    std::fs::write(&p, out).unwrap();
    PrinterConfig::load(&p, &opts())
}

const TRIDENT_EDDY: &str = "configs/sim/trident-eddy.kdl";
const TRIDENT: &str = "configs/printers/trident-manta-ebb36.kdl";

fn real_limits(t: String) -> String {
    t.replace("max-correction 1\n", "max-correction 2\n")
        .replace("max-total-correction 2\n", "max-total-correction 4\n")
        .replace("max-skew 2\n", "max-skew 4\n")
}

/// `D_cap` by brute force: for each gradient direction the largest scale
/// the caps allow, the depth there; the maximum over 72 000 directions.
fn brute(pivots: &[(f64, f64)], home: (f64, f64), pts: &[(f64, f64)], t: f64, skew: f64) -> f64 {
    let n = pivots.len() as f64;
    let c = (
        pivots.iter().map(|p| p.0).sum::<f64>() / n,
        pivots.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let mut best = 0.0f64;
    for k in 0..72_000 {
        let th = k as f64 / 72_000.0 * std::f64::consts::TAU;
        let u = (th.cos(), th.sin());
        // Corrections per unit gradient along u.
        let cu: Vec<f64> = pivots
            .iter()
            .map(|p| u.0 * (p.0 - c.0) + u.1 * (p.1 - c.1))
            .collect();
        let maxc = cu.iter().map(|v| v.abs()).fold(0.0, f64::max);
        let spread = cu.iter().cloned().fold(f64::MIN, f64::max)
            - cu.iter().cloned().fold(f64::MAX, f64::min);
        let s = (t / maxc).min(skew / spread);
        for p in pts {
            best = best.max(s * (u.0 * (home.0 - p.0) + u.1 * (home.1 - p.1)));
        }
    }
    best
}

/// A small deterministic generator for the random layouts.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn at(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}

#[test]
fn cap_depth_matches_a_brute_force_over_the_gradient() {
    let mut r = Lcg(7);
    for n in [3usize, 4] {
        for _ in 0..12 {
            let pivots: Vec<(f64, f64)> = (0..n)
                .map(|_| (r.at(-60.0, 360.0), r.at(-40.0, 350.0)))
                .collect();
            let pts: Vec<(f64, f64)> = (0..n + 1)
                .map(|_| (r.at(0.0, 300.0), r.at(0.0, 300.0)))
                .collect();
            let home = (r.at(50.0, 250.0), r.at(50.0, 250.0));
            for (t, skew) in [(4.0, 4.0), (4.0, 2.5), (2.0, 1e9), (3.0, 1.0)] {
                let a = cap_depth(&pivots, home, &pts, t, skew);
                let b = brute(&pivots, home, &pts, t, skew);
                assert!(
                    (a - b).abs() <= 5e-4 * a.max(1.0),
                    "{n} pivots {pivots:?} home {home:?} T {t} skew {skew}: {a} vs {b}"
                );
                assert!(a >= b - 1e-12, "the vertex is the maximum: {a} {b}");
            }
        }
    }
}

/// The proposal's section 2 table: the Trident pivots and points, coil
/// homing X150 Y100, fresh motors.
#[test]
fn the_proposals_table() {
    let fixture = load_edited("table-fixture", TRIDENT_EDDY, |t| t).unwrap();
    let real = load_edited("table-real", TRIDENT_EDDY, real_limits).unwrap();
    for (c, d, dcap, dt) in [(&fixture, 0.69, 0.85, 1.39), (&real, 1.39, 1.70, 2.78)] {
        let t = c.z_tilt.as_ref().unwrap();
        let off = c.eddy_probe.as_ref().unwrap().offset;
        let home = (150.0, 100.0);
        let got_d = t.probe_depth(home, off);
        let got_cap = t.cap_depth(home, off);
        let pv: Vec<(f64, f64)> = t.pivots.iter().map(|p| (p.1, p.2)).collect();
        let pts: Vec<(f64, f64)> = t
            .points
            .iter()
            .map(|p| (p.0 + off.0, p.1 + off.1))
            .collect();
        let alone = cap_depth(&pv, home, &pts, t.max_total_correction, 1e9);
        println!("D {got_d:.3} D_cap {got_cap:.3} (T alone {alone:.3})");
        assert!((got_d - d).abs() < 0.01, "{got_d}");
        assert!((got_cap - dcap).abs() < 0.01, "{got_cap}");
        assert!((alone - dt).abs() < 0.01, "{alone}");
        assert_eq!(t.coarse_off, None);
        assert_eq!(t.cap_note, None);
        let s = c.summary();
        assert!(
            s.contains("coarse steps for a need over max-correction"),
            "{s}"
        );
        assert!(!s.contains("z-tilt: note"), "{s}");
    }
}

#[test]
fn every_repo_z_tilt_config_has_coarse_steps_and_no_note() {
    let mut n = 0;
    for dir in ["configs/printers", "configs/sim"] {
        for f in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = f.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if !name.ends_with(".kdl")
                || name.ends_with(".board.kdl")
                || name.ends_with(".saved-data.kdl")
            {
                continue;
            }
            let c = PrinterConfig::load(&p, &opts()).unwrap();
            if let Some(t) = &c.z_tilt {
                assert_eq!(t.coarse_off, None, "{name}");
                assert_eq!(t.cap_note, None, "{name}");
                n += 1;
            }
        }
    }
    assert!(n >= 2, "{n}");
}

#[test]
fn coarse_false_turns_them_off() {
    let c = load_edited("off", TRIDENT, |t| {
        t.replace("max-skew 4 ", "max-skew 4\n    coarse #false ")
    })
    .unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    assert_eq!(t.coarse_off.as_deref(), Some("`coarse #false`"));
    assert!(c.summary().contains("off (`coarse #false`)"));
    let c = load_edited("on", TRIDENT, |t| {
        t.replace("max-skew 4 ", "max-skew 4\n    coarse #true ")
    })
    .unwrap();
    assert_eq!(c.z_tilt.as_ref().unwrap().coarse_off, None);
    let e = load_edited("bad", TRIDENT, |t| {
        t.replace("max-skew 4 ", "max-skew 4\n    coarse 1 ")
    })
    .unwrap_err();
    assert!(format!("{e:?}").contains("#true or #false"), "{e:?}");
}

/// The nozzle cannot reach the pivots' centre: coarse steps off with the
/// reason; the rest of the config loads.
#[test]
fn the_pivots_centre_out_of_reach_turns_them_off() {
    let c = load_edited("centre", TRIDENT, |t| {
        t.replace(
            "pivot \"z-rear\" 150.66 344.10",
            "pivot \"z-rear\" 150.66 1044.10",
        )
    })
    .unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    let why = t.coarse_off.clone().unwrap();
    println!("{why}");
    assert!(why.contains("cannot reach the pivots' centre"), "{why}");
    assert!(c.summary().contains("off (the nozzle cannot reach"));
}

/// Caps reaching past the reading window (eddy, `max-total-correction` and
/// `max-skew` 6): loads, with the note in the description.
#[test]
fn caps_past_what_a_pass_reads_are_noted() {
    let c = load_edited("note", TRIDENT_EDDY, |t| {
        t.replace("max-total-correction 2\n", "max-total-correction 6\n")
            .replace("max-skew 2\n", "max-skew 6\n")
    })
    .unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    let n = t.cap_note.clone().unwrap();
    println!("{n}");
    assert!(
        n.contains("beyond the 2.00 mm one probing pass reads"),
        "{n}"
    );
    assert!(c.summary().contains("z-tilt: note: a bed within"));
}
