// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lookahead velocity planning over a window of queued moves (pure; no
//! devices). See `docs/motion.md`, "Continuous motion and lookahead".
//!
//! # Model
//!
//! A move is a straight line in the pose space `(x, y, z, e)` (mm; `e` is
//! filament). Its *path* is the XYZ line, parametrised by the distance `s`
//! along it; an extrude-only move (no XYZ motion) is parametrised by the
//! filament distance instead. Every coordinate moves as `start + dir s`,
//! so for the linear kinematics (cartesian, CoreXY, E) every motor moves
//! as an affine function of `s` and a trapezoid in `s` is piecewise
//! quadratic on every motor.
//!
//! Each move carries its cruise limit `v_max` (feed, toolhead, per-axis,
//! extruder and per-motor step-rate limits, all along this direction) and
//! its acceleration `accel` (toolhead, per-axis and extruder limits along
//! this direction), plus `v_junction`, the largest speed at which it may
//! *start* given the corner with the previous move ([`junction_speed`]).
//!
//! # Passes
//!
//! [`plan`] computes entry/exit speeds for a window that **ends at rest**
//! (the last move's exit is 0) and starts at a given fixed entry speed (the
//! exit of the last move already committed to the devices):
//!
//! * backward: `exit[n-1] = 0`, `entry_max[i] = min(v_junction[i], v_max[i],
//!   sqrt(exit[i]^2 + 2 a_i L_i))`, `exit[i-1] = entry_max[i]`;
//! * forward: `entry[0] = fixed`, `exit[i] = min(exit_bw[i],
//!   sqrt(entry[i]^2 + 2 a_i L_i))`, `entry[i+1] = exit[i]`.
//!
//! After both passes every move can change its speed from entry to exit
//! within its length at its acceleration, and the window can always be
//! brought to rest at its end. Appending moves only *raises* backward
//! limits (the last exit goes from 0 to something >= 0), so a prefix that
//! was committed under an earlier plan stays feasible under every later
//! one: this is the planner's no-underrun invariant (see
//! `docs/host-architecture.md`, "Print-time queue").

/// Tolerance for "zero" lengths and speeds.
pub const EPS: f64 = 1e-9;

/// What a queued item does to the toolhead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A straight move.
    Move,
    /// Stand still for this many seconds (G4): the moves around it end and
    /// start at rest.
    Dwell(f64),
}

/// One queued move with its limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveSpec {
    /// Move or dwell.
    pub kind: Kind,
    /// Start pose (x, y, z, e), mm, machine frame.
    pub start: [f64; 4],
    /// End pose.
    pub end: [f64; 4],
    /// Path length, mm (XYZ length; filament length for an extrude-only
    /// move; 0 for a dwell).
    pub length: f64,
    /// Pose change per mm of path (`(end - start) / length`).
    pub dir: [f64; 4],
    /// Cruise speed limit along the path, mm/s.
    pub v_max: f64,
    /// Acceleration along the path, mm/s^2.
    pub accel: f64,
    /// Largest entry speed allowed by the corner with the previous move.
    pub v_junction: f64,
    /// Pressure advance `(K s, smooth time s)` in force when the move was
    /// queued (set by the queue; the transform stage advances the move's
    /// filament with it, `crate::shaping`).
    pub advance: (f64, f64),
    /// Per motor class of the move's segment count as the planner
    /// predicted it (set by the machine; learned at commit in the same
    /// class).
    pub(crate) seg_class: crate::seg_budget::SegClasses,
    /// The handle it belongs to (`crate::move_log`; 0: none), set by the
    /// queue.
    pub(crate) tag: u64,
}

impl MoveSpec {
    /// A move from `start` to `end` (the caller fills the limits).
    /// `None` for a move of zero length (nothing to do).
    pub fn line(start: [f64; 4], end: [f64; 4], v_max: f64, accel: f64) -> Option<Self> {
        let d = [
            end[0] - start[0],
            end[1] - start[1],
            end[2] - start[2],
            end[3] - start[3],
        ];
        let xyz = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let length = if xyz > EPS { xyz } else { d[3].abs() };
        if length <= EPS || !length.is_finite() {
            return None;
        }
        Some(Self {
            kind: Kind::Move,
            start,
            end,
            length,
            dir: d.map(|x| x / length),
            v_max,
            accel,
            v_junction: 0.0,
            advance: (0.0, 0.0),
            seg_class: Default::default(),
            tag: 0,
        })
    }

