// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bed mesh (`bed-mesh` in the config, bean ksk-lddy,
//! `docs/host-architecture.md`, "Bed mesh"): measure the bed's height on a
//! grid with the Z probe and compensate Z for it during motion.
//!
//! # Frames
//!
//! *Logical* coordinates are what G-code asks for and what the position
//! reports show. *Motor* coordinates (the machine frame of every other
//! module: kinematics, planner, mirror) are where the motors go. With a
//! mesh in force, `motor = (x, y, z + M(x, y) F(z))`, `M` the mesh at the
//! nozzle's X/Y, `F` the fade; X, Y and E are unchanged.
//!
//! # Values and their zero
//!
//! A grid value is the height of the bed surface at that bed point in the
//! motor frame: switch probe, the trigger Z there minus the homing
//! trigger position (the probe triggers at the same gap everywhere);
//! eddy probe, the motor Z of the reading minus the calibrated height read
//! (Z homing set Z from such a reading). A higher bed is a larger value
//! (the nozzle must go up there). The grid is then shifted so that the
//! mesh is exactly 0 at the nozzle's Z homing X/Y (for the eddy probe
//! `xy-position - offset`): homing, through the paper test behind the
//! switch probe's `position` or the eddy calibration, makes Z right for
//! the NOZZLE there, so a first layer at Z0.2 is 0.2 above the bed at the
//! homing point with or without the mesh, and elsewhere it follows the
//! measured bed relative to that point.
//!
//! # Interpolation: bilinear (impl choice)
//!
//! Bilinear over each grid cell, clamped to the edge value outside the
//! region. Continuous (C0); its slope jumps at cell edges by at most the
//! difference of neighbouring cells' slopes. Chosen over bicubic: it
//! never overshoots the measured values (so `max-range` bounds the
//! compensation itself, which the soft-limit and fade checks rely on),
//! along a straight line inside a cell it is a quadratic with a constant
//! second derivative `2 k du dv` (`k` the cell's twist term), which gives
//! an exact error bound for the subdivision below, and its kinks at cell
//! edges are corners of the compensated path that the lookahead's
//! cornering model handles like any other (a Z velocity step of `v`
//! times the slope change: about 0.6 mm/s at 300 mm/s across a 0.002
//! slope change). A bicubic would trade those kinks for more, smaller
//! ones (the path is a polyline either way) and an estimated bound.
//!
//! # Subdivision and its error bound
//!
//! A straight logical move becomes a polyline in the motor frame: broken
//! at every grid line it crosses (X and Y, including the region edges,
//! where clamping starts) and at the fade heights, then each piece split
//! evenly so that, with `c(s) = M F` along the piece (path distance `s`)
//! and `|c''| <= |M''| + 2 |M'| |F'|` (`F` is linear in `s` inside a
//! piece, `M` quadratic), the chord error `L^2 max|c''| / 8` is at most
//! `tolerance`. So every point of the motor path is within `tolerance` of
//! `z + M F` (plus pieces shorter than [`MIN_PIECE`] are not split off:
//! a kink inside such a stretch adds at most `MIN_PIECE` times the slope
//! change, below 1e-4 mm for any sane mesh).
//!
//! # Region of a run (bean ksk-213c)
//!
//! A run may measure only part of the configured region (an area: the
//! print's extents, or a rectangle given on the command):
//! [`mesh_region`] clamps the area to the configured region and, per
//! axis, takes as many cells of the configured spacing `h` as cover it
//! (`ceil(width / h)`, at least one, at most the configured number),
//! centred on the area and shifted back inside the configured region where
//! it would stick out. So the spacing is exactly the configured one, a
//! tiny area (one small object) gets one cell (2 x 2 points), and an area
//! wholly outside on an axis gets the cell at that edge.
//!
//! Everything the config check proves for the configured region holds for
//! such a grid without new checks: every point lies inside the configured
//! rectangle, which the check found reachable by the probe (the reachable
//! set is a rectangle, so it holds every point of a rectangle whose
//! corners it holds); the lift, eddy-range and fade checks do not depend
//! on the region. The measured mesh is checked as before (`max-range`,
//! `below-min`) and, being bilinear with clamped edges, never leaves the
//! range of its own grid values anywhere, inside or outside the grid, so
//! both checks bound every compensation applied. Outside the grid the
//! clamped edge values apply, as outside the configured region; the
//! subdivision breaks at the grid's own edges and its bound covers the
//! clamped strips (see above), whatever the region.
//!
//! The zero: with the switch probe, when the nozzle's homing point lies
//! outside the measured grid (inside it the grid is interpolated there as
//! before), the bed at that point is probed directly after the grid, as
//! the eddy probe always does; if the probe cannot reach it, the grid
//! grows toward it. Interpolating a grid that does not contain the zero
//! would take a clamped edge value as the zero and shift the whole mesh by
//! the difference. The probe can always reach a homing point inside the
//! configured region; for one outside it that the probe cannot reach the
//! grid grows up to the configured region's edge and the zero is the
//! clamped value there, as it is for the whole configured region.

use crate::MachineError;
use crate::machine::Inner;
use kiseki_config::Axis;
use kiseki_config::eddy_probe::MapHeight;
use std::time::Duration;

/// Shortest piece a move is split into, mm of path.
pub const MIN_PIECE: f64 = 0.01;

/// An area asked of a run: lower and upper corner, bed X/Y, mm.
pub type MeshArea = ((f64, f64), (f64, f64));

/// The grid one run measures ([`mesh_region`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshRegion {
    /// Lower corner, bed X/Y.
    pub min: (f64, f64),
    /// Upper corner.
    pub max: (f64, f64),
    /// Points along X and Y.
    pub count: (usize, usize),
    /// The whole configured region.
    pub full: bool,
    /// Part of the area asked for lies outside the configured region
    /// (that part is compensated with the clamped edge values).
    pub clipped: bool,
}

/// The whole configured region as a [`MeshRegion`].
pub fn full_region(cfg: &kiseki_config::mesh::BedMeshConfig) -> MeshRegion {
    MeshRegion {
        min: cfg.min,
        max: cfg.max,
        count: cfg.count,
        full: true,
        clipped: false,
    }
}

