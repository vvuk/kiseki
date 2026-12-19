// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Load-cell state (HAL-independent; `docs/load-cell.md`).
//!
//! The chip (an HX711 on two GPIOs) is read by board code: a thread-mode
//! task polls data-ready, clocks a conversion out and pushes it with
//! [`crate::LinkCtx::load_cell_sample`] (constant work under the device
//! lock). Nothing here touches a pin. The task reads the configuration
//! with [`crate::LinkCtx::load_cell_config`] and resets the chip whenever
//! its generation changes.
//!
//! L classifies each reading (saturation, a stuck value), keeps the
//! median-of-three filter and publishes the filtered value to M, where the
//! trigger (`TriggerCondition::LoadCell`) and the stale check run in the
//! motion tick: integer counts against integer thresholds, constant work.
//! The tare, the threshold in counts and the contact height are host
//! knowledge.

use kiseki_proto::{
    LOAD_CELL_BATCH_LEN, LOAD_CELL_RAW_MAX, LOAD_CELL_RAW_MIN, LOAD_CELL_STUCK_SAMPLES,
    LoadCellConfig, LoadCellDirection, LoadCellError, LoadCellFailure, LoadCellReading,
    LoadCellSample, Tick,
};

/// Load cells fw-core handles. PROVISIONAL.
pub const MAX_LOAD_CELLS: usize = 1;

/// The board's load cells. Every method has a default (no load cell).
pub trait LoadCells {
    /// The image has a load-cell (HX711) reader task.
    const LOAD_CELL: bool = false;
    /// Load cells this image reads (0 or 1; at most [`MAX_LOAD_CELLS`]).
    fn load_cell_count(&self) -> u8 {
        0
    }
}

const EMPTY: LoadCellSample = LoadCellSample {
    tick: 0,
    reading: LoadCellReading::Failed(LoadCellFailure::NoDataReady),
};

/// Per-load-cell state (L).
#[derive(Debug, Clone, Copy)]
pub(crate) struct LoadCellState {
    /// Configured; `None` = not reading.
    pub cfg: Option<LoadCellConfig>,
    /// Bumped by every configuration: the reader resets the chip when it
    /// sees a new one.
    pub generation: u32,
    /// Latest classified, filtered sample (tick already offset); what M
    /// sees. `None` until the filter holds three readings since the last
    /// (re)start (configuration or a failed reading).
    pub latest: Option<LoadCellSample>,
    /// Samples pushed (wrapping; not reset by a configuration, so M sees
    /// every push as new).
    pub seq: u32,
    /// The last raw readings, newest first, `hist_len` valid.
    hist: [i32; 3],
    hist_len: u8,
    /// Raw readings in a row equal to `hist[0]`.
    same: u8,
    /// Stream: every n-th sample, 0 = off.
    pub decimate: u16,
    pub dec_count: u16,
    pub buf: [LoadCellSample; LOAD_CELL_BATCH_LEN],
    pub fill: u8,
    pub dropped: u16,
    /// Tick of the last batch sent (rate bound).
    pub last_batch: Option<Tick>,
}

impl LoadCellState {
    pub(crate) const fn new() -> Self {
        Self {
            cfg: None,
            generation: 0,
            latest: None,
            seq: 0,
            hist: [0; 3],
            hist_len: 0,
            same: 0,
            decimate: 0,
            dec_count: 0,
            buf: [EMPTY; LOAD_CELL_BATCH_LEN],
            fill: 0,
            dropped: 0,
            last_batch: None,
        }
    }

    /// A new configuration: forget every reading (the chip is reset).
    pub(crate) fn configure(&mut self, cfg: LoadCellConfig) {
        self.cfg = Some(cfg);
        self.generation = self.generation.wrapping_add(1);
        self.latest = None;
        self.hist_len = 0;
        self.same = 0;
    }

    /// Record a reading (tick already offset): the raw sample goes to the
    /// stream, the classified and filtered one to [`Self::latest`].
    pub(crate) fn push(&mut self, raw: LoadCellSample) {
        let filtered = match raw.reading {
            LoadCellReading::Failed(f) => {
                // The filter restarts after a failure: no value from
                // before it is mixed into one after it.
                self.hist_len = 0;
                self.same = 0;
                Some(LoadCellReading::Failed(f))
            }
            LoadCellReading::Raw(v) => self.filter(v),
        };
        self.latest = filtered.map(|reading| LoadCellSample {
            tick: raw.tick,
            reading,
        });
        self.seq = self.seq.wrapping_add(1);
        self.stream(raw);
    }

