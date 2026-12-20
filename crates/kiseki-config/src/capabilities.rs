// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a printer, as configured, can do: the machine-wide procedures a
//! valid config can lack (`docs/proposals/capabilities-proposal.md`).
//!
//! One function per rule. Each gives `Err(reason)` when the config does
//! not allow the procedure, and the reason is the text the machine refuses
//! the procedure with: the machine's refusals call these same functions
//! for their config check, so the API's `capabilities` object and the
//! refusal cannot disagree. Readiness (homed, calibrated, a session open,
//! faulted) is not a capability and is not checked here.

use crate::accelerometer::AccelerometerConfig;
use crate::eddy_probe::EddyProbeConfig;
use crate::mesh::BedMeshConfig;
use crate::probing::ProbeHeight;
use crate::ztilt::ZTiltConfig;
use crate::{Axis, AxisConfig, Direction, PrinterConfig};

/// What Z probes the bed with, when the config allows probing
/// ([`probe`]).
#[derive(Clone, Debug, PartialEq)]
pub enum ZProbe {
    /// The eddy probe, Z's endstop; `scan_height` is the probing height.
    Eddy {
        /// `probing { scan-height }`.
        scan_height: f64,
    },
    /// The load cell `index` (into [`PrinterConfig::load_cells`]), Z's
    /// endstop; `lift` is the probing height.
    LoadCell {
        /// Index into [`PrinterConfig::load_cells`].
        index: usize,
        /// `probing { lift }`.
        lift: f64,
    },
    /// A switch on Z's endstop input, at `offset` (probe minus nozzle,
    /// mm) from the nozzle; `lift` is the probing height.
    Switch {
        /// `probe-offset`, (0, 0) when absent.
        offset: (f64, f64),
        /// `probing { lift }`.
        lift: f64,
    },
}

/// What an axis homes against (`config.axes.<axis>.homing` in the API).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomingKind {
    /// A switch on an endstop input.
    Switch,
    /// A TMC2209's stall detection (`endstop stall=`).
    Sensorless,
    /// The eddy probe (`endstop eddy-probe=`).
    Eddy,
    /// The load cell (`endstop load-cell=`).
    LoadCell,
}

impl HomingKind {
    /// Its name in the API: `switch`, `sensorless`, `eddy`, `load_cell`.
    pub fn name(self) -> &'static str {
        match self {
            HomingKind::Switch => "switch",
            HomingKind::Sensorless => "sensorless",
            HomingKind::Eddy => "eddy",
            HomingKind::LoadCell => "load_cell",
        }
    }
}

/// What `axis` homes against; `None`: the axis has no homing.
pub fn homing_kind(axis: &AxisConfig) -> Option<HomingKind> {
    axis.homing.as_ref()?;
    if axis.eddy_probe.is_some() {
        Some(HomingKind::Eddy)
    } else if axis.load_cell.is_some() {
        Some(HomingKind::LoadCell)
    } else if axis.stall.is_some() {
        Some(HomingKind::Sensorless)
    } else if axis.endstop.is_some() {
        Some(HomingKind::Switch)
    } else {
        None
    }
}

/// Probing the bed (`probe.at`, and every procedure that probes): Z
/// homes toward its minimum at an `xy-position` against an eddy probe, a
/// load cell or a switch, with the probing height of that probe.
pub fn probe(cfg: &PrinterConfig) -> Result<ZProbe, String> {
    let zc = cfg.axis(Axis::Z);
    let h = zc
        .homing
        .as_ref()
        .ok_or_else(|| "the Z axis has no homing".to_string())?;
    if h.direction != Direction::Min || h.xy.is_none() {
        return Err(
            "probing needs Z homing toward min on the probe at an `xy-position` (the measured heights are relative to the bed there)"
                .into(),
        );
    }
    if zc.eddy_probe.is_some() {
        if cfg.eddy_probe.is_none() {
            return Err("the config has no `probe`".into());
        }
        // Config load resolves `scan-height` for an eddy Z endstop; a
        // config built in code with the switch `lift` is refused rather
        // than read as the scan height.
        let ProbeHeight::ScanHeight(scan_height) = cfg.probing.height else {
            return Err(
                "the Z endstop is the eddy probe but the probing height is a switch `lift`: set `probing { scan-height }`"
                    .into(),
            );
        };
        return Ok(ZProbe::Eddy { scan_height });
    }
    if let Some(n) = &zc.load_cell {
        let index = cfg
            .load_cells
            .iter()
            .position(|l| &l.name == n)
            .ok_or_else(|| format!("no load cell `{n}`"))?;
        let ProbeHeight::Lift(lift) = cfg.probing.height else {
            return Err(
                "the Z endstop is the load cell but the probing height is an eddy `scan-height`: set `probing { lift }`"
                    .into(),
            );
        };
        return Ok(ZProbe::LoadCell { index, lift });
    }
    if zc.stall.is_some() || zc.endstop.is_none() {
        return Err(
            "the Z axis has no probe as its endstop: probing needs a switch-type probe (`endstop \"<device>:<input>\"`, with `probe-offset` when it is not at the nozzle) or the eddy probe (`endstop eddy-probe=`)"
                .into(),
        );
    }
    let ProbeHeight::Lift(lift) = cfg.probing.height else {
        return Err(
            "the Z endstop is a switch probe but the probing height is an eddy `scan-height`: set `probing { lift }`"
                .into(),
        );
    };
    Ok(ZProbe::Switch {
        offset: zc.probe_offset.unwrap_or((0.0, 0.0)),
        lift,
    })
}

