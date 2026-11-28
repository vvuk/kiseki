// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current probe state (HAL-independent; `docs/eddy-probe.md`).
//!
//! The chip (an LDC1612 on I2C) is slow to talk to: a register read is
//! about 118 µs at 400 kHz. So nothing here touches the bus. Board code
//! runs a thread-mode sampling task that
//!
//! * takes a configuration job ([`crate::Device::take_probe_job`]), writes
//!   the registers and hands the result back
//!   ([`crate::Device::finish_probe_job`], which sends the reply), and
//! * polls the chip and pushes every new conversion, or the error it got
//!   instead, with [`crate::Device::probe_sample`] (a few µs under the
//!   device lock).
//!
//! The trigger check (`TriggerCondition::Probe`) and the stale check run in
//! [`crate::Device::poll`] (the motion tick) on the latest pushed sample:
//! raw counts against a raw threshold, no float, constant work. The
//! frequency to height map is host knowledge.

use kiseki_proto::{
    PROBE_BATCH_LEN, ProbeConfig, ProbeError, ProbeReading, ProbeSample, Tick, VarSeq,
};

/// Probes fw-core handles. PROVISIONAL.
pub const MAX_PROBES: usize = 1;

/// The board's probe buses. Every method has a default (no probe).
pub trait Probes {
    /// Probes this image samples (0 or 1; at most [`MAX_PROBES`]).
    fn probe_count(&self) -> u8 {
        0
    }
}

/// A probe configuration for board code to apply
/// ([`crate::Device::take_probe_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeJob {
    /// Probe index.
    pub probe: u8,
    /// Checked register values.
    pub cfg: ProbeConfig,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingProbe {
    pub seq: VarSeq,
    pub job: ProbeJob,
    pub taken: bool,
}

const EMPTY: ProbeSample = ProbeSample {
    tick: 0,
    reading: ProbeReading::Bus,
};

/// Per-probe state.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProbeState {
    /// Configured (last job succeeded); `None` = not sampling.
    pub cfg: Option<ProbeConfig>,
    /// Latest pushed sample (tick already offset).
    pub latest: Option<ProbeSample>,
    /// Samples pushed since configuration (wrapping); a trigger remembers
    /// the last one it evaluated.
    pub seq: u32,
    /// Stream: every n-th sample, 0 = off.
    pub decimate: u16,
    pub dec_count: u16,
    pub buf: [ProbeSample; PROBE_BATCH_LEN],
    pub fill: u8,
    pub dropped: u16,
    /// Tick of the last batch sent (rate bound).
    pub last_batch: Option<Tick>,
}

impl ProbeState {
    pub(crate) const fn new() -> Self {
        Self {
            cfg: None,
            latest: None,
            seq: 0,
            decimate: 0,
            dec_count: 0,
            buf: [EMPTY; PROBE_BATCH_LEN],
            fill: 0,
            dropped: 0,
            last_batch: None,
        }
    }

    /// Record a sample (tick already offset) and feed the stream.
    pub(crate) fn push(&mut self, s: ProbeSample) {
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

/// Register-value checks of a [`ProbeConfig`] (SNOSCY9A references in
/// `kiseki_proto::ProbeConfig`). `min_stale` = 1 ms of device ticks.
pub(crate) fn check(c: &ProbeConfig, min_stale: u32) -> Result<(), ProbeError> {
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
        && c.far_status & !kiseki_proto::PROBE_FAR_ALLOWED == 0
        && c.stale_ticks >= min_stale
        && c.stale_ticks <= i32::MAX as u32
        && c.sample_offset_ticks <= i32::MAX as u32;
    if ok {
        Ok(())
    } else {
        Err(ProbeError::BadParameter)
    }
}
