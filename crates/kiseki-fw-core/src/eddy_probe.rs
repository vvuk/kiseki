// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current probe state (HAL-independent; `docs/eddy-probe.md`).
//!
//! The chip (an LDC1612 on I2C) is slow to talk to: a register read is
//! about 118 µs at 400 kHz. So nothing here touches the bus. Board code
//! runs a thread-mode sampling task that
//!
//! * takes a configuration job ([`crate::LinkCtx::take_eddy_probe_job`]), writes
//!   the registers and hands the result back
//!   ([`crate::LinkCtx::finish_eddy_probe_job`], which sends the reply), and
//! * polls the chip and pushes every new conversion, or the error it got
//!   instead, with [`crate::LinkCtx::eddy_probe_sample`] (a few µs under the
//!   device lock).
//!
//! The trigger check (`TriggerCondition::EddyProbe`) and the stale check run in
//! [`crate::MotionCtx::tick`] (the motion tick) on the latest pushed sample:
//! raw counts against a raw threshold, no float, constant work. The
//! frequency to height map is host knowledge.

use kiseki_proto::{
    EDDY_PROBE_BATCH_LEN, EddyProbeConfig, EddyProbeError, EddyProbeReading, EddyProbeSample, Tick,
    VarSeq,
};

/// EddyProbes fw-core handles. PROVISIONAL.
pub const MAX_EDDY_PROBES: usize = 1;

/// The board's eddy probe buses. Every method has a default (no eddy probe).
pub trait EddyProbes {
    /// The image has an eddy-current probe (LDC1612) sampling task.
    /// `false` (the default) compiles `kiseki/eddy-probe/stats` out: the
    /// device answers [`kiseki_proto::EddyProbeStatsEp`] like any unknown
    /// key (its reply encoder is about 0.7-1 KB of flash, finding 1 of the
    /// `ldc` review).
    const EDDY_PROBE: bool = false;
    /// EddyProbes this image samples (0 or 1; at most [`MAX_EDDY_PROBES`]).
    fn eddy_probe_count(&self) -> u8 {
        0
    }
    /// The eddy probe's bus and the accelerometer's share their DMA
    /// channels (the Sovol Zero toolhead's STM32F103: I2C2 and SPI2 on
    /// DMA1 channels 4 and 5; K-553, user decision 2026-12-09). `true`:
    /// one sensor at a time (a method, not a constant, so the simulator
    /// can set it per device). The eddy probe holds the channels while its
    /// configuration job runs, its stream is on or an eddy trigger is
    /// armed ([`crate::LinkCtx::eddy_probe_holds_dma`]), and samples only
    /// then; the accelerometer while its configuration job runs or its
    /// stream is on. Activating one while the other holds them is refused
    /// with an error naming the other
    /// ([`kiseki_proto::EddyProbeError::AccelActive`],
    /// [`kiseki_proto::AccelError::EddyProbeActive`]). `false` (the
    /// default): the eddy probe samples whenever it is configured.
    fn shares_dma_with_accel(&self) -> bool {
        false
    }
}

/// An eddy probe configuration for board code to apply
/// ([`crate::LinkCtx::take_eddy_probe_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeJob {
    /// EddyProbe index.
    pub eddy_probe: u8,
    /// Checked register values.
    pub cfg: EddyProbeConfig,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingEddyProbe {
    pub seq: VarSeq,
    pub job: EddyProbeJob,
    pub taken: bool,
}

const EMPTY: EddyProbeSample = EddyProbeSample {
    tick: 0,
    reading: EddyProbeReading::Bus,
};

