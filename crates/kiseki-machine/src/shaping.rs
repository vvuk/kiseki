// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Input shaping and pressure advance: the trajectory transform between
//! velocity planning and segment generation (pure; no I/O). See
//! `docs/host-architecture.md`, "Input shaping and pressure advance".
//!
//! # Model
//!
//! Both features are finite sums of time-shifted copies of the planned
//! trajectory, per pose coordinate:
//!
//! * **Input shaping** (Singer and Seering 1990): `x_s(t) = Σ A_i x(t - t_i)`
//!   with `Σ A_i = 1`, per axis X and Y ([`impulses`]).
//! * **Pressure advance** (the linear model: the extruder leads the nominal
//!   filament position by `K` times the filament speed), with the speed
//!   averaged over a window `w`. The average of `de/dt` over
//!   `[t - w/2, t + w/2]` is exactly `(e(t + w/2) - e(t - w/2)) / w`, so
//!   `e_pa(t) = e(t) + (K/w) (e(t + w/2) - e(t - w/2))`: three impulses
//!   `+K/w, 1, -K/w` at `-w/2, 0, +w/2`, summing to 1.
//!
//! A sum of shifted piecewise quadratics is piecewise quadratic, so for the
//! linear kinematics every motor's shaped position is **exactly** a
//! quadratic in the sample index between two *breakpoints* (a planned
//! piece boundary shifted by one impulse time). [`emit`] gives each such
//! interval to the motor's segment generator as one quadratic; anchoring,
//! merging within the merge tolerance, corner handling and the wire limits
//! are the generator's as before (`crate::trajectory`). Nothing on the wire
//! or in the evaluator changes.
//!
//! # Time alignment
//!
//! Every coordinate's impulse set is shifted so that its centre (a
//! shaper's amplitude-weighted mean time; the unit impulse of the advance
//! set) is at the same *common delay* `D` ([`Taps::delay`]) and no
//! impulse is in the future: X, Y, Z and E stay in step with each other
//! (the shaped toolhead follows the planned path `D` late, the extrusion
//! with it), and the transform only needs motion that is already
//! committed. The whole machine simply runs `D` behind print time; a run
//! ends [`Taps::span`] after its planned end, at rest exactly on the
//! planned end (the amplitudes sum to 1).
//!
//! # What is advanced
//!
//! Pressure advance applies to filament fed during moves with X/Y/Z motion
//! (`dir[3] > 0`, not extrude-only). Retractions, unretractions and other
//! extrude-only moves are not advanced: the planned E coordinate is split
//! into an advanced channel and a plain one (channels 4 and 3 of
//! [`CHANNELS`]) that add up on the extruder motor.