    /// Classify and filter one raw value: `None` while the median window
    /// is not full (fewer than three readings since a (re)start), so a
    /// single spike can never reach the trigger.
    ///
    /// A classified failure (saturated, stuck) restarts the window as a
    /// reader failure does, so the value after it is never the median of
    /// the failed ones. The run of equal readings is kept: a value that
    /// stays frozen keeps reporting `Stuck`.
    fn filter(&mut self, v: i32) -> Option<LoadCellReading> {
        if self.same > 0 && self.hist[0] == v {
            self.same = self.same.saturating_add(1);
        } else {
            self.same = 1;
        }
        self.hist = [v, self.hist[0], self.hist[1]];
        self.hist_len = self.hist_len.saturating_add(1).min(3);
        let failed = if v >= LOAD_CELL_RAW_MAX {
            Some(LoadCellFailure::SaturatedHigh)
        } else if v <= LOAD_CELL_RAW_MIN {
            Some(LoadCellFailure::SaturatedLow)
        } else if self.same >= LOAD_CELL_STUCK_SAMPLES {
            Some(LoadCellFailure::Stuck)
        } else {
            None
        };
        if let Some(f) = failed {
            self.hist_len = 0;
            return Some(LoadCellReading::Failed(f));
        }
        (self.hist_len >= 3)
            .then(|| LoadCellReading::Raw(median3(self.hist[0], self.hist[1], self.hist[2])))
    }

    fn stream(&mut self, s: LoadCellSample) {
        if self.decimate == 0 {
            return;
        }
        self.dec_count = self.dec_count.saturating_add(1);
        if self.dec_count < self.decimate {
            return;
        }
        self.dec_count = 0;
        match self.buf.get_mut(usize::from(self.fill)) {
            Some(slot) => {
                *slot = s;
                self.fill = self.fill.saturating_add(1);
            }
            // Batch full and not sent yet (rate bound or outbox): drop.
            None => self.dropped = self.dropped.saturating_add(1),
        }
    }
}

/// Median of three.
pub(crate) fn median3(a: i32, b: i32, c: i32) -> i32 {
    a.max(b).min(a.min(b).max(c))
}

/// Checks of a [`LoadCellConfig`]. `min_ticks` = 1 ms of device ticks.
pub(crate) fn check(c: &LoadCellConfig, min_ticks: u32) -> Result<(), LoadCellError> {
    let ok = c.stale_ticks >= min_ticks
        && c.stale_ticks <= i32::MAX as u32
        && c.sample_offset_ticks <= i32::MAX as u32
        && c.ready_timeout_us >= 1000
        && c.ready_timeout_us <= i32::MAX as u32;
    if ok {
        Ok(())
    } else {
        Err(LoadCellError::BadParameter)
    }
}

/// Signed force in the trigger's direction, and its size either way, both
/// in counts from `tare` (no overflow: i64).
pub(crate) fn force(v: i32, tare: i32, direction: LoadCellDirection) -> (i64, u64) {
    // Both from i32: the difference and its negation fit an i64 exactly.
    let d = i64::from(v).wrapping_sub(i64::from(tare));
    let signed = match direction {
        LoadCellDirection::Positive => d,
        LoadCellDirection::Negative => d.wrapping_neg(),
        LoadCellDirection::Either => d.abs(),
    };
    (signed, d.unsigned_abs())
}

/// What one look at the latest sample found (M, every motion tick).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadCellCheck {
    /// No new sample, and the latest is fresh.
    Nothing,
    /// A new sample below the threshold.
    Below,
    /// A new sample at or past the threshold, its tick.
    Past(Tick),
    /// Stop and fault: the code and its detail.
    Fault(kiseki_proto::FaultCode, u32),
}

/// Parameters of an armed load-cell trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoadCellTrigger {
    pub tare: i32,
    pub direction: LoadCellDirection,
    pub threshold: u32,
    pub limit: u32,
}

