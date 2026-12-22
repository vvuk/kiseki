// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device clock estimation.
//!
//! Each `GetClock` exchange gives (host send time, device tick, host receive
//! time). We take the midpoint as the host time of the device reading,
//! extend the 32-bit tick to 64 bits, and fit `tick = offset + rate * t` by
//! least squares over the lowest-round-trip samples of a sliding window
//! (ksk-23tv): a reply that waited for the host's next USB poll (up to one
//! 1 ms frame) has a late midpoint, by half its extra round trip, so only
//! the fastest samples are fitted. The sample instants are dithered
//! ([`sample_dither`]) so a fixed sampling period cannot lock onto one phase
//! of that frame and hide the fast slot.

use kiseki_proto::{Tick, extend_tick};
use std::time::{Duration, Instant};

/// Exchanges [`ClockModel::recent_rtt`] takes its median over.
pub const RECENT_RTT_SAMPLES: usize = 5;

/// Extends wrapping 32-bit ticks to monotonic 64-bit ticks. Correct as long
/// as consecutive observations are less than 2^31 ticks apart.
#[derive(Debug, Clone, Copy, Default)]
pub struct TickExtender {
    last: Option<u64>,
}

impl TickExtender {
    /// Extend `t`.
    pub fn extend(&mut self, t: Tick) -> u64 {
        let v = match self.last {
            None => u64::from(t),
            Some(last) => extend_tick(t, last),
        };
        self.last = Some(v);
        v
    }
}

/// One clock exchange.
#[derive(Debug, Clone, Copy)]
pub struct ClockObs {
    /// Host time of the reading (midpoint), seconds since the model epoch.
    pub host_s: f64,
    /// Extended device tick.
    pub tick: u64,
    /// Round-trip time. On CAN the longest that it can have been with an
    /// answer of full length ([`Missing`]).
    pub rtt: Duration,
    /// How much of `rtt` was not measured but added for that.
    pub added: Duration,
    /// How far `host_s` can be off because of it, seconds. The round trip
    /// is then between `rtt - 4 doubt` and `rtt`.
    pub doubt: f64,
    /// Bytes of its tick on the wire, on CAN: 5, 4, or 3 for an answer that
    /// was a frame shorter. Elsewhere 5, which stands for full length.
    pub len: u8,
}

impl ClockObs {
    /// The round trip as it was measured.
    fn taken(&self) -> Duration {
        self.rtt.saturating_sub(self.added)
    }
}

/// What an answer on CAN lacks against one with a tick of full length, in
/// bit times: between `least` and `most`.
///
/// The tick travels as a variable-length number of 1 to 5 bytes behind a
/// header of 3. From 7 bytes on the answer takes a second frame, so for
/// 2^21 ticks after each wrap (2.1 s at 1 MHz, 0.26 s at 8 MHz) it is a
/// whole frame shorter than usual. Taken as it is, such a sample would be
/// the fastest of the window and all others would look late by the frame.
///
/// What the frame takes is known only within a range, but it is the same for
/// every answer that lacks it. So the samples of one frame and those of two
/// are each fitted by themselves ([`ClockModel::fit_window`]), as if there
/// were no others, and the range goes into the bound of the fit over the
/// short ones. The fit with the least bound counts: over the long answers of
/// before the wrap while they are recent enough, else over the short ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Missing {
    least: u32,
    most: u32,
    /// Bytes of the tick, 3 for fewer.
    len: u8,
}

impl Missing {
    /// Header of an answer: format, key, sequence number.
    const HEADER: usize = 3;
    /// Bytes of a full-length tick.
    const FULL: usize = 5;
    /// A second frame that follows the first at once: 4 data bytes without
    /// stuff bits (44 bits of frame, 32 of data, 3 between frames).
    const FRAME_LEAST: u32 = 79;
    /// One that the device hands to its controller only when it next looks,
    /// a frame time (135 bits) after the first: with that wait, and again
    /// a frame of the longest kind. This holds for the fastest answers, which
    /// are the ones that the fit uses: behind other traffic on the bus the
    /// second frame can wait longer, and the longer round trip shows it.
    const FRAME_MOST: u32 = 270;
    /// A byte and its stuff bits.
    const BYTE_MOST: u32 = 10;

    /// For an answer with `tick`.
    fn of(tick: Tick) -> Self {
        let bits = Tick::BITS - tick.leading_zeros();
        let len = bits.div_ceil(7).max(1) as usize;
        let frames = |n: usize| kiseki_link::can::frames_for(Self::HEADER + n);
        // Bytes lacking in frames that both answers have.
        let (short, frame) = if frames(len) < frames(Self::FULL) {
            // The last that fits one frame has 3.
            (3usize.saturating_sub(len), true)
        } else {
            (Self::FULL.saturating_sub(len), false)
        };
        let bytes = Self::BYTE_MOST * short as u32;
        Self {
            least: if frame { Self::FRAME_LEAST } else { 0 },
            most: bytes + if frame { Self::FRAME_MOST } else { 0 },
            len: len.max(3) as u8,
        }
    }
}

/// Linear clock model for one device.
#[derive(Debug, Clone)]
pub struct ClockModel {
    clock: kiseki_time::Clock,
    epoch: Instant,
    ext: TickExtender,
    obs: Vec<ClockObs>,
    window: usize,
    nominal_hz: f64,
    /// Bit rate of the device's CAN bus; `None`: another link.
    can_bit_rate: Option<u32>,
    /// Fitted rate (ticks per second).
    pub rate: f64,
    /// Fitted tick at epoch.
    pub offset: f64,
    /// Quality of the last fit (see [`ClockModel::uncertainty`]).
    quality: Quality,
    /// The last break that did not end the window.
    suspicion: Suspicion,
}

#[derive(Debug, Clone, Default)]
struct Quality {
    /// Kept samples: (host seconds, error bound seconds).
    kept: Vec<(f64, f64)>,
    /// Mean host time of the kept samples.
    t_mean: f64,
    /// Sum of squared deviations of the kept host times.
    sxx: f64,
    /// Host time of the newest sample, seconds since epoch.
    last_s: f64,
}

impl Quality {
    /// With `by` seconds more for every sample.
    fn widened(&self, by: f64) -> Self {
        let mut q = self.clone();
        for k in &mut q.kept {
            k.1 += by;
        }
        q
    }

    /// `sum |w_i(t)| * E_i + W/2 * min_a (|t - a| + sum |w_i(t)| * |x_i - a|)`
    /// at host time `t` (seconds since the epoch), `W` = [`WANDER_PPM`];
    /// infinite without a usable fit.
    ///
    /// The second term covers a clock rate that wanders within a band `W`
    /// wide over the window: with the truth `linear + d`, `|d'| <= W/2`
    /// about the band's centre, the fit reproduces the linear part (its
    /// weights sum to 1 and reproduce a line), so its error from `d` at `t`
    /// is `(d(t) - d(a)) - sum w_i (d(x_i) - d(a))` for any anchor `a`, at
    /// most `W/2 * (|t - a| + sum |w_i| |x_i - a|)`. The least over `a` is
    /// at the weighted median of `t` (weight 1) and the `x_i` (weights
    /// `|w_i|`): near `t` for a window spread up to it, near the samples
    /// for a tight cluster far from `t` (a connect burst extrapolated).
    ///
    /// Every `E_i` may have been widened ([`Quality::widened`]).
    fn bound(&self, t: f64) -> f64 {
        if self.kept.len() < 2 || self.sxx <= 0.0 {
            return f64::INFINITY;
        }
        let n = self.kept.len() as f64;
        let mut e = 0.0;
        let mut pts: Vec<(f64, f64)> = Vec::with_capacity(self.kept.len() + 1);
        pts.push((t, 1.0));
        for (x, ei) in &self.kept {
            let w = (1.0 / n + (t - self.t_mean) * (x - self.t_mean) / self.sxx).abs();
            e += w * ei;
            pts.push((*x, w));
        }
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let total: f64 = pts.iter().map(|p| p.1).sum();
        let mut acc = 0.0;
        let mut a = t;
        for p in &pts {
            acc += p.1;
            if acc >= total / 2.0 {
                a = p.0;
                break;
            }
        }
        let wander: f64 = pts.iter().map(|p| p.1 * (p.0 - a).abs()).sum();
        e + WANDER_PPM * 1e-6 / 2.0 * wander
    }
}

/// Samples kept in the model (the sliding window). At the background
/// service's 100 ms that is 12.8 s of history: long enough that the fastest
/// eighth of a round-trip spread over one USB frame is likely to include
/// several samples spread in time (so the rate is pinned and the fit does
/// not extrapolate from a cluster), short against crystal drift (a few ppm
/// per minute while warming up moves the offset well under a microsecond
/// over the window). Replayed on the Trident traces (ksk-23tv), 128 kept
/// the figure under 260 µs where 64 reached 390 µs (with the 2-sd spread
/// term of the first version; see the trace test for today's figures). A
/// consistency failure shrinks the window ([`ClockModel::trend_break`],
/// [`ClockModel::inconsistency`]); it grows back sample by sample.
pub const WINDOW: usize = 128;