    /// A dwell at `pose`.
    pub fn dwell(pose: [f64; 4], seconds: f64) -> Self {
        Self {
            kind: Kind::Dwell(seconds.max(0.0)),
            start: pose,
            end: pose,
            length: 0.0,
            dir: [0.0; 4],
            v_max: 0.0,
            accel: 1.0,
            v_junction: 0.0,
            advance: (0.0, 0.0),
            seg_class: Default::default(),
            tag: 0,
        }
    }

    /// No XYZ motion (extrude-only, or a dwell).
    pub fn extrude_only(&self) -> bool {
        let d = &self.dir;
        d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 0.25
    }

    /// Pose at path distance `s`.
    pub fn pose_at(&self, s: f64) -> [f64; 4] {
        [0, 1, 2, 3].map(|i| self.start[i] + self.dir[i] * s)
    }
}

/// Cornering parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cornering {
    /// Junction deviation δ, mm: the largest distance by which the
    /// circular arc of the cornering model passes inside the corner (see
    /// [`junction_speed`]). 0 stops at every corner.
    pub deviation: f64,
    /// Largest instantaneous change of the extruder's filament speed at a
    /// junction, mm/s.
    pub e_jump: f64,
    /// With pressure advance, its smoothing window `w`, s (0: off): the
    /// step allowed at the junction into a move is `e_jump` times
    /// `min(1, T / w)`, `T` the least time that move can take
    /// (`length / v_max`). The steps at all junctions inside any time
    /// span `τ` then add up to at most `e_jump (τ / w + 1)`: every move
    /// that starts in the span except the last also ends in it, so their
    /// times add up to at most `τ`. The advance limits rest on this bound
    /// (`docs/host-architecture.md`, "Limits: the proofs").
    pub e_window: f64,
    /// Largest instantaneous change of the Z axis' velocity at a
    /// junction, mm/s (`f64::INFINITY`: no own limit). The machine sets
    /// it to the square-corner velocity the same deviation gives at the Z
    /// axis' acceleration, `v_sc sqrt(a_z / a)` (`v² = a R`, same `R`):
    /// without it a shallow corner of a fast move (a bed-mesh kink) could
    /// step Z by `v` times the slope change, which the vector cornering
    /// limit alone allows up to about `sqrt(8 a δ)`.
    pub z_jump: f64,
    /// Stop at every junction (milestone-1 behaviour and the reference plan
    /// of the property tests).
    pub stop_at_corners: bool,
}

impl Cornering {
    /// Junction deviation equivalent to a square-corner speed `v_sc` (mm/s)
    /// at acceleration `a`: a 90° corner has `sin(θ/2) = √½`, so
    /// `R = δ √½ / (1 - √½)` and `v_sc² = a R` give
    /// `δ = v_sc² (1 - √½) / (a √½)`.
    pub fn from_square_corner(v_sc: f64, a: f64, e_jump: f64) -> Self {
        let s = std::f64::consts::FRAC_1_SQRT_2;
        Self {
            deviation: if a > 0.0 {
                v_sc * v_sc * (1.0 - s) / (a * s)
            } else {
                0.0
            },
            e_jump,
            e_window: 0.0,
            z_jump: f64::INFINITY,
            stop_at_corners: false,
        }
    }
}

