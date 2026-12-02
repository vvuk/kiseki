// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The LDC1612 sampling task, written once for every firmware crate
//! (feature `ldc1612-task`; `docs/eddy-probe.md` "Firmware", user
//! decision 2026-12-01: one driver over a generic I2C bus).
//!
//! The task is generic over the bus (`embedded_hal_async::i2c::I2c`, the
//! trait embassy-stm32 and embassy-rp both implement; static dispatch)
//! and takes its time from embassy-time. A chip crate supplies three
//! small seams:
//!
//! * [`BusPort`]: build the bus driver for one session (pins, clock,
//!   pull-ups) and, while no driver exists, take the pins as open-drain
//!   GPIOs with the build's pull-ups ([`BusPort::lines`], usually
//!   [`OdLines`]) for the bus clear ([`i2c::recover`]);
//! * [`EddyProbeLink`]: the hand-off to fw-core (take a configuration job,
//!   the configuration in force, push a reading stamped with the device
//!   tick, finish a job once the reply has room);
//! * the build's bus ([`BuiltBus`]) for the configuration check.
//!
//! What the task does (unchanged from the per-chip loops it replaces):
//!
//! * on a configuration job: check the requested bus against the build
//!   (`i2c::check_bus`; a mismatch is refused with no bus traffic), check
//!   the chip ids, reset it and write the registers
//!   (`ldc1612::init_writes`, sleep first, wake last), then finish the
//!   job (the reply);
//! * while fw-core has the eddy probe configured: read STATUS each poll; on a
//!   new conversion of the channel read DATA MSB then LSB and push `Data`;
//!   a fatal STATUS error bit pushes `Status`; a conversion after only
//!   tolerated bits pushes `Far` (`ldc1612::StatusLatch`); a failed
//!   transfer pushes `Bus` and ends the session;
//! * after a failed session: drop the driver, take the pins as released
//!   GPIOs with the build's pull-ups and hold them so through the pause of
//!   `i2c::RETRY_US` (the lines never float, `ldc` review finding 5),
//!   clear the bus, build the driver again and rewrite the configuration
//!   fw-core still holds (a chip that lost power comes back in its reset
//!   state).
//!
//! Every bus await is one transfer under `with_timeout` of
//! `i2c::transaction_timeout_us` of the build's clock. A timed-out
//! transfer is dropped mid-flight; the session then ends and the driver
//! is dropped before the bus clear, and the next session builds a new
//! one. Both chip libraries reset the peripheral when the driver is built
//! (embassy-stm32 0.6.0 `I2c::new`: `rcc.enable_and_reset`; embassy-rp
//! 0.10.0 `I2c::new_inner`: `reset::reset` of the block), so nothing a
//! cancelled transfer left in the peripheral survives into the next
//! session; the GPIO clear in between finishes any byte a slave was
//! still sending (`docs/eddy-probe.md` "Bus recovery").
//!
//! Poll rule (ksk-yr89; user decision 2026-12-01): the poll period is
//! `ldc1612::poll_us` (1 ms at 400 kHz, 2 ms at 100 kHz), counted from
//! the scheduled start of the previous poll, but never less than
//! `ldc1612::poll_gap_us` (a quarter period) after the previous poll
//! ended: a poll slower than three quarters of the period (slow edges on
//! internal pull-ups) stretches the period instead of running polls back
//! to back, so the bus and the executor get an idle gap every poll and
//! nothing piles up. [`next_poll`] is the rule.
//!
//! Poll timing (ksk-yr89): each poll that read DATA reports its duration
//! (STATUS start to DATA LSB end) and the longest interval between poll
//! starts since the previous report, with the reading; fw-core keeps the
//! minimum, mean and maximum for `kiseki/eddy-probe/stats`.

use crate::i2c::{self as bus, BuiltBus, BusHealth, Recovery};
use crate::ldc1612::{self as ldc, StatusAction, StatusLatch};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::i2c::{ErrorKind, I2c};
use kiseki_proto::{
    EddyProbeChipId, EddyProbeConfig, EddyProbeConfigResult, EddyProbeError, EddyProbeReading,
};

macro_rules! log_info {
    ($($t:tt)*) => {{
        #[cfg(feature = "defmt")]
        defmt::info!($($t)*);
    }};
}
macro_rules! log_warn {
    ($($t:tt)*) => {{
        #[cfg(feature = "defmt")]
        defmt::warn!($($t)*);
    }};
}