/// Candidate numbers of lowest-RTT samples to fit ([`ClockModel::fit`]
/// keeps the one with the least bound). 8 is about the fastest sixteenth of
/// a full window: on a full-speed USB link whose replies wait up to one
/// 1 ms frame, those samples sit within about 60 µs of the least round
/// trip. Larger candidates help a link whose round trips are narrow but
/// noisy (more samples average the noise down). The 8-sample candidate's
/// residual term alone was too thin for the best sample's unseen wait
/// (reviewed: 0.1 % of predictions over on a frame-grid link); the gap
/// term ([`gap_term`]) is common to every candidate, so choosing the
/// tightest candidate no longer picks an understated one.
const KEEP: &[usize] = &[8, 12, 16, 24];

/// Fewest samples for the statistical per-sample terms ([`Fit::new`]);
/// with fewer, each sample is bounded by half its round trip, whatever
/// the split (reviewed: fits over 3 to 7 samples with the statistical
/// terms understated up to 13 times).
const MIN_STAT: usize = 10;

/// Lowest-RTT samples of the window whose spacing estimates the best
/// sample's own unseen wait ([`gap_term`]).
const GAP_SPAN: usize = 24;

/// Accepted chance that the best sample's unseen wait exceeds the gap
/// estimate ([`gap_term`]).
const GAP_MISS: f64 = 1e-4;

/// Width of the band, ppm, within which the bound covers a wander of the
/// clock rate across the window ([`Quality::bound`]): host clocks under
/// NTP discipline change frequency by a few ppm at an update. A larger
/// step is caught by the break test ([`ClockModel::trend_break`]). On the
/// Trident traces it costs 10 to 20 µs of figure.
const WANDER_PPM: f64 = 3.0;

/// Smallest window a consistency failure shrinks it to (1.6 s at 100 ms).
const MIN_SHRINK: usize = 16;

/// Newest-sample counts the break test compares with the older samples.
const BREAK_SUFFIXES: [usize; 4] = [3, 6, 12, 24];

/// Standard errors a suffix must sit off the older samples' line to count
/// as a break.
const BREAK_Z: f64 = 5.0;

/// ... and the least shift that counts, as a fraction of the per-sample
/// floor: a shift well inside what the figure already allows needs no
/// restart (a slow ramp on a coarse link).
const BREAK_FLOOR_FRACTION: f64 = 0.5;

/// How far off the line the newest sample can be, as a multiple of the mean
/// of those after a break: a rate step makes a ramp, which ends at twice its
/// mean.
const BREAK_RAMP: f64 = 2.0;

/// Fits after a break that did not end the window for which the figure stays
/// widened: as many as the longest suffix has samples. After a real step of
/// the rate the test does not fire at every sample.
const BREAK_HOLD: usize = 24;

/// A restart must have a figure this many times that of the kept window, or
/// less. To take the lower of the two picks, now and then, a fit over 16
/// samples that understates its error by chance.
const BREAK_BETTER: f64 = 0.7;

/// How far off the line, in robust standard deviations of the window, the
/// newest samples may be and still count as ordinary scatter
/// ([`Break::alike`]). On a toolhead whose accelerometer streams chance
/// gives 3 to 6; a quiet link that turns noisy, hundreds.
const BREAK_ALIKE: f64 = 8.0;

/// Least residual scatter the break test assumes (host timestamping).
const BREAK_SD_MIN: f64 = 0.5e-6;

/// Half the best sample's unseen wait, estimated from the spacing of the
/// window's `m` lowest round trips, `rtt` sorted ascending (seconds).
///
/// Near the least round trip the waits behave like a Poisson process (an
/// even spread over a USB frame, an exponential tail): the best wait is
/// exponential with the mean spacing, and the spacing of the `m` lowest
/// estimates that mean with `m - 1` degrees of freedom. With factor `c`
/// the chance that the best wait exceeds `c` times the estimate is
/// `(1 + c/(m-1))^-(m-1)`; `c` is chosen so that is [`GAP_MISS`].
fn gap_term(rtt: &[f64]) -> f64 {
    let m = GAP_SPAN.min(rtt.len());
    if m < 2 {
        return 0.0;
    }
    let dof = (m - 1) as f64;
    let c = dof * (GAP_MISS.powf(-1.0 / dof) - 1.0);
    c * (rtt[m - 1] - rtt[0]) / dof / 2.0
}

/// Residual standard deviations in the spread term of the per-sample bound
/// ([`Fit::new`]). Two were not enough: over 6000 seeds of symmetric
/// uniform jitter (0.5 ms each way, with outliers) one prediction came out
/// 1.17 times its bound; with three the worst is 0.87 (0.58 with the gap
/// and wander terms added since). On the Trident traces three cost about
/// 40 µs of figure.
const SPREAD_SDS: f64 = 3.0;

/// Prediction horizon, seconds after the newest sample, at which the
/// candidate fits are compared: the background service's sampling interval.
const HORIZON_S: f64 = 0.1;

/// Largest delay [`sample_dither`] adds before a clock sample: one
/// full-speed USB frame.
pub const SAMPLE_DITHER_MAX: Duration = Duration::from_millis(1);

/// A random delay in `0..SAMPLE_DITHER_MAX` to wait before a clock sample,
/// from `clock` (seeded and deterministic in virtual time).
///
/// A full-speed USB device behind a transaction translator answers at the
/// host's next poll, once per 1 ms frame; a request sent at a fixed period
/// (2 ms, 100 ms) meets the same phase of that frame every time, and if that
/// phase is a slow one every round trip is equally long, so the round trips
/// cannot show that every midpoint is late (on the Trident host, 400 µs late
/// while the old estimate claimed 60 to 120 µs; ksk-23tv). Dithering every
/// sample instant by up to one frame spreads the phases, so the window
/// holds fast samples and the slow ones show their excess.
///
/// Assumption: the link's replies wait at most one 1 ms frame (full-speed
/// USB bulk endpoints are polled every frame; high-speed ones every 125 µs
/// microframe; the CAN adapters are full-speed bulk). A link whose replies
/// sit on a coarser grid (an interrupt endpoint with a longer interval, a
/// bridge that batches) is not covered: the dither then meets only part of
/// the grid's phases, the fastest samples are all late by up to half the
/// rest of the grid, and nothing in the round trips shows it (reviewed: a
/// 2 ms grid understated 10 times, 4 ms 33 times).
/// No such link is known among the supported boards.
pub fn sample_dither(clock: &kiseki_time::Clock) -> Duration {
    let max = SAMPLE_DITHER_MAX.as_nanos() as u64;
    Duration::from_nanos(clock.random_u64() % max)
}

/// The newest samples of the window are off the line of the older ones
/// ([`ClockModel::trend_break`]).
struct Break {
    /// How many samples to keep.
    keep: usize,
    /// How far the newest are off in the mean, seconds.
    off: f64,
    /// Whether none of them is farther off than the window's own scatter
    /// explains: it can be chance. If not, the link or the clock has changed.
    alike: bool,
}

/// A break that did not end the window: the clock may have changed its rate
/// inside it.
#[derive(Debug, Clone, Default)]
struct Suspicion {
    /// How far off the line can be because of it, seconds.
    off: f64,
    /// For how many more fits.
    fits: usize,
}

/// One candidate fit over a set of kept samples.
struct Fit {
    rate: f64,
    offset: f64,
    quality: Quality,
    /// Its bound at the comparison horizon, seconds.
    u: f64,
}

impl Fit {
    /// Least-squares fit over `v` (sorted by RTT, best first). `None` when
    /// the samples do not span any host time.
    ///
    /// The per-sample bound `E_i = (rtt_i - rtt_min)/2 + max(3 s, gap) +
    /// 1 tick`: the first term is the midpoint's lateness if the sample's
    /// extra round trip is all waiting in one direction. The second covers
    /// the best sample's own unseen wait (every kept midpoint is late by at
    /// least half of it): `s` is the residual standard deviation of the
    /// kept samples (`n - 2` degrees of freedom), `gap` the window's
    /// order-statistic estimate of that wait (`min_gap`, computed by the
    /// caller from the whole window). One device tick covers the reading's
    /// quantisation. With `hard`, `E_i = rtt_i/2 + 1 tick`: a bound
    /// whatever the split of each round trip (used with too few samples
    /// for the statistical terms, [`MIN_STAT`]). Either has the sample's
    /// own doubt on top ([`ClockObs::doubt`], 0 but on CAN).
    fn new(v: &[ClockObs], nominal_hz: f64, min_gap: f64, hard: bool) -> Option<Self> {
        let first = *v.first()?;
        let n = v.len() as f64;
        // Centre for numerical stability.
        let t0 = v.iter().map(|o| o.host_s).sum::<f64>() / n;
        let y = |o: &ClockObs| (o.tick as i64 - first.tick as i64) as f64;
        let k0 = v.iter().map(y).sum::<f64>() / n;
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for o in v {
            let x = o.host_s - t0;
            sxy += x * (y(o) - k0);
            sxx += x * x;
        }
        if sxx <= 1e-12 {
            return None;
        }
        let rate = sxy / sxx;
        let offset = first.tick as f64 + k0 - rate * t0;
        let tick_s = 1.0 / nominal_hz.max(1.0);
        let kept: Vec<(f64, f64)> = if hard || v.len() < 3 {
            v.iter()
                .map(|o| (o.host_s, o.rtt.as_secs_f64() / 2.0 + tick_s + o.doubt))
                .collect()
        } else {
            let rtt_min = first.rtt.as_secs_f64();
            let ssr: f64 = v
                .iter()
                .map(|o| {
                    let r = (y(o) - k0 - rate * (o.host_s - t0)) / rate.max(1.0);
                    r * r
                })
                .sum();
            let spread = (SPREAD_SDS * (ssr / (n - 2.0)).sqrt()).max(min_gap);
            v.iter()
                .map(|o| {
                    (
                        o.host_s,
                        (o.rtt.as_secs_f64() - rtt_min) / 2.0 + spread + tick_s + o.doubt,
                    )
                })
                .collect()
        };
        Some(Self {
            rate,
            offset,
            quality: Quality {
                kept,
                t_mean: t0,
                sxx,
                last_s: 0.0,
            },
            u: f64::INFINITY,
        })
    }
}

