// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The accelerometer sampling task (feature `accel-task`, or `ldc1612-task`,
//! which the firmware crates enable):
//! the hardware counterpart of the simulator's accelerometer
//! task, driving fw-core's accelerometer module (`kiseki_fw_core::accel`)
//! the same way, for any chip described by an [`AccelChip`]
//! (`crate::adxl345::Adxl345`, `crate::lis2dw12::Lis2dw12`).
//!
//! Generic over the bus (`embedded_hal_async::spi::SpiDevice`: the device
//! owns chip select, low for one transaction) and over its time
//! ([`TaskTime`]): embassy-time on a chip ([`EmbassyTime`]), a thread's
//! clock in the Linux-process device (`kiseki-linux`, feature
//! `accel-loop`, which has no embassy-time). A chip crate supplies the SPI
//! device (the chip's mode and clock) and the hand-off to fw-core
//! ([`AccelLink`]).
//!
//! What it does:
//!
//! * at start: one write stops the chip measuring ([`AccelChip::STANDBY`]:
//!   a chip a reset left measuring stops);
//! * a configuration job: read the id register (else `NoChip` when nothing
//!   drives MISO, `WrongChip` for another value, or for a job of another
//!   chip kind than this image reads); a rate the chip does not have is
//!   `NoSuchAccel`; then [`AccelChip::config_writes`] and the read-back of
//!   [`AccelChip::config_check`] (a mismatch is `Bus`: the chip did not take
//!   the writes); the chip stays not measuring;
//! * a stream start (a new [`Run::run`]): the run's whole configuration
//!   again (the chip may have reset since the job), FIFO and measuring on
//!   ([`AccelChip::start_writes`]), then [`AccelChip::start_check`] read
//!   back (a mismatch ends the stream as `NotConfigured`); then a poll
//!   every [`crate::accel_chip::POLL_SAMPLES`] nominal sample periods: the
//!   FIFO count, and every entry it counts read in one 7-byte transaction,
//!   pushed with the device tick at which its read started and the entries
//!   the count gave after it (`left`); an overflow the count shows is
//!   reported before the entries. The first [`AccelChip::START_DISCARD`]
//!   entries of a stream are read and not pushed;
//! * when fw-core says the stream ended (a stop, its time limit, a fault,
//!   host loss, an armed trigger, a bus error): one write stops the chip
//!   measuring; while idle the task makes no bus traffic, holds no bus
//!   ([`SpiPort::release`]: a bus whose DMA channels are shared with the
//!   eddy probe gives them back, K-553) and checks for work every
//!   [`IDLE_POLL_US`].
//!
//! Faults end the stream with the status fw-core defines: a failed or timed
//! out transfer, or a FIFO count no chip sends ([`AccelChip::fifo`]),
//! report `Bus`; a chip that delivers fewer than [`STALL_ENTRIES`] samples
//! (half the configured rate) in [`STALL_POLLS`] polls is checked: the id
//! wrong or unreadable is `Bus`, a register of [`AccelChip::stall_check`]
//! not what the start wrote (a chip that lost power and came back in its
//! reset state) is `NotConfigured`, otherwise `Bus`. A reset during a
//! stream is so found within 8 poll periods (80, 40, 20 ms at 800, 1600,
//! 3200 Hz), whether the chip then delivers nothing or samples at its reset
//! rate; a healthy stream pays no bus traffic for it.
//!
//! Bounds: every transfer is under [`TRANSFER_TIMEOUT_US`]; a poll reads at
//! most 63 entries (the count's 6 bits; a chip's own bound is lower and
//! enforced by [`AccelChip::fifo`]); every loop iteration awaits a timer or
//! a transfer. Nothing here runs in an interrupt. Between the end of one
//! entry's read and the next FIFO or FIFO count read the task leaves at
//! least [`AccelChip::FIFO_POP_US`].

/// The SPI device trait the task takes, re-exported for the chip crates
/// (which then need no dependency of their own on it).
pub use embedded_hal_async::spi;

