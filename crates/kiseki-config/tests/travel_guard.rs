// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard settings, `probing { guard-height; guard-slope }`
//!: parsing,
//! defaults, the per-travel height, and the load-time refusals.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::probing::{
    DEFAULT_GUARD_SLOPE_PCT, GUARD_CLEARANCE, GUARD_LATENCY_S, GuardNeed, GuardSpeeds, TravelGuard,
};
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
        include_dirs: vec![root()],
        ..Default::default()
    }
}

/// A printer config that includes `base` (under the repo root) and adds
/// `extra`, loaded from a fresh directory.
fn load_with(test: &str, base: &str, extra: &str) -> Result<PrinterConfig, Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guard-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("format-version 1\ninclude \"{base}\"\n{extra}\n");
    let p = dir.join("printer.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(&p, &opts())
}

fn err_text(r: Result<PrinterConfig, Error>) -> String {
    match r {
        Ok(_) => panic!("expected the config to be refused"),
        Err(e) => {
            e.0.iter()
                .map(|d| format!("{} | {}", d.message, d.help.clone().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

const ENDER: &str = "configs/printers/ender3-skr-mini-eddy.kdl";
const FIXTURE: &str = "configs/printers/ender3-skr-mini-test-fixture.kdl";
const TRIDENT_EDDY: &str = "configs/sim/trident-eddy.kdl";
const TRIDENT: &str = "configs/printers/trident-manta-ebb36.kdl";

#[test]
fn every_repo_printer_config_still_loads() {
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
            if let Err(e) = PrinterConfig::load(&p, &opts()) {
                panic!("{name} no longer loads: {e:?}");
            }
            n += 1;
        }
    }
    assert!(n >= 9, "{n} configs");
}

/// The slope's guard height of an X/Y move is the same in every
/// direction (review finding 1 of ksk-hmok): the bed under the nozzle can
/// be `slope x |offset|` above the bed under the coil whichever way the
/// toolhead moves, so the lead is `|offset|` plus the stop path.
#[test]
fn defaults_larger_wins_and_the_slope_need_has_no_direction() {
    let c = PrinterConfig::load(root().join(ENDER), &opts()).unwrap();
    let g = &c.probing.guard;
    assert!(!g.off);
    assert_eq!((g.height, g.slope_pct), (None, DEFAULT_GUARD_SLOPE_PCT));
    let off = c.eddy_probe.as_ref().unwrap().offset;
    assert_eq!(off, (-40.0, -10.0));
    let (scan, depth, v) = (2.5, 1.0, 50.0);
    // Every X/Y move: 2.5 % x (41.23 + 0.55) + 0.1 = 1.1445, above the
    // default distance min(1, (2.5 - 1)/2) = 0.75.
    let xy = g
        .height_for(scan, depth, GuardNeed::xy_travel(off, v))
        .unwrap();
    let r = 40f64.hypot(10.0);
    assert!((xy - (0.025 * (r + v * GUARD_LATENCY_S) + GUARD_CLEARANCE)).abs() < 1e-12);
    assert!((xy - 1.1445).abs() < 1e-4, "{xy}");
    // The Z descent (Z homing speed 5): 2.5 % x 41.23 + 0.055 + 0.1. Z
    // homing's move to its xy-position at the X/Y homing speed 10.
    let speeds = GuardSpeeds::of(&c.probing, c.axis(Axis::Z), c.kinematics.max_velocity);
    assert_eq!(
        speeds,
        GuardSpeeds {
            travel: 50.0,
            descent: 5.0,
            homing: 10.0
        }
    );
    let [t, h, zd] = speeds.needs(off);
    assert_eq!(t, GuardNeed::xy_travel(off, v));
    assert_eq!(h, GuardNeed::xy_travel(off, 10.0));
    let wz = g.slope_height(zd);
    assert!((wz - (0.025 * r + 0.055 + 0.1)).abs() < 1e-9, "{wz}");
    // Both below the limit 2.5 - 1 - 0.25 = 1.25: the config loads.
    assert!(xy < 1.25 && wz < 1.25);
    // Covered: 2.5 % on every move (the descent needs the most).
    let cover = TravelGuard::slope_cover(1.25, &speeds.needs(off));
    assert!(
        (cover - (1.25 - 0.1 - 0.055) / r * 100.0).abs() < 1e-9,
        "{cover}"
    );
    // With the coil at the nozzle (the test fixture) only the stop path is
    // left: the distance wins.
    let f = PrinterConfig::load(root().join(FIXTURE), &opts()).unwrap();
    let h = f
        .probing
        .guard
        .height_for(2.5, 1.0, GuardNeed::xy_travel((0.0, 0.0), 100.0))
        .unwrap();
    assert_eq!(h, 0.75);
}

#[test]
fn distance_only_slope_only_both_and_off() {
    let off = (-40.0, -10.0);
    let n = GuardNeed::xy_travel(off, 50.0);
    let lead = 40f64.hypot(10.0) + 0.55;
    // Distance set above the slope's need: it wins.
    let c = load_with(
        "dist",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-height 1.2; }",
    )
    .unwrap();
    let g = &c.probing.guard;
    assert_eq!(g.height, Some(1.2));
    assert_eq!(g.height_for(2.5, 1.0, n), Some(1.2));
    // Slope set: the default distance is the floor.
    let c = load_with(
        "slope",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-slope 2; }",
    )
    .unwrap();
    let g = &c.probing.guard;
    assert_eq!((g.height, g.slope_pct), (None, 2.0));
    let h = g.height_for(2.5, 1.0, n).unwrap();
    assert!((h - (0.02 * lead + 0.1)).abs() < 1e-9, "{h}");
    let c = load_with(
        "slope-small",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-slope 1; }",
    )
    .unwrap();
    assert_eq!(c.probing.guard.height_for(2.5, 1.0, n), Some(0.75));
    // Both: the larger.
    let c = load_with(
        "both",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-height 0.9; guard-slope 2.5; }",
    )
    .unwrap();
    let g = &c.probing.guard;
    assert!((g.height_for(2.5, 1.0, n).unwrap() - (0.025 * lead + 0.1)).abs() < 1e-9);
    // Off.
    let c = load_with(
        "off",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-height \"off\"; }",
    )
    .unwrap();
    assert!(c.probing.guard.off);
    assert_eq!(c.probing.guard.height_for(2.5, 1.0, n), None);
}