/// The bus of one chip crate: builds the driver for a session, and the
/// pins as GPIO lines while no driver exists.
pub trait BusPort {
    /// The driver (borrows the peripheral and pins from the port).
    type Bus<'a>: I2c
    where
        Self: 'a;
    /// The two pins as open-drain GPIOs (borrowed from the port).
    type Lines<'a>: bus::OpenDrainPair
    where
        Self: 'a;
    /// The pins as open-drain GPIOs, released, with the build's internal
    /// pull-ups on when it has them, held so for as long as the value
    /// lives (the task keeps them through the retry pause and clears the
    /// bus with them, [`bus::recover`]). Called with no driver alive.
    fn lines(&mut self) -> Self::Lines<'_>;
    /// Build a new driver at the build's clock and pull-ups. Contract the
    /// recovery depends on: this constructs a fresh driver that resets the
    /// peripheral (both chip libraries do so in their constructors), never
    /// a handle on a driver kept from an earlier session.
    fn open(&mut self) -> Self::Bus<'_>;
}

/// Timing of a poll that read DATA (ksk-yr89).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollTime {
    /// STATUS start to the end of the DATA LSB read, µs.
    pub dur_us: u32,
    /// Longest interval between two poll starts since the previous
    /// report, µs (0: none measured yet in this session).
    pub interval_us: u32,
}

/// The hand-off to fw-core (the chip crate wraps its device lock).
#[allow(async_fn_in_trait)]
pub trait EddyProbeLink {
    /// A configuration job, if one is pending (marks it taken).
    fn take_job(&mut self) -> Option<EddyProbeConfig>;
    /// The configuration fw-core holds (`None`: not sampling).
    fn config(&mut self) -> Option<EddyProbeConfig>;
    /// Push a reading, stamped with the device tick read now (before the
    /// lock), with the poll timing when the poll read DATA.
    fn push(&mut self, reading: EddyProbeReading, poll: Option<PollTime>);
    /// Finish the taken job with `r` once the reply has room (a session
    /// end that cancelled the job makes this a no-op).
    async fn finish(&mut self, r: EddyProbeConfigResult);
}

/// A failed transfer (`nack`: the address or a byte was not
/// acknowledged; anything else, a timeout included, is not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed {
    /// No acknowledge.
    pub nack: bool,
}

fn outcome<E: embedded_hal_async::i2c::Error, T>(
    r: Result<Result<(), E>, embassy_time::TimeoutError>,
    v: T,
) -> Result<T, Failed> {
    match r {
        Ok(Ok(())) => Ok(v),
        Ok(Err(e)) => Err(Failed {
            nack: matches!(e.kind(), ErrorKind::NoAcknowledge(_)),
        }),
        Err(_) => Err(Failed { nack: false }),
    }
}

/// 16-bit register access with the per-transfer bound.
struct Regs<'b, B> {
    bus: &'b mut B,
    timeout: Duration,
}

impl<B: I2c> Regs<'_, B> {
    async fn read16(&mut self, addr: u8, r: u8) -> Result<u16, Failed> {
        let mut b = [0u8; 2];
        let res = with_timeout(self.timeout, self.bus.write_read(addr, &[r], &mut b)).await;
        outcome(res, ())?;
        Ok(bus::read_value(b))
    }

    async fn write16(&mut self, addr: u8, r: u8, v: u16) -> Result<(), Failed> {
        let f = bus::write_frame(r, v);
        let res = with_timeout(self.timeout, self.bus.write(addr, &f)).await;
        outcome(res, ())
    }

    /// Ids, reset, registers (sleep first, wake last).
    async fn configure(&mut self, c: &EddyProbeConfig) -> Result<EddyProbeChipId, EddyProbeError> {
        let e = |f: Failed| bus::config_error(f.nack);
        let a = c.address;
        let m = self.read16(a, ldc::reg::MANUFACTURER_ID).await.map_err(e)?;
        let d = self.read16(a, ldc::reg::DEVICE_ID).await.map_err(e)?;
        let id = ldc::check_ids(m, d)?;
        self.write16(a, ldc::reg::RESET_DEV, ldc::RESET_VALUE)
            .await
            .map_err(e)?;
        Timer::after_micros(u64::from(ldc::RESET_DELAY_US)).await;
        for (r, v) in ldc::init_writes(c) {
            self.write16(a, r, v).await.map_err(e)?;
        }
        Ok(id)
    }
}

