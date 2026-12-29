// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The correction of the eddy probe's drift after a homing tap
//! (`docs/eddy-probe.md` "Correction").
//!
//! The tap knows where the bed is, so three readings at known heights over
//! the tapped point say what the coil's readings are off by. From then on
//! every *measured bed height* goes through the correction. Everything that
//! protects the machine (the homing trigger, the travel guard, the contact
//! trigger, a tap's own checks) stays on the plain calibration.
//!
//! The separation is by type. The calibration, [`FreqMap`], knows nothing of
//! the correction, and it alone turns a height into a trigger threshold.
//! [`EddyCorrection`] applies itself only inside this module, and the module
//! gives out only the Z of the bed ([`Inner::bed_under_coil`]) and a height
//! to show ([`Inner::eddy_shown_height`]). A new use of a reading gets the
//! plain height unless it asks for one of these.
//!
//! [`FreqMap`]: kiseki_config::eddy_probe::FreqMap

use crate::machine::Inner;
use crate::{EddyProbeMeasurement, MachineError};
use kiseki_config::Axis;
use kiseki_config::eddy_probe::MapHeight;
use kiseki_config::eddy_tap::TapConfig;

/// The readings lie this far below and above `scan-height`, mm.
const HALF_SPAN: f64 = 0.5;
/// Lowest height read, mm: clear of the coil's disturbed reading at half the
/// chip's reference clock, about 1 mm above the bed on the Sovol Zero.
const LOWEST: f64 = 1.5;
/// The highest reading stays this far below the calibration's top, mm, so
/// that one of a drifted coil still has a height.
const TOP_MARGIN: f64 = MAX_OFFSET;
/// Least distance between the lowest and the highest reading, mm.
const LEAST_SPAN: f64 = 0.5;
/// Z comes down to the highest reading from this far above it, mm: every
/// height is approached downward, as the calibration and the bed
/// measurements do.
const OVERSHOOT: f64 = 0.5;

/// Largest offset taken for drift, mm.
pub(crate) const MAX_OFFSET: f64 = 0.5;
/// Largest deviation of the scale from 1 taken for drift.
const MAX_SCALE: f64 = 0.25;
/// Largest distance of a reading from the line, mm.
const MAX_RESIDUAL: f64 = 0.02;

/// What the readings of the eddy probe are off by, found after a homing tap:
/// a reading `h` means the height `at + offset + scale * (h - at)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EddyCorrection {
    at: f64,
    offset: f64,
    scale: f64,
}

impl EddyCorrection {
    /// The height it is centred on, `scan-height`, mm.
    pub fn at(&self) -> f64 {
        self.at
    }

    /// Added to a reading of [`EddyCorrection::at`], mm.
    pub fn offset(&self) -> f64 {
        self.offset
    }

    /// True millimetres per millimetre read.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Private: see the module docs.
    fn height(&self, read: f64) -> f64 {
        self.at + self.offset + self.scale * (read - self.at)
    }

    /// The line through `points` (height read, true height), centred on
    /// `at`. Refused when it is no plausible drift.
    fn fit(at: f64, points: &[(f64, f64)], adjust: f64) -> Result<Self, String> {
        let n = points.len() as f64;
        let mean = |f: fn(&(f64, f64)) -> f64| points.iter().map(f).sum::<f64>() / n;
        let (mx, my) = (mean(|p| p.0), mean(|p| p.1));
        let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        let scale = sxy / sxx;
        let c = Self {
            at,
            offset: my + scale * (at - mx) - at,
            scale,
        };
        let off = points
            .iter()
            .map(|p| (c.height(p.0) - p.1).abs())
            .fold(0.0, f64::max);
        // The tap's `adjust` puts the bed at Z -adjust: chosen, no drift.
        // Both conditions are false for a NaN.
        let plausible = (c.offset + adjust).abs() <= MAX_OFFSET && (scale - 1.0).abs() <= MAX_SCALE;
        if !plausible {
            return Err(format!(
                "the eddy probe is too far from its calibration to be corrected ({c}; at most {MAX_OFFSET} mm and a scale of {} to {} are drift): clean the nozzle and home again, and if it stays so, calibrate the probe at printing temperature (`ks eddy start`)",
                1.0 - MAX_SCALE,
                1.0 + MAX_SCALE
            ));
        }
        let straight = off <= MAX_RESIDUAL;
        if !straight {
            return Err(format!(
                "the eddy probe's readings above the tapped point lie up to {off:.3} mm off a straight line (at most {MAX_RESIDUAL}): home again, and if it stays so, calibrate the probe (`ks eddy start`)"
            ));
        }
        Ok(c)
    }
}