use crate::accel_chip::{AccelChip, POLL_SAMPLES, Regs, poll_us};
use core::marker::PhantomData;
use embedded_hal_async::spi::{Operation, SpiDevice};
use kiseki_proto::AccelRate;
use kiseki_proto::{AccelChipId, AccelConfig, AccelConfigResult, AccelError, AccelStatus};

/// Bound on one SPI transaction, µs (the longest, 7 bytes, takes 14 µs at
/// 4 MHz plus the driver's set-up; about 0.1 ms bit-banged).
pub const TRANSFER_TIMEOUT_US: u64 = 1_000;
/// While no stream runs: how often the task looks for a job or a start, µs
/// (the default of [`TaskTime::IDLE_POLL_US`]).
pub const IDLE_POLL_US: u64 = 1_000;
/// Polls (four poll periods: 32 sample periods) in which the chip must
/// deliver [`STALL_ENTRIES`] samples, else it is checked (the ADXL345's
/// turn-on time of `1/rate + 1.1 ms`, Rev. 0 Table 1 note 5, and the
/// LIS2DW12's 3 discarded start samples cost under 5 of the 32).
pub const STALL_POLLS: u8 = 4;
/// Half the nominal samples of [`STALL_POLLS`] polls.
pub const STALL_ENTRIES: u8 = STALL_POLLS * (POLL_SAMPLES as u8) / 2;

/// The task's time. Every wait of the task goes through it. By value, and
/// with futures passed through as they are: [`EmbassyTime`] adds next to
/// nothing to the task's state (an STM32F103 image has about 100 B to
/// spare).
pub trait TaskTime: Copy {
    /// What a [`TaskTime::bounded`] future that was given up returns.
    type Late;
    /// A point in time.
    type Instant: Copy + PartialOrd;
    /// How often an idle task looks for work, µs.
    const IDLE_POLL_US: u64 = IDLE_POLL_US;
    /// Now.
    fn now(self) -> Self::Instant;
    /// `us` after `t` (saturating).
    fn after(t: Self::Instant, us: u64) -> Self::Instant;
    /// Wait until `t` (at once when it has passed).
    fn until(self, t: Self::Instant) -> impl Future<Output = ()>;
    /// `f`, given up after `us`.
    fn bounded<F: Future>(
        self,
        us: u64,
        f: F,
    ) -> impl Future<Output = Result<F::Output, Self::Late>>;
}

/// [`TaskTime`] on embassy-time: every chip's.
#[cfg(any(feature = "accel-task", feature = "ldc1612-task", test))]
#[derive(Debug, Clone, Copy)]
pub struct EmbassyTime;

#[cfg(any(feature = "accel-task", feature = "ldc1612-task", test))]
impl TaskTime for EmbassyTime {
    type Instant = embassy_time::Instant;
    type Late = embassy_time::TimeoutError;

    fn now(self) -> Self::Instant {
        embassy_time::Instant::now()
    }

    fn after(t: Self::Instant, us: u64) -> Self::Instant {
        t.checked_add(embassy_time::Duration::from_micros(us))
            .unwrap_or(embassy_time::Instant::MAX)
    }

    fn until(self, t: Self::Instant) -> impl Future<Output = ()> {
        embassy_time::Timer::at(t)
    }

    fn bounded<F: Future>(
        self,
        us: u64,
        f: F,
    ) -> impl Future<Output = Result<F::Output, Self::Late>> {
        embassy_time::with_timeout(embassy_time::Duration::from_micros(us), f)
    }
}

/// A running stream as the task sees it (fw-core's `AccelRun`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// The configuration in force.
    pub cfg: AccelConfig,
    /// Changes at every stream start: the task empties the FIFO then.
    pub run: u32,
}

/// The hand-off to fw-core (the chip crate wraps its device lock).
#[allow(async_fn_in_trait)]
pub trait AccelLink {
    /// A configuration job, if one is pending (marks it taken).
    fn take_job(&mut self) -> Option<AccelConfig>;
    /// The running stream, `None` when none runs.
    fn run(&mut self) -> Option<Run>;
    /// The device tick now.
    fn tick(&mut self) -> u32;
    /// One FIFO entry: the tick at which its read started, the entries
    /// after it, the raw X, Y, Z bytes.
    fn push(&mut self, tick: u32, left: u8, raw: [u8; 6]);
    /// A FIFO overflow, or the end of the stream (`Bus`, `NotConfigured`).
    fn event(&mut self, status: AccelStatus);
    /// Finish the taken job with `r` once the reply has room.
    async fn finish(&mut self, r: AccelConfigResult);
}