use crate::lookahead::{Kind, MoveSpec, Piece};
use crate::trajectory::{DeviceGen, GenError, MotorMap, Quad, SampleGrid};
use kiseki_config::{PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_motion_eval::RawPosition;
use std::collections::VecDeque;
use std::f64::consts::PI;

/// Trajectory channels: x, y, z, plain filament, advanced filament.
pub const CHANNELS: usize = 5;

/// The impulses `(amplitude, time s)` of a shaper, first at time 0,
/// amplitudes summing to 1.
///
/// **Derivation** (Singer and Seering 1990, "Preshaping command inputs to
/// reduce system vibration", ASME J. Dyn. Sys. Meas. Control 112(1)): a
/// second-order mode with natural frequency `ω_n` and damping ratio `ζ`
/// (damped frequency `ω_d = ω_n √(1-ζ²)`) answers an impulse `A_i` at
/// `t_i` with `A_i e^{-ζ ω_n (t - t_i)} sin(ω_d (t - t_i))`. After the
/// last impulse the sum has amplitude proportional to
/// `|Σ A_i e^{ζ ω_n t_i} e^{j ω_d t_i}|` ([`residual`]); a shaper makes it
/// zero. With impulses evenly spaced by the phase `θ = ω_d Δ` and
/// `A_i = b_i K^i`, `K = e^{-ζ ω_n Δ} = e^{-ζ θ / √(1-ζ²)}`, the condition
/// is `Σ b_i e^{j i θ} = 0`:
///
/// * two impulses: `1 + b_1 e^{jθ} = 0` needs `θ = π`, `b = (1, 1)`: **ZV**
///   (half a damped period apart, amplitudes `1, K` over `1 + K`);
/// * three impulses: `1 + b_1 e^{jθ} + b_2 e^{2jθ} = 0` with real `b` gives
///   `b = (1, -2 cos θ, 1)` for any `θ`. `θ = π`: `(1, 2, 1)`, **ZVD**
///   (the derivative with respect to frequency is zero too: a double
///   root). `θ = 3π/4`: `(1, √2, 1)`, **MZV**: three impulses 3/8 of a
///   damped period apart, 25 % shorter than ZVD and less sensitive to a
///   frequency error than ZV.
pub fn impulses(s: &ShaperConfig) -> Vec<(f64, f64)> {
    let z = s.damping.clamp(0.0, 0.99);
    let root = (1.0 - z * z).sqrt();
    let td = 1.0 / (s.frequency.max(1e-3) * root);
    let (theta, b): (f64, Vec<f64>) = match s.kind {
        ShaperKind::Zv => (PI, vec![1.0, 1.0]),
        ShaperKind::Zvd => (PI, vec![1.0, 2.0, 1.0]),
        ShaperKind::Mzv => {
            let t = 0.75 * PI;
            (t, vec![1.0, -2.0 * t.cos(), 1.0])
        }
    };
    let k = (-z * theta / root).exp();
    let dt = theta / (2.0 * PI) * td;
    let raw: Vec<f64> = b
        .iter()
        .enumerate()
        .map(|(i, b)| b * k.powi(i as i32))
        .collect();
    let sum: f64 = raw.iter().sum();
    raw.iter()
        .enumerate()
        .map(|(i, a)| (a / sum, i as f64 * dt))
        .collect()
}

/// Residual vibration of a mode (`frequency` Hz, damping ratio `zeta`)
/// after the impulse sequence `imp`, relative to one unit impulse
/// (Singer and Seering's percentage vibration): 0 is cancelled, 1 is
/// unshaped.
pub fn residual(imp: &[(f64, f64)], frequency: f64, zeta: f64) -> f64 {
    let wn = 2.0 * PI * frequency;
    let wd = wn * (1.0 - zeta * zeta).sqrt();
    let tn = imp.iter().map(|i| i.1).fold(0.0, f64::max);
    let (mut c, mut s) = (0.0, 0.0);
    for (a, t) in imp {
        let g = a * (zeta * wn * t).exp();
        c += g * (wd * t).cos();
        s += g * (wd * t).sin();
    }
    (-zeta * wn * tn).exp() * (c * c + s * s).sqrt()
}

/// The shaping settings in force (from the config, changed at run time by
/// `Machine::set_input_shaper` / `Machine::set_pressure_advance`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Shaping {
    /// X shaper.
    pub x: Option<ShaperConfig>,
    /// Y shaper.
    pub y: Option<ShaperConfig>,
    /// Pressure advance, s (0: off).
    pub advance: f64,
    /// Pressure advance smoothing window, s.
    pub smooth_time: f64,
}

impl Shaping {
    /// The config's settings, with the pressure advance of the active
    /// toolhead `active`'s extruder (off without one).
    pub fn new(cfg: &PrinterConfig, active: Option<&kiseki_config::ToolheadConfig>) -> Self {
        let x = active.and_then(|t| t.extruder.as_ref());
        Self {
            x: cfg.axes.first().and_then(|a| a.input_shaper),
            y: cfg.axes.get(1).and_then(|a| a.input_shaper),
            advance: x.map_or(0.0, |x| x.pressure_advance),
            smooth_time: x.map_or(kiseki_config::PRESSURE_ADVANCE_SMOOTH_DEFAULT, |x| {
                x.pressure_advance_smooth_time
            }),
        }
    }

    /// Pressure advance is on.
    pub fn advancing(&self) -> bool {
        self.advance > 0.0 && self.smooth_time > 0.0
    }

    /// Anything is on (off: the planner's pieces go to the segment
    /// generators untouched).
    pub fn active(&self) -> bool {
        self.x.is_some() || self.y.is_some() || self.advancing()
    }