/// The grid for `area` (see the module docs, "Region of a run"): clamped
/// to the configured region, per axis `ceil(width / h)` cells of the
/// configured spacing `h` (at least one, at most the configured number)
/// centred on the area and shifted inside the configured region. `Err`
/// for corners that are not finite or not lower/upper.
pub fn mesh_region(
    cfg: &kiseki_config::mesh::BedMeshConfig,
    area: MeshArea,
) -> Result<MeshRegion, String> {
    let (lo, hi) = area;
    if ![lo.0, lo.1, hi.0, hi.1].iter().all(|v| v.is_finite()) {
        return Err(format!(
            "the area X{}..{} Y{}..{} is not finite",
            lo.0, hi.0, lo.1, hi.1
        ));
    }
    if lo.0 > hi.0 || lo.1 > hi.1 {
        return Err(format!(
            "the area's lower corner X{} Y{} is above its upper corner X{} Y{}",
            lo.0, lo.1, hi.0, hi.1
        ));
    }
    let axis = |a: f64, b: f64, cmin: f64, cmax: f64, n: usize| -> (f64, f64, usize, bool) {
        let clipped = a < cmin - 1e-9 || b > cmax + 1e-9;
        let (a, b) = (a.clamp(cmin, cmax), b.clamp(cmin, cmax));
        let cells = n - 1;
        let h = (cmax - cmin) / cells as f64;
        // A hair of slack so an area exactly k cells wide is k cells.
        let k = ((b - a) / h - 1e-6).ceil().clamp(1.0, cells as f64) as usize;
        if k == cells {
            return (cmin, cmax, n, clipped);
        }
        let w = h * k as f64;
        let start = (0.5 * (a + b) - 0.5 * w).clamp(cmin, cmax - w);
        (start, start + w, k + 1, clipped)
    };
    let (x0, x1, nx, cx) = axis(lo.0, hi.0, cfg.min.0, cfg.max.0, cfg.count.0);
    let (y0, y1, ny, cy) = axis(lo.1, hi.1, cfg.min.1, cfg.max.1, cfg.count.1);
    Ok(MeshRegion {
        min: (x0, y0),
        max: (x1, y1),
        count: (nx, ny),
        full: (nx, ny) == cfg.count,
        clipped: cx || cy,
    })
}

impl MeshRegion {
    fn contains(&self, p: (f64, f64)) -> bool {
        (self.min.0 - 1e-9..=self.max.0 + 1e-9).contains(&p.0)
            && (self.min.1 - 1e-9..=self.max.1 + 1e-9).contains(&p.1)
    }
}

/// Mesh statistics (of the zero-shifted grid).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshStats {
    /// Lowest value, mm.
    pub min: f64,
    /// Highest value, mm.
    pub max: f64,
    /// max - min, mm.
    pub range: f64,
    /// RMS distance from the least-squares plane, mm (the part a Z tilt
    /// cannot remove).
    pub rms_from_plane: f64,
    /// Mean, mm.
    pub mean: f64,
}

/// A measured bed mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct BedMesh {
    /// Lower corner (bed X/Y of the first grid point).
    pub min: (f64, f64),
    /// Upper corner.
    pub max: (f64, f64),
    /// Points along X and Y.
    pub count: (usize, usize),
    /// Values, row-major (`z[j * nx + i]`, X index `i`, Y index `j`),
    /// zero at `reference`, mm.
    pub z: Vec<f64>,
    /// The nozzle X/Y where the mesh is zero (the Z homing point).
    pub reference: (f64, f64),
    /// What was subtracted from the measured values to make it zero
    /// there, mm.
    pub shift: f64,
    /// Fade start and end, logical Z, mm.
    pub fade: (f64, f64),
    /// Subdivision tolerance, mm.
    pub tolerance: f64,
    /// Statistics.
    pub stats: MeshStats,
}

fn bilinear(min: (f64, f64), max: (f64, f64), n: (usize, usize), z: &[f64], x: f64, y: f64) -> f64 {
    let (ix, fx) = cell(min.0, max.0, n.0, x);
    let (iy, fy) = cell(min.1, max.1, n.1, y);
    let at = |i: usize, j: usize| z[j * n.0 + i];
    let a = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
    let b = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
    a * (1.0 - fy) + b * fy
}

/// The cell index (0..n-2) and the clamped fraction in it of `v`.
fn cell(lo: f64, hi: f64, n: usize, v: f64) -> (usize, f64) {
    let h = (hi - lo) / (n - 1) as f64;
    let t = ((v - lo) / h).clamp(0.0, (n - 1) as f64);
    let i = (t.floor() as usize).min(n - 2);
    (i, t - i as f64)
}

impl BedMesh {
    /// Build from measured values (row-major, bed coordinates) with the
    /// zero at `reference`.
    pub fn new(
        min: (f64, f64),
        max: (f64, f64),
        count: (usize, usize),
        measured: Vec<f64>,
        reference: (f64, f64),
        fade: (f64, f64),
        tolerance: f64,
    ) -> Result<Self, String> {
        Self::with_zero(min, max, count, measured, reference, None, fade, tolerance)
    }

    /// As [`BedMesh::new`], with the bed's height at `reference` given
    /// directly (`zero`, a reading taken there) instead of interpolated
    /// from the grid: when the reference is not a grid point the
    /// interpolation's error there would shift the whole mesh.
    #[allow(clippy::too_many_arguments)]
    pub fn with_zero(
        min: (f64, f64),
        max: (f64, f64),
        count: (usize, usize),
        measured: Vec<f64>,
        reference: (f64, f64),
        zero: Option<f64>,
        fade: (f64, f64),
        tolerance: f64,
    ) -> Result<Self, String> {
        if count.0 < 2 || count.1 < 2 || measured.len() != count.0 * count.1 {
            return Err(format!(
                "bad mesh shape {count:?} with {} values",
                measured.len()
            ));
        }
        if measured.iter().any(|v| !v.is_finite()) {
            return Err("a mesh value is not a number".into());
        }
        if zero.is_some_and(|v| !v.is_finite()) {
            return Err("the reference reading is not a number".into());
        }
        let shift =
            zero.unwrap_or_else(|| bilinear(min, max, count, &measured, reference.0, reference.1));
        let z: Vec<f64> = measured.iter().map(|v| v - shift).collect();
        let n = z.len() as f64;
        let lo = z.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = z.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = z.iter().sum::<f64>() / n;
        let pts: Vec<(f64, f64, f64)> = (0..z.len())
            .map(|k| {
                let (i, j) = (k % count.0, k / count.0);
                let (x, y) = grid_xy(min, max, count, i, j);
                (x, y, z[k])
            })
            .collect();
        let rms = crate::ztilt::fit_plane(&pts).map_or(f64::NAN, |p| {
            (pts.iter()
                .map(|q| (q.2 - (p[0] + p[1] * q.0 + p[2] * q.1)).powi(2))
                .sum::<f64>()
                / n)
                .sqrt()
        });
        Ok(Self {
            min,
            max,
            count,
            z,
            reference,
            shift,
            fade,
            tolerance,
            stats: MeshStats {
                min: lo,
                max: hi,
                range: hi - lo,
                rms_from_plane: rms,
                mean,
            },
        })
    }

