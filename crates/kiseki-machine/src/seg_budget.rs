// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The queue-time segment budget: a token bucket per motor, charged in
//! queue order by the planner (`Inner::move_spec`, `Inner::queue_dwell`
//! callers) so that no span of `min_queue_time` holds more segment starts
//! of one motor than its device queue keeps filled
//! (`docs/host-architecture.md`, "Segment rate limits").
//!
//! Pure bookkeeping: what a move costs (its predicted segment count per
//! motor) and how long it lasts at least come from the caller.

use crate::lookahead::{EPS, MoveSpec};

/// How a move starts for one motor, the class its segment count is
/// predicted and learned in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegClass {
    /// The move does not turn the motor (not charged, nothing learned).
    None,
    /// The move starts from rest (its entry junction speed is zero: the
    /// first move, after a dwell, a reversal, an extrude-only move).
    FromRest,
    /// The motor's velocity steps at the entry corner by more than merging
    /// absorbs (a kink segment).
    Cornered,
    /// Neither: the motor's velocity is continuous enough to merge.
    Smooth,
}

/// Classes with a learned density: from rest, cornered, smooth.
pub(crate) const N_CLASSES: usize = 3;

/// Index of the all-moves density after the classes (every move that
/// turns the motor, whatever its class): what a smooth move costs below
/// full depth.
pub(crate) const ALL_MOVES: usize = N_CLASSES;

impl SegClass {
    /// Index into a motor's learned densities (`None` has none).
    pub(crate) fn index(self) -> Option<usize> {
        match self {
            SegClass::None => None,
            SegClass::FromRest => Some(0),
            SegClass::Cornered => Some(1),
            SegClass::Smooth => Some(2),
        }
    }

    fn code(self) -> u128 {
        self.index().map_or(0, |i| i as u128 + 1)
    }

    fn from_code(c: u128) -> Self {
        match c {
            0 => SegClass::None,
            1 => SegClass::FromRest,
            2 => SegClass::Cornered,
            _ => SegClass::Smooth,
        }
    }
}

/// Per motor [`SegClass`] of one move, four bits per motor. Motors from
/// [`SegClasses::MAX_MOTORS`] on have no bits: they read back as
/// `Cornered`, so they are predicted (when turned) and learned (at every
/// move) in that class alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SegClasses(u128);

impl SegClasses {
    /// Motors with a class of their own.
    pub(crate) const MAX_MOTORS: usize = 32;

    /// The class of motor `i`.
    pub(crate) fn get(self, i: usize) -> SegClass {
        if i >= Self::MAX_MOTORS {
            return SegClass::Cornered;
        }
        SegClass::from_code((self.0 >> (4 * i)) & 15)
    }

    /// The classes of a straight continuation of the move (a piece after
    /// the first): every turned motor smooth.
    pub(crate) fn continued(self) -> Self {
        let mut out = Self::default();
        for i in 0..Self::MAX_MOTORS {
            if self.get(i) != SegClass::None {
                out.set(i, SegClass::Smooth);
            }
        }
        out
    }

    /// Record motor `i`'s class.
    pub(crate) fn set(&mut self, i: usize, c: SegClass) {
        if i < Self::MAX_MOTORS {
            self.0 = (self.0 & !(15 << (4 * i))) | (c.code() << (4 * i));
        }
    }
}

/// Burst and rate of one motor's bucket: the device keeps `k` segments
/// queued (`QUEUE_FILL x depth`); `burst` of them may be spent at once and
/// the rest refills over `min_queue_time`, so `burst + rate x
/// min_queue_time = k`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BucketParams {
    /// Most tokens a motor holds, segments.
    pub burst: f64,
    /// Refill, segments per second.
    pub rate: f64,
    /// The device has the full queue depth
    /// ([`crate::queue::model::FULL_QUEUE_DEPTH`]): moves cost their learned
    /// counts. Below it a cornered move costs at least
    /// [`crate::queue::model::SHALLOW_CORNER_SEGMENTS`].
    pub full: bool,
}

impl BucketParams {
    /// The parameters for `k` kept segments and a guarantee of `tq` s with
    /// a burst of a quarter of `k` (`BURST_SHARE`, the full-depth case);
    /// `None` when the guarantee is off (`tq` 0) or the queue is empty.
    pub(crate) fn new(k: f64, tq: f64) -> Option<Self> {
        Self::with_burst(k, tq, crate::queue::model::BURST_SHARE * k, true)
    }

    /// The parameters of a device with queue `depth`: full depth as
    /// [`BucketParams::new`]; below it a burst of `SHALLOW_BURST` (at most
    /// a quarter of the kept queue), the rest to the rate.
    pub(crate) fn for_depth(depth: u16, tq: f64) -> Option<Self> {
        use crate::queue::model::*;
        let k = QUEUE_FILL * f64::from(depth);
        if depth >= FULL_QUEUE_DEPTH {
            Self::new(k, tq)
        } else {
            Self::with_burst(k, tq, SHALLOW_BURST.min(BURST_SHARE * k), false)
        }
    }

