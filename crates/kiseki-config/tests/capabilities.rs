// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a printer can do (`kiseki_config::capabilities`,
//! `docs/proposals/capabilities-proposal.md`): each rule both ways, on the
//! shipped configs and on configs changed in code, and the probes and
//! homing kinds the API lists.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::capabilities::{self as caps, HomingKind, SWITCH_PROBE_NAME, ZProbe};
use kiseki_config::probing::ProbeHeight;
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load(file: &str) -> PrinterConfig {
    PrinterConfig::load(
        root().join(file),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
            include_dirs: vec![root().join("configs"), root().join("configs/sim")],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// Ender 3 homing Z on the eddy probe.
const ENDER_EDDY: &str = "configs/printers/ender3-skr-mini-test-fixture.kdl";
/// Trident: Z on a switch, `z-tilt`, `bed-mesh`.
const TRIDENT: &str = "configs/printers/trident-manta-ebb36.kdl";
/// The Trident with the EBB36's accelerometer measuring X and Y.
const ACCEL: &str = "configs/sim/corexy-accel-ebb36.kdl";
/// Sovol SV06 ACE homing Z on its load cell.
const LOAD_CELL: &str = "configs/sim/sovol-sv06-ace-load-cell.kdl";

fn z(c: &mut PrinterConfig) -> &mut AxisConfig {
    &mut c.axes[Axis::Z.index()]
}

#[test]
fn eddy_endstop_probes() {
    let c = load(ENDER_EDDY);
    assert!(matches!(caps::probe(&c), Ok(ZProbe::Eddy { .. })));
    assert_eq!(caps::homing_kind(c.axis(Axis::Z)), Some(HomingKind::Eddy));
    let k = c.capabilities();
    assert_eq!(k.probe, Ok(()));
    assert_eq!(k.eddy_calibration, Ok(()));
    let p = caps::probes(&c);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].kind, HomingKind::Eddy);
    assert!(p[0].z_endstop);
    assert_eq!(p[0].offset, c.eddy_probe.as_ref().unwrap().offset);
}

#[test]
fn a_switch_at_an_xy_position_probes() {
    let c = load(TRIDENT);
    assert_eq!(caps::homing_kind(c.axis(Axis::Z)), Some(HomingKind::Switch));
    assert!(matches!(caps::probe(&c), Ok(ZProbe::Switch { .. })));
    let k = c.capabilities();
    assert_eq!(k.probe, Ok(()));
    assert_eq!(k.z_tilt, Ok(()));
    assert_eq!(k.bed_mesh, Ok(()));
    let p = caps::probes(&c);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].name, SWITCH_PROBE_NAME);
    assert_eq!(p[0].kind, HomingKind::Switch);
    assert!(p[0].z_endstop);
    // No eddy probe: its calibration is not available, and says so.
    assert_eq!(
        k.eddy_calibration,
        Err("the config has no `eddy probe`".into())
    );
}

/// A Z switch without `xy-position` is a plain Z endstop: no probing, no
/// probe object, and every procedure that probes says why.
#[test]
fn a_z_switch_without_xy_position_cannot_probe() {
    let mut c = load(TRIDENT);
    z(&mut c).homing.as_mut().unwrap().xy = None;
    let why = caps::probe(&c).unwrap_err();
    assert!(why.contains("`xy-position`"), "{why}");
    let k = c.capabilities();
    assert_eq!(k.probe, Err(why.clone()));
    // Z tilt and the mesh are in the config, and refused for the probe.
    assert_eq!(k.z_tilt, Err(why.clone()));
    assert_eq!(k.bed_mesh, Err(why));
    assert!(caps::probes(&c).is_empty());
    assert_eq!(caps::homing_kind(c.axis(Axis::Z)), Some(HomingKind::Switch));
}

#[test]
fn z_homing_toward_max_cannot_probe() {
    let mut c = load(TRIDENT);
    z(&mut c).homing.as_mut().unwrap().direction = Direction::Max;
    assert!(caps::probe(&c).is_err());
    assert!(caps::probes(&c).is_empty());
}

#[test]
fn no_z_homing_cannot_probe() {
    let mut c = load(TRIDENT);
    z(&mut c).homing = None;
    assert_eq!(
        caps::probe(&c).unwrap_err(),
        "the Z axis has no homing".to_string()
    );
    assert_eq!(caps::homing_kind(c.axis(Axis::Z)), None);
}

#[test]
fn sensorless_z_cannot_probe() {
    let mut c = load(TRIDENT);
    // Stall detection on Z (built in code: the rule only reads `stall`).
    let stall = c
        .axes
        .iter()
        .find_map(|a| a.stall.clone())
        .or_else(|| load(ENDER_EDDY).axes.iter().find_map(|a| a.stall.clone()));
    let Some(stall) = stall else {
        panic!("no config here homes sensorless")
    };
    z(&mut c).stall = Some(stall);
    assert_eq!(
        caps::homing_kind(c.axis(Axis::Z)),
        Some(HomingKind::Sensorless)
    );
    let why = caps::probe(&c).unwrap_err();
    assert!(why.contains("no probe as its endstop"), "{why}");
    assert!(caps::probes(&c).is_empty());
}

/// The probing height must be the probe's kind: a switch with an eddy
/// `scan-height` is refused (only a config built in code can have it).
#[test]
fn the_probing_height_follows_the_probe() {
    let mut c = load(TRIDENT);
    c.probing.height = ProbeHeight::ScanHeight(2.0);
    assert!(caps::probe(&c).unwrap_err().contains("`probing { lift }`"));
    let mut e = load(ENDER_EDDY);
    e.probing.height = ProbeHeight::Lift(5.0);
    assert!(
        caps::probe(&e)
            .unwrap_err()
            .contains("`probing { scan-height }`")
    );
}