    /// `K / w`: the amplitude of the advance impulses, and the factor by
    /// which a step of the filament speed is multiplied in the advance
    /// term (0 when off).
    pub fn advance_gain(&self) -> f64 {
        if self.advancing() {
            self.advance / self.smooth_time
        } else {
            0.0
        }
    }

    /// The advance key `(K/w, w/2)` of this setting; `(0, 0)` when off.
    pub fn advance_key(&self) -> (f64, f64) {
        advance_key(self.advance, self.smooth_time)
    }

    /// Whether a change from `self` to `next` can take effect at a move
    /// boundary inside a run (bean ksk-9ubx): only the advance changes,
    /// a transform stage is running (`self` is active), and the new
    /// advance window fits the stage's common delay `D`, which a run keeps
    /// from its start.
    pub fn live_change(&self, next: &Shaping) -> bool {
        if self.x != next.x || self.y != next.y {
            return false;
        }
        let Some(t) = self.taps() else {
            return false;
        };
        let (g, h) = next.advance_key();
        g == 0.0 || h <= t.delay + 1e-12
    }

    /// The impulse sets per channel, aligned; `None` when nothing is on.
    pub fn taps(&self) -> Option<Taps> {
        if !self.active() {
            return None;
        }
        // Per channel: (amplitude, time relative to its mean).
        let centred = |s: &Option<ShaperConfig>| -> Vec<(f64, f64)> {
            match s {
                Some(s) => {
                    let imp = impulses(s);
                    let mean: f64 = imp.iter().map(|(a, t)| a * t).sum();
                    imp.iter().map(|(a, t)| (*a, t - mean)).collect()
                }
                None => vec![(1.0, 0.0)],
            }
        };
        let g = self.advance_gain();
        let h = self.smooth_time / 2.0;
        let adv = if g > 0.0 {
            vec![(g, -h), (1.0, 0.0), (-g, h)]
        } else {
            vec![(1.0, 0.0)]
        };
        let mut chan = [
            centred(&self.x),
            centred(&self.y),
            vec![(1.0, 0.0)],
            vec![(1.0, 0.0)],
            adv,
        ];
        let delay = chan
            .iter()
            .flatten()
            .map(|(_, t)| -t)
            .fold(0.0f64, f64::max);
        let mut span = 0.0f64;
        for c in &mut chan {
            for (_, t) in c.iter_mut() {
                *t += delay;
                span = span.max(*t);
            }
        }
        Some(Taps { chan, delay, span })
    }
}

/// The advance key `(K/w, w/2)` of advance `k` with smooth time `w`;
/// `(0, 0)` when off.
pub fn advance_key(k: f64, w: f64) -> (f64, f64) {
    if k > 0.0 && w > 0.0 {
        (k / w, w / 2.0)
    } else {
        (0.0, 0.0)
    }
}

/// The advance impulse set with key `(g, h)` centred at delay `d`.
fn advance_set((g, h): (f64, f64), d: f64) -> Vec<(f64, f64)> {
    if g > 0.0 {
        vec![(g, (d - h).max(0.0)), (1.0, d), (-g, d + h)]
    } else {
        vec![(1.0, d)]
    }
}

/// Aligned impulse sets (see the module docs, "Time alignment").
#[derive(Debug, Clone, PartialEq)]
pub struct Taps {
    /// Per channel: (amplitude, delay s >= 0).
    pub chan: [Vec<(f64, f64)>; CHANNELS],
    /// The common delay `D`, s.
    pub delay: f64,
    /// The largest delay, s: how long after its planned end a run ends.
    pub span: f64,
}

/// A planned piece in channel coordinates.
#[derive(Debug, Clone, Copy)]
struct HPiece {
    t0: f64,
    t1: f64,
    origin: [f64; CHANNELS],
    dir: [f64; CHANNELS],
    s0: f64,
    v: f64,
    a: f64,
}

impl HPiece {
    fn s(&self, t: f64) -> f64 {
        let x = t - self.t0;
        self.s0 + self.v * x + self.a * x * x / 2.0
    }
}

/// One impulse of one channel as a motor sees it.
#[derive(Debug, Clone, Copy)]
struct MotorTap {
    chan: usize,
    /// Microsteps per mm of the channel times the impulse amplitude.
    coef: f64,
    delay: f64,
    /// Advanced channel: the advance epoch the impulse belongs to (it sees
    /// only that epoch's filament, held at its ends outside it).
    ep: Option<usize>,
    /// Subtracted from the channel value (an epoch's start, except the
    /// first's; see [`Epoch`]).
    off: f64,
}