/// Per-probe state.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EddyProbeState {
    /// Configured (last job succeeded); `None` = not sampling.
    pub cfg: Option<EddyProbeConfig>,
    /// Latest pushed sample (tick already offset).
    pub latest: Option<EddyProbeSample>,
    /// Samples pushed since configuration (wrapping); a trigger remembers
    /// the last one it evaluated.
    pub seq: u32,
    /// Stream: every n-th sample, 0 = off.
    pub decimate: u16,
    pub dec_count: u16,
    pub buf: [EddyProbeSample; EDDY_PROBE_BATCH_LEN],
    pub fill: u8,
    pub dropped: u16,
    /// Tick of the last batch sent (rate bound).
    pub last_batch: Option<Tick>,
    /// Poll timing reported by the sampling task (`kiseki/eddy-probe/stats`).
    pub eddy_poll: EddyProbePollStats,
}

/// The eddy probe (LDC1612) sampling task's poll timing since the last
/// stats read, µs.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EddyProbePollStats {
    polls: u32,
    min: u32,
    max: u32,
    /// Running mean x 16 (weight 1/16), kept across reads.
    typical16: u32,
    interval_max: u32,
}

impl EddyProbePollStats {
    /// A poll that read DATA took `dur_us`; the longest interval between
    /// poll starts since the previous one was `interval_us`.
    pub(crate) fn record(&mut self, dur_us: u32, interval_us: u32) {
        let dur = dur_us.min(u32::from(u16::MAX));
        self.min = if self.polls == 0 {
            dur
        } else {
            self.min.min(dur)
        };
        self.max = self.max.max(dur);
        self.typical16 = if self.typical16 == 0 {
            dur.saturating_mul(16)
        } else {
            // t16 += dur - t16 / 16 (bounded: t16 <= 16 x u16::MAX).
            self.typical16
                .saturating_sub(self.typical16 / 16)
                .saturating_add(dur)
        };
        self.interval_max = self.interval_max.max(interval_us);
        self.polls = self.polls.saturating_add(1);
    }

    /// The window as the wire reports it; starts a new window.
    pub(crate) fn take(&mut self) -> kiseki_proto::EddyProbeStats {
        let sat = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let s = kiseki_proto::EddyProbeStats {
            polls: self.polls,
            poll_min_us: sat(self.min),
            poll_typical_us: sat(self.typical16 / 16),
            poll_max_us: sat(self.max),
            interval_max_us: sat(self.interval_max),
        };
        *self = Self {
            typical16: self.typical16,
            ..Self::default()
        };
        s
    }
}

impl EddyProbeState {
    pub(crate) const fn new() -> Self {
        Self {
            cfg: None,
            latest: None,
            seq: 0,
            decimate: 0,
            dec_count: 0,
            buf: [EMPTY; EDDY_PROBE_BATCH_LEN],
            fill: 0,
            dropped: 0,
            last_batch: None,
            eddy_poll: EddyProbePollStats {
                polls: 0,
                min: 0,
                max: 0,
                typical16: 0,
                interval_max: 0,
            },
        }
    }

    /// Record a sample (tick already offset) and feed the stream.
    pub(crate) fn push(&mut self, s: EddyProbeSample) {
        self.latest = Some(s);
        self.seq = self.seq.wrapping_add(1);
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

/// Register-value checks of a [`EddyProbeConfig`] (SNOSCY9A references in
/// `kiseki_proto::EddyProbeConfig`). `min_stale` = 1 ms of device ticks.
pub(crate) fn check(c: &EddyProbeConfig, min_stale: u32) -> Result<(), EddyProbeError> {
    let fin = c.clock_dividers >> 12;
    let fref = c.clock_dividers & 0x03FF;
    let ok = c.address <= 0x7F
        && c.channel <= 1
        && c.rcount > 8
        && c.settlecount > 3
        && fin >= 1
        && fref >= 1
        && c.clock_dividers & 0x0C00 == 0
        && c.idrive <= 31
        && matches!(c.deglitch, 1 | 4 | 5 | 7)
        && c.far_status & !kiseki_proto::EDDY_PROBE_FAR_ALLOWED == 0
        && c.stale_ticks >= min_stale
        && c.stale_ticks <= i32::MAX as u32
        && c.sample_offset_ticks <= i32::MAX as u32;
    if ok {
        Ok(())
    } else {
        Err(EddyProbeError::BadParameter)
    }
}
