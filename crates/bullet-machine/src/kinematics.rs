// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kinematics: toolhead position (X, Y, Z in mm) to motor positions (mm of
//! travel along each motor) and back.
//!
//! Cartesian and CoreXY are both **linear**: every motor's travel is a
//! fixed linear combination of the toolhead coordinates, `m = M p` (one row
//! per stepper). That is what makes a straight toolhead move with a
//! trapezoidal velocity profile map to exactly the same profile, scaled, on
//! every motor (see `planner`). A non-linear kinematics (delta, polar)
//! would implement the same three operations, and the planner would then
//! have to fit segments instead of mapping them exactly; that seam is the
//! [`Kinematics`] type.
//!
//! Rows: cartesian `x*` = (1, 0, 0), `y*` = (0, 1, 0), `z*` = (0, 0, 1);
//! CoreXY `x*` = motor A = (1, 1, 0), `y*` = motor B = (1, -1, 0),
//! `z*` = (0, 0, 1). The toolhead from motor positions is the least-squares
//! solution `p = (MᵀM)⁻¹ Mᵀ m`, exact when the motors agree (several Z
//! motors at the same height).

use bullet_config::{Axis, KinematicsKind, PrinterConfig};

/// Linear kinematics for the steppers of a config, in config order.
#[derive(Debug, Clone, PartialEq)]
pub struct Kinematics {
    /// Kind.
    pub kind: KinematicsKind,
    rows: Vec<[f64; 3]>,
    /// (MᵀM)⁻¹ Mᵀ, 3 rows of `rows.len()` columns.
    pinv: Vec<[f64; 3]>,
}

impl Kinematics {
    /// From the config's steppers.
    pub fn from_config(cfg: &PrinterConfig) -> Result<Self, String> {
        let rows = cfg
            .steppers
            .iter()
            .map(|s| row(cfg.kinematics.kind, s.axis))
            .collect();
        Self::new(cfg.kinematics.kind, rows)
    }

    /// From explicit rows (tests, other layouts).
    pub fn new(kind: KinematicsKind, rows: Vec<[f64; 3]>) -> Result<Self, String> {
        // N = MᵀM.
        let mut n = [[0.0f64; 3]; 3];
        for r in &rows {
            for i in 0..3 {
                for j in 0..3 {
                    n[i][j] += r[i] * r[j];
                }
            }
        }
        let inv = invert3(&n).ok_or("kinematics: the motors do not determine X, Y and Z")?;
        let pinv = rows
            .iter()
            .map(|r| {
                let mut c = [0.0; 3];
                for (i, ci) in c.iter_mut().enumerate() {
                    *ci = (0..3).map(|j| inv[i][j] * r[j]).sum();
                }
                c
            })
            .collect();
        Ok(Self { kind, rows, pinv })
    }

    /// Number of motors.
    pub fn motors(&self) -> usize {
        self.rows.len()
    }

    /// Row of motor `i`: its travel per mm of X, Y, Z.
    pub fn row(&self, i: usize) -> [f64; 3] {
        self.rows.get(i).copied().unwrap_or([0.0; 3])
    }

    /// Motor travel (mm) for toolhead position `p`.
    pub fn motors_from_toolhead(&self, p: [f64; 3]) -> Vec<f64> {
        self.rows
            .iter()
            .map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2])
            .collect()
    }

    /// Toolhead position from motor travel (least squares).
    pub fn toolhead_from_motors(&self, m: &[f64]) -> [f64; 3] {
        let mut p = [0.0; 3];
        for (c, v) in self.pinv.iter().zip(m) {
            for i in 0..3 {
                p[i] += c[i] * v;
            }
        }
        p
    }

    /// Motors that move when `axis` moves.
    pub fn axis_motors(&self, axis: Axis) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| self.rows[i][axis.index()] != 0.0)
            .collect()
    }
}

/// The kinematics row of a stepper named after `axis`.
pub fn row(kind: KinematicsKind, axis: Axis) -> [f64; 3] {
    match (kind, axis) {
        (KinematicsKind::Cartesian, Axis::X) => [1.0, 0.0, 0.0],
        (KinematicsKind::Cartesian, Axis::Y) => [0.0, 1.0, 0.0],
        (KinematicsKind::CoreXy, Axis::X) => [1.0, 1.0, 0.0],
        (KinematicsKind::CoreXy, Axis::Y) => [1.0, -1.0, 0.0],
        (_, Axis::Z) => [0.0, 0.0, 1.0],
    }
}

fn invert3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    let adj = [
        [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
        [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
        [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
    ];
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = adj[i][j] / det;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corexy_round_trip() {
        let k = Kinematics::new(
            KinematicsKind::CoreXy,
            vec![
                row(KinematicsKind::CoreXy, Axis::X),
                row(KinematicsKind::CoreXy, Axis::Y),
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
            ],
        )
        .unwrap();
        let p = [12.5, -3.25, 7.0];
        let m = k.motors_from_toolhead(p);
        assert_eq!(&m[..3], &[9.25, 15.75, 7.0]);
        let q = k.toolhead_from_motors(&m);
        for i in 0..3 {
            assert!((q[i] - p[i]).abs() < 1e-12);
        }
        assert_eq!(k.axis_motors(Axis::X), vec![0, 1]);
        assert_eq!(k.axis_motors(Axis::Z), vec![2, 3, 4, 5]);
    }

    #[test]
    fn missing_axis_is_refused() {
        assert!(Kinematics::new(KinematicsKind::Cartesian, vec![[1.0, 0.0, 0.0]]).is_err());
    }
}