impl std::fmt::Display for EddyCorrection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:+.4} mm at {} mm, scale {:.4}",
            self.offset, self.at, self.scale
        )
    }
}

/// What the last homing left when it was a tap. The two belong together and
/// go together, in [`Inner::reference_lost`]; read them through
/// [`Inner::tapped_at`] and [`Inner::eddy_correction`], which also want Z
/// homed (an axis can be marked unhomed before its reference is dropped).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tapped {
    at: (f64, f64),
    correction: EddyCorrection,
    /// The tap's `adjust`, mm: the nozzle touches the bed at Z -adjust.
    adjust: f64,
}

impl Tapped {
    /// After `by` mm more of `adjust`: every Z is lower by it, and so is the
    /// height that a reading means.
    pub(crate) fn shifted(self, by: f64) -> Self {
        Self {
            correction: EddyCorrection {
                offset: self.correction.offset - by,
                ..self.correction
            },
            adjust: self.adjust + by,
            ..self
        }
    }
}

/// Z of the three readings, highest first, mm. The bed is at Z -`adjust`, so
/// a height above it is Z plus `adjust`.
fn heights(scan: f64, h_hi: f64, z_max: f64, adjust: f64) -> Result<[f64; 3], String> {
    let top = (h_hi - TOP_MARGIN - adjust).min(z_max - OVERSHOOT);
    let lo = (scan - HALF_SPAN)
        .min(top - 2.0 * HALF_SPAN)
        .max(LOWEST - adjust);
    let hi = (lo + 2.0 * HALF_SPAN).min(top);
    // False for a NaN; 1 nm of slack.
    let fits = hi - lo >= LEAST_SPAN - 1e-9;
    if !fits {
        return Err(format!(
            "no room for the readings that correct the eddy probe, {LOWEST} mm above the bed to {:.2} mm: calibrate higher (`calibrate {{ height }}`), or raise Z's `position-max`",
            top + adjust
        ));
    }
    Ok([hi, f64::midpoint(hi, lo), lo])
}

impl Inner {
    /// The bed point where Z is 0, when the last homing was a tap.
    pub(crate) fn tapped_at(&self) -> Option<(f64, f64)> {
        self.tapped.filter(|_| self.homed[2]).map(|t| t.at)
    }

    /// The correction in force.
    pub(crate) fn eddy_correction(&self) -> Option<EddyCorrection> {
        self.tapped.filter(|_| self.homed[2]).map(|t| t.correction)
    }

    /// Where to expect the contact for a bed that a reading puts at Z `bed`:
    /// a corrected reading counts from Z 0, which is `adjust` off the
    /// contact.
    pub(crate) fn contact_expected(&self, bed: f64) -> f64 {
        bed - self
            .tapped
            .filter(|_| self.homed[2])
            .map_or(0.0, |t| t.adjust)
    }

    /// Z of the bed under the coil: the toolhead at `z` and the calibration
    /// saying `read`, corrected.
    pub(crate) fn bed_under_coil(&self, z: f64, read: f64) -> f64 {
        z - self.eddy_correction().map_or(read, |c| c.height(read))
    }

    /// The corrected height of a reading, for a status. `None` without a
    /// correction or a height.
    pub(crate) fn eddy_shown_height(&self, m: &EddyProbeMeasurement) -> Option<f64> {
        match m.height {
            Some(MapHeight::Height(h)) if m.far == 0 => Some(self.eddy_correction()?.height(h)),
            _ => None,
        }
    }

    /// Z of the readings of [`Inner::measure_correction`], with the tap's
    /// `adjust`, or why there are none.
    pub(crate) fn correction_heights(&self, adjust: f64) -> Result<[f64; 3], MachineError> {
        let h_hi = self
            .eddy_probe
            .as_ref()
            .and_then(|p| p.map.as_ref())
            .map_or(f64::NAN, |m| m.h_hi);
        heights(
            self.cfg.probing.height.z(),
            h_hi,
            self.cfg.axis(Axis::Z).max,
            adjust,
        )
        .map_err(MachineError::Probe)
    }

