// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard settings, `probing { guard-height; guard-slope }`
//! (`docs/eddy-travel-guard-proposal.md`, "As built: slice 2"): parsing,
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
            if !name.ends_with(".kdl") || name.ends_with(".board.kdl") {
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
    // The Z descent (Z homing speed 5): 2.5 % x 41.23 + 0.055 + 0.1.
    let speeds = GuardSpeeds::of(&c.probing, c.axis(Axis::Z), c.kinematics.max_velocity);
    assert_eq!(
        speeds,
        GuardSpeeds {
            travel: 50.0,
            descent: 5.0,
            homing: 50.0
        }
    );
    let [t, h, zd] = speeds.needs(off);
    assert_eq!(t, GuardNeed::xy_travel(off, v));
    assert_eq!(h, t);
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

/// Review finding 4 of ksk-hmok: eddy Z homing's guarded move runs at the
/// kinematics' `max-velocity`, and the load check uses that speed for it.
/// The Ender at 500 mm/s: the homing move needs 2.5 % x (41.23 + 5.5) +
/// 0.1 = 1.268 mm, above its 1.25 limit (the travel at 50 mm/s needs only
/// 1.145): refused, naming the homing move's speed; at 300 mm/s (1.213)
/// it loads.
#[test]
fn the_homing_move_is_checked_at_its_own_speed() {
    let text = std::fs::read_to_string(root().join(ENDER)).unwrap();
    let line = "max-velocity 50         // mm/s, kept low for first runs";
    assert!(text.contains(line));
    let load = |test: &str, v: &str| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guard-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("printer.kdl");
        std::fs::write(&p, text.replace(line, &format!("max-velocity {v}"))).unwrap();
        PrinterConfig::load(&p, &opts())
    };
    let e = err_text(load("homing-fast", "500"));
    assert!(e.contains("cannot be covered at scan-height 2.5"), "{e}");
    assert!(
        e.contains("Z homing's move to its xy-position at 500 mm/s (kinematics max-velocity)"),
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