/// Review finding 4 of ksk-hmok: eddy Z homing's guarded move runs at its
/// `xy-speed` (at most the kinematics' `max-velocity`), and the load check
/// uses that speed for it. The Ender with `xy-speed 500` and
/// `max-velocity 500`: the homing move needs 2.5 % x (41.23 + 5.5) + 0.1 =
/// 1.268 mm, above its 1.25 limit (the travel at 50 mm/s needs only
/// 1.145): refused, naming the homing move's speed; with `max-velocity
/// 300` the move is capped at 300 mm/s (1.213) and it loads.
#[test]
fn the_homing_move_is_checked_at_its_own_speed() {
    let text = std::fs::read_to_string(root().join(ENDER)).unwrap();
    let line = "max-velocity 50         // mm/s, kept low for first runs";
    assert!(text.contains(line));
    let xy = "        xy-position ";
    assert_eq!(text.matches(xy).count(), 1);
    let load = |test: &str, v: &str| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guard-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("printer.kdl");
        let t = text
            .replace(line, &format!("max-velocity {v}"))
            .replace(xy, &format!("        xy-speed 500\n{xy}"));
        std::fs::write(&p, t).unwrap();
        PrinterConfig::load(&p, &opts())
    };
    let e = err_text(load("homing-fast", "500"));
    assert!(e.contains("cannot be covered at scan-height 2.5"), "{e}");
    assert!(
        e.contains("Z homing's move to its xy-position at 500 mm/s (its `xy-speed`)"),
        "{e}"
    );
    assert!(e.contains("must stop at 1.27 mm"), "{e}");
    let c = load("homing-300", "300").unwrap();
    let off = c.eddy_probe.as_ref().unwrap().offset;
    let s = GuardSpeeds::of(&c.probing, c.axis(Axis::Z), c.kinematics.max_velocity);
    assert_eq!(s.homing, 300.0);
    let h = c.probing.guard.slope_height(s.needs(off)[1]);
    assert!(
        (h - (0.025 * (40f64.hypot(10.0) + 3.3) + 0.1)).abs() < 1e-9,
        "{h}"
    );
    assert!(h < 1.25);
}

#[test]
fn a_slope_the_scan_height_cannot_cover_is_refused_naming_the_scan_height() {
    // 3 % on the Ender: the travel needs 3 % x 41.78 + 0.1 = 1.353, the Z
    // descent (5 mm/s) 3 % x 41.23 + 0.055 + 0.1 = 1.392, both above
    // 2.5 - 1 - 0.25 = 1.25: needs scan-height 1.392 + 1 + 0.25 = 2.65.
    let e = err_text(load_with(
        "slope3",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-slope 3; }",
    ));
    assert!(
        e.contains("probe-at: probing guard-slope 3 % cannot"),
        "{e}"
    );
    assert!(e.contains("cannot be covered at scan-height 2.5"), "{e}");
    assert!(e.contains("scan-height }` to at least 2.65 mm"), "{e}");
    assert!(e.contains("lower `guard-slope` to at most 2.65 %"), "{e}");
    // ... and it loads at that scan-height.
    load_with(
        "slope3ok",
        ENDER,
        "probing { speed 50; scan-height 2.65; guard-slope 3; }",
    )
    .unwrap();
    // 10 %: no scan-height inside the 5 mm calibration covers it.
    let e = err_text(load_with(
        "slope10",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-slope 10; }",
    ));
    assert!(
        e.contains("no scan-height inside the calibration covers it"),
        "{e}"
    );
    // A distance above the limit.
    let e = err_text(load_with(
        "dist2",
        ENDER,
        "probing { speed 50; scan-height 2.5; guard-height 1.5; }",
    ));
    assert!(
        e.contains("guard-height 1.5 would stop the travel over a bed this procedure accepts"),
        "{e}"
    );
    assert!(e.contains("at most 1.25 mm"), "{e}");
    assert!(e.contains("scan-height }` to at least 2.75 mm"), "{e}");
}

#[test]
fn the_check_runs_per_procedure_with_its_depth() {
    // Trident eddy fixture: Z tilt's own depth and the probe-at depth
    // (max-correction 1). A bed mesh with max-range 2 is a deeper window:
    // the default slope fits, a distance of 1.0 does not (limit
    // 3 - 2 - 0.25 = 0.75), refused for the mesh only.
    let e = err_text(load_with(
        "mesh-deep",
        TRIDENT_EDDY,
        "probing { speed 200; scan-height 3; samples 2; guard-height 1.0; }\nbed-mesh { min 20 40; max 280 280; count 3 3; max-range 2; }",
    ));
    assert!(e.contains("bed-mesh: probing guard-height 1"), "{e}");
    assert!(!e.contains("probe-at:"), "{e}");
}