/// The largest speed at which the toolhead may pass from move `a` into
/// move `b` (the entry limit of `b`).
///
/// **Cornering model** (own derivation, `docs/motion.md`): replace the
/// sharp corner by the circular arc tangent to both lines whose closest
/// point is `δ` from the corner. With `φ` the angle between the two
/// directions and `θ = π - φ` the interior angle, the arc's centre lies on
/// the bisector at `R / sin(θ/2)` from the corner, so
/// `δ = R / sin(θ/2) - R`, i.e. `R = δ s / (1 - s)` with
/// `s = sin(θ/2) = cos(φ/2) = sqrt((1 + cos φ) / 2)`. Uniform circular
/// motion needs the centripetal acceleration `v²/R` (any mechanics
/// textbook, e.g. Halliday, Resnick and Walker, *Fundamentals of Physics*,
/// "Uniform circular motion"), so keeping it within the acceleration `A`
/// of both moves gives `v_j = sqrt(A R)`. The path itself is not rounded:
/// `δ` only sets the speed; the per-axis velocity steps at the corner are
/// `v_j |u_b - u_a|` (`2 v_j sin(φ/2)`).
///
/// Further limits: both moves' cruise limits; the extruder's filament
/// speed may jump by at most `e_jump` (`v |r_b - r_a| <= e_jump`, `r` =
/// filament per mm of path; less into a short move while pressure advance
/// is on, [`Cornering::e_window`]); the Z velocity likewise by `z_jump`; a
/// dwell, an extrude-only move on either side or a reversal is a stop (0).
pub fn junction_speed(a: &MoveSpec, b: &MoveSpec, c: &Cornering) -> f64 {
    if c.stop_at_corners
        || a.kind != Kind::Move
        || b.kind != Kind::Move
        || a.extrude_only()
        || b.extrude_only()
    {
        return 0.0;
    }
    let cos = (a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1] + a.dir[2] * b.dir[2]).clamp(-1.0, 1.0);
    let acc = a.accel.min(b.accel);
    let mut v = a.v_max.min(b.v_max);
    if cos < 1.0 - 1e-12 {
        let s = ((1.0 + cos) / 2.0).sqrt();
        if s < 1e-6 {
            return 0.0;
        }
        let r = c.deviation * s / (1.0 - s);
        v = v.min((acc * r).sqrt());
    }
    let de = (b.dir[3] - a.dir[3]).abs();
    if de > EPS {
        let mut jump = c.e_jump;
        if c.e_window > 0.0 && b.v_max > 0.0 {
            jump *= (b.length / (b.v_max * c.e_window)).min(1.0);
        }
        v = v.min(jump / de);
    }
    let dz = (b.dir[2] - a.dir[2]).abs();
    if dz > EPS {
        v = v.min(c.z_jump / dz);
    }
    v.max(0.0)
}

/// Entry and exit speed of one move after planning.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Speeds {
    /// Entry speed, mm/s.
    pub entry: f64,
    /// Exit speed, mm/s.
    pub exit: f64,
}

/// Plan `moves` (with `v_junction` filled) from the fixed entry speed
/// `entry` (clamped to what the first move allows) to rest at the end.
pub fn plan(moves: &[MoveSpec], entry: f64) -> Vec<Speeds> {
    let n = moves.len();
    let mut out = vec![Speeds::default(); n];
    if n == 0 {
        return out;
    }
    // Backward: the largest entry from which each move can still reach the
    // (already limited) entry of its successor.
    let mut bw_entry = vec![0.0f64; n];
    let mut next_entry = 0.0f64;
    for i in (0..n).rev() {
        let m = &moves[i];
        let reach = (next_entry * next_entry + 2.0 * m.accel * m.length).sqrt();
        let cap = if m.kind == Kind::Move {
            m.v_junction.min(m.v_max)
        } else {
            0.0
        };
        bw_entry[i] = cap.min(reach);
        next_entry = bw_entry[i];
    }
    // Forward.
    let mut v = entry.max(0.0);
    for i in 0..n {
        let m = &moves[i];
        let exit_bw = if i + 1 < n { bw_entry[i + 1] } else { 0.0 };
        let reach = (v * v + 2.0 * m.accel * m.length).sqrt();
        let exit = if m.kind == Kind::Move {
            exit_bw.min(reach)
        } else {
            0.0
        };
        out[i] = Speeds { entry: v, exit };
        v = exit;
    }
    out
}