impl ClockModel {
    /// New model with a nominal rate from the device's capabilities, on
    /// the host time source `clock` (the device client's,
    /// [`crate::Client::clock`]).
    pub fn new(nominal_hz: u32, clock: &kiseki_time::Clock) -> Self {
        Self {
            clock: clock.clone(),
            epoch: clock.now(),
            ext: TickExtender::default(),
            obs: Vec::new(),
            window: WINDOW,
            nominal_hz: f64::from(nominal_hz),
            can_bit_rate: None,
            rate: f64::from(nominal_hz),
            offset: 0.0,
            quality: Quality::default(),
            suspicion: Suspicion::default(),
        }
    }

    /// The device is on a CAN bus of `bit_rate` bit/s (`None`: on another
    /// link, which is how a model begins). The answers just after the tick
    /// wraps are shorter there. The model allows for what they lack, and
    /// for what is not known about it.
    #[must_use]
    pub fn on_can(mut self, bit_rate: Option<u32>) -> Self {
        self.can_bit_rate = bit_rate.filter(|b| *b > 0);
        self
    }

    /// Longest gap between two samples, seconds, after which the older
    /// samples are dropped: a quarter of the time the device tick needs
    /// for 2^31 ticks (268 s at 8 MHz, so 67 s), the span within which
    /// [`TickExtender`] alone is right.
    fn stale_gap_s(&self) -> f64 {
        f64::from(1u32 << 31) / self.nominal_hz.max(1.0) / 4.0
    }

    /// Add an exchange.
    ///
    /// After a gap longer than [`ClockModel::stale_gap_s`] since the newest
    /// sample (a machine that sampled nothing while faulted), the old
    /// samples are dropped and the model starts over from this one. Its
    /// tick is extended to the wrap nearest the old model's estimate
    /// (minutes of extrapolation are far inside half a wrap), so extended
    /// ticks stay continuous for every caller; the old samples are not
    /// mixed into the new fit (ksk-c539).
    ///
    /// On CAN an answer that is shorter than usual counts as one that came
    /// later ([`Missing`]): its midpoint takes the middle of what it can
    /// lack, and the rest is its doubt.
    pub fn add(&mut self, sent: Instant, tick: Tick, received: Instant) {
        let taken = received.saturating_duration_since(sent);
        let (mut mid, mut rtt) = (sent + taken / 2, taken);
        let (mut added, mut doubt, mut len) = (Duration::ZERO, 0.0, Missing::FULL as u8);
        if let Some(rate) = self.can_bit_rate {
            let m = Missing::of(tick);
            let time =
                |bits: u32| Duration::from_nanos(u64::from(bits) * 1_000_000_000 / u64::from(rate));
            let (least, most) = (time(m.least), time(m.most));
            // Half of the middle between the two.
            mid += (least + most) / 4;
            doubt = most.saturating_sub(least).as_secs_f64() / 4.0;
            added = most;
            rtt += added;
            len = m.len;
        }
        let host_s = mid.saturating_duration_since(self.epoch).as_secs_f64();
        let tick = match self.obs.last() {
            Some(last) if host_s - last.host_s > self.stale_gap_s() => {
                let ext = self.extend_near(tick, mid);
                self.obs.clear();
                self.quality = Quality::default();
                self.suspicion = Suspicion::default();
                self.ext = TickExtender { last: Some(ext) };
                ext
            }
            _ => self.ext.extend(tick),
        };
        self.obs.push(ClockObs {
            host_s,
            tick,
            rtt,
            added,
            doubt,
            len,
        });
        if self.obs.len() > self.window {
            self.obs.remove(0);
        }
        self.fit();
    }

    /// Round-trip time of the newest exchange.
    pub fn last_rtt(&self) -> Option<Duration> {
        self.obs.last().map(ClockObs::taken)
    }

    /// Least round-trip time in the model's window.
    pub fn min_rtt(&self) -> Option<Duration> {
        self.obs.iter().map(ClockObs::taken).min()
    }

    /// Round trip a request is expected to take now: the median of the
    /// newest [`RECENT_RTT_SAMPLES`] exchanges, never below
    /// [`Self::min_rtt`]. Follows a link that slowed after the least round
    /// trip was seen within a few samples, and one outlier does not move it
    /// (start leads count it per segment request, review of ksk-6kxy).
    pub fn recent_rtt(&self) -> Option<Duration> {
        let n = self.obs.len().min(RECENT_RTT_SAMPLES);
        let mut v: Vec<Duration> = self.obs[self.obs.len() - n..]
            .iter()
            .map(ClockObs::taken)
            .collect();
        v.sort();
        let med = *v.get(v.len() / 2)?;
        Some(self.min_rtt().map_or(med, |m| med.max(m)))
    }

    /// Host instant of the oldest exchange in the window: from here on the
    /// model rests on exchanges on both sides, before it only on its rate.
    pub fn since(&self) -> Option<Instant> {
        let s = self.obs.first()?.host_s;
        Some(self.epoch + Duration::from_secs_f64(s))
    }

    /// Whether the clock may have changed its rate inside the window: the
    /// newest samples left the line a moment ago and the window was kept.
    /// The figure allows for that; what it says about earlier instants is no
    /// better than what an earlier model said.
    pub fn suspect(&self) -> bool {
        self.suspicion.fits > 0
    }

    /// Number of observations.
    pub fn len(&self) -> usize {
        self.obs.len()
    }

    /// True if no observations yet.
    pub fn is_empty(&self) -> bool {
        self.obs.is_empty()
    }

    fn fit(&mut self) {
        let last_s = self.obs.iter().map(|o| o.host_s).fold(0.0, f64::max);
        loop {
            let Some(best) = self.fit_window(&self.obs, last_s) else {
                // Fewer than two samples, or every one at one host instant:
                // no rate.
                if let Some(first) = self.obs.iter().min_by_key(|o| o.rtt) {
                    self.rate = self.nominal_hz;
                    self.offset = first.tick as f64 - self.rate * first.host_s;
                }
                self.quality = Quality {
                    last_s,
                    ..Quality::default()
                };
                return;
            };
            if self.obs.len() > MIN_SHRINK {
                // The newest samples left the line the older ones follow
                // (a rate step, a link that changed): start over from the
                // samples after the break. But on a link with much scatter
                // chance alone looks like a break now and then, and the few
                // newest samples say far less than the window. So the line
                // stays if the window's scatter explains them, and a restart
                // has no clearly lower figure than the line with what the
                // newest are off it allowed for.
                if let Some(b) = self.trend_break(&best) {
                    let cut = self.obs.len() - b.keep.max(MIN_SHRINK).min(self.obs.len());
                    let off = BREAK_RAMP * b.off;
                    let widened = best.quality.widened(off).bound(last_s + HORIZON_S);
                    let anew = self.fit_window(&self.obs[cut..], last_s);
                    let better = anew.is_some_and(|f| f.u < BREAK_BETTER * widened);
                    if cut > 0 && (better || !b.alike) {
                        self.obs.drain(..cut);
                        self.suspicion = Suspicion::default();
                        continue;
                    }
                    self.suspicion = Suspicion {
                        off,
                        fits: BREAK_HOLD,
                    };
                }
            }
            let excess = self.inconsistency(&best);
            if excess > 0.0 && self.obs.len() > MIN_SHRINK {
                // A sample outside what the model allows for it: the line
                // does not describe the window. Start over from the newer
                // half and check again.
                let cut = (self.obs.len() / 2).min(self.obs.len() - MIN_SHRINK);
                self.obs.drain(..cut);
                continue;
            }
            self.rate = best.rate;
            self.offset = best.offset;
            // Widen every sample's bound by the largest violation, if it is
            // still inconsistent at the smallest window, and by what a break
            // that did not end the window can put the line off.
            let mut off = 0.0;
            if self.suspicion.fits > 0 {
                off = self.suspicion.off;
                self.suspicion.fits -= 1;
            }
            let quality = best.quality.widened(excess + off);
            self.quality = Quality { last_s, ..quality };
            return;
        }
    }

    /// The best candidate fit over `obs`, `None` without one: over the
    /// samples of two frames or those of one ([`Missing`]). Those of two are
    /// also tried by each length of the tick: a byte that takes less than
    /// allowed for would else let the fit stay with old samples. Off CAN all
    /// samples are of full length, and this is one fit over the window.
    fn fit_window(&self, obs: &[ClockObs], last_s: f64) -> Option<Fit> {
        let full = |o: &ClockObs| usize::from(o.len) == Missing::FULL;
        if obs.iter().all(full) {
            return self.fit_samples(obs.to_vec(), last_s);
        }
        let mut best: Option<Fit> = None;
        for lens in [5..=5, 4..=5, 4..=4, 3..=3] {
            let v = obs.iter().filter(|o| lens.contains(&o.len)).copied();
            if let Some(f) = self.fit_samples(v.collect(), last_s)
                && best.as_ref().is_none_or(|b| f.u < b.u)
            {
                best = Some(f);
            }
        }
        best
    }