/// An eddy probe that Z does not home against is listed, not as the Z
/// endstop; probing goes by what Z homes against (here a switch).
#[test]
fn an_eddy_probe_that_is_not_the_z_endstop() {
    let mut c = load(TRIDENT);
    c.eddy_probe = load(ENDER_EDDY).eddy_probe;
    let eddy = c.eddy_probe.as_ref().unwrap().name.clone();
    let p = caps::probes(&c);
    assert_eq!(p.len(), 2, "{p:?}");
    let e = p.iter().find(|p| p.name == eddy).unwrap();
    assert_eq!(e.kind, HomingKind::Eddy);
    assert!(!e.z_endstop);
    let s = p.iter().find(|p| p.name == SWITCH_PROBE_NAME).unwrap();
    assert_eq!(s.kind, HomingKind::Switch);
    assert!(s.z_endstop);
    assert!(matches!(caps::probe(&c), Ok(ZProbe::Switch { .. })));
    assert_eq!(c.capabilities().eddy_calibration, Ok(()));
}

#[test]
fn a_load_cell_z_endstop_probes() {
    let c = load(LOAD_CELL);
    assert_eq!(
        caps::homing_kind(c.axis(Axis::Z)),
        Some(HomingKind::LoadCell)
    );
    assert!(matches!(caps::probe(&c), Ok(ZProbe::LoadCell { .. })));
    let p = caps::probes(&c);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].kind, HomingKind::LoadCell);
    assert_eq!(p[0].offset, (0.0, 0.0));
    assert!(p[0].z_endstop);
    // A load cell Z does not home against is not a probe.
    let mut c = c;
    let cell = z(&mut c).load_cell.take();
    z(&mut c).endstop = None;
    assert!(cell.is_some());
    assert!(caps::probes(&c).is_empty());
    assert!(caps::probe(&c).is_err());
}

#[test]
fn bed_mesh_and_z_tilt_need_their_nodes() {
    let mut c = load(TRIDENT);
    c.bed_mesh = None;
    c.z_tilt = None;
    let k = c.capabilities();
    assert_eq!(k.probe, Ok(()));
    assert!(k.bed_mesh.unwrap_err().contains("no `bed-mesh`"));
    assert!(k.z_tilt.unwrap_err().contains("no `z-tilt`"));
}

#[test]
fn resonance_follows_resonance_test() {
    let c = load(ACCEL);
    let k = c.capabilities();
    assert_eq!(k.resonance_x, Ok(()));
    assert_eq!(k.resonance_y, Ok(()));
    let a = &c.accelerometers[0];
    assert_eq!(caps::accelerometer_axes(&c, a), [Axis::X, Axis::Y]);
    // No accelerometer: neither axis.
    let t = load(TRIDENT);
    let k = t.capabilities();
    assert!(k.resonance_x.unwrap_err().contains("measures X"));
    assert!(k.resonance_y.unwrap_err().contains("measures Y"));
}

/// One accelerometer measuring X only (a bed slinger with the sensor on
/// the toolhead): X is available, Y is not, and the sensor lists X.
#[test]
fn one_accelerometer_measuring_x_only() {
    let mut c = load(ACCEL);
    c.resonance_test.accels[0].axes = vec![Axis::X];
    let k = c.capabilities();
    assert_eq!(k.resonance_x, Ok(()));
    assert_eq!(
        k.resonance_y,
        Err(
            "no accelerometer measures Y: name one in resonance-test (`accel \"NAME\" axes=\"y\"`)"
                .into()
        )
    );
    assert_eq!(caps::resonance(&c, Axis::X), Ok(0));
    assert_eq!(
        caps::accelerometer_axes(&c, &c.accelerometers[0]),
        [Axis::X]
    );
    // Declared but in no `resonance-test`: listed with no axes.
    c.resonance_test.accels.clear();
    assert!(caps::accelerometer_axes(&c, &c.accelerometers[0]).is_empty());
    assert!(c.capabilities().resonance_x.is_err());
}

/// Every shipped config: the capabilities agree with the probes the API
/// lists (a probe that Z homes against exists exactly when probing is
/// available, or when Z homes on an eddy probe or a load cell).
#[test]
fn shipped_configs_agree_with_their_probes() {
    for dir in ["configs/printers", "configs/sim"] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = e.unwrap().path();
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            if !n.ends_with(".kdl") || n.ends_with(".board.kdl") {
                continue;
            }
            let c = load(&format!("{dir}/{n}"));
            let k = c.capabilities();
            let zk = caps::homing_kind(c.axis(Axis::Z));
            let endstop_probe = caps::probes(&c).into_iter().find(|p| p.z_endstop);
            match zk {
                Some(HomingKind::Switch) => {
                    assert_eq!(endstop_probe.is_some(), k.probe.is_ok(), "{n}");
                }
                Some(HomingKind::Eddy | HomingKind::LoadCell) => {
                    assert_eq!(endstop_probe.map(|p| p.kind), zk, "{n}");
                }
                _ => assert!(endstop_probe.is_none(), "{n}"),
            }
            if k.probe.is_err() {
                assert!(k.bed_mesh.is_err() && k.z_tilt.is_err(), "{n}");
            }
        }
    }
}
