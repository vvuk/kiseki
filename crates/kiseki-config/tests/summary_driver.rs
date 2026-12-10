// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `PrinterConfig::summary()` names each stepper's real driver chip (K-604).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::*;
use std::path::Path;

fn load(rel: &str) -> PrinterConfig {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../configs")
        .join(rel);
    PrinterConfig::load(p, &LoadOptions::default()).unwrap()
}

/// The Sovol Zero simulation config has soldered TMC5160s: the summary must
/// not call them TMC2209.
#[test]
fn summary_names_a_tmc5160() {
    let cfg = load("sim/sovol-zero-sim.kdl");
    assert!(cfg.steppers.iter().any(|s| {
        s.driver
            .as_ref()
            .is_some_and(|d| d.kind == ModuleKind::Tmc5160)
    }));
    let s = cfg.summary();
    for st in &cfg.steppers {
        let Some(d) = &st.driver else { continue };
        let line = s
            .lines()
            .find(|l| {
                l.trim_start()
                    .starts_with(&format!("stepper {} (", st.name))
            })
            .unwrap();
        assert!(
            line.contains(&format!(", {} {} A", d.kind.chip(), d.run_current)),
            "{line}"
        );
        if d.kind == ModuleKind::Tmc5160 {
            assert!(
                line.contains("TMC5160") && !line.contains("TMC2209"),
                "{line}"
            );
        }
    }
}

/// A TMC2209 config still prints TMC2209.
#[test]
fn summary_names_a_tmc2209() {
    let cfg = load("printers/ender3-skr-mini-eddy.kdl");
    let s = cfg.summary();
    assert!(s.contains(", TMC2209 "), "{s}");
    assert!(!s.contains("TMC5160"), "{s}");
}