    /// The best candidate fit over the samples `v`.
    fn fit_samples(&self, mut v: Vec<ClockObs>, last_s: f64) -> Option<Fit> {
        // Fastest first; among equal round trips the newest first (a link
        // with a constant round trip would otherwise keep the oldest
        // samples and extrapolate from them).
        v.sort_by(|a, b| a.rtt.cmp(&b.rtt).then(b.host_s.total_cmp(&a.host_s)));
        if v.len() < 2 {
            return None;
        }
        let hard = v.len() < MIN_STAT;
        let rtts: Vec<f64> = v.iter().map(|o| o.rtt.as_secs_f64()).collect();
        let min_gap = gap_term(&rtts);
        // Candidate fits over the K lowest-RTT samples, K from KEEP (all
        // samples when there are fewer than the smallest K); the one whose
        // bound is least `HORIZON_S` after the newest sample wins. Each
        // candidate's bound covers its own prediction, so the least of them
        // is a bound too.
        let mut best: Option<Fit> = None;
        let mut tried = 0;
        for &k in KEEP {
            let k = k.min(v.len());
            if k <= tried {
                break;
            }
            tried = k;
            let Some(f) = Fit::new(&v[..k], self.nominal_hz, min_gap, hard) else {
                continue;
            };
            let u = f.quality.bound(last_s + HORIZON_S);
            if best.as_ref().is_none_or(|b| u < b.u) {
                best = Some(Fit { u, ..f });
            }
        }
        best
    }