/// A stretch of a run under one pressure advance setting (bean
/// ksk-9ubx). The advanced filament `a(t)` is split at the epoch starts
/// `T_e` into pieces `a_e(t) = a(clamp(t, T_e, T_{e+1}))`; each is shaped
/// with its own impulse set (all centred at the run's common delay, each
/// summing to 1), and `Σ_e S_e[a_e] - Σ_{e>=1} a(T_e)` is the shaped
/// advanced filament. Every term is a sum of shifted continuous functions,
/// so the result is continuous; with one epoch it is the single-set
/// formula; after the last impulse of the last epoch it equals `a(t)`.
#[derive(Debug, Clone)]
struct Epoch {
    /// Start, print time s (the first piece of the first move under the
    /// setting; minus infinity for the first epoch).
    t0: f64,
    /// Advanced filament at the start, mm.
    a0: f64,
    /// `(K/w, w/2)`.
    key: (f64, f64),
    /// Impulses (amplitude, delay).
    set: Vec<(f64, f64)>,
}

/// The transform stage of one run: the planned pieces still needed (the
/// last [`Taps::span`] of committed motion) and the shaped trajectory
/// they define.
#[derive(Debug, Clone)]
pub struct Stage {
    taps: Taps,
    hist: VecDeque<HPiece>,
    /// Channel pose before the first kept piece.
    before: [f64; CHANNELS],
    /// Channel pose after the last piece.
    after: [f64; CHANNELS],
    /// Advanced filament so far, mm.
    adv: f64,
    /// Planned end, print time s.
    end: f64,
    started: bool,
    /// Advance epochs still needed, oldest first (at least one).
    epochs: Vec<Epoch>,
}

impl Stage {
    /// A stage for a run that starts at rest.
    pub fn new(shaping: &Shaping) -> Option<Self> {
        let taps = shaping.taps()?;
        let epochs = vec![Epoch {
            t0: f64::NEG_INFINITY,
            a0: 0.0,
            key: shaping.advance_key(),
            set: taps.chan[4].clone(),
        }];
        Some(Self {
            taps,
            hist: VecDeque::new(),
            before: [0.0; CHANNELS],
            after: [0.0; CHANNELS],
            adv: 0.0,
            end: 0.0,
            started: false,
            epochs,
        })
    }

    /// The impulse sets.
    pub fn taps(&self) -> &Taps {
        &self.taps
    }

    /// Print time at the end of the planned motion given so far.
    pub fn end(&self) -> f64 {
        self.end
    }

    /// Whether `m`'s filament is advanced (see the module docs), under
    /// the advance it was queued with.
    pub fn advanced(m: &MoveSpec) -> bool {
        advance_key(m.advance.0, m.advance.1).0 > 0.0
            && m.kind == Kind::Move
            && !m.extrude_only()
            && m.dir[3] > 0.0
    }

    /// Start a new advance epoch at print time `t0` when `m` was queued
    /// under another advance than the last epoch's.
    fn epoch_for(&mut self, m: &MoveSpec, t0: f64) {
        let key = advance_key(m.advance.0, m.advance.1);
        let d = self.taps.delay;
        let Some(last) = self.epochs.last_mut() else {
            return;
        };
        if last.key == key {
            return;
        }
        let set = advance_set(key, d);
        self.taps.span = self.taps.span.max(d + key.1);
        if !self.started {
            // Nothing given yet: the run starts under this setting.
            last.key = key;
            last.set = set;
            return;
        }
        self.epochs.push(Epoch {
            t0,
            a0: self.adv,
            key,
            set,
        });
    }