    /// After a homing tap at bed point `at` that found Z `zero` there, in the
    /// reference still in force: read the bed with the coil over the point at
    /// three heights above `zero` and fit the correction for the reference in
    /// which `zero` is 0. Changes no reference and puts nothing in force. The
    /// nozzle ends where it began, `start-height` above the point; after a
    /// [`MachineError::Probe`] it is at least that high, and a fault leaves it
    /// where it stopped.
    pub(crate) fn measure_correction(
        &mut self,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        zero: f64,
    ) -> Result<Tapped, MachineError> {
        self.eddy_hold()?;
        let r = self.measure_correction_held(op, t, at, zero);
        self.eddy_release();
        r.map_err(|e| {
            if matches!(e, MachineError::Faulted(_)) {
                return e;
            }
            let tail = self.probe_safe_lift(zero + t.start_height.max(self.cfg.probing.height.z()));
            let why = match e {
                MachineError::Probe(m) => m,
                e => e.to_string(),
            };
            MachineError::Probe(format!("after the tap: {why}{tail}"))
        })
    }

    fn measure_correction_held(
        &mut self,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        zero: f64,
    ) -> Result<Tapped, MachineError> {
        let heights = self.correction_heights(t.adjust)?;
        let depth = self.default_probe_depth();
        let bp = self.bed_probe(Some((depth, &format!("{depth} mm (the probe-at depth)"))))?;
        let travel = zero + bp.travel_z();
        let bp = bp.at_travel_z(travel);
        let off = bp.offset();
        let probing = self.cfg.probing.clone();
        self.probe_travel(&bp, op, &probing, (at.0 - off.0, at.1 - off.1), depth, None)?;
        // Not guarded: the tap has just shown where the bed under the coil
        // is, which is all a guard could see.
        self.probe_move_z(zero + heights[0] + OVERSHOOT)?;
        let mut points = Vec::with_capacity(heights.len());
        for h in heights {
            self.probe_abort_point(op)?;
            self.probe_move_z(zero + h)?;
            let (z, read) = self.eddy_heights(op, &probing)?;
            let (lo, hi) = read
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                    (lo.min(v), hi.max(v))
                });
            if hi - lo > probing.sample_tolerance {
                return Err(MachineError::Probe(format!(
                    "readings at Z{z:.3} spread {:.4} mm, more than sample-tolerance {} mm (noise, a moving bed)",
                    hi - lo,
                    probing.sample_tolerance
                )));
            }
            points.push((read.iter().sum::<f64>() / read.len() as f64, z - zero));
        }
        let correction = EddyCorrection::fit(probing.height.z(), &points, t.adjust)
            .map_err(MachineError::Probe)?;
        self.probe_travel(&bp, op, &probing, at, depth, None)?;
        self.probe_move_z(zero + t.start_height)?;
        self.probe_abort_point(op)?;
        Ok(Tapped {
            at,
            correction,
            adjust: t.adjust,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A coil whose frequency at height `h` is `far + 300 kHz exp(-(h +
    /// 2.75) / 2)`, as the simulator's, read by its calibration after `far`
    /// fell by `drift` Hz.
    fn read(h: f64, drift: f64) -> f64 {
        let u = (-(h + 2.75) / 2.0).exp() - drift / 3.0e5;
        -2.0 * u.ln() - 2.75
    }

    fn drifted(scan: f64, drift: f64) -> Result<EddyCorrection, String> {
        let h = heights(scan, 5.0, 200.0, 0.0).unwrap();
        EddyCorrection::fit(scan, &h.map(|h| (read(h, drift), h)), 0.0)
    }

    /// What is left of a drift, over the heights a bed 0.3 mm out of level
    /// is read at, and further out.
    #[test]
    fn a_line_puts_a_plausible_drift_right() {
        for (scan, drift, near, far) in [
            (2.5, 1000.0, 0.0025, 0.013),
            (2.5, 3000.0, 0.008, 0.045),
            (2.5, -3000.0, 0.006, 0.03),
            (3.0, 4000.0, 0.014, 0.09),
        ] {
            let c = drifted(scan, drift).unwrap();
            let left = |by: f64| {
                [-by, 0.0, by]
                    .map(|d| (c.height(read(scan + d, drift)) - scan - d).abs())
                    .into_iter()
                    .fold(0.0, f64::max)
            };
            println!(
                "{drift} Hz at {scan}: read {:.4}, {c}, left {:.4} within 0.3 mm, {:.4} within 1 mm",
                read(scan, drift),
                left(0.3),
                left(1.0)
            );
            assert!(
                left(0.3) < near && left(1.0) < far,
                "{} {}",
                left(0.3),
                left(1.0)
            );
        }
    }

    #[test]
    fn what_is_no_drift_is_refused() {
        // Heights read right are left alone.
        let c = EddyCorrection::fit(3.0, &[(3.5, 3.5), (3.0, 3.0), (2.5, 2.5)], 0.0).unwrap();
        assert!(c.offset().abs() < 1e-12 && (c.scale() - 1.0).abs() < 1e-12);
        for (what, points) in [
            ("offset", [(4.1, 3.5), (3.6, 3.0), (3.1, 2.5)]),
            ("scale", [(3.35, 3.5), (3.0, 3.0), (2.65, 2.5)]),
            ("the same everywhere", [(3.0, 3.5), (3.0, 3.0), (3.0, 2.5)]),
            ("not a number", [(f64::NAN, 3.5), (3.0, 3.0), (2.5, 2.5)]),
        ] {
            let e = EddyCorrection::fit(3.0, &points, 0.0).unwrap_err();
            assert!(e.contains("too far from its calibration"), "{what}: {e}");
        }
        // `adjust` 0.4 moves Z 0 by as much, and is not held against it.
        let moved = [(3.9, 3.5), (3.4, 3.0), (2.9, 2.5)];
        let c = EddyCorrection::fit(3.0, &moved, 0.4).unwrap();
        assert!((c.offset() + 0.4).abs() < 1e-12);
        let e = EddyCorrection::fit(3.0, &moved, -0.2).unwrap_err();
        assert!(e.contains("too far from its calibration"), "{e}");
        let e = EddyCorrection::fit(3.0, &[(3.5, 3.5), (3.05, 3.0), (2.5, 2.5)], 0.0).unwrap_err();
        assert!(e.contains("straight line"), "{e}");
    }

    #[test]
    fn the_heights_stay_in_the_calibration_and_the_travel() {
        assert_eq!(heights(3.0, 5.0, 200.0, 0.0).unwrap(), [3.5, 3.0, 2.5]);
        assert_eq!(heights(2.5, 5.0, 200.0, 0.0).unwrap(), [3.0, 2.5, 2.0]);
        // Never below 1.5 mm, nor near the calibration's or the axis' top.
        assert_eq!(heights(1.5, 5.0, 200.0, 0.0).unwrap(), [2.5, 2.0, 1.5]);
        assert_eq!(heights(4.0, 4.5, 200.0, 0.0).unwrap(), [4.0, 3.5, 3.0]);
        assert_eq!(heights(3.0, 5.0, 3.5, 0.0).unwrap(), [3.0, 2.5, 2.0]);
        assert_eq!(heights(2.0, 2.5, 200.0, 0.0).unwrap(), [2.0, 1.75, 1.5]);
        for (h_hi, z_max) in [(2.4, 200.0), (5.0, 2.4), (f64::NAN, 2.0)] {
            let e = heights(2.0, h_hi, z_max, 0.0).unwrap_err();
            assert!(e.contains("no room"), "{e}");
        }
        // Heights above the bed, which `adjust` puts at another Z.
        assert_eq!(heights(1.5, 5.0, 200.0, -0.5).unwrap(), [3.0, 2.5, 2.0]);
        assert_eq!(heights(4.5, 5.0, 200.0, 0.5).unwrap(), [4.0, 3.5, 3.0]);
        assert_eq!(heights(3.0, 5.0, 200.0, 0.5).unwrap(), [3.5, 3.0, 2.5]);
    }
}

/// The triggers do not see the correction.
#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod separation {
    use super::*;
    use crate::machine::lock;
    use crate::sim::{SimOptions, SimPrinter, with_model_calibration};
    use crate::{Machine, MachineOptions};
    use kiseki_config::{LoadOptions, PrinterConfig};
    use kiseki_sim::{SimEddyProbeSpec, SimNozzleContact};
    use std::time::Duration;

    /// A printer homed by tap with the coil 15 mm beside the nozzle.
    pub(crate) fn tapped() -> (SimPrinter, Machine) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cfg = with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        let p = cfg.eddy_probe.as_mut().unwrap();
        (p.offset, p.tap) = ((15.0, 0.0), Some(TapConfig::default()));
        let so = SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([30.0, 25.0, 8.0]),
            bed_z: 0.37,
            eddy_probe_spec: Some(SimEddyProbeSpec {
                contact: Some(SimNozzleContact::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let mo = MachineOptions {
            tap_seed: Some(7),
            ..Default::default()
        };
        let m = Machine::start(cfg, links, mo).unwrap();
        m.enable().unwrap();
        m.home(&[Axis::X, Axis::Y]).unwrap();
        m.home_tap(&mut false).unwrap();
        (sim, m)
    }

    /// The same run with `correction` in place of the one found: a tap, a
    /// travel into a rising bed, and a homing by scan.
    fn run(correction: Option<EddyCorrection>) -> (Vec<String>, f64) {
        let (sim, m) = tapped();
        {
            let mut g = lock(&m.inner);
            let at = g.tapped_at().unwrap();
            g.tapped = correction.map(|correction| Tapped {
                at,
                correction,
                adjust: 0.0,
            });
            assert_eq!(g.eddy_correction(), correction);
        }
        let mut seen = Vec::new();
        // The contact trigger, and the check where a tap starts.
        let t = TapConfig::default();
        let tap = lock(&m.inner).tap_once("test", &t, 0.0).unwrap();
        seen.push(format!("{tap:?}"));
        // The plain reading.
        let plain = lock(&m.inner).eddy_probe_measure(Duration::from_millis(100));
        seen.push(format!("{:?}", plain.unwrap()));
        let bed = m.probe_point(100.0, 117.5).unwrap().z;
        // The travel guard: the bed rises 1 mm in 25.
        sim.set_bed_tilt([4.0, -0.04, 0.0]);
        let e = m.probe_point(200.0, 117.5).unwrap_err();
        let stop = m.guard_stop().expect("no guard stop");
        seen.push(format!("{e} {stop:?}"));
        sim.set_bed_tilt([0.0; 3]);
        assert_eq!(lock(&m.inner).eddy_correction(), correction);
        // The homing trigger, armed with the correction still in force.
        if m.homed() != [true; 3] {
            m.home(&[Axis::X, Axis::Y]).unwrap();
        }
        assert_eq!(lock(&m.inner).eddy_correction(), correction);
        let r = m.home(&[Axis::Z]).unwrap();
        seen.push(format!("{r:?} {:?}", sim.nozzle_gap()));
        (seen, bed)
    }

    /// Each trigger and check does the very same with the largest
    /// correction there can be as with none. The measured bed does not.
    #[test]
    fn no_trigger_sees_the_correction() {
        let (none, plain) = run(None);
        for (offset, scale) in [
            (MAX_OFFSET, 1.0 + MAX_SCALE),
            (-MAX_OFFSET, 1.0 - MAX_SCALE),
        ] {
            let c = EddyCorrection {
                at: 2.5,
                offset,
                scale,
            };
            let (with, bed) = run(Some(c));
            println!("{c}: the bed at {bed:.4}, without {plain:.4}");
            assert!((plain - bed - offset).abs() < 0.02, "{bed} {plain}");
            for (a, b) in with.iter().zip(&none) {
                assert_eq!(a, b);
            }
        }
    }

    /// A failed homing of X or Y marks Z unhomed before its reference is
    /// dropped: the correction is out of force at once, and the next homing
    /// of Z does not bring it back.
    #[test]
    fn it_is_out_of_force_as_soon_as_z_is_unhomed() {
        let (_sim, m) = tapped();
        let mut g = lock(&m.inner);
        assert!(g.eddy_correction().is_some() && g.tapped_at().is_some());
        g.homed = [false; 3];
        assert!(g.tapped.is_some());
        assert!(g.eddy_correction().is_none() && g.tapped_at().is_none());
        assert_eq!(g.bed_under_coil(3.0, 2.0), 1.0);
        g.set_axis_here(Axis::Z, 3.0).unwrap();
        g.homed = [true; 3];
        assert!(g.eddy_correction().is_none() && g.tapped_at().is_none());
    }
}