/// The velocity profile of one move: accelerate from `v0` to `vp`, cruise,
/// decelerate to `v1` (each phase may be empty).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trapezoid {
    /// Entry speed.
    pub v0: f64,
    /// Peak speed.
    pub vp: f64,
    /// Exit speed.
    pub v1: f64,
    /// Acceleration (both ramps).
    pub accel: f64,
    /// Accelerating time, s.
    pub t1: f64,
    /// Cruise time, s.
    pub tc: f64,
    /// Decelerating time, s.
    pub t3: f64,
    /// Path length, mm.
    pub length: f64,
}

impl Trapezoid {
    /// The fastest profile over `length` from `v0` to `v1` within `v_max`
    /// and `accel`. `v0`, `v1` must be reachable from each other (the passes
    /// guarantee it); a small infeasibility from rounding is absorbed by the
    /// ramps (peak = max(v0, v1)).
    pub fn new(length: f64, v0: f64, v1: f64, v_max: f64, accel: f64) -> Self {
        let l = length.max(0.0);
        // Infeasible by rounding only (the passes guarantee reach): use the
        // acceleration that makes it exact (a hair above the limit).
        let need = (v0 * v0 - v1 * v1).abs() / (2.0 * l.max(EPS));
        let a = accel.max(need).max(EPS);
        let vmax = v_max.max(v0).max(v1);
        let vp = ((2.0 * a * l + v0 * v0 + v1 * v1) / 2.0)
            .sqrt()
            .min(vmax)
            .max(v0)
            .max(v1);
        let d1 = (vp * vp - v0 * v0) / (2.0 * a);
        let d3 = (vp * vp - v1 * v1) / (2.0 * a);
        let dc = (l - d1 - d3).max(0.0);
        let (t1, t3) = ((vp - v0) / a, (vp - v1) / a);
        let tc = if vp > EPS { dc / vp } else { 0.0 };
        Self {
            v0,
            vp,
            v1,
            accel: a,
            t1,
            tc,
            t3,
            length: l,
        }
    }

    /// Total time, s.
    pub fn duration(&self) -> f64 {
        self.t1 + self.tc + self.t3
    }

    /// Distance after the accelerating phase.
    pub fn d1(&self) -> f64 {
        self.v0 * self.t1 + self.accel * self.t1 * self.t1 / 2.0
    }

    /// Distance at time `t` (0..=duration).
    pub fn s_at(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, self.duration());
        if t <= self.t1 {
            self.v0 * t + self.accel * t * t / 2.0
        } else if t <= self.t1 + self.tc {
            self.d1() + self.vp * (t - self.t1)
        } else {
            let u = t - self.t1 - self.tc;
            (self.d1() + self.vp * self.tc + self.vp * u - self.accel * u * u / 2.0)
                .min(self.length)
        }
    }

    /// Speed at time `t`.
    pub fn v_at(&self, t: f64) -> f64 {
        if t <= self.t1 {
            self.v0 + self.accel * t
        } else if t <= self.t1 + self.tc {
            self.vp
        } else {
            (self.vp - self.accel * (t - self.t1 - self.tc)).max(0.0)
        }
    }
}

/// A piece of the planned trajectory with a constant acceleration along a
/// straight line: pose(τ) = `origin + dir (s0 + v τ + a τ²/2)` for
/// τ in `[0, duration]`, starting at print time `t0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Print time at the start, s.
    pub t0: f64,
    /// Duration, s.
    pub duration: f64,
    /// Pose at path distance 0 of the move.
    pub origin: [f64; 4],
    /// Pose change per mm of path.
    pub dir: [f64; 4],
    /// Path distance at the start of the piece.
    pub s0: f64,
    /// Speed at the start.
    pub v: f64,
    /// Acceleration (signed).
    pub a: f64,
}

impl Piece {
    /// Pose at print time `t`.
    pub fn pose_at(&self, t: f64) -> [f64; 4] {
        let tau = t - self.t0;
        let s = self.s0 + self.v * tau + self.a * tau * tau / 2.0;
        [0, 1, 2, 3].map(|i| self.origin[i] + self.dir[i] * s)
    }