/// The bed mesh (`BED_MESH_CALIBRATE`): the config has `bed-mesh`, and
/// [`probe`] holds.
pub fn bed_mesh(cfg: &PrinterConfig) -> Result<&BedMeshConfig, String> {
    let m = cfg.bed_mesh.as_ref().ok_or_else(|| {
        "no `bed-mesh` in the printer config (docs/config.md \"Bed mesh\")".to_string()
    })?;
    probe(cfg)?;
    Ok(m)
}

/// Z tilt (`Z_TILT_ADJUST`): the config has `z-tilt`, and [`probe`]
/// holds.
pub fn z_tilt(cfg: &PrinterConfig) -> Result<&ZTiltConfig, String> {
    let t = cfg.z_tilt.as_ref().ok_or_else(|| {
        "no `z-tilt` in the printer config (pivots and probe points, docs/config.md \"Z tilt\")"
            .to_string()
    })?;
    probe(cfg)?;
    Ok(t)
}

/// The eddy probe's calibration (`eddy.start`, `eddy.accept`,
/// `eddy.abort`): the config has an eddy probe.
pub fn eddy_calibration(cfg: &PrinterConfig) -> Result<&EddyProbeConfig, String> {
    cfg.eddy_probe
        .as_ref()
        .ok_or_else(|| "the config has no `eddy probe`".to_string())
}

/// The resonance measurement on `axis` (X or Y) without a named
/// accelerometer: `resonance-test` names one that measures it. Its index
/// into [`PrinterConfig::accelerometers`].
pub fn resonance(cfg: &PrinterConfig, axis: Axis) -> Result<usize, String> {
    cfg.resonance_test
        .accels
        .iter()
        .find(|r| r.axes.contains(&axis))
        .map(|r| r.accel)
        .ok_or_else(|| {
            format!(
                "no accelerometer measures {}: name one in resonance-test (`accel \"NAME\" axes=\"{}\"`)",
                axis.name().to_uppercase(),
                axis.name()
            )
        })
}

/// The axes `resonance-test` measures with `accel` (X before Y).
pub fn accelerometer_axes(cfg: &PrinterConfig, accel: &AccelerometerConfig) -> Vec<Axis> {
    let Some(i) = cfg.accelerometers.iter().position(|a| a.name == accel.name) else {
        return Vec::new();
    };
    [Axis::X, Axis::Y]
        .into_iter()
        .filter(|a| {
            cfg.resonance_test
                .accels
                .iter()
                .any(|r| r.accel == i && r.axes.contains(a))
        })
        .collect()
}

/// The id of the switch probe in the API (`probes.z`): the switch has no
/// name in the config.
pub const SWITCH_PROBE_NAME: &str = "z";

/// A bed probe of the config, as the API lists it (`probes.<name>`).
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeEntry {
    /// Its name: the eddy probe's or load cell's, [`SWITCH_PROBE_NAME`]
    /// for a switch.
    pub name: String,
    /// [`HomingKind::Eddy`], [`HomingKind::LoadCell`] or
    /// [`HomingKind::Switch`].
    pub kind: HomingKind,
    /// Probe minus nozzle, mm ((0, 0) for a load cell).
    pub offset: (f64, f64),
    /// Z homes against it.
    pub z_endstop: bool,
}

/// The bed probes of a config: the eddy probe when there is one, the load
/// cell Z homes against, and the switch Z homes against when [`probe`]
/// holds (a switch that cannot probe is a plain Z endstop). The switch's
/// name ([`SWITCH_PROBE_NAME`], `z`) cannot be another probe's: config
/// load refuses the name `z` for any node but the axis (one namespace).
pub fn probes(cfg: &PrinterConfig) -> Vec<ProbeEntry> {
    let zc = cfg.axis(Axis::Z);
    let mut v = Vec::new();
    if let Some(p) = &cfg.eddy_probe {
        v.push(ProbeEntry {
            name: p.name.clone(),
            kind: HomingKind::Eddy,
            offset: p.offset,
            z_endstop: zc.eddy_probe.as_deref() == Some(p.name.as_str()),
        });
    }
    if homing_kind(zc) == Some(HomingKind::LoadCell)
        && let Some(n) = &zc.load_cell
    {
        v.push(ProbeEntry {
            name: n.clone(),
            kind: HomingKind::LoadCell,
            offset: (0.0, 0.0),
            z_endstop: true,
        });
    }
    if homing_kind(zc) == Some(HomingKind::Switch)
        && let Ok(ZProbe::Switch { offset, .. }) = probe(cfg)
    {
        v.push(ProbeEntry {
            name: SWITCH_PROBE_NAME.into(),
            kind: HomingKind::Switch,
            offset,
            z_endstop: true,
        });
    }
    v
}

/// Every capability of a config: `Err` holds the reason it is not
/// available.
#[derive(Clone, Debug, PartialEq)]
pub struct Capabilities {
    /// [`probe`].
    pub probe: Result<(), String>,
    /// [`bed_mesh`].
    pub bed_mesh: Result<(), String>,
    /// [`z_tilt`].
    pub z_tilt: Result<(), String>,
    /// [`eddy_calibration`].
    pub eddy_calibration: Result<(), String>,
    /// [`resonance`] on X.
    pub resonance_x: Result<(), String>,
    /// [`resonance`] on Y.
    pub resonance_y: Result<(), String>,
}

impl PrinterConfig {
    /// What this config allows ([`Capabilities`]).
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            probe: probe(self).map(|_| ()),
            bed_mesh: bed_mesh(self).map(|_| ()),
            z_tilt: z_tilt(self).map(|_| ()),
            eddy_calibration: eddy_calibration(self).map(|_| ()),
            resonance_x: resonance(self, Axis::X).map(|_| ()),
            resonance_y: resonance(self, Axis::Y).map(|_| ()),
        }
    }
}