    fn with_burst(k: f64, tq: f64, burst: f64, full: bool) -> Option<Self> {
        if !(tq > 0.0 && k > 0.0) {
            return None;
        }
        Some(Self {
            burst,
            rate: (k - burst) / tq,
            full,
        })
    }
}

/// The bucket of every motor, in queue order.
#[derive(Debug, Clone, Default)]
pub(crate) struct SegBudget {
    /// Tokens per motor after the last charge (negative: the last move
    /// was slowed until its refill pays the debt). Missing entries are full.
    tokens: Vec<f64>,
    /// A lower bound of the duration of the last queued item, s: what the
    /// next item's refill is.
    prev_lb: f64,
    /// The last queued item (the next move's junction bound), `None` at
    /// rest with nothing queued.
    pub prev: Option<MoveSpec>,
}

impl SegBudget {
    /// Every bucket full, nothing queued before: motion starts from rest
    /// with the device queues empty.
    pub(crate) fn reset(&mut self) {
        self.tokens.clear();
        self.prev_lb = 0.0;
        self.prev = None;
    }

    /// Motor `i`'s tokens once the last item's duration bound has
    /// refilled them (capped at the burst).
    pub(crate) fn available(&self, i: usize, p: BucketParams) -> f64 {
        match self.tokens.get(i) {
            Some(t) => (t + p.rate * self.prev_lb).min(p.burst),
            None => p.burst,
        }
    }

    /// Queue one item of `n` motors: each motor `i` is refilled
    /// ([`SegBudget::available`]) and pays `cost(i)` (0 for motors it does
    /// not charge); `lb` is a lower bound of the item's duration (the next
    /// item's refill). Motors without bucket parameters keep no state.
    pub(crate) fn charge(
        &mut self,
        n: usize,
        params: impl Fn(usize) -> Option<BucketParams>,
        cost: impl Fn(usize) -> f64,
        lb: f64,
        item: MoveSpec,
    ) {
        let mut next = Vec::with_capacity(n);
        for i in 0..n {
            next.push(match params(i) {
                Some(p) => self.available(i, p) - cost(i),
                None => 0.0,
            });
        }
        self.tokens = next;
        self.prev_lb = lb.max(0.0);
        self.prev = Some(item);
    }
}