    /// Print time at the end.
    pub fn t1(&self) -> f64 {
        self.t0 + self.duration
    }
}

/// The pieces of one move with profile `tr` starting at print time `t0`
/// (empty phases left out; a dwell is one standing piece).
pub fn pieces(m: &MoveSpec, tr: &Trapezoid, t0: f64) -> Vec<Piece> {
    if let Kind::Dwell(secs) = m.kind {
        return vec![Piece {
            t0,
            duration: secs,
            origin: m.start,
            dir: [0.0; 4],
            s0: 0.0,
            v: 0.0,
            a: 0.0,
        }];
    }
    let mut out = Vec::with_capacity(3);
    let mut t = t0;
    let mut s = 0.0;
    for (dur, v, a) in [
        (tr.t1, tr.v0, tr.accel),
        (tr.tc, tr.vp, 0.0),
        (tr.t3, tr.vp, -tr.accel),
    ] {
        if dur > 0.0 {
            out.push(Piece {
                t0: t,
                duration: dur,
                origin: m.start,
                dir: m.dir,
                s0: s,
                v,
                a,
            });
            s += v * dur + a * dur * dur / 2.0;
            t += dur;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(a: [f64; 2], b: [f64; 2]) -> MoveSpec {
        MoveSpec::line(
            [a[0], a[1], 0.0, 0.0],
            [b[0], b[1], 0.0, 0.0],
            100.0,
            1000.0,
        )
        .unwrap()
    }

    #[test]
    fn square_corner_speed_matches_its_definition() {
        let c = Cornering::from_square_corner(5.0, 1000.0, 1.0);
        let a = mv([0.0, 0.0], [10.0, 0.0]);
        let b = mv([10.0, 0.0], [10.0, 10.0]);
        let v = junction_speed(&a, &b, &c);
        assert!((v - 5.0).abs() < 1e-9, "{v}");
        // Straight on: the cruise limit; reversal: stop.
        let s = mv([10.0, 0.0], [20.0, 0.0]);
        assert!((junction_speed(&a, &s, &c) - 100.0).abs() < 1e-9);
        let r = mv([10.0, 0.0], [0.0, 0.0]);
        assert_eq!(junction_speed(&a, &r, &c), 0.0);
        // Shallow 1° corner: much faster than a square one.
        let t = 1f64.to_radians();
        let sh = mv([10.0, 0.0], [10.0 + 10.0 * t.cos(), 10.0 * t.sin()]);
        let vs = junction_speed(&a, &sh, &c);
        assert!(vs > 50.0 && vs <= 100.0, "{vs}");
    }

    #[test]
    fn trapezoid_covers_the_length() {
        for (l, v0, v1) in [
            (10.0, 0.0, 0.0),
            (10.0, 50.0, 20.0),
            (0.05, 30.0, 30.0),
            (1.0, 0.0, 44.0),
            (100.0, 100.0, 100.0),
        ] {
            let t = Trapezoid::new(l, v0, v1, 100.0, 1000.0);
            assert!(
                (t.s_at(t.duration()) - l).abs() < 1e-9,
                "{l} {v0} {v1}: {t:?}"
            );
            assert!(t.vp <= 100.0 + 1e-9);
        }
    }

    #[test]
    fn passes_end_at_rest_and_respect_reach() {
        let c = Cornering::from_square_corner(5.0, 1000.0, 1.0);
        let pts = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.5, 0.2],
            [11.0, 0.5],
            [20.0, 9.0],
        ];
        let mut ms: Vec<MoveSpec> = pts.windows(2).map(|w| mv(w[0], w[1])).collect();
        for i in 1..ms.len() {
            let vj = junction_speed(&ms[i - 1], &ms[i], &c);
            ms[i].v_junction = vj;
        }
        let sp = plan(&ms, 0.0);
        assert_eq!(sp.last().unwrap().exit, 0.0);
        for (m, s) in ms.iter().zip(&sp) {
            let reach = (s.entry.powi(2) - s.exit.powi(2)).abs();
            assert!(reach <= 2.0 * m.accel * m.length + 1e-9);
        }
    }
}