    /// The mesh at nozzle X/Y (bilinear, clamped to the edge), mm.
    pub fn at(&self, x: f64, y: f64) -> f64 {
        bilinear(self.min, self.max, self.count, &self.z, x, y)
    }

    /// The fade factor at logical Z: 1 up to the fade start, 0 from the
    /// end, linear between.
    pub fn fade_at(&self, z: f64) -> f64 {
        let (s, e) = self.fade;
        if z <= s {
            1.0
        } else if z >= e {
            0.0
        } else {
            (e - z) / (e - s)
        }
    }

    /// Motor-frame toolhead for a logical one.
    pub fn to_motor(&self, p: [f64; 3]) -> [f64; 3] {
        [p[0], p[1], p[2] + self.at(p[0], p[1]) * self.fade_at(p[2])]
    }

    /// Logical toolhead for a motor-frame one (the inverse of
    /// [`BedMesh::to_motor`]; unique because the config keeps the fade
    /// span above twice `max-range`).
    pub fn to_logical(&self, p: [f64; 3]) -> [f64; 3] {
        let m = self.at(p[0], p[1]);
        let (s, e) = self.fade;
        let zp = p[2];
        let z = if zp - m <= s {
            zp - m
        } else if zp >= e {
            zp
        } else {
            let k = m / (e - s);
            (zp - k * e) / (1.0 - k)
        };
        [p[0], p[1], z]
    }

    /// Grid point (i, j) in bed coordinates.
    pub fn point(&self, i: usize, j: usize) -> (f64, f64) {
        grid_xy(self.min, self.max, self.count, i, j)
    }