#[test]
fn bad_values_are_refused() {
    for (v, want) in [
        ("guard-height -1", "outside 0..=10 (and not 0)"),
        ("guard-height 0", "outside 0..=10 (and not 0)"),
        ("guard-height 50", "outside 0..=10 (and not 0)"),
        ("guard-height \"on\"", "expected a height in mm or \"off\""),
        ("guard-slope 0", "outside 0..=20 (and not 0)"),
        ("guard-slope -2", "outside 0..=20 (and not 0)"),
        ("guard-slope 45", "outside 0..=20 (and not 0)"),
        (
            "guard-height \"off\"; guard-slope 2",
            "`guard-slope` with `guard-height \"off\"`",
        ),
    ] {
        let e = err_text(load_with(
            "bad",
            ENDER,
            &format!("probing {{ speed 50; scan-height 2.5; {v}; }}"),
        ));
        assert!(e.contains(want), "{v}: {e}");
    }
}

#[test]
fn slope_without_a_coil_offset_and_switch_probes_are_refused() {
    // The test fixture's coil is at the nozzle (offset 0 0).
    let e = err_text(load_with("nooff", FIXTURE, "probing { guard-slope 2; }"));
    assert!(
        e.contains("`guard-slope` needs the eddy probe's `offset`"),
        "{e}"
    );
    // ... a distance alone is fine there.
    load_with("nooff-dist", FIXTURE, "probing { guard-height 0.8; }").unwrap();
    // The Trident with its switch probe.
    for s in ["guard-height 1", "guard-slope 2", "guard-height \"off\""] {
        let e = err_text(load_with("switch", TRIDENT, &format!("probing {{ {s}; }}")));
        assert!(
            e.contains("is for an eddy probe as the Z endstop; this Z endstop is not one"),
            "{s}: {e}"
        );
    }
}

/// The Trident eddy fixture with `edit` applied to its text, loaded from a
/// fresh directory (the include made absolute).
fn trident_eddy(test: &str, edit: impl Fn(String) -> String) -> Result<PrinterConfig, Error> {
    let text = std::fs::read_to_string(root().join(TRIDENT_EDDY))
        .unwrap()
        .replace(
            "include \"../printers/trident-manta-ebb36.kdl\"",
            &format!("include \"{TRIDENT}\""),
        );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guard-zt-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("printer.kdl");
    std::fs::write(&p, edit(text)).unwrap();
    PrinterConfig::load(&p, &opts())
}

/// Adds the line `s` to the fixture's `probing` node.
fn scan(s: &str) -> impl Fn(String) -> String + '_ {
    move |t: String| {
        t.replace(
            "    scan-height 3 ",
            &format!("    {s}\n    scan-height 3 "),
        )
    }
}

/// The Trident pivots: the narrowest width is the altitude onto the
/// longest side (front-left to rear, 427.38 mm), 355.53 mm.
#[test]
fn the_racking_slope_is_the_racking_over_the_narrowest_width_of_the_pivots() {
    use kiseki_config::ztilt::{pivot_width, racking_slope_pct};
    let pv = [(-52.12, -32.11), (150.66, 344.10), (351.20, -33.17)];
    let w = pivot_width(&pv);
    assert!((w - 355.5336).abs() < 1e-3, "{w}");
    assert!((racking_slope_pct(&pv, 2.0) - 0.56253).abs() < 1e-4);
    // A 300 x 200 rectangle of four pivots: 200; a right triangle 300 x
    // 400: its altitude onto the hypotenuse, 240.
    let rect = [(0.0, 0.0), (300.0, 0.0), (300.0, 200.0), (0.0, 200.0)];
    assert!((pivot_width(&rect) - 200.0).abs() < 1e-9);
    assert!((pivot_width(&[(0.0, 0.0), (300.0, 0.0), (0.0, 400.0)]) - 240.0).abs() < 1e-9);
    let c = trident_eddy("slope", |t| t).unwrap();
    let zt = c.z_tilt.as_ref().unwrap();
    assert!((zt.racking_slope_pct() - 0.56253).abs() < 1e-4);
}

/// Eddy travel guard slice 3: with an eddy Z endstop and the guard on,
/// Z tilt's travel clearance (`scan-height >= max(max-skew,
/// max-total-correction) + 1`) is dropped where the guard's `guard-slope`
/// covers the slope the racking gives the bed; the reading window and the
/// guard rule stay.
#[test]
fn z_tilt_clearance_is_dropped_where_the_guard_covers_the_racking() {
    // scan-height 2 (the old rule wanted 3): racking 2 mm is 0.56 %, inside
    // the default 2.5 %.
    let c = trident_eddy("covered", |t: String| {
        t.replace("scan-height 3 ", "scan-height 2 ")
    })
    .unwrap();
    assert_eq!(c.probing.height.z(), 2.0);
    let zt = c.z_tilt.as_ref().unwrap();
    assert!(zt.racking_slope_pct() < c.probing.guard.slope_pct);
    // Up to the edge: max-skew 8.88 is 2.498 %; with max-total-correction
    // as large.
    let edge = |t: String| {
        t.replace("scan-height 3 ", "scan-height 2 ")
            .replace("max-total-correction 2\n", "max-total-correction 8.88\n")
            .replace("max-skew 2\n", "max-skew 8.88\n")
    };
    trident_eddy("edge", edge).unwrap();
    // The reading window still applies: scan-height 1.1 is below 0.5 + the
    // depth 0.69.
    let e = err_text(trident_eddy("window", |t: String| {
        t.replace("scan-height 3 ", "scan-height 1.1 ")
    }));
    assert!(e.contains("must stay within 0.5..5 mm"), "{e}");
    assert!(!e.contains("largest racking"), "{e}");
}