    /// Append the pieces of the next committed move (contiguous in time).
    pub fn push_move(&mut self, m: &MoveSpec, pieces: &[Piece]) {
        if let Some(p) = pieces.first() {
            self.epoch_for(m, p.t0);
        }
        let adv = Self::advanced(m);
        let e0 = m.start[3];
        let origin = [m.start[0], m.start[1], m.start[2], e0 - self.adv, self.adv];
        if !self.started {
            self.started = true;
            self.before = origin;
            self.after = origin;
        }
        for p in pieces {
            let (dp, da) = if adv {
                (0.0, p.dir[3])
            } else {
                (p.dir[3], 0.0)
            };
            let h = HPiece {
                t0: p.t0,
                t1: p.t1(),
                origin,
                dir: [p.dir[0], p.dir[1], p.dir[2], dp, da],
                s0: p.s0,
                v: p.v,
                a: p.a,
            };
            self.end = h.t1;
            let s1 = h.s(h.t1);
            self.after = [0, 1, 2, 3, 4].map(|c| h.origin[c] + h.dir[c] * s1);
            self.hist.push_back(h);
        }
        if adv {
            self.adv += m.end[3] - e0;
        }
        // The move's own end is the pose from here on (the pieces end on
        // it up to rounding).
        self.after = [m.end[0], m.end[1], m.end[2], m.end[3] - self.adv, self.adv];
    }

    /// Forget pieces that ended before print time `t`, and advance epochs
    /// no impulse sees any more.
    pub fn trim(&mut self, t: f64) {
        while self.epochs.len() > 1 && self.epochs[1].t0 + self.taps.span < t {
            self.epochs.remove(0);
        }
        while self.hist.len() > 1 && self.hist.front().is_some_and(|p| p.t1 < t) {
            if let Some(p) = self.hist.pop_front() {
                let s1 = p.s(p.t1);
                self.before = [0, 1, 2, 3, 4].map(|c| p.origin[c] + p.dir[c] * s1);
            }
        }
    }

    /// Channel `c` around print time `probe` as `v0 + v1 x + v2 x²` for
    /// the time `tr + x` (valid inside the piece that holds `probe`).
    fn chan_poly(&self, c: usize, tr: f64, probe: f64) -> [f64; 3] {
        let i = self.hist.partition_point(|p| p.t1 <= probe);
        match self.hist.get(i) {
            None => [self.after[c], 0.0, 0.0],
            // Before the first kept piece: the pose the run (or the kept
            // history) starts from.
            Some(p) if probe < p.t0 && i == 0 => [self.before[c], 0.0, 0.0],
            // In a rounding gap between two pieces (their times are sums
            // associated differently): the pose at the start of the later
            // one, where the earlier one ends.
            Some(p) if probe < p.t0 => [p.origin[c] + p.dir[c] * p.s0, 0.0, 0.0],
            Some(p) => {
                let d = tr - p.t0;
                let g = p.dir[c];
                [
                    p.origin[c] + g * (p.s0 + p.v * d + p.a * d * d / 2.0),
                    g * (p.v + p.a * d),
                    g * p.a / 2.0,
                ]
            }
        }
    }

    /// Tap `t`'s channel value around `probe` (shifted by its delay) as a
    /// polynomial in the time since `tr`, less its offset.
    fn tap_poly(&self, t: &MotorTap, tr: f64, probe: f64) -> [f64; 3] {
        let (tr, probe) = (tr - t.delay, probe - t.delay);
        let mut p = match t.ep {
            Some(e) => {
                let next = self.epochs.get(e + 1);
                match self.epochs.get(e) {
                    Some(ep) if probe < ep.t0 => [ep.a0, 0.0, 0.0],
                    _ => match next {
                        Some(n) if probe >= n.t0 => [n.a0, 0.0, 0.0],
                        _ => self.chan_poly(t.chan, tr, probe),
                    },
                }
            }
            None => self.chan_poly(t.chan, tr, probe),
        };
        p[0] -= t.off;
        p
    }

    /// The impulses of every channel with factors `k` (per channel; the
    /// advanced channel uses `k[3]` like the plain one).
    fn taps_with(&self, k: [f64; 4]) -> Vec<MotorTap> {
        let mut out = Vec::new();
        for (c, kc) in k.iter().enumerate() {
            if *kc == 0.0 {
                continue;
            }
            for (a, d) in &self.taps.chan[c] {
                out.push(MotorTap {
                    chan: c,
                    coef: kc * a,
                    delay: *d,
                    ep: None,
                    off: 0.0,
                });
            }
        }
        if k[3] != 0.0 {
            for (e, ep) in self.epochs.iter().enumerate() {
                for (a, d) in &ep.set {
                    out.push(MotorTap {
                        chan: 4,
                        coef: k[3] * a,
                        delay: *d,
                        ep: Some(e),
                        off: if e == 0 { 0.0 } else { ep.a0 },
                    });
                }
            }
        }
        out
    }