    /// A break in the window's residuals: the newest samples sit off the
    /// line the older ones follow, by more than their scatter explains.
    /// On CAN only the samples
    /// count whose answers took as many frames as the newest one's,
    /// once there are more than [`MIN_SHRINK`] of them.
    ///
    /// The residuals of every sample of the window (against fit `f`) are
    /// first corrected for the part that goes with the round trip (a
    /// regression on the extra round trip, slope within ±1/2: one-sided
    /// waits make slow samples' midpoints late), clipped at four robust
    /// standard deviations (heavy-tailed links). For each suffix of
    /// [`BREAK_SUFFIXES`] newest samples, a line through the older samples'
    /// corrected residuals is extrapolated to the suffix; a suffix mean off
    /// it by more than [`BREAK_Z`] standard errors (from the older samples'
    /// scatter, at least [`BREAK_SD_MIN`]) and by more than
    /// [`BREAK_FLOOR_FRACTION`] of the per-sample floor is a break. A rate
    /// step shows as a ramp in the newest residuals and is found in a
    /// fraction of a second to a few seconds, depending on its size and the
    /// link's scatter.
    fn trend_break(&self, f: &Fit) -> Option<Break> {
        let short = |o: &ClockObs| o.len < 4;
        let newest = short(self.obs.last()?);
        let same = |o: &&ClockObs| short(o) == newest;
        let n = self.obs.iter().filter(same).count();
        if n <= MIN_SHRINK {
            return None;
        }
        let rtt_min = self.obs.iter().filter(same).map(|o| o.rtt).min()?;
        let rtt_min = rtt_min.as_secs_f64();
        let floor = f.quality.kept.first()?.1;
        // What the bytes that some of them lack can explain.
        let doubt = self.obs.iter().filter(same).map(|o| o.doubt);
        let (least, most) = doubt.fold((f64::INFINITY, 0.0), |(a, b), d| (d.min(a), d.max(b)));
        let bytes = 2.0 * (most - least);
        let rate = f.rate.max(1.0);
        let pts: Vec<(f64, f64, f64)> = self
            .obs
            .iter()
            .filter(same)
            .map(|o| {
                let r = (o.tick as f64 - (f.offset + f.rate * o.host_s)) / rate;
                (o.host_s, r, o.rtt.as_secs_f64() - rtt_min)
            })
            .collect();
        // Midpoint lateness that goes with the round trip (one-sided waits).
        let nf = n as f64;
        let em = pts.iter().map(|p| p.2).sum::<f64>() / nf;
        let rm = pts.iter().map(|p| p.1).sum::<f64>() / nf;
        let vxx: f64 = pts.iter().map(|p| (p.2 - em) * (p.2 - em)).sum();
        let vxy: f64 = pts.iter().map(|p| (p.2 - em) * (p.1 - rm)).sum();
        let beta = if vxx > 0.0 {
            (vxy / vxx).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let c: Vec<(f64, f64)> = pts.iter().map(|p| (p.0, p.1 - beta * p.2)).collect();
        // Robust scale.
        let mut v: Vec<f64> = c.iter().map(|p| p.1).collect();
        v.sort_by(f64::total_cmp);
        let med = v[n / 2];
        let mut dev: Vec<f64> = v.iter().map(|x| (x - med).abs()).collect();
        dev.sort_by(f64::total_cmp);
        // At least the scatter floor the test assumes: on a link whose
        // quiet samples are all alike a tick-sized clip would squash every
        // new residual below what the test can see.
        let sigma = (1.4826 * dev[n / 2]).max(BREAK_SD_MIN);
        let clip = |x: f64| x.clamp(med - 4.0 * sigma, med + 4.0 * sigma);
        for s in BREAK_SUFFIXES {
            if 2 * s > n {
                break;
            }
            let (rest, suf) = c.split_at(n - s);
            let k = rest.len() as f64;
            let xm = rest.iter().map(|p| p.0).sum::<f64>() / k;
            let ym = rest.iter().map(|p| clip(p.1)).sum::<f64>() / k;
            let sxx: f64 = rest.iter().map(|p| (p.0 - xm) * (p.0 - xm)).sum();
            let b = if sxx > 0.0 {
                rest.iter()
                    .map(|p| (p.0 - xm) * (clip(p.1) - ym))
                    .sum::<f64>()
                    / sxx
            } else {
                0.0
            };
            // Scatter of the clipped values about the older samples' line.
            let ssr: f64 = rest
                .iter()
                .map(|p| {
                    let e = clip(p.1) - (ym + b * (p.0 - xm));
                    e * e
                })
                .sum();
            let sd = (ssr / (k - 2.0).max(1.0)).sqrt().max(BREAK_SD_MIN);
            let sx = suf.iter().map(|p| p.0).sum::<f64>() / s as f64;
            let sy = suf.iter().map(|p| clip(p.1)).sum::<f64>() / s as f64;
            let d = sy - (ym + b * (sx - xm));
            let se = sd
                * (1.0 / s as f64
                    + 1.0 / k
                    + if sxx > 0.0 {
                        (sx - xm) * (sx - xm) / sxx
                    } else {
                        0.0
                    })
                .sqrt();
            if d.abs() > BREAK_Z * se && d.abs() > BREAK_FLOOR_FRACTION * floor + bytes {
                // With those of another length among them.
                let from = suf.first()?.0;
                let first = self.obs.iter().position(|o| o.host_s >= from)?;
                // As they are, not clipped: that is for the test only.
                let off = |p: &(f64, f64)| p.1 - (ym + b * (p.0 - xm));
                let mean = suf.iter().map(off).sum::<f64>() / s as f64;
                let far = suf.iter().map(|p| off(p).abs()).fold(0.0, f64::max);
                return Some(Break {
                    keep: self.obs.len() - first,
                    off: mean.abs().max(d.abs()),
                    alike: far <= BREAK_ALIKE * sigma,
                });
            }
        }
        None
    }

    /// How far, seconds, the worst sample of the window lies outside what
    /// fit `f` allows for it (0 when every sample is consistent). Under
    /// the model's assumptions a sample's midpoint is within `(rtt -
    /// rtt_min)/2` plus the fit's per-sample floor (the best kept sample's
    /// `E`) of the true line, and the fitted line within its bound of the
    /// true line, so `|residual|` is at most the sum of those.
    fn inconsistency(&self, f: &Fit) -> f64 {
        let Some(&(_, floor)) = f.quality.kept.first() else {
            return 0.0;
        };
        // The least that a round trip can have been.
        let least = |o: &ClockObs| o.rtt.saturating_sub(Duration::from_secs_f64(4.0 * o.doubt));
        let Some(rtt_min) = self.obs.iter().map(least).min() else {
            return 0.0;
        };
        let rate = f.rate.max(1.0);
        self.obs
            .iter()
            .map(|o| {
                let r = (o.tick as f64 - (f.offset + f.rate * o.host_s)) / rate;
                let allow = (o.rtt.saturating_sub(rtt_min)).as_secs_f64() / 2.0
                    + floor
                    + f.quality.bound(o.host_s)
                    + o.doubt;
                r.abs() - allow
            })
            .fold(0.0, f64::max)
    }

    /// Time since the newest clock sample, at host instant `at`.
    pub fn age(&self, at: Instant) -> Duration {
        let s = at.saturating_duration_since(self.epoch).as_secs_f64() - self.quality.last_s;
        Duration::from_secs_f64(s.max(0.0))
    }

    /// Error figure for [`ClockModel::tick_at`] at host instant `at`, as
    /// host time: a high-confidence bound, not a certain one. The fit is a
    /// linear combination of the kept samples, `tick(at) = sum w_i(at) *
    /// y_i`; with every sample's midpoint error bounded by `E_i`, the
    /// prediction error is at most `sum |w_i(at)| * E_i`. `E_i` is the
    /// sample's RTT excess over the best kept sample, halved (the midpoint
    /// of a reply that waited is late by half the wait), plus a term for
    /// the best sample's own unseen wait (the larger of three residual
    /// standard deviations and an order-statistic estimate, [`Fit::new`]),
    /// plus one device tick; with fewer than [`MIN_STAT`] samples, half the
    /// sample's round trip. A rate wander of up to [`WANDER_PPM`] across
    /// the window is added ([`Quality::bound`]). The bound grows with the
    /// distance from the sampled interval, so extrapolation is covered.
    /// Infinite with fewer than two samples.
    ///
    /// What it rests on: the two directions have the same *base* delay (a
    /// constant asymmetry biases the offset by half of it without showing
    /// in any RTT); the waits near the least round trip are spread evenly
    /// enough for the order-statistic term, which is set for a 1e-4 chance
    /// per window of missing the best sample's wait ([`GAP_MISS`]); the
    /// sample instants are not locked to the link's poll grid
    /// ([`sample_dither`], one 1 ms frame); the clock rate wanders within
    /// [`WANDER_PPM`] or steps by enough for the break test to catch
    /// ([`ClockModel::trend_break`]). For some seconds after a break that
    /// did not end the window every `E_i` is wider.
    pub fn uncertainty(&self, at: Instant) -> Duration {
        let t = if at >= self.epoch {
            at.duration_since(self.epoch).as_secs_f64()
        } else {
            -self.epoch.duration_since(at).as_secs_f64()
        };
        let u = self.quality.bound(t);
        if u.is_finite() {
            Duration::from_secs_f64(u.max(0.0))
        } else {
            Duration::MAX
        }
    }

    /// Estimated extended device tick at host instant `t`.
    pub fn tick_at(&self, t: Instant) -> u64 {
        let s = t.saturating_duration_since(self.epoch).as_secs_f64();
        (self.offset + self.rate * s).max(0.0) as u64
    }

    /// Host instant at which the device's extended tick is `tick`
    /// (inverse of [`ClockModel::tick_at`]).
    pub fn instant_at(&self, tick: f64) -> Instant {
        let s = (tick - self.offset) / self.rate.max(1.0);
        if s >= 0.0 {
            self.epoch + Duration::from_secs_f64(s)
        } else {
            self.epoch
                .checked_sub(Duration::from_secs_f64(-s))
                .unwrap_or(self.epoch)
        }
    }

    /// Extended (non-wrapping) device tick for wire tick `t`, taking the
    /// wrap nearest to the model's estimate at host instant `near`.
    pub fn extend_near(&self, t: Tick, near: Instant) -> u64 {
        extend_tick(t, self.tick_at(near))
    }

    /// Estimated extended device tick at host instant `t`, unrounded.
    pub fn tick_at_f64(&self, t: Instant) -> f64 {
        let s = if t >= self.epoch {
            t.duration_since(self.epoch).as_secs_f64()
        } else {
            -self.epoch.duration_since(t).as_secs_f64()
        };
        self.offset + self.rate * s
    }

    /// The host time source this model reads "now" from.
    pub fn host_clock(&self) -> &kiseki_time::Clock {
        &self.clock
    }

    /// Estimated extended device tick now.
    pub fn tick_now(&self) -> u64 {
        self.tick_at(self.clock.now())
    }

    /// Estimated device tick `d` in the future (wire form).
    pub fn tick_in(&self, d: Duration) -> Tick {
        self.tick_at(self.clock.now() + d) as u32
    }

    /// Estimated rate error vs nominal, ppm.
    pub fn ppm(&self) -> f64 {
        (self.rate / self.nominal_hz - 1.0) * 1e6
    }

    /// Max |residual| (ticks) of the fit over current samples.
    pub fn max_residual(&self) -> f64 {
        self.obs
            .iter()
            .map(|o| (o.tick as f64 - (self.offset + self.rate * o.host_s)).abs())
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic generator (no extra crate).
    struct Lcg(u64);
    impl Lcg {
        fn f(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
        }
    }

    /// Over many seeds of symmetric random delay jitter (incl. outliers),
    /// extrapolated and interpolated predictions stay within the stated
    /// uncertainty, every time.
    #[test]
    fn uncertainty_bounds_error_for_symmetric_jitter() {
        let mut worst = 0.0f64;
        for seed in 0..6000u64 {
            let mut g = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let ppm = (g.f() - 0.5) * 400.0;
            let rate = 2.5e6 * (1.0 + ppm * 1e-6);
            // Ticks stay below 2^32 (the model extends from the first one).
            let off = g.f() * 4.2e9;
            let d = 1e-4 + g.f() * 2e-3;
            let jmax = [5e-6, 20e-6, 100e-6, 500e-6][(seed % 4) as usize];
            let gap = 0.2 + g.f() * 2.0;
            let jit = |g: &mut Lcg| {
                if g.f() < 0.05 {
                    g.f() * 5e-3
                } else {
                    g.f() * jmax
                }
            };
            let true_tick = |t: f64| off + rate * t;
            let c = kiseki_time::World::new(seed);
            let mut m = ClockModel::new(2_500_000, &c);
            // Host instants after the model's epoch.
            let base = c.now() + Duration::from_millis(1);
            let at = |s: f64| base + Duration::from_secs_f64(s);
            let mut t = 0.01;
            let sample = |m: &mut ClockModel, t: f64, g: &mut Lcg| {
                let (j1, j2) = (jit(g), jit(g));
                let read = t + d + j1;
                let tick = (true_tick(read) as u64) as u32;
                m.add(at(t), tick, at(read + d + j2));
            };
            for _ in 0..24 {
                sample(&mut m, t, &mut g);
                t += 0.005;
            }
            // Extrapolation over the gap.
            let q = t + gap;
            let check = |m: &ClockModel, q: f64, worst: &mut f64| {
                let err = (m.tick_at_f64(at(q)) - true_tick(q)) / rate;
                let u = m.uncertainty(at(q)).as_secs_f64();
                *worst = worst.max(err.abs() / u);
                assert!(
                    err.abs() <= u,
                    "seed {seed}: error {err:e} s > bound {u:e} s"
                );
            };
            // The model's tick extension starts from the first sample.
            check(&m, q, &mut worst);
            t += gap;
            for _ in 0..8 {
                sample(&mut m, t, &mut g);
                t += 0.005;
            }
            // Interpolation inside the gap.
            check(&m, t - gap / 2.0, &mut worst);
            check(&m, t + 0.5, &mut worst);
        }
        println!("worst error / stated bound: {worst:.3}");
    }

    /// `recent_rtt` follows a link that slowed within a few samples (the
    /// least round trip stays at the old value for the whole window), and
    /// one slow outlier does not move it.
    #[test]
    fn recent_rtt_follows_a_slower_link_and_ignores_one_outlier() {
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(1_000_000, &c);
        assert_eq!(m.recent_rtt(), None);
        let t0 = c.now();
        let mut k = 0u32;
        let mut add = |m: &mut ClockModel, rtt_ms: u64| {
            let sent = t0 + Duration::from_millis(100 * u64::from(k));
            m.add(sent, k * 100_000, sent + Duration::from_millis(rtt_ms));
            k += 1;
        };
        for _ in 0..20 {
            add(&mut m, 1);
        }
        add(&mut m, 200);
        assert_eq!(m.recent_rtt(), Some(Duration::from_millis(1)));
        for n in 1..=5 {
            add(&mut m, 40);
            let want = if n >= 2 { 40 } else { 1 };
            assert_eq!(m.recent_rtt(), Some(Duration::from_millis(want)), "{n}");
        }
        assert_eq!(m.min_rtt(), Some(Duration::from_millis(1)));
    }

    /// One exchange of a recorded trace: host send (s), tick, host receive (s).
    fn trace(csv: &str) -> Vec<(f64, u32, f64)> {
        csv.lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let mut f = l.split(',');
                let t0: f64 = f.next()?.parse().ok()?;
                let tick: u32 = f.next()?.parse().ok()?;
                let t1: f64 = f.next()?.parse().ok()?;
                Some((t0 * 1e-6, tick, t1 * 1e-6))
            })
            .collect()
    }

    /// Least squares `tick = a + b * t` over `(t, tick)`.
    fn line(p: &[(f64, f64)]) -> (f64, f64) {
        let n = p.len() as f64;
        let tm = p.iter().map(|x| x.0).sum::<f64>() / n;
        let km = p.iter().map(|x| x.1).sum::<f64>() / n;
        let sxx: f64 = p.iter().map(|x| (x.0 - tm) * (x.0 - tm)).sum();
        let sxy: f64 = p.iter().map(|x| (x.0 - tm) * (x.1 - km)).sum();
        let b = sxy / sxx;
        (km - b * tm, b)
    }