/// µs between two instants (saturating; 0 if `b` is before `a`).
fn us_between(a: Instant, b: Instant) -> u32 {
    u32::try_from(b.saturating_duration_since(a).as_micros()).unwrap_or(u32::MAX)
}

/// The poll rule: the start after a poll scheduled at `scheduled` that
/// ended at `end`: one `period` after the scheduled start, but at least
/// `gap` after the end (a poll longer than `period - gap` stretches the
/// period; no catch-up burst after a late wake either, since the end is
/// after the wake).
pub fn next_poll(scheduled: Instant, end: Instant, period: Duration, gap: Duration) -> Instant {
    let a = scheduled.checked_add(period).unwrap_or(Instant::MAX);
    let b = end.checked_add(gap).unwrap_or(Instant::MAX);
    if a > b { a } else { b }
}

/// Poll start bookkeeping for [`PollTime`].
#[derive(Default)]
struct PollClock {
    last_start: Option<Instant>,
    interval_max: u32,
}

impl PollClock {
    fn start(&mut self, now: Instant) {
        if let Some(prev) = self.last_start {
            self.interval_max = self.interval_max.max(us_between(prev, now));
        }
        self.last_start = Some(now);
    }

    fn report(&mut self, start: Instant, end: Instant) -> PollTime {
        let t = PollTime {
            dur_us: us_between(start, end),
            interval_us: self.interval_max,
        };
        self.interval_max = 0;
        t
    }
}

/// One poll: STATUS, and DATA on a new conversion.
async fn poll<B: I2c, L: EddyProbeLink>(
    regs: &mut Regs<'_, B>,
    link: &mut L,
    c: &EddyProbeConfig,
    latch: &mut StatusLatch,
    clock: &mut PollClock,
    start: Instant,
) -> Result<(), Failed> {
    let s = regs.read16(c.address, ldc::reg::STATUS).await?;
    match latch.on_status(s, c.channel, c.far_status) {
        StatusAction::Idle => {}
        StatusAction::Error(r) => link.push(r, None),
        StatusAction::ReadData => {
            let msb = regs
                .read16(c.address, ldc::reg::data_msb(c.channel))
                .await?;
            let lsb = regs
                .read16(c.address, ldc::reg::data_lsb(c.channel))
                .await?;
            let t = clock.report(start, Instant::now());
            link.push(latch.reading(msb, lsb), Some(t));
        }
    }
    Ok(())
}

