// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Accelerometer stream state (HAL-independent;
//! `docs/resonance-measurement-proposal.md` 3.3, 3.4 and 4).
//!
//! Nothing here touches the bus and nothing runs in the motion interrupt:
//! everything is L's (thread mode). Board code runs an accelerometer task
//! that
//!
//! * takes a configuration job ([`crate::LinkCtx::take_accel_job`]), talks to
//!   the chip and hands the result back
//!   ([`crate::LinkCtx::finish_accel_job`], which sends the reply);
//! * while [`crate::LinkCtx::accel_run`] says the stream runs, reads the
//!   chip's FIFO and pushes every entry with the tick at which its read
//!   started and the entries left after it ([`crate::LinkCtx::accel_push`],
//!   constant work under the device lock), and reports a FIFO overflow or a
//!   bus error ([`crate::LinkCtx::accel_event`]);
//! * calls [`crate::LinkCtx::flush_accel_batches`] from the L chore slot of
//!   the housekeeping rotation (the eddy probe's flush slot,
//!   [`crate::Chore::EddyProbeFlush`]).
//!
//! An image whose HAL leaves [`Accelerometers::ACCEL`] `false` compiles the
//! two endpoints and every entry point's work out, and holds no stream state
//! at all: the state is an [`AccelPort`] the board keeps in its link half's
//! HAL and lends through [`Accelerometers::accel_port`], as the LED buffers
//! live in the board's [`crate::LedPort`] (decision 5: an image without the
//! sensor is the size it was before the module existed).
//!
//! What a stream can delay (`docs/resonance-measurement-proposal.md` 13.1):
//! no batch is made while a trigger is armed (a start is refused, an arm
//! ends the stream and drops its unsent batches), so `Triggered` and
//! `TriggerAlive` never queue behind one. A batch goes only into an empty
//! outbox ([`crate::Outbox::grant_stream`], [`crate::STREAM_QUEUED_MAX`]):
//! the stream holds at most one queued datagram, so every other message
//! (thermal reports, Credits, fault records, replies) finds a slot however
//! slowly the link drains, and ahead of any of them are at most that batch
//! and the two the firmware's CAN path holds outside the queue: 3 batches,
//! 30 CAN frames, at most 8.1 ms at 1 Mbit/s and 16.2 ms at 500 kbit/s with
//! the firmware's one frame in flight (computed from `fw/`; ksk-dq4h).
//!
//! Bounds: [`ACCEL_BUFS`] batch buffers per accelerometer, a whole FIFO on
//! top of a partly filled batch (a
//! sample that finds them all full is dropped and counted), at most one batch per
//! [`kiseki_proto::accel_batch_min_us`] of the link's bit rate on average
//! with a burst of [`kiseki_proto::ACCEL_BATCH_BURST`] (token bucket), so no
//! board code and no host can make a stream load the link above about 500
//! batches/s, nor above [`kiseki_proto::ACCEL_CAN_SHARE_PCT`] of a CAN bus
//! (a rate that needs more is refused at configuration); and every stream
//! ends by itself at its time limit, at most
//! [`kiseki_proto::ACCEL_STREAM_MAX_S`].

use kiseki_proto::{
    ACCEL_BATCH_BURST, ACCEL_BATCH_LEN, ACCEL_MAX_LEFT, ACCEL_SAMPLE_BYTES, AccelBatch,
    AccelConfig, AccelStatus, Tick, VarSeq, tick_diff,
};

/// Accelerometers fw-core handles per device (the first build: one,
/// `docs/resonance-measurement-proposal.md` 3.7).
pub const MAX_ACCELS: usize = 1;