/// The guard on but not covering the racking: the clearance rule applies,
/// and its message says why and what to change (`guard-slope`, the
/// racking, `scan-height`).
#[test]
fn z_tilt_clearance_stays_where_the_guard_does_not_cover_the_racking() {
    // max-skew 10: 10 / 355.53 = 2.81 % > 2.5 %.
    let big = |t: String| {
        t.replace("max-total-correction 2\n", "max-total-correction 10\n")
            .replace("max-skew 2\n", "max-skew 10\n")
    };
    let e = err_text(trident_eddy("not-covered", big));
    assert!(
        e.contains("z-tilt: probing scan-height 3 is only 3 mm above the bed at the homing point (Z 0), less than the largest racking 10"),
        "{e}"
    );
    assert!(
        e.contains("the travel guard covers a bed sloped up to guard-slope 2.5 %, less than the 2.81 % this racking can tilt it: 10 mm over 355.5 mm"),
        "{e}"
    );
    assert!(
        e.contains("raise `probing { scan-height }` to at least 11"),
        "{e}"
    );
    assert!(
        e.contains("raise `probing { guard-slope }` to at least 2.82 %"),
        "{e}"
    );
    assert!(
        e.contains("lower `max-skew` / `max-total-correction` to at most 8.88 (what guard-slope 2.5 % covers)"),
        "{e}"
    );
    // Each remedy it names works: guard-slope 2.82 ...
    trident_eddy("slope-up", |t| scan("guard-slope 2.82")(big(t))).unwrap();
    // ... the racking the guard covers ...
    trident_eddy("rack-down", |t| {
        t.replace("max-total-correction 2\n", "max-total-correction 8.88\n")
            .replace("max-skew 2\n", "max-skew 8.88\n")
    })
    .unwrap();
    // ... and the old clearance.
    trident_eddy("scan-up", |t| {
        big(t)
            .replace("scan-height 3 ", "scan-height 11 ")
            .replace("        height 5\n", "        height 15\n")
    })
    .unwrap();
    // A smaller guard-slope that no longer covers the fixture's 2 mm
    // (0.56 %): the clearance applies again at scan-height 2.
    let e = err_text(trident_eddy("slope-small", |t| {
        scan("guard-slope 0.5")(t).replace("scan-height 3 ", "scan-height 2 ")
    }));
    assert!(e.contains("less than the largest racking 2"), "{e}");
    assert!(e.contains("guard-slope 0.5 %, less than the 0.56 %"), "{e}");
}

/// The guard off: the clearance rule as before, with a hint.
#[test]
fn z_tilt_clearance_stays_with_the_guard_off() {
    let e = err_text(trident_eddy("off", |t| {
        scan("guard-height \"off\"")(t).replace("scan-height 3 ", "scan-height 2 ")
    }));
    assert!(
        e.contains("scan-height 2 is only 2 mm above the bed at the homing point (Z 0), less than the largest racking 2 (max-skew, max-total-correction) plus 1 mm"),
        "{e}"
    );
    assert!(
        e.contains("(the travel guard is off: `guard-height \"off\"`)"),
        "{e}"
    );
    assert!(e.contains("or turn the travel guard on"), "{e}");
    // At scan-height 3 it loads, as before slice 3.
    trident_eddy("off-3", scan("guard-height \"off\"")).unwrap();
}

/// The switch probe: unchanged (no travel guard; ksk-yieg).
#[test]
fn z_tilt_clearance_unchanged_for_the_switch_probe() {
    let e = err_text(load_with(
        "switch-lift",
        TRIDENT,
        "probing { speed 200; lift 3; probe-speed 5; samples 3; sample-retract 2; sample-tolerance 0.02; }",
    ));
    assert!(
        e.contains("z-tilt: probing lift 3 is only 3.2 mm above the trigger position -0.2, less than the largest racking 4"),
        "{e}"
    );
    assert!(
        e.contains("raise `probing { lift }` to at least 4.8"),
        "{e}"
    );
    assert!(!e.contains("guard"), "{e}");
    PrinterConfig::load(root().join(TRIDENT), &opts()).unwrap();
}

/// The real Trident's limits (`max-correction 2`, `max-total-correction
/// 4`, `max-skew 4`: 1.13 % over its pivots) with the fixture's eddy coil:
/// before slice 3 the clearance wanted `scan-height 5` and a calibration
/// to about 6.4 mm; with the guard covering the racking `scan-height 3`
/// and the 5 mm calibration fit Z tilt (`D` 1.39) and `probe-at` without a
/// mesh (`D` = `max-correction` 2, checked at run time: window and guard).
#[test]
fn the_real_tridents_limits_fit_a_5_mm_calibration_with_the_guard() {
    use kiseki_config::probing::{eddy_window_problem, guard_problem, probe_at_depth};
    let limits = |t: String| {
        t.replace("max-correction 1\n", "max-correction 2\n")
            .replace("max-total-correction 2\n", "max-total-correction 4\n")
            .replace("max-skew 2\n", "max-skew 4\n")
    };
    let c = trident_eddy("real-limits", limits).unwrap();
    let zt = c.z_tilt.as_ref().unwrap();
    assert!((zt.racking_slope_pct() - 1.1251).abs() < 1e-3);
    let p = c.eddy_probe.as_ref().unwrap();
    assert_eq!((c.probing.height.z(), p.calibrate.height), (3.0, 5.0));
    let d = zt.probe_depth((150.0, 100.0), p.offset);
    assert!((d - 1.39).abs() < 0.01, "{d}");
    let pa = probe_at_depth(None, Some(zt.max_correction));
    assert_eq!(pa, 2.0);
    assert_eq!(eddy_window_problem(3.0, pa, "probe-at", 5.0), None);
    let speeds = GuardSpeeds::of(&c.probing, c.axis(Axis::Z), c.kinematics.max_velocity);
    assert_eq!(
        guard_problem(&c.probing, p.offset, speeds, (pa, "probe-at"), 5.0),
        None
    );
    // With the guard off the old clearance applies: scan-height 5.
    let e = err_text(trident_eddy("real-limits-off", |t| {
        scan("guard-height \"off\"")(limits(t))
    }));
    assert!(
        e.contains("raise `probing { scan-height }` to at least 5"),
        "{e}"
    );
}