    /// The shaped channel pose at print time `t` (x, y, z, plain and
    /// advanced filament; the extruder is the sum of the last two).
    pub fn pose_at(&self, t: f64) -> [f64; CHANNELS] {
        let mut out = [0.0; CHANNELS];
        for tap in self.taps_with([1.0; 4]) {
            out[tap.chan] += tap.coef * self.tap_poly(&tap, t, t)[0];
        }
        out
    }

    /// The planned (unshaped) channel pose at print time `t`.
    pub fn planned_at(&self, t: f64) -> [f64; CHANNELS] {
        [0, 1, 2, 3, 4].map(|c| self.chan_poly(c, t, t)[0])
    }

    fn motor_taps(&self, map: &MotorMap) -> Vec<MotorTap> {
        self.taps_with(map.c)
    }

    /// The times in `(lo, hi)` at which a motor's shaped trajectory
    /// changes its quadratic, ascending.
    fn breakpoints(&self, taps: &[MotorTap], lo: f64, hi: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut delays: Vec<f64> = taps.iter().map(|t| t.delay).collect();
        delays.sort_by(f64::total_cmp);
        delays.dedup();
        for d in delays {
            let i = self.hist.partition_point(|p| p.t0 + d <= lo);
            for p in self.hist.iter().skip(i) {
                let b = p.t0 + d;
                if b >= hi {
                    break;
                }
                out.push(b);
            }
            let b = self.end + d;
            if b > lo && b < hi {
                out.push(b);
            }
        }
        out.sort_by(f64::total_cmp);
        out.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
        out
    }

    /// A motor's shaped position (µsteps) around `probe` as a polynomial
    /// in the time since `tr`.
    fn motor_poly(&self, map: &MotorMap, taps: &[MotorTap], tr: f64, probe: f64) -> [f64; 3] {
        let mut out = [map.base, 0.0, 0.0];
        for t in taps {
            let p = self.tap_poly(t, tr, probe);
            out[0] += t.coef * p[0];
            out[1] += t.coef * p[1];
            out[2] += t.coef * p[2];
        }
        out
    }

    /// A motor's shaped ideal position (µsteps) at print time `t`, and its
    /// speed there (µsteps/s).
    pub fn motor_line(&self, map: &MotorMap, t: f64) -> (f64, f64) {
        let p = self.motor_poly(map, &self.motor_taps(map), t, t);
        (p[0], p[1])
    }

    /// A motor's shaped ideal position (µsteps) at print time `t`.
    pub fn motor_at(&self, map: &MotorMap, t: f64) -> f64 {
        let taps = self.motor_taps(map);
        self.motor_poly(map, &taps, t, t)[0]
    }
}