/// A lower bound of the time a move of `length` takes when it enters at
/// `v_entry` at most, cruises at `v_max` at most and accelerates at
/// `accel` at most: the time to cover the length accelerating from
/// `min(v_entry, v_max)`, capped at `v_max`. Any trapezoid the lookahead
/// can plan for the move is at least as long: its entry is at most the
/// junction limit, its speed never exceeds `v_max` and never grows faster
/// than `accel`, and a deceleration only takes longer. The result is
/// shortened by a relative 1e-9 for the rounding the trapezoid absorbs.
pub(crate) fn duration_lower_bound(length: f64, v_entry: f64, v_max: f64, accel: f64) -> f64 {
    if !(length > 0.0 && v_max > EPS) {
        return 0.0;
    }
    let v0 = v_entry.clamp(0.0, v_max);
    let t = if accel > EPS && accel.is_finite() {
        let d_acc = (v_max * v_max - v0 * v0) / (2.0 * accel);
        if length <= d_acc {
            ((v0 * v0 + 2.0 * accel * length).sqrt() - v0) / accel
        } else {
            (v_max - v0) / accel + (length - d_acc) / v_max
        }
    } else {
        length / v_max
    };
    (t * (1.0 - 1e-9)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lookahead::Trapezoid;

    /// Small deterministic generator (xorshift64*).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[test]
    fn classes_pack_four_bits_per_motor() {
        let mut c = SegClasses::default();
        assert_eq!(c.get(0), SegClass::None);
        c.set(0, SegClass::Smooth);
        c.set(5, SegClass::FromRest);
        c.set(31, SegClass::Cornered);
        c.set(5, SegClass::Cornered);
        assert_eq!(c.get(0), SegClass::Smooth);
        assert_eq!(c.continued().get(0), SegClass::Smooth);
        assert_eq!(c.continued().get(1), SegClass::None);
        assert_eq!(c.get(5), SegClass::Cornered);
        assert_eq!(c.get(31), SegClass::Cornered);
        assert_eq!(c.get(1), SegClass::None);
        assert_eq!(c.get(40), SegClass::Cornered);
    }

    #[test]
    fn params_fill_the_kept_queue_over_the_guarantee() {
        let p = BucketParams::new(38.4, 0.1).unwrap();
        assert!((p.burst - 9.6).abs() < 1e-12);
        assert!((p.burst + p.rate * 0.1 - 38.4).abs() < 1e-9);
        assert!(BucketParams::new(38.4, 0.0).is_none());
        let full = BucketParams::for_depth(127, 0.1).unwrap();
        assert!(full.full && (full.burst - 0.25 * 76.2).abs() < 1e-9);
        let shallow = BucketParams::for_depth(64, 0.1).unwrap();
        assert!(!shallow.full);
        assert!((shallow.burst - 5.0).abs() < 1e-12);
        assert!((shallow.rate - 334.0).abs() < 1e-9);
        let tiny = BucketParams::for_depth(8, 0.1).unwrap();
        assert!((tiny.burst - 0.25 * 4.8).abs() < 1e-12);
    }

    /// Over random sequences of items (a duration lower bound and a cost),
    /// each lasting at least what the bucket demands (`(cost - tokens) /
    /// rate`), the charged segments placed as a token bucket spends them
    /// (the available tokens at the item's start, then one per refilled
    /// token) never put more than `k = burst + rate x tq` into any span of
    /// `tq`.
    #[test]
    fn no_span_of_the_guarantee_holds_more_than_the_kept_queue() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let tq = 0.1;
        for case in 0..200 {
            let k = 10.0 + 120.0 * rng.next();
            let p = BucketParams::new(k, tq).unwrap();
            let mut b = SegBudget::default();
            // (time, mass) point masses and (t0, t1, rate) spreads.
            let mut points: Vec<(f64, f64)> = Vec::new();
            let mut spreads: Vec<(f64, f64, f64)> = Vec::new();
            let mut t = 0.0;
            let dummy = MoveSpec::dwell([0.0; 4], 0.0);
            for _ in 0..400 {
                let cost = match (rng.next() * 4.0) as u32 {
                    0 => 0.0,
                    1 => rng.next() * 1.5,
                    2 => 1.0 + rng.next() * 4.0,
                    _ => rng.next() * 0.4 * k,
                };
                let lb = match (rng.next() * 3.0) as u32 {
                    0 => 0.0,
                    1 => rng.next() * 0.003,
                    _ => rng.next() * 0.05,
                };
                let avail = b.available(0, p);
                let demanded = ((cost - avail) / p.rate).max(0.0);
                // The move is slowed to the demand (or lasts longer).
                let lb = lb.max(demanded);
                let real = lb * (1.0 + 0.5 * rng.next() * f64::from(u8::from(rng.next() < 0.3)));
                let instant = cost.min(avail.max(0.0));
                if instant > 0.0 {
                    points.push((t, instant));
                }
                if cost > instant + 1e-15 {
                    spreads.push((t, t + (cost - instant) / p.rate, p.rate));
                }
                b.charge(1, |_| Some(p), |_| cost, lb, dummy);
                t += real;
            }
            let mass = |x0: f64, x1: f64| -> f64 {
                let pm: f64 = points
                    .iter()
                    .filter(|(s, _)| *s >= x0 - 1e-12 && *s <= x1 + 1e-12)
                    .map(|(_, m)| m)
                    .sum();
                let sm: f64 = spreads
                    .iter()
                    .map(|(a, e, r)| (e.min(x1) - a.max(x0)).max(0.0) * r)
                    .sum();
                pm + sm
            };
            let mut starts: Vec<f64> = points.iter().map(|p| p.0).collect();
            starts.extend(spreads.iter().flat_map(|s| [s.0, s.1, s.0 - tq, s.1 - tq]));
            starts.extend(points.iter().map(|p| p.0 - tq));
            for x in starts {
                let m = mass(x, x + tq);
                assert!(
                    m <= k * (1.0 + 1e-9) + 1e-9,
                    "case {case}: {m} > {k} at {x}"
                );
            }
        }
    }

    /// The bound is never above a trapezoid the lookahead could plan: any
    /// entry up to the junction limit, any exit, cruise up to `v_max`.
    #[test]
    fn duration_bound_is_below_every_feasible_trapezoid() {
        let mut rng = Rng(42);
        for _ in 0..20_000 {
            let l = 10f64.powf(-3.0 + 4.0 * rng.next());
            let vmax = 1.0 + 999.0 * rng.next();
            let a = 100.0 + 50_000.0 * rng.next();
            let vj = vmax * 1.2 * rng.next();
            let v0 = (vj * rng.next()).min(vmax);
            let reach = (v0 * v0 + 2.0 * a * l).sqrt();
            let v1 = (reach.min(vmax) * rng.next()).max((v0 * v0 - 2.0 * a * l).max(0.0).sqrt());
            let tr = Trapezoid::new(l, v0, v1, vmax, a);
            let lb = duration_lower_bound(l, vj, vmax, a);
            assert!(
                lb <= tr.duration() * (1.0 + 1e-12),
                "{lb} > {}",
                tr.duration()
            );
        }
        // From rest, short of cruise: the triangle's accelerating half,
        // half the rest-to-rest time.
        let lb = duration_lower_bound(0.1, 0.0, 1000.0, 40_000.0);
        let tr = Trapezoid::new(0.1, 0.0, 0.0, 1000.0, 40_000.0);
        assert!((lb - (2.0 * 0.1 / 40_000.0f64).sqrt()).abs() < 1e-9);
        assert!(lb < tr.duration());
    }
}