/// The board's accelerometers. Every item has a default (none).
pub trait Accelerometers {
    /// The image has an accelerometer task. `false` (the default) compiles
    /// `kiseki/accel/cfg` and `kiseki/accel/stream` out: the device answers
    /// them like any unknown key (decision 5: only images whose config
    /// declares an accelerometer carry the code).
    const ACCEL: bool = false;
    /// Accelerometers this image reads (0 or 1; at most [`MAX_ACCELS`]).
    fn accel_count(&self) -> u8 {
        0
    }
    /// The stream state the board holds for fw-core. `None` (the default):
    /// no accelerometer, whatever [`Accelerometers::accel_count`] says.
    fn accel_port(&mut self) -> Option<&mut AccelPort> {
        None
    }
    /// Bit rate of the bus the device's link shares, bit/s (CAN: the
    /// image's `KISEKI_CAN_BITRATE`); 0 (the default) for a point-to-point
    /// link. fw-core holds the stream to
    /// [`kiseki_proto::ACCEL_CAN_SHARE_PCT`] of it
    /// ([`kiseki_proto::accel_rate_fits`], the token bucket). On a CAN link
    /// ([`crate::Config::link`]) 0 means unknown and every rate is refused
    /// ([`kiseki_proto::AccelError::BusShare`]): an image that forgets it
    /// streams nothing rather than without a bound. Here and not in
    /// [`crate::Config`] so an image without the accelerometer carries none
    /// of it (decision 5).
    fn accel_bus_bit_rate(&self) -> u32 {
        0
    }
}

/// The accelerometer stream state: what a board with the accelerometer code
/// holds (in its link half's HAL) and lends through
/// [`Accelerometers::accel_port`]. About 280 bytes; an image without the
/// code does not contain it.
#[derive(Debug, Clone)]
pub struct AccelPort {
    pub(crate) accels: [AccelState; MAX_ACCELS],
    pub(crate) job: Option<PendingAccel>,
}

impl Default for AccelPort {
    fn default() -> Self {
        Self::new()
    }
}

impl AccelPort {
    /// Every stream off, nothing configured, no job.
    pub const fn new() -> Self {
        Self {
            accels: [const { AccelState::new() }; MAX_ACCELS],
            job: None,
        }
    }
}

/// A configuration for board code to apply ([`crate::LinkCtx::take_accel_job`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelJob {
    /// The request (index checked).
    pub cfg: AccelConfig,
}

/// A running stream as board code sees it ([`crate::LinkCtx::accel_run`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelRun {
    /// The configuration in force.
    pub cfg: AccelConfig,
    /// Changes at every stream start (wrapping): board code empties the
    /// chip's FIFO when it sees a new value, so a stream never starts with
    /// entries taken before it.
    pub run: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingAccel {
    pub seq: VarSeq,
    pub job: AccelJob,
    pub taken: bool,
}

#[derive(Debug, Clone, Copy)]
struct Buf {
    data: [[u8; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN],
    fill: u8,
    first: u16,
    dropped: u8,
    left: u8,
    tick: Tick,
    status: AccelStatus,
}

impl Buf {
    const fn new() -> Self {
        Self {
            data: [[0; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN],
            fill: 0,
            first: 0,
            dropped: 0,
            left: 0,
            tick: 0,
            status: AccelStatus::Ok,
        }
    }
}

/// Batch buffers per accelerometer: a whole FIFO (32 entries, a poll that
/// came late) fits without a drop on top of a partly filled batch (up to 7
/// samples), `ceil((7 + 32) / 8)` = 5, provided no complete batch is still
/// waiting to be sent. With batches held back (the bucket empty, the
/// outbox full) a late poll can still drop; the drop is counted
/// (`dropped`, and the index gap), never silent.
pub const ACCEL_BUFS: usize = 5;

/// Per-accelerometer state (L's).
#[derive(Debug, Clone, Copy)]
pub(crate) struct AccelState {
    /// The last successful configuration.
    pub cfg: Option<AccelConfig>,
    pub streaming: bool,
    /// Stream starts (wrapping), [`AccelRun::run`].
    pub run: u32,
    /// The host's id of the running stream ([`kiseki_proto::AccelStream::stream`]),
    /// in every batch.
    stream: u8,
    /// Index of the next sample pushed (wrapping), counting dropped ones.
    next: u16,
    /// A ring: `ready` complete batches from `head`, then the one being
    /// filled (none while all are complete).
    bufs: [Buf; ACCEL_BUFS],
    head: u8,
    ready: u8,
    /// Samples dropped since the last complete batch (saturating).
    dropped: u8,
    /// A FIFO overflow since the last complete batch.
    overflow: bool,
    /// A terminal status to send (an empty batch if needed) after the
    /// complete batches, though the stream is off.
    terminal: Option<AccelStatus>,
    /// Token bucket, device ticks of credit (at most `burst x min`).
    credit: u32,
    last_flush: Option<Tick>,
    /// The stream's time limit and the time it has run, device ticks
    /// (counted at each flush; a backwards step counts nothing).
    limit: u64,
    elapsed: u64,
}

impl AccelState {
    pub(crate) const fn new() -> Self {
        Self {
            cfg: None,
            streaming: false,
            run: 0,
            stream: 0,
            next: 0,
            bufs: [Buf::new(); ACCEL_BUFS],
            head: 0,
            ready: 0,
            dropped: 0,
            overflow: false,
            terminal: None,
            credit: 0,
            last_flush: None,
            limit: 0,
            elapsed: 0,
        }
    }