/// Give every motor of a device the shaped trajectory up to print time
/// `to` (at most the stage's planned end; that end plus [`Taps::span`]
/// with `rest_targets`, which closes every motor at rest on its target).
/// Returns the samples given.
pub fn emit(
    stage: &Stage,
    tg: &mut DeviceGen,
    grid: &SampleGrid,
    to: f64,
    rest_targets: Option<&[RawPosition]>,
) -> Result<u64, GenError> {
    let ka = tg.next_k;
    let mut kb = grid.first_at_or_after(to, ka);
    if rest_targets.is_some() {
        kb = kb.max(ka + 1);
    }
    if kb == ka {
        return Ok(0);
    }
    let lo = grid.t(ka);
    let period = grid.period;
    for (_, m) in &mut tg.motors {
        let map = m.map;
        let taps = stage.motor_taps(&map);
        let bps = stage.breakpoints(&taps, lo, to);
        let n = bps.len();
        let mut k = ka;
        for j in 0..=n {
            let last = j == n;
            let mut ke = match bps.get(j) {
                Some(w) => grid.first_at_or_after(*w, k).min(kb),
                None => kb,
            };
            if rest_targets.is_some() && !last {
                // The closing segment needs a sample.
                ke = ke.min(kb - 1);
            }
            if ke <= k {
                continue;
            }
            // Every sample of the interval lies in one quadratic: take it
            // at the middle of the samples.
            let tr = grid.t(k);
            let probe = (tr + grid.t(ke - 1)) / 2.0;
            let c = stage.motor_poly(&map, &taps, tr, probe);
            let quad = |kk| {
                let x = grid.t(kk) - tr;
                Quad {
                    k0: kk,
                    a0: c[0] + c[1] * x + c[2] * x * x,
                    a1: (c[1] + 2.0 * c[2] * x) * period,
                    a2: c[2] * period * period,
                    a3: 0.0,
                }
            };
            if last && rest_targets.is_some() {
                m.add_closing(k, ke, grid, quad)?;
            } else {
                m.add_interval(k, ke, grid, quad)?;
            }
            k = ke;
        }
    }
    match rest_targets {
        Some(t) => tg.close_rest(kb, grid, t)?,
        None => tg.next_k = kb,
    }
    Ok(tg.next_k - ka)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shaper(kind: ShaperKind, f: f64, z: f64) -> ShaperConfig {
        ShaperConfig {
            kind,
            frequency: f,
            damping: z,
        }
    }

    #[test]
    fn every_shaper_cancels_its_mode_and_sums_to_one() {
        for (kind, _) in ShaperKind::ALL {
            for (f, z) in [(40.0, 0.1), (25.0, 0.0), (90.0, 0.3)] {
                let imp = impulses(&shaper(kind, f, z));
                let sum: f64 = imp.iter().map(|i| i.0).sum();
                assert!((sum - 1.0).abs() < 1e-12, "{kind:?} sum {sum}");
                assert!(imp.iter().all(|i| i.0 > 0.0 && i.1 >= 0.0));
                let r = residual(&imp, f, z);
                assert!(r < 1e-12, "{kind:?} {f} Hz zeta {z}: residual {r}");
            }
        }
        // Unshaped: one impulse, residual 1.
        assert!((residual(&[(1.0, 0.0)], 40.0, 0.1) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn shaper_lengths_and_robustness_are_as_derived() {
        let (f, z) = (40.0, 0.0);
        let td = 1.0 / f;
        let len = |k| impulses(&shaper(k, f, z)).last().map_or(0.0, |i| i.1);
        assert!((len(ShaperKind::Zv) - td / 2.0).abs() < 1e-12);
        assert!((len(ShaperKind::Mzv) - td * 0.75).abs() < 1e-12);
        assert!((len(ShaperKind::Zvd) - td).abs() < 1e-12);
        // 10 % frequency error: ZVD < MZV < ZV.
        let off = |k| residual(&impulses(&shaper(k, f, z)), f * 1.1, z);
        let (zv, mzv, zvd) = (
            off(ShaperKind::Zv),
            off(ShaperKind::Mzv),
            off(ShaperKind::Zvd),
        );
        assert!(zvd < mzv && mzv < zv, "{zv} {mzv} {zvd}");
        assert!(zv < 0.2 && zvd < 0.03, "{zv} {zvd}");
    }

    /// A probe in a rounding gap between two pieces reads the junction
    /// pose, not the pose the kept history starts from (review finding 2).
    #[test]
    fn a_gap_between_pieces_reads_the_junction() {
        let sh = Shaping {
            x: Some(shaper(ShaperKind::Zv, 40.0, 0.0)),
            ..Shaping::default()
        };
        let mut st = Stage::new(&sh).unwrap();
        let a = MoveSpec::line([0.0; 4], [10.0, 0.0, 0.0, 0.0], 10.0, 100.0).unwrap();
        let b = MoveSpec::line(a.end, [10.0, 5.0, 0.0, 0.0], 10.0, 100.0).unwrap();
        let piece = |m: &MoveSpec, t0: f64| Piece {
            t0,
            duration: 1.0,
            origin: m.start,
            dir: m.dir,
            s0: 0.0,
            v: m.length,
            a: 0.0,
        };
        st.push_move(&a, &[piece(&a, 0.0)]);
        // The second move starts a hair after the first ends.
        let gap = 1e-9;
        st.push_move(&b, &[piece(&b, 1.0 + gap)]);
        let p = st.planned_at(1.0 + gap / 2.0);
        assert!((p[0] - 10.0).abs() < 1e-12 && p[1].abs() < 1e-12, "{p:?}");
        // Before everything: the start.
        assert_eq!(st.planned_at(-1.0)[0], 0.0);
    }

    /// Moves queued under different advance settings: the shaped extruder
    /// position is continuous across every change, leads by the move's
    /// own `K` times the filament speed once the window has passed the
    /// change, and ends on the planned position (bean ksk-9ubx).
    #[test]
    fn advance_epochs_are_continuous_and_end_on_the_plan() {
        let w = 0.04;
        let sh = Shaping {
            advance: 0.04,
            smooth_time: w,
            ..Shaping::default()
        };
        let mut st = Stage::new(&sh).unwrap();
        // Filament 1 mm per mm of path at 10 mm/s; each move 1 s.
        let ks = [0.04, 0.08, 0.0, 0.02, 0.06];
        let mut from = [0.0; 4];
        for (i, k) in ks.iter().enumerate() {
            let to = [from[0] + 10.0, 0.0, 0.0, from[3] + 10.0];
            let mut m = MoveSpec::line(from, to, 10.0, 100.0).unwrap();
            m.advance = (*k, if i == 4 { 0.02 } else { w });
            let p = Piece {
                t0: i as f64,
                duration: 1.0,
                origin: m.start,
                dir: m.dir,
                s0: 0.0,
                v: m.length,
                a: 0.0,
            };
            st.push_move(&m, &[p]);
            from = to;
        }
        let mut trimmed = st.clone();
        trimmed.trim(trimmed.end() - trimmed.taps().span - 0.05);
        let d = st.taps().delay;
        let e = |t: f64| {
            let p = st.pose_at(t);
            p[3] + p[4]
        };
        let dt = 1e-5;
        let n = ((ks.len() as f64 + 0.2) / dt) as usize;
        let mut worst = 0.0f64;
        let mut prev = e(-0.1);
        for j in 1..=n {
            let x = e(-0.1 + j as f64 * dt);
            worst = worst.max((x - prev).abs());
            prev = x;
        }
        // At 10 mm/s with a gain of at most 2 per side: < 50 mm/s.
        assert!(worst < 50.0 * dt, "step {worst}");
        for (i, k) in ks.iter().enumerate() {
            // Mid-move: the lead is K v.
            let t = i as f64 + 0.5 + d;
            let lead = e(t) - st.planned_at(t - d)[3] - st.planned_at(t - d)[4];
            assert!((lead - k * 10.0).abs() < 1e-9, "move {i}: {lead}");
        }
        let end = ks.len() as f64 + st.taps().span + 0.01;
        assert!((e(end) - 50.0).abs() < 1e-9, "{}", e(end));
        // Trimmed to what the last move still needs: the same trajectory.
        for j in 0..200 {
            let t = ks.len() as f64 - 0.9 + j as f64 * 0.005;
            let (a, b) = (st.pose_at(t), trimmed.pose_at(t));
            assert!((a[3] + a[4] - b[3] - b[4]).abs() < 1e-9, "{t}: {a:?} {b:?}");
        }
    }

    #[test]
    fn taps_share_one_mean_delay() {
        let s = Shaping {
            x: Some(shaper(ShaperKind::Mzv, 40.0, 0.1)),
            y: Some(shaper(ShaperKind::Zv, 30.0, 0.05)),
            advance: 0.04,
            smooth_time: 0.02,
        };
        let t = s.taps().unwrap();
        for (n, c) in t.chan.iter().enumerate() {
            let sum: f64 = c.iter().map(|i| i.0).sum();
            let mean: f64 = c.iter().map(|i| i.0 * i.1).sum();
            assert!((sum - 1.0).abs() < 1e-12);
            // The advanced channel leads the others by the advance.
            let want = if n == 4 { t.delay - 0.04 } else { t.delay };
            assert!((mean - want).abs() < 1e-12, "{n}: {mean} vs {want}");
            assert!(c.iter().all(|i| i.1 >= -1e-15 && i.1 <= t.span + 1e-15));
        }
        assert!(Shaping::default().taps().is_none());
    }
}