/// Runs until a transfer fails (the caller recovers the bus). `restore`:
/// the configuration fw-core still holds after a recovery, written again
/// before polling.
async fn session<B: I2c, L: EddyProbeLink>(
    bus: &mut B,
    link: &mut L,
    built: &BuiltBus,
    health: &mut BusHealth,
    mut restore: bool,
) {
    let khz = built.mode.khz;
    let mut regs = Regs {
        bus,
        timeout: Duration::from_micros(u64::from(bus::transaction_timeout_us(khz))),
    };
    let period = Duration::from_micros(u64::from(ldc::poll_us(khz)));
    let gap = Duration::from_micros(u64::from(ldc::poll_gap_us(khz)));
    let mut next = Instant::now();
    let mut latch = StatusLatch::default();
    let mut clock = PollClock::default();
    loop {
        if let Some(cfg) = link.take_job() {
            // The bus is fixed at build time: a config naming another bus
            // (or clock, or pull-ups) is refused with no bus traffic and
            // no recovery.
            if let Err(e) = bus::check_bus(built, cfg.bus, cfg.bus_mode) {
                log_warn!(
                    "eddy probe: config names another bus than this image's (built for SCL 0x{=u8:x} SDA 0x{=u8:x}, board bus {}, {} kHz, internal pull-ups {}); rebuild with KISEKI_EDDY_PROBE=<the config's pins> and KISEKI_EDDY_PROBE_KHZ / KISEKI_EDDY_PROBE_PULLUPS matching `i2c-khz` / `i2c-internal-pull-ups`",
                    built.scl,
                    built.sda,
                    built.board_index,
                    built.mode.khz,
                    built.mode.internal_pull_ups
                );
                link.finish(Err(e)).await;
                continue;
            }
            let r = regs.configure(&cfg).await;
            match &r {
                Ok(_id) => log_info!(
                    "ldc1612: at {=u8:#x} ({=u16:#x}/{=u16:#x}), channel {}",
                    cfg.address,
                    _id.manufacturer,
                    _id.device,
                    cfg.channel
                ),
                Err(_e) => log_warn!("ldc1612: configuration failed: {}", _e),
            }
            let bus_failed = matches!(r, Err(EddyProbeError::Bus));
            link.finish(r).await;
            if bus_failed {
                return;
            }
            restore = false;
            latch = StatusLatch::default();
            clock = PollClock::default();
            next = Instant::now();
            continue;
        }
        if restore {
            // A new job (above) takes precedence; otherwise rewrite what
            // fw-core still holds.
            restore = false;
            if let Some(c) = link.config() {
                if regs.configure(&c).await.is_err() {
                    link.push(EddyProbeReading::Bus, None);
                    return;
                }
                log_info!("ldc1612: configuration restored after a bus recovery");
            }
        }
        if let Some(c) = link.config() {
            let start = Instant::now();
            clock.start(start);
            if poll(&mut regs, link, &c, &mut latch, &mut clock, start)
                .await
                .is_err()
            {
                link.push(EddyProbeReading::Bus, None);
                return;
            }
            health.ok();
            next = next_poll(next, Instant::now(), period, gap);
        } else {
            // Not sampling: check for a job every period.
            clock = PollClock::default();
            next = next_poll(next, Instant::now(), period, Duration::from_ticks(0));
        }
        Timer::at(next).await;
    }
}

/// The sampling task (never returns): sessions separated by a bus clear
/// and the retry pause.
pub async fn run<P: BusPort, L: EddyProbeLink>(port: &mut P, link: &mut L, built: &BuiltBus) -> ! {
    log_info!(
        "ldc1612 bus: SCL 0x{=u8:x} SDA 0x{=u8:x} at {} kHz, internal pull-ups {}",
        built.scl,
        built.sda,
        built.mode.khz,
        built.mode.internal_pull_ups
    );
    let mut health = BusHealth::default();
    let mut restore = false;
    let mut pause = None;
    loop {
        let rec = {
            // Released, pulled up as built, through the pause; then the
            // clear (the lines are dropped only right before the driver is
            // built).
            let mut l = port.lines();
            if let Some(us) = pause {
                Timer::after_micros(u64::from(us)).await;
            }
            bus::recover(&mut l)
        };
        if rec != Recovery::Free && health.should_log() {
            log_warn!("ldc1612 bus: {} ({} failures)", &rec, health.failures);
        }
        {
            let mut b = port.open();
            session(&mut b, link, built, &mut health, restore).await;
        }
        pause = Some(health.failed());
        if health.should_log() {
            log_warn!(
                "ldc1612 bus: transfer failed ({} in a row)",
                health.failures
            );
        }
        restore = true;
    }
}

/// Two GPIO pins in open-drain mode as the bus clear's lines (the chip
/// crate sets the pins up: open drain, released, pull-ups as built).
/// The bus clear's waits are deadlines on embassy-time's clock
/// ([`bus::OpenDrainPair::now_us`]).
pub struct OdLines<P> {
    /// SCL.
    pub scl: P,
    /// SDA.
    pub sda: P,
}

impl<P: InputPin + OutputPin> bus::OpenDrainPair for OdLines<P> {
    fn scl(&mut self, release: bool) {
        let _ = if release {
            self.scl.set_high()
        } else {
            self.scl.set_low()
        };
    }
    fn sda(&mut self, release: bool) {
        let _ = if release {
            self.sda.set_high()
        } else {
            self.sda.set_low()
        };
    }
    fn scl_high(&mut self) -> bool {
        self.scl.is_high().unwrap_or(false)
    }
    fn sda_high(&mut self) -> bool {
        self.sda.is_high().unwrap_or(false)
    }
    fn now_us(&mut self) -> u64 {
        Instant::now().as_micros()
    }
}

#[cfg(test)]
#[path = "ldc1612_task_tests.rs"]
mod tests;