    /// Where a straight logical move from `a` to `b` (x, y, z, e) is
    /// broken: path fractions `0 < t_1 < ... < t_n = 1` (see the module
    /// docs for the bound). A move without XY motion is linear in the
    /// motor frame (`M` is constant, `F` linear) except across the fade
    /// heights.
    pub fn split(&self, a: [f64; 4], b: [f64; 4]) -> Vec<f64> {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len.is_nan() || len <= MIN_PIECE || !len.is_finite() {
            return vec![1.0];
        }
        let mut ts: Vec<f64> = vec![0.0, 1.0];
        for (ax, n, lo, hi) in [
            (0, self.count.0, self.min.0, self.max.0),
            (1, self.count.1, self.min.1, self.max.1),
        ] {
            if d[ax].abs() > 1e-12 {
                let h = (hi - lo) / (n - 1) as f64;
                for k in 0..n {
                    let t = (lo + h * k as f64 - a[ax]) / d[ax];
                    if t > 0.0 && t < 1.0 {
                        ts.push(t);
                    }
                }
            }
        }
        if d[2].abs() > 1e-12 {
            for zf in [self.fade.0, self.fade.1] {
                let t = (zf - a[2]) / d[2];
                if t > 0.0 && t < 1.0 {
                    ts.push(t);
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        // Drop breaks closer than MIN_PIECE to the previous one (and to
        // the end).
        let mut br: Vec<f64> = vec![0.0];
        for &t in &ts[1..] {
            if t < 1.0 && (t - br[br.len() - 1]) * len >= MIN_PIECE {
                br.push(t);
            }
        }
        // The end: replaces a break closer than MIN_PIECE to it.
        let n = br.len();
        if n > 1 && (1.0 - br[n - 1]) * len < MIN_PIECE {
            br[n - 1] = 1.0;
        } else {
            br.push(1.0);
        }
        let mut out = Vec::new();
        for w in br.windows(2) {
            let (t0, t1) = (w[0], w[1]);
            let l = (t1 - t0) * len;
            let c2 = self.curvature_bound(a, d, len, t0, t1);
            let k = if c2 > 0.0 && self.tolerance > 0.0 {
                (l * (c2 / (8.0 * self.tolerance)).sqrt()).ceil().max(1.0)
            } else {
                1.0
            };
            let k = (k as usize).min(((l / MIN_PIECE).floor() as usize).max(1));
            for q in 1..=k {
                out.push(t0 + (t1 - t0) * q as f64 / k as f64);
            }
        }
        if let Some(l) = out.last_mut() {
            *l = 1.0;
        }
        out
    }

    /// Upper bound of `|c''|` (per mm² of path) of `c = M F` over the
    /// piece `t0..t1` of the move from `a` along `d` (length `len`): the
    /// piece lies in one cell (or one clamped strip) and one fade region.
    fn curvature_bound(&self, a: [f64; 4], d: [f64; 3], len: f64, t0: f64, t1: f64) -> f64 {
        let tm = 0.5 * (t0 + t1);
        let (xm, ym, zm) = (a[0] + d[0] * tm, a[1] + d[1] * tm, a[2] + d[2] * tm);
        let (ux, uy, uz) = (d[0] / len, d[1] / len, d[2] / len);
        let n = self.count;
        let hx = (self.max.0 - self.min.0) / (n.0 - 1) as f64;
        let hy = (self.max.1 - self.min.1) / (n.1 - 1) as f64;
        let (ix, _) = cell(self.min.0, self.max.0, n.0, xm);
        let (iy, _) = cell(self.min.1, self.max.1, n.1, ym);
        // Clamped strips: the mesh does not change along that axis there.
        let cx = if xm < self.min.0 || xm > self.max.0 {
            0.0
        } else {
            1.0
        };
        let cy = if ym < self.min.1 || ym > self.max.1 {
            0.0
        } else {
            1.0
        };
        let at = |i: usize, j: usize| self.z[j * n.0 + i];
        let (z00, z10, z01, z11) = (
            at(ix, iy),
            at(ix + 1, iy),
            at(ix, iy + 1),
            at(ix + 1, iy + 1),
        );
        // M = z00 + bx u + by v + k u v, u, v in mm from the cell corner.
        // In a clamped strip the mesh is the edge column (row) of the
        // cell: beyond the upper edge that is `ix + 1` (`iy + 1`), so the
        // slope along the strip comes from there.
        let ex = if xm > self.max.0 { ix + 1 } else { ix };
        let ey = if ym > self.max.1 { iy + 1 } else { iy };
        let bx = (at(ix + 1, ey) - at(ix, ey)) / hx * cx;
        let by = (at(ex, iy + 1) - at(ex, iy)) / hy * cy;
        let k = (z11 - z10 - z01 + z00) / (hx * hy) * cx * cy;
        let du = ux * cx;
        let dv = uy * cy;
        let m2 = (2.0 * k * du * dv).abs();
        // |M'| is linear along the piece: its largest value is at an end.
        let x0 = self.min.0 + hx * ix as f64;
        let y0 = self.min.1 + hy * iy as f64;
        let m1 = [t0, t1]
            .iter()
            .map(|&t| {
                let u = (a[0] + d[0] * t - x0) * cx;
                let v = (a[1] + d[1] * t - y0) * cy;
                (bx * du + by * dv + k * (u * dv + v * du)).abs()
            })
            .fold(0.0, f64::max);
        let (s, e) = self.fade;
        let f1 = if zm > s && zm < e {
            uz.abs() / (e - s)
        } else {
            0.0
        };
        m2 + 2.0 * m1 * f1
    }

    /// A readable dump: the grid (Y rows from the top, X across) and the
    /// statistics.
    pub fn dump(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let st = &self.stats;
        let _ = writeln!(
            s,
            "bed mesh {} x {} over X{}..{} Y{}..{}: min {:+.4} max {:+.4} range {:.4} mm, RMS from plane {:.4} mm; zero at nozzle X{} Y{} (measured {:+.4} there); fade {}..{} mm",
            self.count.0,
            self.count.1,
            self.min.0,
            self.max.0,
            self.min.1,
            self.max.1,
            st.min,
            st.max,
            st.range,
            st.rms_from_plane,
            self.reference.0,
            self.reference.1,
            self.shift,
            self.fade.0,
            self.fade.1
        );
        let _ = write!(s, "{:>9}", "Y \\ X");
        for i in 0..self.count.0 {
            let _ = write!(s, " {:>8.1}", self.point(i, 0).0);
        }
        s.push('\n');
        for j in (0..self.count.1).rev() {
            let _ = write!(s, "{:>9.1}", self.point(0, j).1);
            for i in 0..self.count.0 {
                let _ = write!(s, " {:>+8.4}", self.z[j * self.count.0 + i]);
            }
            s.push('\n');
        }
        s
    }
}

fn grid_xy(min: (f64, f64), max: (f64, f64), n: (usize, usize), i: usize, j: usize) -> (f64, f64) {
    (
        min.0 + (max.0 - min.0) * i as f64 / (n.0 - 1) as f64,
        min.1 + (max.1 - min.1) * j as f64 / (n.1 - 1) as f64,
    )
}

/// The measuring order: rows along X, serpentine (every other row
/// backwards), as (i, j).
pub fn serpentine(n: (usize, usize)) -> Vec<(usize, usize)> {
    let mut v = Vec::with_capacity(n.0 * n.1);
    for j in 0..n.1 {
        for k in 0..n.0 {
            v.push((if j % 2 == 0 { k } else { n.0 - 1 - k }, j));
        }
    }
    v
}

/// The toolhead in both frames at rest, for checking a mesh on the
/// printer (`machine` REPL `position`, `mesh show`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshReadout {
    /// Nozzle X, mm.
    pub x: f64,
    /// Nozzle Y, mm.
    pub y: f64,
    /// Logical Z (G-code, M114), mm.
    pub logical_z: f64,
    /// Motor-frame Z (where the Z motors are), mm.
    pub motor_z: f64,
    /// The mesh value at X/Y, mm.
    pub mesh: f64,
    /// The fade factor at the logical Z: `motor_z - logical_z` is
    /// `mesh * fade`.
    pub fade: f64,
}

/// Progress of a mesh measurement.
#[derive(Debug, Clone)]
pub enum MeshEvent {
    /// One point measured.
    Point {
        /// 1-based number in measuring order.
        n: usize,
        /// Points in all.
        total: usize,
        /// Bed X/Y measured.
        bed: (f64, f64),
        /// Bed height there (before the zero shift), mm.
        z: f64,
        /// Spread of the point's samples, mm.
        spread: f64,
    },
    /// The extra reading at the nozzle's homing point (the mesh's zero):
    /// always with the eddy probe; with the switch probe when the grid
    /// does not contain that point.
    Reference {
        /// Bed X/Y under the coil.
        bed: (f64, f64),
        /// Bed height there, mm.
        z: f64,
        /// Spread of the samples, mm.
        spread: f64,
    },
}

impl Inner {
    /// The mesh in force for motion: present and X, Y, Z homed.
    pub(crate) fn comp(&self) -> Option<&BedMesh> {
        self.mesh
            .as_ref()
            .filter(|_| self.homed == [true, true, true])
    }

    /// Logical pose of a motor-frame pose.
    pub(crate) fn to_logical4(&self, p: [f64; 4]) -> [f64; 4] {
        match self.comp() {
            Some(m) => {
                let l = m.to_logical([p[0], p[1], p[2]]);
                [l[0], l[1], l[2], p[3]]
            }
            None => p,
        }
    }

    /// The motor-frame moves of a logical move from `from` to `to`
    /// (`from_motor` is `from` in the motor frame, the exact end of what is
    /// queued) under toolhead limits `k`: one move without a mesh in force, else the pieces of
    /// [`BedMesh::split`], each with every limit along its own motor-frame
    /// direction (so the lookahead sees the true per-axis motion). Refused
    /// as a whole when a piece would end above Z `position-max`.
    pub(crate) fn compensated_specs(
        &mut self,
        from_motor: [f64; 4],
        from: [f64; 4],
        to: [f64; 4],
        feed: f64,
        k: crate::ToolheadLimits,
    ) -> Result<Vec<crate::lookahead::MoveSpec>, MachineError> {
        let Some(mesh) = self.comp().cloned() else {
            let spec = self.move_spec(from_motor, to, feed, k)?;
            if let Some(m) = &spec {
                self.last_dir = Some(m.dir);
            }
            return Ok(spec.into_iter().collect());
        };
        let zmax = self.cfg.axis(Axis::Z).max;
        let saved = self.last_dir;
        let mut out = Vec::new();
        let mut a = from_motor;
        for t in mesh.split(from, to) {
            let l: [f64; 4] = [0, 1, 2, 3].map(|i| from[i] + (to[i] - from[i]) * t);
            let l = if t >= 1.0 { to } else { l };
            let p = mesh.to_motor([l[0], l[1], l[2]]);
            let b = [p[0], p[1], p[2], l[3]];
            if b[2] > zmax + 1e-9 {
                self.last_dir = saved;
                return Err(MachineError::Refused(format!(
                    "Z{:.4} at X{:.3} Y{:.3} plus the bed mesh's {:+.4} mm there is Z{:.4} for the motors, above position-max {zmax}: nothing of the move was queued",
                    l[2],
                    l[0],
                    l[1],
                    b[2] - l[2],
                    b[2]
                )));
            }
            match self.move_spec(a, b, feed, k) {
                Ok(Some(m)) => {
                    self.last_dir = Some(m.dir);
                    out.push(m);
                    a = b;
                }
                // Nothing queued: the next piece starts at the same tail.
                Ok(None) => {}
                Err(e) => {
                    self.last_dir = saved;
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    fn mesh_err(msg: impl Into<String>) -> MachineError {
        MachineError::Mesh(msg.into())
    }

    fn mesh_abort_point(&mut self) -> Result<(), MachineError> {
        if self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            let r = self.abort_reason("bed-mesh: aborted");
            self.fault(r);
            return Err(MachineError::Faulted(
                "bed-mesh: aborted (no mesh applied)".into(),
            ));
        }
        Ok(())
    }

    /// The grid a run measures and whether the switch probe's zero is read
    /// directly: [`mesh_region`] of the area, grown toward the homing point
    /// `reference` (bed X/Y) when a switch probe cannot reach it. The one
    /// place this is decided: the run and the G-code layer's "measuring"
    /// note ([`crate::Machine::bed_mesh_region`]) both use it.
    fn mesh_plan_region(
        &self,
        mc: &kiseki_config::mesh::BedMeshConfig,
        area: Option<MeshArea>,
        eddy: bool,
        off: (f64, f64),
        reference: (f64, f64),
    ) -> Result<(MeshRegion, bool), MachineError> {
        let (xa, ya) = (self.cfg.axis(Axis::X), self.cfg.axis(Axis::Y));
        let reachable = |b: (f64, f64)| {
            let (nx, ny) = (b.0 - off.0, b.1 - off.1);
            (xa.min - 1e-9..=xa.max + 1e-9).contains(&nx)
                && (ya.min - 1e-9..=ya.max + 1e-9).contains(&ny)
        };
        let mut region = match area {
            None => full_region(mc),
            Some(a) => {
                mesh_region(mc, a).map_err(|e| MachineError::Refused(format!("bed-mesh: {e}")))?
            }
        };
        // The switch probe's zero (module docs, "Region of a run"): probed
        // directly when the grid does not contain it.
        let mut switch_zero = !eddy && !region.contains(reference);
        if switch_zero && !reachable(reference) {
            if let Some(a) = area {
                let grown = (
                    (a.0.0.min(reference.0), a.0.1.min(reference.1)),
                    (a.1.0.max(reference.0), a.1.1.max(reference.1)),
                );
                let clipped = region.clipped;
                region = mesh_region(mc, grown)
                    .map_err(|e| MachineError::Refused(format!("bed-mesh: {e}")))?;
                region.clipped = clipped;
            }
            switch_zero = false;
        }
        Ok((region, switch_zero))
    }

    /// The grid a run for `area` would measure (grown toward the homing
    /// point for a switch probe that cannot reach it), for the G-code
    /// layer's note. `None` when the config has no bed mesh or no Z homing
    /// point, or the area is refused (the run then says why).
    pub(crate) fn mesh_run_region(&self, area: MeshArea) -> Option<MeshRegion> {
        let mc = self.cfg.bed_mesh.as_ref()?;
        let zc = self.cfg.axis(Axis::Z);
        let hxy = zc.homing.as_ref()?.xy?;
        let eddy = zc.eddy_probe.is_some();
        let off = self.cfg.probe_xy_offset();
        let reference = if eddy {
            (hxy.0 - off.0, hxy.1 - off.1)
        } else {
            hxy
        };
        self.mesh_plan_region(mc, Some(area), eddy, off, reference)
            .ok()
            .map(|r| r.0)
    }

    /// Measure the mesh and put it in force (see the module docs).
    /// Requires X, Y, Z homed. Nothing changes on failure: the mesh in
    /// force before (if any) stays.
    pub(crate) fn mesh_calibrate(
        &mut self,
        area: Option<MeshArea>,
        progress: &mut dyn FnMut(&MeshEvent),
    ) -> Result<BedMesh, MachineError> {
        let mc = self.cfg.bed_mesh.clone().ok_or_else(|| {
            MachineError::Refused(
                "no `bed-mesh` in the printer config (docs/config.md \"Bed mesh\")".into(),
            )
        })?;
        if self.homed != [true, true, true] {
            let axes: String = ["X", "Y", "Z"]
                .iter()
                .zip(self.homed)
                .filter(|(_, h)| !h)
                .map(|(a, _)| *a)
                .collect();
            return Err(MachineError::NotHomed { axes });
        }
        let zc = self.cfg.axis(Axis::Z).clone();
        let h = zc
            .homing
            .clone()
            .ok_or_else(|| Self::mesh_err("the Z axis has no homing"))?;
        let eddy = zc.eddy_probe.is_some();
        let off = self.cfg.probe_xy_offset();
        let pr = self.cfg.probing.clone();
        let Some(hxy) = h.xy else {
            return Err(Self::mesh_err("Z homing has no `xy-position`"));
        };
        // The nozzle's homing point: the mesh's zero.
        let reference = if eddy {
            (hxy.0 - off.0, hxy.1 - off.1)
        } else {
            hxy
        };
        if eddy {
            let p = self
                .eddy_probe
                .as_ref()
                .ok_or_else(|| Self::mesh_err("the config has no `probe`"))?;
            if let Err(e) = &p.ready {
                return Err(Self::mesh_err(format!(
                    "probe `{}` is not working ({e})",
                    p.cfg.name
                )));
            }
            if p.map.is_none() {
                return Err(Self::mesh_err(format!(
                    "probe `{}` is not calibrated: {}",
                    p.cfg.name,
                    p.problem.clone().unwrap_or_default()
                )));
            }
            if p.session.is_some() {
                return Err(Self::mesh_err(
                    "a probe calibration session is open (`kiseki-cli eddy accept` or `abort`)",
                ));
            }
        }
        let (xa, ya) = (
            self.cfg.axis(Axis::X).clone(),
            self.cfg.axis(Axis::Y).clone(),
        );
        let reachable = |b: (f64, f64)| {
            let (nx, ny) = (b.0 - off.0, b.1 - off.1);
            (xa.min - 1e-9..=xa.max + 1e-9).contains(&nx)
                && (ya.min - 1e-9..=ya.max + 1e-9).contains(&ny)
        };
        let (region, switch_zero) = self.mesh_plan_region(&mc, area, eddy, off, reference)?;
        let n = region.count;
        let order = serpentine(n);
        let total = order.len();
        let mut measured = vec![f64::NAN; total];
        for (k, &(i, j)) in order.iter().enumerate() {
            let bed = grid_xy(region.min, region.max, n, i, j);
            let (nx, ny) = (bed.0 - off.0, bed.1 - off.1);
            if !reachable(bed) {
                return Err(Self::mesh_err(format!(
                    "point X{} Y{} needs the nozzle at X{nx} Y{ny}, outside the X/Y limits (bug: the config check)",
                    bed.0, bed.1
                )));
            }
            let (z, spread) = if eddy {
                self.mesh_eddy_point(&pr, nx, ny)?
            } else {
                self.mesh_switch_point(nx, ny, mc.max_range, h.position)?
            };
            if z.abs() > mc.max_range {
                let tail = self.mesh_safe_lift(pr.lift);
                return Err(Self::mesh_err(format!(
                    "the bed at X{} Y{} is {z:+.4} mm from the homing reference, more than max-range {} mm: a bed this uneven (or a wrong probe offset, a loose sheet) is refused; no mesh applied{tail}",
                    bed.0, bed.1, mc.max_range
                )));
            }
            measured[j * n.0 + i] = z;
            progress(&MeshEvent::Point {
                n: k + 1,
                total,
                bed,
                z,
                spread,
            });
            self.mesh_abort_point()?;
        }
        // The eddy probe's reference bed point (under the nozzle at its
        // homing point) is generally not a grid point: put the coil over
        // it and read the bed there directly, so the mesh's zero is
        // physical rather than interpolated.
        // The switch probe's likewise when the grid does not contain it.
        let zero = if eddy || switch_zero {
            let (nx, ny) = (reference.0 - off.0, reference.1 - off.1);
            if !reachable(reference) {
                return Err(Self::mesh_err(format!(
                    "the zero reading needs the nozzle at X{nx} Y{ny}, outside the X/Y limits; no mesh applied"
                )));
            }
            let (z, spread) = if eddy {
                self.mesh_eddy_point(&pr, nx, ny)?
            } else {
                self.mesh_switch_point(nx, ny, mc.max_range, h.position)?
            };
            if z.abs() > mc.max_range {
                let tail = self.mesh_safe_lift(pr.lift);
                return Err(Self::mesh_err(format!(
                    "the bed at the homing point X{} Y{} reads {z:+.4} mm from the homing reference, more than max-range {} mm; no mesh applied{tail}",
                    reference.0, reference.1, mc.max_range
                )));
            }
            progress(&MeshEvent::Reference {
                bed: reference,
                z,
                spread,
            });
            Some(z)
        } else {
            None
        };
        let mesh = BedMesh::with_zero(
            region.min,
            region.max,
            n,
            measured,
            reference,
            zero,
            (mc.fade_start, mc.fade_end),
            mc.tolerance,
        )
        .map_err(Self::mesh_err)?;
        if mesh.stats.range > mc.max_range {
            return Err(Self::mesh_err(format!(
                "the mesh's range {:.4} mm (min {:+.4}, max {:+.4}) is more than max-range {} mm: refused, no mesh applied",
                mesh.stats.range, mesh.stats.min, mesh.stats.max, mc.max_range
            )));
        }
        // The motors' lowest Z with the mesh in force: at the lowest
        // logical Z (motor Z rises with logical Z, see the fade check in
        // the config), over the mesh's lowest value.
        let zmin = zc.min;
        let below = -mesh.stats.min * mesh.fade_at(zmin);
        if below > mc.below_min + 1e-9 {
            return Err(Self::mesh_err(format!(
                "the mesh's lowest point {:+.4} mm would take the Z motors to {:.4}, {below:.4} mm below Z position-min {zmin}, more than below-min {} mm: refused, no mesh applied",
                mesh.stats.min,
                zmin - below,
                mc.below_min
            )));
        }
        // Applying it must not change the logical position: the toolhead
        // rests at the measuring height, compensation off, so its logical
        // Z is its motor Z now; move Z (at most max-range, at this X/Y) to
        // where that logical Z is with the mesh. (Lowering the nozzle
        // there is to that same height over the bed: the probing lift,
        // clear of it by the config checks.)
        let cur = self.toolhead();
        let to = mesh.to_motor(cur);
        if (to[2] - cur[2]).abs() > 1e-9 {
            if to[2] > zc.max + 1e-9 {
                return Err(Self::mesh_err(format!(
                    "Z{:.4} with the mesh is above position-max {}: lower `probing {{ lift }}`; no mesh applied",
                    to[2], zc.max
                )));
            }
            let speed = zc.homing.as_ref().map_or(zc.max_velocity, |h| h.speed);
            let homed = self.homed;
            self.move_toolhead(cur, to, speed, None, homed)?;
        }
        self.mesh = Some(mesh.clone());
        Ok(mesh)
    }

    /// Where the toolhead is in both frames and what the mesh adds there
    /// (`None` without a mesh in force).
    pub(crate) fn mesh_readout(&self) -> Option<MeshReadout> {
        self.mesh_readout_at(self.toolhead())
    }

    /// [`Self::mesh_readout`] at motor-frame toolhead position `p` (the
    /// live one while a run streams, so it matches the motor position).
    pub(crate) fn mesh_readout_at(&self, p: [f64; 3]) -> Option<MeshReadout> {
        let m = self.comp()?;
        let l = m.to_logical(p);
        Some(MeshReadout {
            x: p[0],
            y: p[1],
            logical_z: l[2],
            motor_z: p[2],
            mesh: m.at(p[0], p[1]),
            fade: m.fade_at(l[2]),
        })
    }

    /// One switch-probe point with the nozzle at `nx`, `ny`: the bed's
    /// height there from the homing trigger position and the samples'
    /// spread.
    fn mesh_switch_point(
        &mut self,
        nx: f64,
        ny: f64,
        depth: f64,
        trigger: f64,
    ) -> Result<(f64, f64), MachineError> {
        match self.probe_point(nx, ny, depth) {
            Ok(p) => Ok((p.z - trigger, p.spread)),
            Err(e @ MachineError::Faulted(_)) => {
                Err(MachineError::Faulted(format!("{e}; no mesh applied")))
            }
            Err(e) => {
                let m = e.to_string();
                Err(Self::mesh_err(format!(
                    "{}; no mesh applied",
                    m.trim_start_matches("z-tilt: ")
                )))
            }
        }
    }

    /// Best effort after a failure: Z back up to the lift height.
    fn mesh_safe_lift(&mut self, lift: f64) -> String {
        if !matches!(self.state, crate::State::Ready) || self.toolhead()[2] >= lift - 1e-6 {
            return String::new();
        }
        let cur = self.toolhead();
        let zc = self.cfg.axis(Axis::Z).clone();
        let speed = zc.homing.as_ref().map_or(zc.max_velocity, |h| h.speed);
        match self.move_toolhead(cur, [cur[0], cur[1], lift], speed, None, self.homed) {
            Ok(_) => format!(" (moved back up to Z{lift})"),
            Err(e) => format!(" (moving back up to Z{lift} failed too: {e})"),
        }
    }

    /// One eddy point: up to the lift height, across, settle, `samples`
    /// readings of `dwell-ms`; the bed's motor-frame height there (Z
    /// minus the mean calibrated height) and the readings' spread.
    fn mesh_eddy_point(
        &mut self,
        pr: &kiseki_config::probing::ProbingConfig,
        nx: f64,
        ny: f64,
    ) -> Result<(f64, f64), MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        let cur = self.toolhead();
        let homed = self.homed;
        if (cur[2] - pr.lift).abs() > 1e-9 {
            let speed = zc.homing.as_ref().map_or(zc.max_velocity, |h| h.speed);
            self.move_toolhead(cur, [cur[0], cur[1], pr.lift], speed, None, homed)?;
            self.mesh_abort_point()?;
        }
        let cur = self.toolhead();
        self.move_toolhead(cur, [nx, ny, pr.lift], pr.speed, None, homed)?;
        self.mesh_abort_point()?;
        self.wait_serviced(Duration::from_secs_f64(pr.settle_ms / 1000.0))?;
        let z = self.toolhead()[2];
        let mut hs = Vec::new();
        for _ in 0..pr.samples {
            let m = match self.eddy_probe_measure(Duration::from_secs_f64(pr.dwell_ms / 1000.0)) {
                Ok(m) => m,
                Err(MachineError::EddyProbe(e)) if e == "aborted" => {
                    self.mesh_abort_point()?;
                    return Err(Self::mesh_err("aborted"));
                }
                Err(e @ MachineError::Faulted(_)) => return Err(e),
                Err(e) => {
                    return Err(Self::mesh_err(format!(
                        "reading at X{nx} Y{ny}: {e}; no mesh applied"
                    )));
                }
            };
            let bad = |why: &str| {
                Self::mesh_err(format!(
                    "reading with the nozzle at X{nx} Y{ny} Z{z:.3}: {m}: {why}; no mesh applied"
                ))
            };
            if m.errors > 0 {
                return Err(bad("the probe reported errors"));
            }
            if m.far > 0 {
                return Err(bad(
                    "the probe reads far (amplitude-high): no bed seen under the coil",
                ));
            }
            match m.height {
                Some(MapHeight::Height(v)) => hs.push(v),
                Some(MapHeight::BelowRange) => {
                    return Err(bad("below the calibrated range (the bed is very close)"));
                }
                Some(MapHeight::AboveRange) => {
                    return Err(bad(
                        "above the calibrated range (no bed in reach, or far below)",
                    ));
                }
                None => return Err(bad("not calibrated")),
            }
            self.mesh_abort_point()?;
        }
        let lo = hs.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = hs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if hi - lo > pr.sample_tolerance {
            return Err(Self::mesh_err(format!(
                "readings at X{nx} Y{ny} spread {:.4} mm, more than sample-tolerance {} mm (noise, a moving bed); no mesh applied",
                hi - lo,
                pr.sample_tolerance
            )));
        }
        let mean = hs.iter().sum::<f64>() / hs.len().max(1) as f64;
        Ok((z - mean, hi - lo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(f: impl Fn(f64, f64) -> f64, n: (usize, usize)) -> BedMesh {
        let (min, max) = ((0.0, 0.0), (200.0, 100.0));
        let mut z = Vec::new();
        for j in 0..n.1 {
            for i in 0..n.0 {
                let (x, y) = grid_xy(min, max, n, i, j);
                z.push(f(x, y));
            }
        }
        BedMesh::new(min, max, n, z, (100.0, 50.0), (1.0, 10.0), 0.005).unwrap()
    }

    #[test]
    fn interpolation_zero_clamp_and_round_trip() {
        let m = mesh(|x, y| 0.001 * x - 0.002 * y + 0.1, (3, 3));
        // Planar: bilinear is exact; zero at the reference.
        assert!(m.at(100.0, 50.0).abs() < 1e-12);
        assert!(
            (m.at(30.0, 70.0) - (0.001 * (30.0 - 100.0) - 0.002 * (70.0 - 50.0))).abs() < 1e-12
        );
        // Clamped outside.
        assert_eq!(m.at(-50.0, 0.0), m.at(0.0, 0.0));
        assert_eq!(m.at(300.0, 200.0), m.at(200.0, 100.0));
        for z in [0.0, 0.5, 1.0, 3.0, 9.99, 10.0, 20.0] {
            for (x, y) in [(0.0, 0.0), (200.0, 0.0), (37.0, 81.0)] {
                let p = m.to_motor([x, y, z]);
                let l = m.to_logical(p);
                assert!((l[2] - z).abs() < 1e-12, "{z} {x} {y}: {l:?}");
            }
        }
        assert_eq!(m.fade_at(0.5), 1.0);
        assert_eq!(m.fade_at(10.0), 0.0);
        assert!((m.fade_at(5.5) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn split_follows_the_mesh_within_the_tolerance() {
        // Twist plus bowl: cells with a cross term.
        let f = |x: f64, y: f64| 2e-5 * (x - 100.0) * (y - 50.0) + 1e-5 * (x - 100.0).powi(2);
        let m = mesh(f, (5, 4));
        let a = [-10.0, -5.0, 0.2, 0.0];
        let b = [210.0, 105.0, 0.2, 3.0];
        let ts = m.split(a, b);
        assert!(ts.len() > 6 && ts.len() < 200, "{}", ts.len());
        assert_eq!(*ts.last().unwrap(), 1.0);
        let worst = chord_error(&m, a, b);
        assert!(worst <= 0.005 + 1e-9, "worst {worst}");
        // A move through the fade, Z only: broken at the fade heights only.
        let ts = m.split([50.0, 50.0, 0.0, 0.0], [50.0, 50.0, 20.0, 0.0]);
        assert_eq!(ts.len(), 3, "{ts:?}");
        // Short moves: one piece.
        assert_eq!(
            m.split([1.0, 1.0, 0.2, 0.0], [1.5, 1.2, 0.2, 0.0]),
            vec![1.0]
        );
    }

    /// The largest distance of the split motor polyline from the ideal
    /// compensated path (dense samples in every piece).
    fn chord_error(m: &BedMesh, a: [f64; 4], b: [f64; 4]) -> f64 {
        let lerp = |t: f64| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        let mut prev = 0.0;
        let mut worst = 0.0f64;
        for t in m.split(a, b) {
            let pa = m.to_motor(lerp(prev));
            let pb = m.to_motor(lerp(t));
            for q in 0..=50 {
                let s = prev + (t - prev) * q as f64 / 50.0;
                let w = q as f64 / 50.0;
                let chord = pa[2] + (pb[2] - pa[2]) * w;
                let ideal = m.to_motor(lerp(s))[2];
                worst = worst.max((chord - ideal).abs());
            }
            prev = t;
        }
        worst
    }

    #[test]
    fn clamped_strips_through_the_fade_stay_within_the_tolerance() {
        // Each edge column (row) sloped along it, the next one in flat:
        // the clamped strip beyond that edge follows the edge's slope,
        // and a move climbing through the fade there is curved
        // (c = M F, both linear: c'' = 2 M' F').
        let f = |x: f64, y: f64| {
            let e = |t: f64| t.powi(6);
            0.4 * (e(x / 200.0) - e(1.0 - x / 200.0)) * (y - 50.0) / 50.0
                + 0.4 * (e(y / 100.0) - e(1.0 - y / 100.0)) * (x - 100.0) / 100.0
        };
        let m = mesh(f, (5, 5));
        for (a, b) in [
            ([230.0, 0.0, 1.0, 0.0], [230.0, 100.0, 10.0, 0.0]),
            ([-30.0, 0.0, 1.0, 0.0], [-30.0, 100.0, 10.0, 0.0]),
            ([0.0, 130.0, 1.0, 0.0], [200.0, 130.0, 10.0, 0.0]),
            ([0.0, -30.0, 1.0, 0.0], [200.0, -30.0, 10.0, 0.0]),
        ] {
            let worst = chord_error(&m, a, b);
            assert!(worst <= 0.005 + 1e-9, "{a:?} -> {b:?}: worst {worst}");
        }
    }

    fn mcfg(
        min: (f64, f64),
        max: (f64, f64),
        count: (usize, usize),
    ) -> kiseki_config::mesh::BedMeshConfig {
        kiseki_config::mesh::BedMeshConfig {
            min,
            max,
            count,
            max_range: 1.0,
            fade_start: 1.0,
            fade_end: 10.0,
            tolerance: 0.005,
            below_min: 1.0,
            origin: kiseki_config::Origin::default(),
        }
    }

    #[test]
    fn region_keeps_the_spacing_and_stays_inside() {
        // 30..270 with 5 points: spacing 60 on both axes.
        let c = mcfg((30.0, 30.0), (270.0, 270.0), (5, 5));
        let r = |a: MeshArea| mesh_region(&c, a).unwrap();
        // 100 mm wide: two cells (120 mm), centred on the area.
        let g = r(((100.0, 140.0), (200.0, 160.0)));
        assert_eq!(g.count, (3, 2));
        assert!(
            (g.min.0 - 90.0).abs() < 1e-9 && (g.max.0 - 210.0).abs() < 1e-9,
            "{g:?}"
        );
        // 20 mm high: one cell (the minimum), centred: 120..180.
        assert!(
            (g.min.1 - 120.0).abs() < 1e-9 && (g.max.1 - 180.0).abs() < 1e-9,
            "{g:?}"
        );
        assert!(!g.full && !g.clipped);
        // Exactly two cells wide: two cells, not three.
        let g = r(((60.0, 60.0), (180.0, 180.0)));
        assert_eq!(g.count, (3, 3));
        // A point: one cell each way.
        let g = r(((150.0, 150.0), (150.0, 150.0)));
        assert_eq!(g.count, (2, 2));
        assert!((g.max.0 - g.min.0 - 60.0).abs() < 1e-9);
        // Near an edge: shifted back inside, spacing kept.
        let g = r(((31.0, 31.0), (40.0, 40.0)));
        assert_eq!((g.min, g.max), ((30.0, 30.0), (90.0, 90.0)));
        let g = r(((260.0, 30.0), (269.0, 100.0)));
        assert!(
            (g.max.0 - 270.0).abs() < 1e-9 && (g.min.0 - 210.0).abs() < 1e-9,
            "{g:?}"
        );
        // Partly outside: clipped to the region, flagged.
        let g = r(((0.0, 100.0), (100.0, 300.0)));
        assert!(g.clipped);
        assert_eq!(g.min.0, 30.0);
        assert_eq!((g.min.1, g.max.1, g.count.1), (90.0, 270.0, 4));
        // Wholly outside on X: the edge cell.
        let g = r(((280.0, 100.0), (300.0, 120.0)));
        assert!(g.clipped && g.count.0 == 2 && (g.max.0 - 270.0).abs() < 1e-9);
        // Covering everything: the configured grid exactly.
        let g = r(((0.0, 0.0), (400.0, 400.0)));
        assert!(g.full && g.clipped);
        assert_eq!((g.min, g.max, g.count), (c.min, c.max, c.count));
        let g = r(((30.0, 30.0), (270.0, 270.0)));
        assert!(g.full && !g.clipped);
        // Bad areas.
        assert!(mesh_region(&c, ((10.0, 0.0), (5.0, 1.0))).is_err());
        assert!(mesh_region(&c, ((f64::NAN, 0.0), (5.0, 1.0))).is_err());
        // Never more points than configured, never a finer spacing, every
        // point inside the configured region (a sweep of areas).
        let c = mcfg((10.0, 40.0), (290.0, 240.0), (7, 4));
        for a in 0..40 {
            for w in 0..40 {
                let x0 = -20.0 + 8.0 * a as f64;
                let x1 = x0 + 9.0 * w as f64;
                let (y0, y1) = (x0 * 0.5, x0 * 0.5 + w as f64 * 6.0);
                let g = mesh_region(&c, ((x0, y0), (x1, y1))).unwrap();
                for (lo, hi, n, cl, ch, cn, a, b) in [
                    (
                        g.min.0, g.max.0, g.count.0, c.min.0, c.max.0, c.count.0, x0, x1,
                    ),
                    (
                        g.min.1, g.max.1, g.count.1, c.min.1, c.max.1, c.count.1, y0, y1,
                    ),
                ] {
                    assert!((2..=cn).contains(&n), "{g:?}");
                    assert!(lo >= cl - 1e-9 && hi <= ch + 1e-9, "{g:?}");
                    // The part of the area inside the configured region
                    // is covered.
                    let (a, b) = (a.clamp(cl, ch), b.clamp(cl, ch));
                    assert!(lo <= a + 1e-9 && hi >= b - 1e-9, "{g:?} {a} {b}");
                    let h = (ch - cl) / (cn - 1) as f64;
                    assert!(((hi - lo) / (n - 1) as f64 - h).abs() < 1e-9, "{g:?}");
                }
            }
        }
    }

    #[test]
    fn serpentine_order() {
        assert_eq!(
            serpentine((3, 2)),
            vec![(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)]
        );
    }

    #[test]
    fn stats_and_dump() {
        let m = mesh(|x, _| 0.001 * x, (3, 2));
        assert!((m.stats.range - 0.2).abs() < 1e-12);
        assert!(m.stats.rms_from_plane < 1e-12);
        assert!(m.dump().contains("range 0.2000"));
    }
}