/// The corner layout of finding 1 of the ksk-ipvt review: the fixture with
/// close pivots (50,0) (150,200) (250,0) (centre X150 Y66.7), Z homing and
/// the points in the far corner, `max-correction 2`, `scan-height 2`. The
/// racking 2 mm is 1.12 %, covered by the guard's 2.5 %, so slice 3 alone
/// dropped the travel clearance; but the correction move leaves the bed
/// level at its height over the pivots' centre, up to 4.75 mm above the
/// homing point's, and the toolhead waits at scan-height 2 over it.
fn corner(t: String) -> String {
    let out = t
        .replace("xy-position 150 100", "xy-position 290 290")
        .replace("scan-height 3 ", "scan-height 2 ")
        .replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" 50 0",
        )
        .replace("pivot \"z-rear\" 150.66 344.10", "pivot \"z-rear\" 150 200")
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" 250 0",
        )
        .replace(
            "    point 10 40\n    point 150 240\n    point 290 40\n",
            "    point 270 250\n    point 290 250\n    point 290 230\n",
        )
        .replace("max-correction 1\n", "max-correction 2\n");
    assert_eq!(out.matches("290 290").count(), 1);
    assert!(out.contains("point 290 230") && out.contains("max-correction 2\n"));
    out
}

/// Review finding 1 (ksk-ipvt): the corner layout is refused at load, the
/// message names what to change, and each value it names loads.
#[test]
fn z_tilt_correction_move_must_clear_the_bed_under_the_parked_nozzle() {
    let e = err_text(trident_eddy("corner", corner));
    assert!(
        e.contains("z-tilt: probing scan-height 2 does not clear the correction move"),
        "{e}"
    );
    assert!(
        e.contains("the bed can stand 4.75 mm above the bed at the Z homing point: the level every correction leaves it at (its height over the pivots' centre X150.0 Y66.7)"),
        "{e}"
    );
    assert!(
        e.contains("raise `probing { scan-height }` to at least 5.75 mm and `calibrate { height }` to at least 10.5 mm (recalibrate)"),
        "{e}"
    );
    assert!(e.contains("lower `max-correction` to at most 0.42"), "{e}");
    assert!(
        e.contains("move the Z homing `xy-position` nearer the pivots' centre X150.0 Y66.7"),
        "{e}"
    );
    // The travel clearance is not what refuses it (the guard covers it).
    assert!(!e.contains("largest racking"), "{e}");
    // The named scan-height with the named calibration loads; one step
    // below does not.
    let raised = |s: &'static str| {
        move |t: String| {
            corner(t)
                .replace("scan-height 2 ", &format!("scan-height {s} "))
                .replace("        height 5\n", "        height 10.5\n")
        }
    };
    let c = trident_eddy("corner-up", raised("5.75")).unwrap();
    let zt = c.z_tilt.as_ref().unwrap();
    let p = c.eddy_probe.as_ref().unwrap();
    let (h, at) = zt.correction_height((290.0, 290.0), p.offset);
    assert!((h - 4.75).abs() < 1e-6, "{h}");
    let centre = zt.pivot_centre();
    assert_eq!(at, centre);
    // Its reading window covers the later rounds' level: 4.75.
    assert!((zt.probe_depth((290.0, 290.0), p.offset) - 4.75).abs() < 1e-6);
    let e = err_text(trident_eddy("corner-up-low", raised("5.74")));
    assert!(e.contains("does not clear the correction move"), "{e}");
    // The named max-correction loads at scan-height 2 (with the other
    // limits that only need to stay at or above it).
    trident_eddy("corner-mc", |t| {
        corner(t).replace("max-correction 2\n", "max-correction 0.42\n")
    })
    .unwrap();
}

/// Where the bound peaks: the fixture's homing point is next to the
/// pivots' centre, so the worst parked place is a probe point's first
/// bed (0.69 mm: `scan-height` at least 1.69 for this rule, below the
/// 1.94 its bed mesh and guard rule need); the corner layout peaks at the
/// level after a correction. The real Trident's limits (`max-correction
/// 2`) need 2.39.
#[test]
fn the_correction_bound_peaks_where_the_bed_under_the_nozzle_is_highest() {
    let c = trident_eddy("peak-fixture", |t| t).unwrap();
    let zt = c.z_tilt.as_ref().unwrap();
    let off = c.eddy_probe.as_ref().unwrap().offset;
    let (h, at) = zt.correction_height((150.0, 100.0), off);
    println!("fixture: {h:.4} at {at:?}");
    assert!((h - 0.695).abs() < 1e-3, "{h}");
    assert!(zt.points.contains(&at), "{at:?}");
    assert!(zt.corrected_level((150.0, 100.0)) < 0.03);
    // Checked against a brute force over the tilts:
    // `the_correction_bound_matches_a_brute_force_over_the_tilts`.
    let real = trident_eddy("peak-real", |t| {
        t.replace("max-correction 1\n", "max-correction 2\n")
            .replace("max-total-correction 2\n", "max-total-correction 4\n")
            .replace("max-skew 2\n", "max-skew 4\n")
    })
    .unwrap();
    let (hr, _) = real
        .z_tilt
        .as_ref()
        .unwrap()
        .correction_height((150.0, 100.0), off);
    assert!((hr - 1.39).abs() < 1e-3, "{hr}");
    // The lowest scan-heights: the fixture keeps 1.94 (mesh and guard),
    // this rule alone wanting 1.69.
    trident_eddy("peak-194", |t| {
        t.replace("scan-height 3 ", "scan-height 1.94 ")
    })
    .unwrap();
    let e = err_text(trident_eddy("peak-168", |t| {
        t.replace("scan-height 3 ", "scan-height 1.68 ")
    }));
    assert!(e.contains("does not clear the correction move"), "{e}");
    assert!(e.contains("to at least 1.7 mm"), "{e}");
}