    /// Replays a recorded trace sample by sample. Truth is the line
    /// through the run's fastest tenth of round trips (the whole run, 45 s,
    /// so its midpoints are good to about 20 µs; the diagnosis checked it
    /// against the samples under 250 µs, which are good to 125 µs whatever
    /// the link's asymmetry). At every sample from the 3rd on, at the
    /// receive instant and 100 ms later (the background service's
    /// interval), the figure must cover the error; from `settled` samples
    /// on (index) it must also be under `limit_us`. Returns (worst figure after
    /// settling, worst error / figure) in µs and as a ratio.
    fn replay(csv: &str, settled: usize, limit_us: f64) -> (f64, f64) {
        let tr = trace(csv);
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let mut ext = TickExtender::default();
        let pts: Vec<(f64, f64, f64)> = tr
            .iter()
            .map(|&(t0, k, t1)| ((t0 + t1) / 2.0, ext.extend(k) as f64, t1 - t0))
            .collect();
        let mut rtts: Vec<f64> = pts.iter().map(|p| p.2).collect();
        rtts.sort_by(f64::total_cmp);
        let p10 = rtts[rtts.len() / 10];
        let fast: Vec<(f64, f64)> = pts
            .iter()
            .filter(|p| p.2 <= p10)
            .map(|p| (p.0, p.1))
            .collect();
        let (a, b) = line(&fast);
        // The truth checked whatever the link's asymmetry: every sample
        // under 250 µs round trip read the device within its round trip,
        // so its midpoint is within 125 µs of the true line.
        for p in pts.iter().filter(|p| p.2 < 250e-6) {
            let off = (p.1 - (a + b * p.0)) / b;
            assert!(
                off.abs() <= 125e-6,
                "truth line {:.1} us off a fast sample",
                off * 1e6
            );
        }
        let (mut worst_fig, mut worst_ratio) = (0.0f64, 0.0f64);
        for (i, &(t0, k, t1)) in tr.iter().enumerate() {
            m.add(at(t0), k, at(t1));
            if i < 2 {
                continue;
            }
            for q in [t1, t1 + 0.1] {
                let err = (m.tick_at_f64(at(q)) - (a + b * q)) / b;
                let u = m.uncertainty(at(q)).as_secs_f64();
                worst_ratio = worst_ratio.max(err.abs() / u);
                assert!(
                    err.abs() <= u,
                    "sample {i}: error {:.1} us > figure {:.1} us",
                    err * 1e6,
                    u * 1e6
                );
                if i >= settled {
                    worst_fig = worst_fig.max(u * 1e6);
                    assert!(
                        u * 1e6 <= limit_us,
                        "sample {i}: figure {:.1} us over {limit_us} us",
                        u * 1e6
                    );
                }
            }
        }
        (worst_fig, worst_ratio)
    }

    /// ksk-23tv: the Trident's Manta (USB behind the FE1.1S hub's
    /// transaction translator on the CM5's dwc2) and EBB36 (CAN through a
    /// gs_usb adapter on the same hub), sampled every 100 ms plus a random
    /// 0 to 1 ms as the host now samples. The old estimator said 600 to
    /// 950 µs here (enable refused at 350 µs) while its real error was
    /// under 200 µs. The figure now stays under the 350 µs limit from the
    /// 50th sample on (5 s of the background service; before that the
    /// lowest 8 of fewer samples are not all fast ones), and above the real
    /// error at every point. With the review's fixes (gap term, 3 ppm
    /// wander, break test) the worst figure after the 50th sample is
    /// 266 µs (Manta) and 326 µs (EBB36); worst error / figure 0.54 and
    /// 0.35.
    #[test]
    fn trident_traces_fit_under_the_limit_and_cover_the_error() {
        for (name, csv) in [
            (
                "manta",
                include_str!("../testdata/clock-trident-manta-dither.csv"),
            ),
            (
                "ebb36",
                include_str!("../testdata/clock-trident-ebb-dither.csv"),
            ),
        ] {
            let (fig, ratio) = replay(csv, 50, 350.0);
            println!("{name}: worst figure {fig:.0} us, worst error / figure {ratio:.2}");
        }
    }

    /// The estimator before ksk-23tv, for comparisons: the lower-RTT half
    /// of the last 64 samples, each bounded by its RTT excess halved plus
    /// half the median excess. Returns (prediction error at `t`, figure),
    /// seconds, for truth `true_tick`.
    fn old_rule(m: &ClockModel, t: f64, true_tick: &dyn Fn(f64) -> f64) -> (f64, f64) {
        let mut v: Vec<ClockObs> = m.obs.iter().rev().take(64).copied().collect();
        v.sort_by_key(|o| o.rtt);
        let med = v[v.len() / 2].rtt.as_secs_f64();
        v.truncate(v.len().div_ceil(2));
        let pts: Vec<(f64, f64)> = v.iter().map(|o| (o.host_s, o.tick as f64)).collect();
        let (a, b) = line(&pts);
        let rmin = v[0].rtt.as_secs_f64();
        let n = v.len() as f64;
        let tm = pts.iter().map(|p| p.0).sum::<f64>() / n;
        let sxx: f64 = pts.iter().map(|p| (p.0 - tm) * (p.0 - tm)).sum();
        let u = v
            .iter()
            .map(|o| {
                let w = (1.0 / n + (t - tm) * (o.host_s - tm) / sxx).abs();
                w * ((o.rtt.as_secs_f64() - rmin) / 2.0 + (med - rmin) / 2.0)
            })
            .sum();
        ((a + b * t - true_tick(t)) / b, u)
    }

    /// Symmetric low jitter (an SKR-like USB link: 100 µs each way plus
    /// 0 to 20 µs, sampled every 100 ms plus the dither): the new figure is
    /// no worse than the old rule's, and both cover the error.
    #[test]
    fn symmetric_low_jitter_no_worse_than_the_old_rule() {
        let c = kiseki_time::World::new(11);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let rate = 8_000_000.0 * (1.0 - 37e-6);
        let true_tick = |t: f64| 1.0e9 + rate * t;
        let mut g = Lcg(99);
        let (mut new_sum, mut old_sum, mut n) = (0.0, 0.0, 0);
        let mut t = 0.0;
        for i in 0..400 {
            t += 0.1 + g.f() * 1e-3;
            let read = t + 100e-6 + g.f() * 20e-6;
            let back = read + 100e-6 + g.f() * 20e-6;
            m.add(at(t), (true_tick(read) as u64) as u32, at(back));
            if i < 64 {
                continue;
            }
            let q = back + 0.1;
            let err = (m.tick_at_f64(at(q)) - true_tick(q)) / rate;
            let u = m.uncertainty(at(q)).as_secs_f64();
            // `old_rule` takes the model's time (from its epoch, 1 ms before `at(0)`).
            let off = at(0.0).duration_since(m.epoch).as_secs_f64();
            let (old_err, old_u) = old_rule(&m, q + off, &|x| true_tick(x - off));
            assert!(err.abs() <= u, "sample {i}: error {err:e} > figure {u:e}");
            assert!(old_err.abs() <= old_u, "old rule, sample {i}");
            new_sum += u;
            old_sum += old_u;
            n += 1;
        }
        let (new_mean, old_mean) = (new_sum / n as f64 * 1e6, old_sum / n as f64 * 1e6);
        println!("symmetric 20 us jitter: mean figure new {new_mean:.1} us, old {old_mean:.1} us");
        assert!(
            new_mean <= old_mean,
            "new {new_mean:.1} us > old {old_mean:.1} us"
        );
    }

    /// The Trident traces through the old rule: it covered the error but
    /// said 600 to 950 µs, the refusals of ksk-23tv.
    #[test]
    fn trident_traces_old_rule_was_far_over_the_limit() {
        let tr = trace(include_str!("../testdata/clock-trident-manta-dither.csv"));
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let mut least = f64::INFINITY;
        for (i, &(t0, k, t1)) in tr.iter().enumerate() {
            m.add(at(t0), k, at(t1));
            if i >= 64 {
                let q = at(t1).duration_since(m.epoch).as_secs_f64();
                least = least.min(old_rule(&m, q, &|_| 0.0).1);
            }
        }
        println!("manta trace, old rule: least figure {:.0} us", least * 1e6);
        assert!(least > 350e-6);
    }