    /// Start stream `stream` (the host's id) at `now` of at most `limit`
    /// device ticks: fresh indices, empty buffers, full credit.
    pub(crate) fn start(&mut self, stream: u8, min: u32, limit: u64, now: Tick) {
        let (cfg, run) = (self.cfg, self.run.wrapping_add(1));
        *self = Self::new();
        self.cfg = cfg;
        self.run = run;
        self.stream = stream;
        self.streaming = true;
        self.credit = min.saturating_mul(ACCEL_BATCH_BURST);
        self.limit = limit;
        self.last_flush = Some(now);
    }

    /// End the stream with a terminal `status` sent after the complete
    /// batches, or (`drop`) instead of them: nothing else of it goes out.
    pub(crate) fn end(&mut self, status: AccelStatus, drop: bool) {
        if !self.streaming {
            return;
        }
        self.streaming = false;
        self.terminal = Some(status);
        if drop {
            self.ready = 0;
            if let Some(b) = self.cur() {
                b.fill = 0;
            }
        }
    }

    /// Time passes to `now` (once per flush): the bucket refills, and a
    /// stream that reached its time limit ends ([`AccelStatus::TimeLimit`],
    /// its complete batches still sent).
    pub(crate) fn advance(&mut self, now: Tick, min: u32) {
        let cap = min.saturating_mul(ACCEL_BATCH_BURST);
        if let Some(last) = self.last_flush {
            let d = tick_diff(now, last);
            if d > 0 {
                self.credit = self.credit.saturating_add(d as u32).min(cap);
                if self.streaming {
                    self.elapsed = self.elapsed.saturating_add(d as u64);
                }
            }
        }
        self.last_flush = Some(now);
        if self.streaming && self.elapsed >= self.limit {
            self.end(AccelStatus::TimeLimit, false);
        }
    }

    /// Stop: nothing more is pushed or sent (a pending terminal batch too
    /// is dropped: the host asked for the stop, or is gone).
    pub(crate) fn stop(&mut self) {
        self.streaming = false;
        self.ready = 0;
        self.terminal = None;
        if let Some(b) = self.cur() {
            b.fill = 0;
        }
    }

    /// The buffer being filled, `None` while every buffer is complete.
    fn cur(&mut self) -> Option<&mut Buf> {
        if usize::from(self.ready) >= ACCEL_BUFS {
            return None;
        }
        let i = usize::from(self.head).wrapping_add(usize::from(self.ready)) % ACCEL_BUFS;
        self.bufs.get_mut(i)
    }