/// Review finding 5 of ksk-ipvt: a `guard-slope` remedy that the guard's
/// slope rule cannot cover at this scan-height says what it also needs.
/// `max-skew 40` is 11.25 % over the fixture's pivots; guard-slope 11.26 %
/// over the 20 mm coil offset needs a guard height above what
/// scan-height 3 leaves.
#[test]
fn a_guard_slope_remedy_names_what_the_slope_rule_also_needs() {
    let big = |t: String| {
        t.replace("max-total-correction 2\n", "max-total-correction 40\n")
            .replace("max-skew 2\n", "max-skew 40\n")
    };
    let e = err_text(trident_eddy("slope-also", big));
    println!("{e}");
    assert!(
        e.contains("raise `probing { guard-slope }` to at least 11.26 % (the guard then covers the racking and this clearance is not needed; at this scan-height the travel guard's slope rule then also needs: raise `probing { scan-height }` to at least "),
        "{e}"
    );
    // The fixture's own racking: the remedy needs nothing more.
    let e = err_text(trident_eddy("slope-also-small", |t| {
        t.replace("max-total-correction 2\n", "max-total-correction 10\n")
            .replace("max-skew 2\n", "max-skew 10\n")
    }));
    assert!(!e.contains("then also needs"), "{e}");
    // The guard off: the same for turning it on.
    let e = err_text(trident_eddy("slope-also-off", |t| {
        scan("guard-height \"off\"")(big(t))
    }));
    assert!(
        e.contains("it then covers the racking and this clearance is not needed; at this scan-height the travel guard's slope rule then also needs: raise `probing { scan-height }` to at least "),
        "{e}"
    );
}

/// Review 2 of ksk-ipvt, findings 2 and 4: the corner pivots with the Z
/// homing point near their centre (coil X150 Y70) and the points far
/// (nozzle X10 Y250, X290 Y250, X290 Y10), `max-correction 1`. The peak is
/// at a probe point (2.05 mm, nozzle X10 Y250), so the message says to
/// move that point, not the homing point; and the scan-height it names
/// also covers the travel guard's slope rule (3.14 with calibration 5.34,
/// where this rule alone would want 3.05 and 5.25).
fn far_points(scan: &'static str) -> impl Fn(String) -> String {
    move |t: String| {
        let out = t
            .replace("xy-position 150 100", "xy-position 150 70")
            .replace("scan-height 3 ", &format!("scan-height {scan} "))
            .replace(
                "pivot \"z-front-left\" -52.12 -32.11",
                "pivot \"z-front-left\" 50 0",
            )
            .replace("pivot \"z-rear\" 150.66 344.10", "pivot \"z-rear\" 150 200")
            .replace(
                "pivot \"z-front-right\" 351.20 -33.17",
                "pivot \"z-front-right\" 250 0",
            )
            .replace(
                "    point 10 40\n    point 150 240\n    point 290 40\n",
                "    point 10 250\n    point 290 250\n    point 290 10\n",
            );
        assert!(out.contains("point 290 10\n") && out.contains("xy-position 150 70"));
        out
    }
}