    /// A link whose round trip never varies (the simulator without
    /// jitter): every sample ties, and the fit must take the newest, not a
    /// burst from long ago to extrapolate from (found in the printer
    /// batch tests: 24 connect samples over 56 ms, then 35 s on, the
    /// figure was 354 µs and refused an enable).
    #[test]
    fn equal_round_trips_fit_the_newest_samples() {
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(10_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let rate = 10_000_000.0 * (1.0 + 12e-6);
        let sample = |m: &mut ClockModel, t: f64| {
            m.add(at(t), ((rate * (t + 200e-6)) as u64) as u32, at(t + 400e-6));
        };
        for i in 0..24 {
            sample(&mut m, f64::from(i) * 0.002);
        }
        let mut t = 35.0;
        for _ in 0..30 {
            sample(&mut m, t);
            t += 0.1;
        }
        let u = m.uncertainty(at(t + 0.1)).as_secs_f64();
        assert!(u < 5e-6, "figure {:.1} us", u * 1e6);
    }

    #[test]
    fn inverse_and_extend_near() {
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(1_000_000, &c);
        let t0 = c.now();
        m.add(t0, u32::MAX - 10, t0);
        m.add(
            t0 + Duration::from_secs(1),
            999_989,
            t0 + Duration::from_secs(1),
        );
        let at = t0 + Duration::from_millis(500);
        let k = m.tick_at_f64(at);
        let back = m.instant_at(k);
        let err = if back > at { back - at } else { at - back };
        assert!(err < Duration::from_micros(1));
        // A wire tick just past the wrap maps beyond 2^32.
        let e = m.extend_near(5, t0);
        assert_eq!(e, u64::from(u32::MAX) + 6);
    }

    /// ksk-c539: samples, then no sample for longer than half a tick wrap
    /// at 8 MHz (268 s; a machine faulted for minutes), the device's rate
    /// drifting by 50 ppm meanwhile, then 8 new samples with lower or
    /// higher RTT than the old ones. The model must predict from the new
    /// samples only: before the fix the new ticks were extended 2^32 wrong
    /// (garbage rate) or, with higher RTT, ignored by the RTT filter (a
    /// stale extrapolation 17 ms off).
    #[test]
    fn resync_after_long_gap_ignores_stale_samples() {
        for new_rtt_us in [50u64, 2000] {
            let c = kiseki_time::World::new(0);
            let mut m = ClockModel::new(8_000_000, &c);
            let base = c.now() + Duration::from_millis(1);
            let at = |s: f64| base + Duration::from_secs_f64(s);
            let r0 = 8_000_000.0 * (1.0 + 20e-6);
            let off = 4.0e9;
            let old = |t: f64| off + r0 * t;
            let sample = |m: &mut ClockModel, t: f64, rtt: f64, f: &dyn Fn(f64) -> f64| {
                let read = t + rtt / 2.0;
                m.add(at(t), (f(read) as u64) as u32, at(t + rtt));
            };
            let mut t = 0.0;
            for _ in 0..64 {
                sample(&mut m, t, 500e-6, &old);
                t += 0.5;
            }
            let tick_before = m.tick_at(at(t));
            let gap_end = t + 352.0;
            let r1 = 8_000_000.0 * (1.0 + 70e-6);
            let new = move |x: f64| old(t) + r1 * (x - t);
            t = gap_end;
            for _ in 0..8 {
                sample(&mut m, t, new_rtt_us as f64 * 1e-6, &new);
                t += 0.002;
            }
            let q = t + 0.1;
            let err_s = (m.tick_at_f64(at(q)) - new(q)) / r1;
            assert!(
                err_s.abs() < 1e-3,
                "new rtt {new_rtt_us} us: error {err_s} s, {} ppm",
                m.ppm()
            );
            assert!((m.ppm() - 70.0).abs() < 50.0, "ppm {}", m.ppm());
            // Extended ticks stay continuous across the gap.
            assert!(m.tick_at(at(q)) > tick_before);
            assert_eq!(m.len(), 8);
        }
    }

    /// ksk-c539: what a restarted model (8 samples) can promise, by the
    /// spacing of those samples, with an RTT jittering between 300 and
    /// 700 us. Prints the table; asserts that `recover`'s spacing (50 ms)
    /// does far better 100 ms ahead than 2 ms spacing. Eight samples are
    /// under [`MIN_STAT`], so each counts with half its round trip (the
    /// statistical terms are not trusted on so few, ksk-23tv review): the
    /// figure is over a triggered move's 350 µs limit either way, and the
    /// move checks' re-sync (8 more samples) or a second of the
    /// background service brings it down.
    #[test]
    fn restarted_model_uncertainty_by_sample_spacing() {
        let unc_100ms = |spacing: f64, n: u32| {
            let c = kiseki_time::World::new(0);
            let mut m = ClockModel::new(10_000_000, &c);
            let base = c.now() + Duration::from_millis(1);
            let at = |s: f64| base + Duration::from_secs_f64(s);
            let r = 10_000_000.0 * (1.0 - 60e-6);
            let mut t = 1000.0;
            for j in 0..n {
                let rtt = 300e-6 + f64::from(j % 3) * 200e-6;
                m.add(at(t), ((r * (t + rtt / 2.0)) as u64) as u32, at(t + rtt));
                t += spacing;
            }
            m.uncertainty(at(t + 0.1)).as_secs_f64() * 1e6
        };
        for sp in [0.002, 0.01, 0.02, 0.05] {
            println!(
                "spacing {sp}: uncertainty at +100 ms {:.0} us (8 samples), {:.0} us (16)",
                unc_100ms(sp, 8),
                unc_100ms(sp, 16)
            );
        }
        assert!(unc_100ms(0.05, 8) * 4.0 < unc_100ms(0.002, 8));
        // A second of the background service (10 samples more at 100 ms).
        assert!(unc_100ms(0.1, 18) < 350.0, "{}", unc_100ms(0.1, 18));
    }

    /// Link models of the ksk-23tv review, sampled as the background
    /// service does (every 100 ms plus the 0 to 1 ms dither).
    #[derive(Clone, Copy)]
    enum Link {
        /// `base` each way; the reply waits for the next 1 ms frame
        /// boundary (offset `phase`), plus uniform 0..`up` request jitter.
        Frame { base: f64, phase: f64, up: f64 },
        /// `base` each way plus symmetric Pareto jitter.
        Pareto { base: f64, scale: f64, alpha: f64 },
        /// `base` each way plus an exponential wait on the request only.
        UpExp { base: f64, mean: f64 },
        /// `base` each way plus uniform 0..`j` each way (SKR-like).
        Uniform { base: f64, j: f64 },
    }

    /// One exchange at host send time `t0`: (device read time, receive time).
    fn exchange(link: Link, t0: f64, g: &mut Lcg) -> (f64, f64) {
        match link {
            Link::Frame { base, phase, up } => {
                let tr = t0 + base + g.f() * up;
                let t1 = tr + base;
                (tr, ((t1 - phase) / 1e-3).ceil() * 1e-3 + phase)
            }
            Link::Pareto { base, scale, alpha } => {
                let mut p = || (scale * (g.f().max(1e-12).powf(-1.0 / alpha) - 1.0)).min(0.02);
                let tr = t0 + base + p();
                (tr, tr + base + p())
            }
            Link::UpExp { base, mean } => {
                let tr = t0 + base - mean * g.f().max(1e-12).ln();
                (tr, tr + base)
            }
            Link::Uniform { base, j } => {
                let tr = t0 + base + g.f() * j;
                (tr, tr + base + g.f() * j)
            }
        }
    }

    /// Runs `samples` exchanges on `link` against the device clock
    /// `truth(t)` (ticks at 8 MHz); from sample `from` on, at the receive
    /// instant and 100 ms later, calls `check(t, err, figure)` (seconds).
    fn run_link(
        seed: u64,
        link: Link,
        truth: &dyn Fn(f64) -> f64,
        samples: usize,
        from: usize,
        check: &mut dyn FnMut(f64, f64, f64),
    ) {
        let c = kiseki_time::World::new(seed);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let mut g = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut grid = 1.0;
        for i in 0..samples {
            grid += 0.1;
            let t0 = grid + g.f() * 1e-3;
            let (tr, t1) = exchange(link, t0, &mut g);
            m.add(at(t0), (truth(tr).round() as u64) as u32, at(t1));
            if i < from {
                continue;
            }
            for q in [t1, t1 + 0.1] {
                let err = (m.tick_at_f64(at(q)) - truth(q)) / 8e6;
                check(q, err, m.uncertainty(at(q)).as_secs_f64());
            }
        }
    }

    fn steady(t: f64) -> f64 {
        1.0e9 + 8e6 * (1.0 + 37e-6) * t
    }

    /// ksk-23tv review finding 3: on a reply frame grid (two phases), with
    /// request-side exponential waits, with frame plus request jitter and
    /// with symmetric heavy tails, the figure covers the error at every
    /// check (the first version failed about 0.1 % of them on the frame
    /// grid, by up to 1.46 times, and 1.7 times with request waits).
    #[test]
    fn figure_covers_the_error_on_frame_one_sided_and_heavy_tailed_links() {
        let links = [
            (
                "frame",
                Link::Frame {
                    base: 60e-6,
                    phase: 0.0,
                    up: 0.0,
                },
            ),
            (
                "frame phase 0.3 ms",
                Link::Frame {
                    base: 60e-6,
                    phase: 0.3e-3,
                    up: 0.0,
                },
            ),
            (
                "frame + 200 us request jitter",
                Link::Frame {
                    base: 60e-6,
                    phase: 0.0,
                    up: 200e-6,
                },
            ),
            (
                "request-side exp 300 us",
                Link::UpExp {
                    base: 100e-6,
                    mean: 300e-6,
                },
            ),
            (
                "pareto 1.1",
                Link::Pareto {
                    base: 100e-6,
                    scale: 20e-6,
                    alpha: 1.1,
                },
            ),
            (
                "pareto 3",
                Link::Pareto {
                    base: 100e-6,
                    scale: 200e-6,
                    alpha: 3.0,
                },
            ),
        ];
        for (name, link) in links {
            let mut worst = 0.0f64;
            for seed in 0..12 {
                run_link(seed, link, &steady, 300, 24, &mut |q, err, u| {
                    worst = worst.max(err.abs() / u);
                    assert!(
                        err.abs() <= u,
                        "{name}, seed {seed}, {q:.1} s: error {:.1} us > figure {:.1} us",
                        err * 1e6,
                        u * 1e6
                    );
                });
            }
            println!("{name}: worst error / figure {worst:.2}");
        }
    }

    /// ksk-23tv review finding 4: fits over 3 to 9 samples (each counted
    /// with half its round trip) cover the error at once.
    #[test]
    fn small_fits_cover_the_error() {
        for n in 3..MIN_STAT + 2 {
            for seed in 0..200 {
                let link = Link::Frame {
                    base: 60e-6,
                    phase: 0.0,
                    up: 0.0,
                };
                run_link(seed, link, &steady, n, n - 1, &mut |_, err, u| {
                    assert!(err.abs() <= u, "{n} samples, seed {seed}: {err:e} > {u:e}");
                });
            }
        }
    }

    /// ksk-23tv review finding 2: a step of the clock rate (an NTP
    /// frequency update on the host) of 2, 5 and 20 ppm at 40 s, on an
    /// SKR-like symmetric narrow link (100 µs plus 0 to 10 µs each way) and
    /// on a frame-grid link: the figure covers the error at every check
    /// from the step on (the first version understated 1.7 to 13 times on
    /// the narrow link for up to 12.8 s), and on the narrow link the real
    /// error stays under what the rule before ksk-23tv let through.
    #[test]
    fn rate_steps_are_covered() {
        for (name, link) in [
            (
                "narrow",
                Link::Uniform {
                    base: 100e-6,
                    j: 10e-6,
                },
            ),
            (
                "frame",
                Link::Frame {
                    base: 60e-6,
                    phase: 0.0,
                    up: 0.0,
                },
            ),
        ] {
            for ppm in [2.0, 5.0, 20.0] {
                let truth = move |t: f64| {
                    let b = 1.0e9 + 8e6 * t;
                    if t > 40.0 {
                        b + 8e6 * ppm * 1e-6 * (t - 40.0)
                    } else {
                        b
                    }
                };
                let (mut worst, mut max_err) = (0.0f64, 0.0f64);
                for seed in 0..10 {
                    run_link(seed, link, &truth, 600, 24, &mut |q, err, u| {
                        if q < 39.0 {
                            return;
                        }
                        worst = worst.max(err.abs() / u);
                        max_err = max_err.max(err.abs());
                        assert!(
                            err.abs() <= u,
                            "{name}, {ppm} ppm, seed {seed}, {q:.1} s: error {:.1} us > figure {:.1} us",
                            err * 1e6,
                            u * 1e6
                        );
                    });
                }
                println!(
                    "{name} step {ppm} ppm: worst error / figure {worst:.2}, max error {:.1} us",
                    max_err * 1e6
                );
                if name == "narrow" {
                    // The old rule's error on this link (reviewer's 30
                    // seeds): 3.6, 7.4, 27 µs.
                    let limit = if ppm < 3.0 {
                        8e-6
                    } else if ppm < 10.0 {
                        12e-6
                    } else {
                        27e-6
                    };
                    assert!(max_err < limit, "{max_err:e}");
                }
            }
        }
    }

    /// K-1323: a toolhead's answers while its accelerometer streams have so
    /// much scatter that chance looks like a break now and then. A restart
    /// from the few newest of them put the figure at 1.5 to 2.6 ms, in 27 of
    /// 150 runs of a minute. Recorded exchanges in random order, in pieces of
    /// 2 s: the figure stays low on a steady clock and covers the error, also
    /// over a step of the rate, and a large step still restarts the model.
    #[test]
    fn scatter_is_not_taken_for_a_break() {
        const PIECE: usize = 20;
        let (mut kept, mut worse) = (0, 0);
        let csv = include_str!("../testdata/clock-zero-toolhead-stream.csv");
        let x: Vec<Vec<f64>> = csv
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                l.split(',')
                    .map(|v| v.parse::<f64>().unwrap() * 1e-6)
                    .collect()
            })
            .collect();
        for (ppm, runs) in [(0.0, 40), (5.0, 20), (20.0, 20), (300.0, 10)] {
            let truth = |t: f64| 1e9 + 8e6 * (t + ppm * 1e-6 * (t - 40.0).max(0.0));
            let (mut spikes, mut restarts) = (0, 0);
            for seed in 1..=runs {
                let c = kiseki_time::World::new(seed);
                let mut m = ClockModel::new(8_000_000, &c).on_can(Some(1_000_000));
                let base = c.now() + Duration::from_millis(1);
                let at = |s: f64| base + Duration::from_secs_f64(s);
                let mut g = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let (mut t, mut most, mut least_len) = (1.0, 0.0f64, WINDOW);
                for n in 0..39 {
                    let from = (g.f() * (x.len() - PIECE) as f64) as usize;
                    for v in &x[from..from + PIECE] {
                        t += v[2].clamp(0.05, 0.3);
                        let back = t + v[1];
                        m.add(at(t - v[0]), (truth(t) as u64) as u32, at(back));
                        if n < 7 {
                            continue;
                        }
                        least_len = least_len.min(m.len());
                        if m.suspect() && m.suspicion.fits == BREAK_HOLD - 1 {
                            // Kept just now: no worse than starting over.
                            let last_s = m.quality.last_s;
                            let h = last_s + HORIZON_S;
                            let anew = m.fit_window(&m.obs[m.len() - MIN_SHRINK..], last_s);
                            kept += 1;
                            worse +=
                                usize::from(anew.is_some_and(|f| f.u < 0.65 * m.quality.bound(h)));
                        }
                        for q in [back, back + 0.1] {
                            let err = (m.tick_at_f64(at(q)) - truth(q)).abs() / 8e6;
                            let u = m.uncertainty(at(q)).as_secs_f64();
                            assert!(
                                err <= u || ppm > 20.0,
                                "{ppm} ppm, seed {seed}, {q:.1} s: {err:e} > {u:e}"
                            );
                            most = most.max(u);
                        }
                    }
                }
                spikes += usize::from(most > 1.2e-3);
                restarts += usize::from(least_len < WINDOW);
            }
            println!("{ppm} ppm: {spikes} of {runs} runs over 1.2 ms, {restarts} with a restart");
            if ppm < 10.0 {
                // Now and then a restart has a clearly lower figure; the old rule
                // restarted in a quarter of the runs.
                assert_eq!(spikes, 0, "{ppm} ppm");
                assert!(restarts * 10 <= runs as usize, "{ppm} ppm: {restarts}");
            } else if ppm > 100.0 {
                assert_eq!(restarts, runs as usize, "{ppm} ppm");
            }
        }
        println!("windows kept {kept}, with a clearly higher figure than a restart {worse}");
        assert!(kept > 20 && worse == 0, "{kept} {worse}");
    }

    /// K-1323 review finding 1: 4.5 s after a step of 30 ppm on a frame-grid
    /// link the break test does not fire at one sample, with the old samples
    /// still in the window: the figure stays widened.
    #[test]
    fn a_kept_window_stays_widened_after_a_step() {
        let link = Link::Frame {
            base: 60e-6,
            phase: 0.0,
            up: 0.0,
        };
        let truth = |t: f64| 1.0e9 + 8e6 * (t + 30e-6 * (t - 40.0).max(0.0));
        for seed in [55, 56, 57] {
            run_link(seed, link, &truth, 600, 24, &mut |q, err, u| {
                assert!(err.abs() <= u, "seed {seed}, {q:.1} s: {err:e} > {u:e}");
            });
        }
    }

    /// ksk-23tv review finding 6: a quiet link that turns noisy (0 to 2 ms
    /// each way, base unchanged) is seen within seconds (the first version
    /// kept the window's quiet samples and took 11.4 s to pass 350 µs).
    #[test]
    fn a_link_turning_noisy_is_seen_within_seconds() {
        let c = kiseki_time::World::new(1);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let mut g = Lcg(77);
        let mut t = 1.0;
        let mut first = None;
        for _ in 0..600 {
            t += 0.1;
            let t0 = t + g.f() * 1e-3;
            let noisy = t > 30.0;
            let mut j = || if noisy { g.f() * 2e-3 } else { g.f() * 20e-6 };
            let tr = t0 + 100e-6 + j();
            let t1 = tr + 100e-6 + j();
            m.add(at(t0), (steady(tr) as u64) as u32, at(t1));
            if noisy && first.is_none() && m.uncertainty(at(t1)) > Duration::from_micros(350) {
                first = Some(t - 30.0);
            }
        }
        println!("noisy from 30 s: figure over 350 us after {first:?} s");
        assert!(first.is_some_and(|d| d < 3.0), "{first:?}");
    }

    /// The wander term on a tight cluster extrapolated (a connect burst of
    /// 24 samples over 48 ms, then nothing fast: a link whose up delay grew
    /// from 1 to 40 ms, ksk-6kxy's test): anchored at the samples it grows
    /// with about `W * |t - cluster|` (9 µs here), not with the cluster's
    /// huge extrapolation weights (the first form of the term said about
    /// 470 µs 3 s on and refused homing). The rest of the figure is the
    /// tick quantisation extrapolated (about 50 µs).
    #[test]
    fn wander_term_stays_small_extrapolating_a_burst() {
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(8_000_000, &c);
        let base = c.now() + Duration::from_millis(1);
        let at = |s: f64| base + Duration::from_secs_f64(s);
        let mut t = 0.0;
        let add = |m: &mut ClockModel, t: f64, up: f64| {
            let tr = t + up;
            m.add(at(t), (steady(tr) as u64) as u32, at(tr + 200e-6));
        };
        for _ in 0..24 {
            add(&mut m, t, 1e-3);
            t += 0.002;
        }
        for _ in 0..30 {
            add(&mut m, t, 40e-3);
            t += 0.1;
        }
        let u = m.uncertainty(at(t + 0.1)).as_secs_f64();
        assert!(u < 100e-6, "figure {:.1} us", u * 1e6);
    }

    #[test]
    fn extender_wraps() {
        let mut e = TickExtender::default();
        assert_eq!(e.extend(u32::MAX - 1), u64::from(u32::MAX - 1));
        assert_eq!(e.extend(3), u64::from(u32::MAX) + 4);
        assert_eq!(e.extend(1), u64::from(u32::MAX) + 2);
    }
}