    /// One FIFO entry (board code). Ignored unless streaming.
    pub(crate) fn push(&mut self, read_tick: Tick, left: u8, raw: [u8; ACCEL_SAMPLE_BYTES]) {
        if !self.streaming {
            return;
        }
        let idx = self.next;
        self.next = self.next.wrapping_add(1);
        let (dropped, overflow) = (self.dropped, self.overflow);
        let Some(b) = self.cur() else {
            // Every buffer holds a batch not sent yet: dropped; the index
            // gap and `dropped` tell the host.
            self.dropped = dropped.saturating_add(1);
            return;
        };
        if b.fill == 0 {
            b.first = idx;
        }
        if let Some(slot) = b.data.get_mut(usize::from(b.fill)) {
            *slot = raw;
            b.fill = b.fill.saturating_add(1);
        }
        b.tick = read_tick;
        b.left = left.min(ACCEL_MAX_LEFT);
        if usize::from(b.fill) >= ACCEL_BATCH_LEN {
            b.dropped = dropped;
            b.status = if overflow {
                AccelStatus::Overflow
            } else {
                AccelStatus::Ok
            };
            self.dropped = 0;
            self.overflow = false;
            self.ready = self.ready.saturating_add(1);
            if let Some(n) = self.cur() {
                n.fill = 0;
            }
        }
    }

    /// A FIFO overflow (flagged in the next batch) or a terminal status
    /// (the stream stops; its partial batch goes out with that status).
    pub(crate) fn event(&mut self, status: AccelStatus) {
        if !self.streaming {
            return;
        }
        match status {
            AccelStatus::Ok => {}
            AccelStatus::Overflow => self.overflow = true,
            AccelStatus::Bus | AccelStatus::NotConfigured => self.end(status, false),
            // Ends fw-core decides itself, never board code's to report.
            AccelStatus::TimeLimit | AccelStatus::TriggerArmed => {}
        }
    }

    /// The next batch to send, if one is due and the bucket allows it
    /// (refilled by [`AccelState::advance`]); `sent` must follow when it
    /// went out.
    pub(crate) fn due(&mut self, accel: u8, min: u32) -> Option<AccelBatch> {
        if self.credit < min {
            return None;
        }
        let b = if self.ready > 0 {
            *self.bufs.get(usize::from(self.head) % ACCEL_BUFS)?
        } else {
            // The stream's last batch: what was filled, with the status.
            let st = self.terminal?;
            let next = self.next;
            let dropped = self.dropped;
            let mut b = *self.cur()?;
            if b.fill == 0 {
                b.first = next;
            }
            b.status = st;
            b.dropped = dropped;
            b
        };
        Some(AccelBatch {
            accel,
            stream: self.stream,
            first: b.first,
            dropped: b.dropped,
            left: b.left,
            status: b.status,
            tick: b.tick.to_le_bytes(),
            count: b.fill.min(ACCEL_BATCH_LEN as u8),
            data: b.data,
        })
    }

    /// The batch from [`AccelState::due`] went out.
    pub(crate) fn sent(&mut self, min: u32) {
        self.credit = self.credit.saturating_sub(min);
        if self.ready > 0 {
            let was_full = usize::from(self.ready) >= ACCEL_BUFS;
            self.head = (usize::from(self.head).wrapping_add(1) % ACCEL_BUFS) as u8;
            self.ready = self.ready.saturating_sub(1);
            if was_full && let Some(n) = self.cur() {
                // The freed buffer is the one filled next.
                n.fill = 0;
            }
        } else if self.terminal.take().is_some() {
            self.dropped = 0;
            if let Some(b) = self.cur() {
                b.fill = 0;
            }
        }
    }
}

/// [`kiseki_proto::accel_batch_min_us`] of the link's bit rate in device
/// ticks, rounded up (a cap errs towards sending less; at least 1).
pub(crate) fn batch_min_ticks(tick_rate_hz: u32, link_bit_rate: u32) -> u32 {
    let us = kiseki_proto::accel_batch_min_us(link_bit_rate);
    let t = u64::from(tick_rate_hz)
        .saturating_mul(u64::from(us))
        .div_ceil(1_000_000);
    u32::try_from(t).unwrap_or(u32::MAX).max(1)
}

/// A stream's time limit in device ticks: `seconds` clamped to
/// [`kiseki_proto::ACCEL_STREAM_MAX_S`].
pub(crate) fn limit_ticks(tick_rate_hz: u32, seconds: u16) -> u64 {
    u64::from(seconds.min(kiseki_proto::ACCEL_STREAM_MAX_S)).saturating_mul(u64::from(tick_rate_hz))
}