/// Each remedy the correction rule names, fed back in, loads (or, for a
/// place to move, is refused by this rule no longer): the far-points layout
/// and the corner layout, both at a low scan-height and at one where
/// lowering `max-correction` is named too.
#[test]
fn every_value_the_correction_rule_names_loads() {
    // The numbers after `text` in `e`, up to the next space.
    fn after(e: &str, text: &str) -> String {
        let i = e.find(text).unwrap_or_else(|| panic!("no {text:?} in {e}")) + text.len();
        e[i..].split([' ', ',', ';']).next().unwrap().to_string()
    }
    // `edit` with `scan-height`, the calibration height and
    // `max-correction` replaced where given.
    fn with(
        edit: &dyn Fn(String) -> String,
        scan: &str,
        cal: Option<&str>,
        mc: Option<&str>,
        t: String,
    ) -> String {
        let t = edit(t);
        let line = |key: &str| {
            t.lines()
                .find(|l| l.trim_start().starts_with(key))
                .unwrap()
                .trim()
                .to_string()
        };
        let (s0, m0) = (line("scan-height "), line("max-correction "));
        let s0 = s0.split(' ').take(2).collect::<Vec<_>>().join(" ");
        let mut t = t.replace(&format!("{s0} "), &format!("scan-height {scan} "));
        if let Some(c) = cal {
            t = t.replace("        height 5\n", &format!("        height {c}\n"));
        }
        if let Some(m) = mc {
            t = t.replace(&format!("{m0}\n"), &format!("max-correction {m}\n"));
        }
        t
    }
    let cases: [(&str, &dyn Fn(String) -> String); 4] = [
        ("far-1", &far_points("1")),
        ("far-2", &far_points("2.5")),
        ("corner-2", &corner),
        ("corner-4", &|t| {
            corner(t).replace("scan-height 2 ", "scan-height 4 ")
        }),
    ];
    let mut named_mc = 0;
    for (name, edit) in cases {
        let e = err_text(trident_eddy(name, edit));
        println!("{name}: {e}");
        let line = e
            .lines()
            .find(|l| l.contains("does not clear the correction move"))
            .unwrap_or_else(|| panic!("{name}: {e}"));
        assert!(!line.contains("homing point's"), "{line}");
        let scan = after(line, "raise `probing { scan-height }` to at least ");
        let cal = line
            .contains("`calibrate { height }` to at least ")
            .then(|| after(line, "`calibrate { height }` to at least "));
        trident_eddy(&format!("{name}-scan"), |t| {
            with(edit, &scan, cal.as_deref(), None, t)
        })
        .unwrap_or_else(|err| panic!("{name}: scan-height {scan} cal {cal:?}: {err:?}"));
        if line.contains("lower `max-correction` to at most ") {
            named_mc += 1;
            let mc = after(line, "lower `max-correction` to at most ");
            let s0 = after(line, "probing scan-height ");
            trident_eddy(&format!("{name}-mc"), |t| {
                with(edit, &s0, None, Some(&mc), t)
            })
            .unwrap_or_else(|err| panic!("{name}: max-correction {mc}: {err:?}"));
        }
    }
    assert_eq!(named_mc, 3);
    // The far layout: the peak is at a probe point, its remedy moves that
    // point; the named scan-height is the slope rule's 3.11 (this rule's
    // own 3.05 does not load).
    let e = err_text(trident_eddy("far-msg", far_points("1")));
    assert!(
        e.contains("the bed can stand 2.05 mm above the bed at the Z homing point: under the nozzle parked over the probe point X10 Y250"),
        "{e}"
    );
    assert!(
        e.contains("raise `probing { scan-height }` to at least 3.11 mm and `calibrate { height }` to at least 5.31 mm (recalibrate)"),
        "{e}"
    );
    assert!(
        e.contains("or move the probe point X10 Y250 nearer the Z homing `xy-position` X150 Y70"),
        "{e}"
    );
    assert!(!e.contains("pivots' centre"), "{e}");
    let e = err_text(trident_eddy("far-305", |t| {
        far_points("3.05")(t).replace("        height 5\n", "        height 5.25\n")
    }));
    assert!(e.contains("guard-slope"), "{e}");
    // Moving the point nearer the homing point clears this rule.
    let e = err_text(trident_eddy("far-moved", |t| {
        far_points("1")(t).replace("    point 10 250\n", "    point 100 150\n")
    }));
    assert!(!e.contains("probe point X10 Y250"), "{e}");
}

/// Review 2 of ksk-ipvt, finding 3: `correction_height` checked against
/// an independent brute force over the first-round tilts, for the fixture
/// (three pivots), the corner layout, the far-points layout and a four-
/// pivot layout. The bed is the plane `a + g . (x, y)`; a round corrects
/// each screw by `g . (P_i - G)` (G the pivots' centre), allowed when
/// every one is within `max-correction`. The bed under a parked nozzle at
/// `q`, relative to the homing point's, is `g . (q - home)` before the
/// correction and `g . (G - home)` after; the bound is the largest of
/// these over every allowed `g` and every parked place.
#[test]
fn the_correction_bound_matches_a_brute_force_over_the_tilts() {
    use kiseki_config::ztilt::{ZTiltConfig, pivot_width};
    fn brute(t: &ZTiltConfig, home: (f64, f64), off: (f64, f64)) -> (f64, f64) {
        let pv: Vec<(f64, f64)> = t.pivots.iter().map(|p| (p.1, p.2)).collect();
        let n = pv.len() as f64;
        let g0 = (
            pv.iter().map(|p| p.0).sum::<f64>() / n,
            pv.iter().map(|p| p.1).sum::<f64>() / n,
        );
        let mut places: Vec<(f64, f64)> = t.points.clone();
        places.push((home.0 - off.0, home.1 - off.1));
        places.push(g0);
        let m = t.max_correction;
        let lim = 2.5 * m / pivot_width(&pv);
        let steps = 1200;
        let step = 2.0 * lim / f64::from(steps);
        let reach = places
            .iter()
            .map(|q| (q.0 - home.0).hypot(q.1 - home.1))
            .fold(0.0, f64::max);
        let mut best: f64 = 0.0;
        for i in 0..=steps {
            for j in 0..=steps {
                let g = (-lim + step * f64::from(i), -lim + step * f64::from(j));
                if pv
                    .iter()
                    .any(|p| (g.0 * (p.0 - g0.0) + g.1 * (p.1 - g0.1)).abs() > m)
                {
                    continue;
                }
                for q in &places {
                    best = best.max(g.0 * (q.0 - home.0) + g.1 * (q.1 - home.1));
                }
            }
        }
        // The grid misses the true peak by at most one cell's slope over
        // the farthest place.
        (best, step * std::f64::consts::SQRT_2 * reach)
    }
    let check = |name: &str, t: &ZTiltConfig, home: (f64, f64), off: (f64, f64)| {
        let (h, _) = t.correction_height(home, off);
        let (b, tol) = brute(t, home, off);
        println!("{name}: correction_height {h:.4}, brute force {b:.4} (grid {tol:.4})");
        assert!(b <= h + 1e-9, "{name}: brute force {b} above {h}");
        assert!(
            b >= h - tol,
            "{name}: brute force {b} more than {tol} below {h}"
        );
    };
    let load = |name: &str, edit: &dyn Fn(String) -> String| {
        let c = trident_eddy(name, edit).unwrap();
        (
            c.z_tilt.clone().unwrap(),
            c.eddy_probe.as_ref().unwrap().offset,
        )
    };
    let (fx, off) = load("bf-fixture", &|t| t);
    check("fixture", &fx, (150.0, 100.0), off);
    let mut cz = fx.clone();
    cz.pivots = vec![
        (cz.pivots[0].0, 50.0, 0.0),
        (cz.pivots[1].0, 150.0, 200.0),
        (cz.pivots[2].0, 250.0, 0.0),
    ];
    cz.max_correction = 2.0;
    let mut corner_t = cz.clone();
    corner_t.points = vec![(270.0, 250.0), (290.0, 250.0), (290.0, 230.0)];
    check("corner", &corner_t, (290.0, 290.0), off);
    let mut far = cz.clone();
    far.max_correction = 1.0;
    far.points = vec![(10.0, 250.0), (290.0, 250.0), (290.0, 10.0)];
    check("far points", &far, (150.0, 70.0), off);
    // Four pivots: a Voron-style quad gantry's corners, the homing point
    // off centre.
    let mut quad = fx.clone();
    let i = quad.pivots[0].0;
    quad.pivots = vec![
        (i, -60.0, -20.0),
        (i, -60.0, 330.0),
        (i, 360.0, 330.0),
        (i, 360.0, -20.0),
    ];
    quad.points = vec![(20.0, 20.0), (20.0, 280.0), (280.0, 280.0), (280.0, 20.0)];
    quad.max_correction = 1.5;
    check("four pivots", &quad, (60.0, 250.0), off);
    check(
        "four pivots, home at a corner point",
        &quad,
        (300.0, 40.0),
        off,
    );
}