/// Look at the latest sample for an armed trigger; `seen` = the sample
/// counter last evaluated.
pub(crate) fn check_sample(
    st: Option<&LoadCellSnap>,
    now: Tick,
    t: &LoadCellTrigger,
    seen: &mut u32,
) -> LoadCellCheck {
    use kiseki_proto::FaultCode;
    let Some(st) = st else {
        return LoadCellCheck::Fault(FaultCode::LoadCellError, u32::MAX);
    };
    // Unconfigured, or reset since the arm: no reading to trust.
    let (Some(stale), Some(s)) = (st.stale_ticks, st.latest) else {
        return LoadCellCheck::Fault(FaultCode::LoadCellError, u32::MAX);
    };
    if st.seq != *seen {
        *seen = st.seq;
        return match s.reading {
            LoadCellReading::Failed(f) => LoadCellCheck::Fault(FaultCode::LoadCellError, f.code()),
            LoadCellReading::Raw(v) => {
                let (signed, size) = force(v, t.tare, t.direction);
                if size >= u64::from(t.limit) {
                    LoadCellCheck::Fault(
                        FaultCode::LoadCellForceLimit,
                        u32::try_from(size).unwrap_or(u32::MAX),
                    )
                } else if signed >= i64::from(t.threshold) {
                    LoadCellCheck::Past(s.tick)
                } else {
                    LoadCellCheck::Below
                }
            }
        };
    }
    let age = kiseki_proto::tick_diff(now, s.tick);
    if age > 0 && age as u32 > stale {
        return LoadCellCheck::Fault(FaultCode::LoadCellStale, age as u32);
    }
    LoadCellCheck::Nothing
}

/// What the motion core needs of a load cell (written by L).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LoadCellSnap {
    /// Configured (`LoadCellConfig::stale_ticks`), `None` = not reading.
    pub stale_ticks: Option<u32>,
    /// Latest classified, filtered sample.
    pub latest: Option<LoadCellSample>,
    /// Samples since configuration (wrapping).
    pub seq: u32,
}