/// A failed transfer (an error or the timeout).
struct Failed;

/// The chip's registers with the per-transfer bound and the FIFO pop gap.
struct Bus<'a, S, C, T: TaskTime> {
    spi: &'a mut S,
    time: T,
    /// End of the last entry read (CS high), for the pop gap.
    popped: Option<T::Instant>,
    chip: PhantomData<C>,
}

impl<S: SpiDevice, C: AccelChip, T: TaskTime> Bus<'_, S, C, T> {
    async fn xfer(&mut self, buf: &mut [u8]) -> Result<(), Failed> {
        let mut ops = [Operation::TransferInPlace(buf)];
        let r = self
            .time
            .bounded(TRANSFER_TIMEOUT_US, self.spi.transaction(&mut ops))
            .await;
        match r {
            Ok(Ok(())) => Ok(()),
            _ => Err(Failed),
        }
    }

    async fn read(&mut self, reg: u8) -> Result<u8, Failed> {
        let mut b = [C::read_cmd(reg), 0];
        self.xfer(&mut b).await?;
        let [_, v] = b;
        Ok(v)
    }

    async fn write(&mut self, (reg, v): (u8, u8)) -> Result<(), Failed> {
        let mut b = C::write_frame(reg, v);
        self.xfer(&mut b).await
    }

    async fn writes(&mut self, w: &Regs) -> Result<(), Failed> {
        for &x in w.as_slice() {
            self.write(x).await?;
        }
        Ok(())
    }

    /// Wait out the FIFO pop time after the last entry read (one µs more
    /// than the chip's: the timer counts whole µs).
    async fn pop_gap(&mut self) {
        if let Some(t) = self.popped.take()
            && C::FIFO_POP_US > 0
        {
            let gap = u64::from(C::FIFO_POP_US) + 1;
            self.time.until(T::after(t, gap)).await;
        }
    }

    async fn fifo_status(&mut self) -> Result<u8, Failed> {
        self.pop_gap().await;
        self.read(C::FIFO_STATUS_REG).await
    }

    /// One FIFO entry (the six data bytes in one multiple-byte read).
    async fn entry(&mut self) -> Result<[u8; 6], Failed> {
        self.pop_gap().await;
        let mut f = C::entry_frame();
        let r = self.xfer(&mut f).await;
        self.popped = Some(self.time.now());
        r?;
        let [_, a, b, c, d, e, g] = f;
        Ok([a, b, c, d, e, g])
    }

    /// Whether every register reads back as `want`.
    async fn holds(&mut self, want: &Regs) -> Result<bool, Failed> {
        for &(reg, v) in want.as_slice() {
            if self.read(reg).await? != v {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The configuration job (the chip left not measuring).
async fn configure<S: SpiDevice, C: AccelChip, T: TaskTime>(
    bus: &mut Bus<'_, S, C, T>,
    cfg: &AccelConfig,
) -> AccelConfigResult {
    let failed = |_: Failed| AccelError::Bus;
    let id = bus.read(C::ID_REG).await.map_err(failed)?;
    crate::accel_chip::check_id(id, C::KIND.chip_id())?;
    if cfg.kind != C::KIND {
        // The host configures another chip than this image reads.
        return Err(AccelError::WrongChip(id));
    }
    if !C::KIND.has_rate(cfg.rate) {
        return Err(AccelError::NoSuchAccel);
    }
    bus.writes(&C::config_writes(cfg)).await.map_err(failed)?;
    if !bus.holds(&C::config_check(cfg)).await.map_err(failed)? {
        return Err(AccelError::Bus);
    }
    Ok(AccelChipId { devid: id })
}

/// Configure (the FIFO emptied), FIFO and measuring on, read back. The
/// status that ends the stream, if one of these fails.
async fn start<S: SpiDevice, C: AccelChip, T: TaskTime>(
    bus: &mut Bus<'_, S, C, T>,
    cfg: &AccelConfig,
) -> Result<(), AccelStatus> {
    let failed = |_: Failed| AccelStatus::Bus;
    bus.writes(&C::start_writes(cfg)).await.map_err(failed)?;
    if !bus.holds(&C::start_check(cfg)).await.map_err(failed)? {
        return Err(AccelStatus::NotConfigured);
    }
    Ok(())
}

/// One poll: the FIFO count and every entry it counts, the first `discard`
/// of them read and not pushed (counted down). The entries read, or the
/// status that ends the stream.
async fn poll<S: SpiDevice, C: AccelChip, L: AccelLink, T: TaskTime>(
    bus: &mut Bus<'_, S, C, T>,
    link: &mut L,
    discard: &mut u8,
) -> Result<u8, AccelStatus> {
    let status = bus.fifo_status().await.map_err(|_| AccelStatus::Bus)?;
    let (n, overflow) = C::fifo(status).ok_or(AccelStatus::Bus)?;
    if overflow {
        link.event(AccelStatus::Overflow);
    }
    for i in 0..n {
        let tick = link.tick();
        let raw = bus.entry().await.map_err(|_| AccelStatus::Bus)?;
        if *discard > 0 {
            *discard = discard.saturating_sub(1);
            continue;
        }
        link.push(tick, n.saturating_sub(1).saturating_sub(i), raw);
    }
    Ok(n)
}

/// A chip that delivered too little ([`STALL_ENTRIES`]): why.
async fn stalled<S: SpiDevice, C: AccelChip, T: TaskTime>(
    bus: &mut Bus<'_, S, C, T>,
    cfg: &AccelConfig,
) -> AccelStatus {
    match bus.read(C::ID_REG).await {
        Ok(id) if id == C::KIND.chip_id() => {}
        _ => return AccelStatus::Bus,
    }
    match bus.holds(&C::stall_check(cfg)).await {
        Ok(false) => AccelStatus::NotConfigured,
        _ => AccelStatus::Bus,
    }
}

/// The poll rule: one period after the scheduled start, but at least a
/// quarter period after the poll ended (a slow poll stretches the period,
/// a late one does not cause a burst).
pub fn next_poll<T: TaskTime>(
    scheduled: T::Instant,
    end: T::Instant,
    period_us: u64,
) -> T::Instant {
    let a = T::after(scheduled, period_us);
    let b = T::after(end, period_us / 4);
    if a > b { a } else { b }
}

fn period(rate: AccelRate) -> u64 {
    u64::from(poll_us(rate))
}

/// The accelerometer's bus for one period of use: a chip crate's SPI
/// device, opened when the task has work and released when it is idle.
/// [`Own`] is a device of its own (open from start to end); a device
/// whose DMA channels are shared with the eddy probe's bus (the Sovol
/// Zero toolhead's STM32F103, K-553, `crate::sensor_dma`) builds its
/// driver on [`SpiPort::open`] from the channels it takes and gives them
/// back on [`SpiPort::release`].
pub trait SpiPort {
    /// The SPI device while open.
    type Dev<'a>: SpiDevice
    where
        Self: 'a;
    /// The device; `None` while the shared DMA channels are held by the
    /// other sensor (the task waits [`IDLE_POLL_US`] and asks again; work
    /// stays pending meanwhile).
    fn open(&mut self) -> Option<Self::Dev<'_>>;
    /// Give shared channels back (called with no device alive, when the
    /// task has no work: no job, no stream, the chip told to stop
    /// measuring). Default: nothing to give.
    fn release(&mut self) {}
}

/// An SPI device of its own as a [`SpiPort`]: always open.
pub struct Own<S>(pub S);

impl<S: SpiDevice> SpiPort for Own<S> {
    type Dev<'a>
        = &'a mut S
    where
        Self: 'a;
    fn open(&mut self) -> Option<&mut S> {
        Some(&mut self.0)
    }
}

/// The sampling task for chip `C` on a device of its own (never returns).
#[cfg(any(feature = "accel-task", feature = "ldc1612-task", test))]
pub async fn run<C: AccelChip, S: SpiDevice, L: AccelLink>(spi: &mut S, link: &mut L) -> ! {
    run_port::<C, _, L>(&mut Own(spi), link).await
}

/// [`run_timed`] on embassy-time.
#[cfg(any(feature = "accel-task", feature = "ldc1612-task", test))]
pub async fn run_port<C: AccelChip, P: SpiPort, L: AccelLink>(port: &mut P, link: &mut L) -> ! {
    run_timed::<C, P, L, _>(port, link, EmbassyTime).await
}

/// The sampling task for chip `C` on `port`, timed by `time` (never
/// returns): the port is opened while there is work (the start-up standby
/// write, a job, a stream) and released when there is none.
pub async fn run_timed<C: AccelChip, P: SpiPort, L: AccelLink, T: TaskTime>(
    port: &mut P,
    link: &mut L,
    time: T,
) -> ! {
    // A chip a reset left measuring stops (no chip: the write goes nowhere,
    // harmlessly): owed until the port first opens.
    let mut standby = true;
    // A job taken while the port could not open: it waits for the bus.
    let mut job: Option<AccelConfig> = None;
    loop {
        if job.is_none() {
            job = link.take_job();
        }
        if !standby && job.is_none() && link.run().is_none() {
            time.until(T::after(time.now(), T::IDLE_POLL_US)).await;
            continue;
        }
        let Some(mut spi) = port.open() else {
            time.until(T::after(time.now(), T::IDLE_POLL_US)).await;
            continue;
        };
        serve::<C, _, _, T>(&mut spi, link, time, &mut job, &mut standby).await;
        drop(spi);
        port.release();
    }
}

/// Serve jobs and streams until there is no work left (returns with the
/// chip not measuring).
async fn serve<C: AccelChip, S: SpiDevice, L: AccelLink, T: TaskTime>(
    spi: &mut S,
    link: &mut L,
    time: T,
    job: &mut Option<AccelConfig>,
    standby: &mut bool,
) {
    let mut bus: Bus<'_, S, C, T> = Bus {
        spi,
        time,
        popped: None,
        chip: PhantomData,
    };
    if core::mem::take(standby) {
        let _ = bus.write(C::STANDBY).await;
    }
    // The stream being served (its run), if any.
    let mut serving: Option<u32> = None;
    let mut next = time.now();
    // Polls and samples since the chip last delivered enough.
    let (mut polls, mut got) = (0u8, 0u8);
    // Entries of the stream still to be read and dropped.
    let mut discard = 0u8;
    loop {
        if let Some(cfg) = job.take().or_else(|| link.take_job()) {
            // fw-core takes no job while a stream runs; the chip ends not
            // measuring either way.
            let r = configure(&mut bus, &cfg).await;
            link.finish(r).await;
            serving = None;
            continue;
        }
        let Some(run) = link.run() else {
            if serving.take().is_some() {
                let _ = bus.write(C::STANDBY).await;
            }
            return;
        };
        // A status that ends the stream is reported and the task still
        // waits for the next poll time: fw-core has ended the stream by
        // then, and the next round stops the chip measuring. The bus is
        // never retried in a loop.
        let p = period(run.cfg.rate);
        if serving != Some(run.run) {
            serving = Some(run.run);
            (polls, got) = (0, 0);
            discard = C::START_DISCARD;
            bus.popped = None;
            if let Err(st) = start(&mut bus, &run.cfg).await {
                link.event(st);
            }
            next = T::after(time.now(), p);
        } else {
            match poll(&mut bus, link, &mut discard).await {
                Ok(n) => {
                    polls = polls.saturating_add(1);
                    got = got.saturating_add(n);
                    if got >= STALL_ENTRIES {
                        (polls, got) = (0, 0);
                    } else if polls >= STALL_POLLS {
                        (polls, got) = (0, 0);
                        let st = stalled(&mut bus, &run.cfg).await;
                        link.event(st);
                    }
                }
                Err(st) => link.event(st),
            }
            next = next_poll::<T>(next, time.now(), p);
        }
        time.until(next).await;
    }
}