// ------------------------------------------------- scanning the bed mesh

fn scan_text(mesh: &str) -> String {
    format!(
        "probing {{ speed 50; scan-height 2.5; }}\nbed-mesh {{ min 20 20; max 170 180; count 5 5; max-range 1; {mesh} }}"
    )
}

#[test]
fn scan_settings_load_with_their_defaults() {
    use kiseki_config::mesh::MeshMethod;
    let mesh = |t: &str, m: &str| {
        load_with(t, ENDER, &scan_text(m))
            .unwrap()
            .bed_mesh
            .unwrap()
    };
    let m = mesh("scan-default", "");
    assert_eq!((m.method, m.scan_speed), (MeshMethod::Static, 50.0));
    let m = mesh("scan-on", "method \"scan\"; scan-speed 80");
    assert_eq!((m.method, m.scan_speed), (MeshMethod::Scan, 80.0));
    // A window reaches half way to the next point, at most 5 mm.
    assert_eq!(m.scan_half_window(), 5.0);
    let m = mesh(
        "scan-fine",
        "method \"scan\"; scan-speed 40; tolerance 0.01",
    );
    assert_eq!(m.x_spacing(), 37.5);
}

#[test]
fn a_scan_the_printer_cannot_do_is_refused_at_load() {
    // 5 mm at 250 samples/s: ten samples at up to 125 mm/s.
    let e = err_text(load_with(
        "scan-fast",
        ENDER,
        &scan_text("method \"scan\"; scan-speed 130"),
    ));
    assert!(e.contains("bed-mesh: scan-speed 130 mm/s gives"), "{e}");
    assert!(
        e.contains("lower `scan-speed` to at most 124.9 mm/s") || e.contains("at most 125"),
        "{e}"
    );
    // The speed alone is checked too; without either key nothing is.
    let e = err_text(load_with("scan-fast2", ENDER, &scan_text("scan-speed 130")));
    assert!(e.contains("scan-speed 130"), "{e}");
    let off = |m: &str| {
        scan_text(m).replace("scan-height 2.5;", "scan-height 2.5; guard-height \"off\";")
    };
    let e = err_text(load_with("scan-off", ENDER, &off("method \"scan\"")));
    assert!(e.contains("a scan needs the eddy travel guard"), "{e}");
    load_with("scan-off2", ENDER, &off("")).unwrap();
    // The guard's rule at the scan speed, with a Z descent slow enough
    // that the row needs the most: 2.72 % x (41.23 + v x 11 ms) + 0.1 is
    // 1.236 mm at 50 mm/s and 1.257 at 120, the limit 1.25.
    let mut c = load_with("scan-steep", ENDER, &scan_text("method \"scan\"")).unwrap();
    c.probing.guard.slope_pct = 2.72;
    let p = c.eddy_probe.as_ref().unwrap();
    let speeds = GuardSpeeds {
        travel: 10.0,
        descent: 1.0,
        homing: 10.0,
    };
    let mut m = c.bed_mesh.clone().unwrap();
    let problem = |m: &_| kiseki_config::mesh::scan_problem(m, &c.probing, p, speeds);
    assert_eq!(problem(&m), None);
    m.scan_speed = 120.0;
    let (e, _) = problem(&m).unwrap();
    assert!(
        e.contains("scan-speed 120: probing guard-slope 2.72 %")
            && e.contains("the X/Y travel at 120 mm/s"),
        "{e}"
    );
    // Not with a switch probe.
    for m in ["method \"scan\"", "scan-speed 50"] {
        let e = err_text(load_with(
            "scan-switch",
            TRIDENT,
            &format!("bed-mesh {{ min 10 40; max 290 240; {m}; }}"),
        ));
        assert!(e.contains("need the eddy probe as the Z endstop"), "{e}");
    }
    let e = err_text(load_with("scan-word", ENDER, &scan_text("method \"fast\"")));
    assert!(e.contains("static") && e.contains("scan"), "{e}");
}

#[test]
fn the_stream_is_decimated_below_its_rate_bound() {
    let c = load_with("rate", ENDER, &scan_text("")).unwrap();
    let mut p = c.eddy_probe.unwrap();
    for (rate, dec) in [(250.0, 1), (500.0, 2), (1000.0, 4)] {
        p.sample_rate = rate;
        assert_eq!(p.stream_decimate(), dec, "{rate}");
        assert!((p.stream_rate() - 250.0).abs() < 1.0, "{}", p.stream_rate());
    }
}