impl LoadCellSnap {
    /// Not reading, no sample.
    pub(crate) const EMPTY: Self = Self {
        stale_ticks: None,
        latest: None,
        seq: 0,
    };
    pub(crate) fn encode(&self) -> [u32; 6] {
        let (kind, val, tick) = match self.latest {
            None => (0, 0, 0),
            Some(s) => match s.reading {
                LoadCellReading::Raw(v) => (1, v as u32, s.tick),
                LoadCellReading::Failed(f) => (2, f.code(), s.tick),
            },
        };
        [
            u32::from(self.stale_ticks.is_some()),
            self.stale_ticks.unwrap_or(0),
            kind,
            val,
            tick,
            self.seq,
        ]
    }
    pub(crate) fn decode(w: [u32; 6]) -> Self {
        let [cfg, stale, kind, val, tick, seq] = w;
        let reading = match kind {
            1 => Some(LoadCellReading::Raw(val as i32)),
            2 => LoadCellFailure::from_code(val).map(LoadCellReading::Failed),
            _ => None,
        };
        Self {
            stale_ticks: (cfg != 0).then_some(stale),
            latest: reading.map(|reading| LoadCellSample { tick, reading }),
            seq,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(tick: Tick, v: i32) -> LoadCellSample {
        LoadCellSample {
            tick,
            reading: LoadCellReading::Raw(v),
        }
    }

    fn cfg() -> LoadCellConfig {
        LoadCellConfig {
            load_cell: 0,
            gain: kiseki_proto::LoadCellGain::A128,
            sample_offset_ticks: 0,
            ready_timeout_us: 40_000,
            stale_ticks: 1000,
        }
    }

    #[test]
    fn median_of_three_rejects_one_spike() {
        let mut s = LoadCellState::new();
        s.configure(cfg());
        let mut out = [None; 6];
        for (i, v) in [100, 90_000, 110, 120, 130, 140].into_iter().enumerate() {
            s.push(raw(i as u32, v));
            out[i] = s.latest.map(|l| match l.reading {
                LoadCellReading::Raw(v) => v,
                r => panic!("{r:?}"),
            });
        }
        // Nothing until three readings are in; the spike (even the second
        // reading since the start) never passes.
        assert_eq!(
            out,
            [None, None, Some(110), Some(120), Some(120), Some(130)]
        );
        assert_eq!(median3(3, 1, 2), 2);
        assert_eq!(median3(i32::MIN, i32::MAX, 0), 0);
    }

    #[test]
    fn saturation_stuck_and_failures_are_classified() {
        let mut s = LoadCellState::new();
        s.configure(cfg());
        s.push(raw(0, LOAD_CELL_RAW_MAX));
        assert_eq!(
            s.latest.unwrap().reading,
            LoadCellReading::Failed(LoadCellFailure::SaturatedHigh)
        );
        s.push(raw(1, LOAD_CELL_RAW_MIN));
        assert_eq!(
            s.latest.unwrap().reading,
            LoadCellReading::Failed(LoadCellFailure::SaturatedLow)
        );
        for i in 0..u32::from(LOAD_CELL_STUCK_SAMPLES) - 1 {
            s.push(raw(i, 0));
            if i >= 2 {
                assert!(matches!(s.latest.unwrap().reading, LoadCellReading::Raw(0)));
            }
        }
        s.push(raw(99, 0));
        assert_eq!(
            s.latest.unwrap().reading,
            LoadCellReading::Failed(LoadCellFailure::Stuck)
        );
        // The stuck reading restarted the window: three fresh readings.
        s.push(raw(100, 1));
        assert_eq!(s.latest, None);
        s.push(raw(101, 2));
        s.push(raw(101, 3));
        assert_eq!(s.latest.unwrap().reading, LoadCellReading::Raw(2));
        s.push(LoadCellSample {
            tick: 101,
            reading: LoadCellReading::Failed(LoadCellFailure::DoutStuckLow),
        });
        assert_eq!(
            s.latest.unwrap().reading,
            LoadCellReading::Failed(LoadCellFailure::DoutStuckLow)
        );
        // The filter restarted: nothing until three readings are in again.
        s.push(raw(102, 5000));
        assert_eq!(s.latest, None);
        s.push(raw(103, 5002));
        assert_eq!(s.latest, None);
        s.push(raw(104, 5001));
        assert_eq!(s.latest.unwrap().reading, LoadCellReading::Raw(5001));
    }

    #[test]
    fn check_threshold_direction_limit_and_stale() {
        use kiseki_proto::FaultCode;
        let t = LoadCellTrigger {
            tare: -1000,
            direction: LoadCellDirection::Negative,
            threshold: 500,
            limit: 5000,
        };
        let snap = |seq, v: i32, tick| LoadCellSnap {
            stale_ticks: Some(100),
            latest: Some(raw(tick, v)),
            seq,
        };
        let mut seen = 0;
        // Pulling the other way does not count, however far (below limit).
        assert_eq!(
            check_sample(Some(&snap(1, 3000, 10)), 10, &t, &mut seen),
            LoadCellCheck::Below
        );
        assert_eq!(
            check_sample(Some(&snap(2, -1500, 11)), 11, &t, &mut seen),
            LoadCellCheck::Past(11)
        );
        assert_eq!(
            check_sample(Some(&snap(2, -1500, 11)), 50, &t, &mut seen),
            LoadCellCheck::Nothing
        );
        assert_eq!(
            check_sample(Some(&snap(2, -1500, 11)), 112, &t, &mut seen),
            LoadCellCheck::Fault(FaultCode::LoadCellStale, 101)
        );
        // The limit acts either way.
        assert_eq!(
            check_sample(Some(&snap(3, 4000, 12)), 12, &t, &mut seen),
            LoadCellCheck::Fault(FaultCode::LoadCellForceLimit, 5000)
        );
        assert_eq!(
            check_sample(Some(&snap(4, -6000, 13)), 13, &t, &mut seen),
            LoadCellCheck::Fault(FaultCode::LoadCellForceLimit, 5000)
        );
        let failed = LoadCellSnap {
            stale_ticks: Some(100),
            latest: Some(LoadCellSample {
                tick: 14,
                reading: LoadCellReading::Failed(LoadCellFailure::NoDataReady),
            }),
            seq: 5,
        };
        assert_eq!(
            check_sample(Some(&failed), 14, &t, &mut seen),
            LoadCellCheck::Fault(FaultCode::LoadCellError, 1)
        );
        let either = LoadCellTrigger {
            direction: LoadCellDirection::Either,
            ..t
        };
        assert_eq!(
            check_sample(Some(&snap(6, -400, 15)), 15, &either, &mut seen),
            LoadCellCheck::Past(15)
        );
        // Extremes do not overflow.
        assert_eq!(
            force(i32::MIN, i32::MAX, LoadCellDirection::Positive).1,
            u64::from(u32::MAX)
        );
    }

    #[test]
    fn snap_round_trips() {
        for s in [
            LoadCellSnap::EMPTY,
            LoadCellSnap {
                stale_ticks: Some(7),
                latest: Some(raw(9, -8_000_000)),
                seq: 3,
            },
            LoadCellSnap {
                stale_ticks: Some(7),
                latest: Some(LoadCellSample {
                    tick: 1,
                    reading: LoadCellReading::Failed(LoadCellFailure::Stuck),
                }),
                seq: 4,
            },
        ] {
            assert_eq!(LoadCellSnap::decode(s.encode()), s);
        }
    }
}
