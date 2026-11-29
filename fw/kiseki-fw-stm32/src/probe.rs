// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current probe sampling (LDC1612 on I2C; `docs/eddy-probe.md`).
//!
//! A thread-mode task, never the motion interrupt. It owns the build's
//! probe I2C bus (`KISEKI_PROBE`, `board::PROBE_BUS`) as an async
//! embassy-stm32 driver (DMA + interrupts, 400 kHz), and
//!
//! * takes a configuration job from the device (`Device::take_probe_job`,
//!   under the device lock), checks the chip ids, resets it and writes the
//!   registers (`kiseki_fw_support::ldc1612::init_writes`) **without** the
//!   lock, then finishes the job (`finish_probe_job`, which replies);
//! * while fw-core has the probe configured, reads STATUS every
//!   millisecond; on a new conversion of the channel reads DATA MSB then
//!   LSB and pushes `Data` with the device tick read right after the
//!   transfer (`probe_sample`, a few µs under the lock); a fatal STATUS
//!   error bit pushes `Status`; a conversion after a tolerated one
//!   (`ProbeConfig::far_status`, amplitude-high) pushes `Far`
//!   (`ldc1612::StatusLatch`); a failed transfer pushes `Bus`.
//!
//! Bounded everywhere: every await on the bus is one `read`/`write` below,
//! each wrapped in `embassy_time::with_timeout` of 1 ms
//! (`TRANSACTION_TIMEOUT_US`), so an async DMA wait that never completes
//! is cut off too; embassy's `Config::timeout` (same value) bounds its own
//! busy waits on BUSY/START inside a transfer. A hung bus (SDA held low,
//! chip unpowered) costs at most 1 ms per attempt; a timed-out transfer is
//! treated as a bus failure (driver dropped, bus cleared). VERIFY on
//! hardware (hardware test queue, probe CPU budget): the busy-wait parts
//! run in the same executor as the supervisor and delay it by at most
//! about 1 ms per transfer and ~110 µs per recovery. After a failure the task drops the driver, clears the bus
//! with GPIO (up to 9 SCL clocks until SDA is released, then a STOP,
//! `ldc1612::recover`, ~110 µs of busy wait), waits 10 ms, builds the
//! driver again and rewrites the chip's configuration (a chip that lost
//! power comes back in its reset state). If the task stalls entirely,
//! fw-core's stale rule stops an armed trigger (`stale_ticks`).

use crate::board;
use crate::hal::TickTimer;
use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::{info, warn};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::i2c::{self, I2c};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::{DMA1_CH1, DMA1_CH2};
use embassy_stm32::time::Hertz;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use kiseki_fw_support::ldc1612::{self as ldc, StatusAction, StatusLatch};
use kiseki_proto::{ProbeChipId, ProbeConfig, ProbeError, ProbeReading};

type Bus<'a> = I2c<'a, Async, i2c::Master>;

/// Probe index this task samples.
const PROBE: u8 = 0;

/// (I2C, SCL, SDA, TX DMA, RX DMA), from `board::probe_parts!`.
pub type Parts = (
    Peri<'static, board::ProbeI2c>,
    Peri<'static, board::ProbeScl>,
    Peri<'static, board::ProbeSda>,
    Peri<'static, DMA1_CH1>,
    Peri<'static, DMA1_CH2>,
);

/// A bus transfer failed (`nack`: no acknowledge).
struct Failed {
    nack: bool,
}

impl From<i2c::Error> for Failed {
    fn from(e: i2c::Error) -> Self {
        Self {
            nack: matches!(e, i2c::Error::Nack),
        }
    }
}

fn config() -> i2c::Config {
    let mut c = i2c::Config::default();
    c.frequency = Hertz(ldc::I2C_HZ);
    c.timeout = Duration::from_micros(u64::from(ldc::TRANSACTION_TIMEOUT_US));
    c
}

fn deadline() -> Duration {
    Duration::from_micros(u64::from(ldc::TRANSACTION_TIMEOUT_US))
}

/// The only awaits on the bus (with `write`): each under a deadline.
async fn read(bus: &mut Bus<'_>, addr: u8, r: u8) -> Result<u16, Failed> {
    let mut b = [0u8; 2];
    with_timeout(deadline(), bus.write_read(addr, &[r], &mut b))
        .await
        .map_err(|_| Failed { nack: false })??;
    Ok(ldc::read_value(b))
}

async fn write(bus: &mut Bus<'_>, addr: u8, r: u8, v: u16) -> Result<(), Failed> {
    with_timeout(deadline(), bus.write(addr, &ldc::write_frame(r, v)))
        .await
        .map_err(|_| Failed { nack: false })??;
    Ok(())
}

/// Ids, reset, registers (sleep first, wake last).
async fn configure(bus: &mut Bus<'_>, c: &ProbeConfig) -> Result<ProbeChipId, ProbeError> {
    let e = |f: Failed| ldc::config_error(f.nack);
    let a = c.address;
    let m = read(bus, a, ldc::reg::MANUFACTURER_ID).await.map_err(e)?;
    let d = read(bus, a, ldc::reg::DEVICE_ID).await.map_err(e)?;
    let id = ldc::check_ids(m, d)?;
    write(bus, a, ldc::reg::RESET_DEV, ldc::RESET_VALUE)
        .await
        .map_err(e)?;
    Timer::after_micros(u64::from(ldc::RESET_DELAY_US)).await;
    for (r, v) in ldc::init_writes(c) {
        write(bus, a, r, v).await.map_err(e)?;
    }
    Ok(id)
}

fn push(reading: ProbeReading) {
    // The read tick is taken before the lock: waiting for it (a motion
    // tick in progress) neither lengthens the hold nor skews the stamp.
    let tick = TickTimer::now_raw();
    motion::with_device_at(crate::sites::Site::Probe, |d| {
        d.probe_sample(PROBE, tick, reading)
    });
}

/// One poll: STATUS, and DATA on a new conversion.
async fn poll(bus: &mut Bus<'_>, c: &ProbeConfig, latch: &mut StatusLatch) -> Result<(), Failed> {
    let s = read(bus, c.address, ldc::reg::STATUS).await?;
    match latch.on_status(s, c.channel, c.far_status) {
        StatusAction::Idle => {}
        StatusAction::Error(r) => push(r),
        StatusAction::ReadData => {
            let msb = read(bus, c.address, ldc::reg::data_msb(c.channel)).await?;
            let lsb = read(bus, c.address, ldc::reg::data_lsb(c.channel)).await?;
            push(latch.reading(msb, lsb));
        }
    }
    Ok(())
}

/// Runs until a transfer fails (the caller recovers the bus). `restore`:
/// the configuration fw-core still holds after a recovery, written again
/// before polling.
async fn session(bus: &mut Bus<'_>, health: &mut ldc::BusHealth, mut restore: bool) {
    let period = Duration::from_micros(u64::from(ldc::POLL_US));
    let mut next = Instant::now();
    let mut latch = StatusLatch::default();
    loop {
        if let Some(job) =
            motion::with_device_at(crate::sites::Site::Probe, |d| d.take_probe_job()).flatten()
        {
            // The bus is fixed at build time: a config naming another bus is
            // refused with no bus traffic (and no recovery).
            if let Err(e) = ldc::check_bus(&board::PROBE_BUILT, job.cfg.bus) {
                warn!(
                    "probe: config names another bus than this image's (built for SCL 0x{=u8:x} SDA 0x{=u8:x}, board bus {}); rebuild with KISEKI_PROBE=<the config's pins>",
                    board::PROBE_BUILT.scl,
                    board::PROBE_BUILT.sda,
                    board::PROBE_BUILT.board_index
                );
                motion::with_device_at(crate::sites::Site::Probe, |d| {
                    let mut out = ChannelOutbox::new(&motion::TX);
                    d.finish_probe_job(Err(e), &mut out);
                });
                continue;
            }
            let r = configure(bus, &job.cfg).await;
            match &r {
                Ok(id) => info!(
                    "probe: LDC1612 at {=u8:#x} ({=u16:#x}/{=u16:#x}), channel {}",
                    job.cfg.address, id.manufacturer, id.device, job.cfg.channel
                ),
                Err(e) => warn!("probe: configuration failed: {}", defmt::Debug2Format(e)),
            }
            let bus_failed = matches!(r, Err(ProbeError::Bus));
            motion::with_device_at(crate::sites::Site::Probe, |d| {
                let mut out = ChannelOutbox::new(&motion::TX);
                d.finish_probe_job(r, &mut out);
            });
            if bus_failed {
                return;
            }
            restore = false;
            latch = StatusLatch::default();
            next = Instant::now();
            continue;
        }
        if restore {
            // A new job (above) takes precedence; otherwise rewrite what
            // fw-core still holds.
            restore = false;
            if let Some(c) =
                motion::with_device_at(crate::sites::Site::Probe, |d| d.probe_config(PROBE))
                    .flatten()
            {
                if configure(bus, &c).await.is_err() {
                    push(ProbeReading::Bus);
                    return;
                }
                info!("probe: configuration restored after a bus recovery");
            }
        }
        if let Some(c) =
            motion::with_device_at(crate::sites::Site::Probe, |d| d.probe_config(PROBE)).flatten()
        {
            if poll(bus, &c, &mut latch).await.is_err() {
                push(ProbeReading::Bus);
                return;
            }
            health.ok();
        }
        next += period;
        let now = Instant::now();
        if next < now {
            // Fell behind (preempted, slow bus): no catch-up burst.
            next = now;
        }
        Timer::at(next).await;
    }
}

/// GPIO view of the two lines for `ldc1612::recover`.
struct Lines<'a> {
    scl: Flex<'a>,
    sda: Flex<'a>,
}

impl ldc::OpenDrainPair for Lines<'_> {
    fn scl(&mut self, release: bool) {
        if release {
            self.scl.set_high();
        } else {
            self.scl.set_low();
        }
    }
    fn sda(&mut self, release: bool) {
        if release {
            self.sda.set_high();
        } else {
            self.sda.set_low();
        }
    }
    fn scl_high(&self) -> bool {
        self.scl.is_high()
    }
    fn sda_high(&self) -> bool {
        self.sda.is_high()
    }
    fn half_bit(&mut self) {
        // >= 5 µs at 64 MHz (interrupts only lengthen it).
        cortex_m::asm::delay(330);
    }
}

fn clear_bus(scl: Peri<'_, board::ProbeScl>, sda: Peri<'_, board::ProbeSda>) -> ldc::Recovery {
    let mut l = Lines {
        scl: Flex::new(scl),
        sda: Flex::new(sda),
    };
    // Open drain, released, with the weak internal pull-up in parallel
    // with the bus's own.
    l.scl.set_high();
    l.sda.set_high();
    l.scl.set_as_input_output_pull(Speed::Low, Pull::Up);
    l.sda.set_as_input_output_pull(Speed::Low, Pull::Up);
    ldc::recover(&mut l)
}

/// The sampling task (never returns).
pub async fn run(parts: Parts) -> ! {
    let (mut periph, mut scl, mut sda, mut tx, mut rx) = parts;
    let (name, scl_name, sda_name) = board::PROBE_BUS;
    info!(
        "probe bus {} (SCL {}, SDA {}) at {} Hz",
        name,
        scl_name,
        sda_name,
        ldc::I2C_HZ
    );
    let mut health = ldc::BusHealth::default();
    let mut restore = false;
    loop {
        let rec = clear_bus(scl.reborrow(), sda.reborrow());
        if rec != ldc::Recovery::Free && health.should_log() {
            warn!(
                "probe bus: {} ({} failures)",
                defmt::Debug2Format(&rec),
                health.failures
            );
        }
        {
            let mut bus = I2c::new(
                periph.reborrow(),
                scl.reborrow(),
                sda.reborrow(),
                tx.reborrow(),
                rx.reborrow(),
                board::ProbeIrqs,
                config(),
            );
            session(&mut bus, &mut health, restore).await;
        }
        let pause = health.failed();
        if health.should_log() {
            warn!("probe bus: transfer failed ({} in a row)", health.failures);
        }
        restore = true;
        Timer::after_micros(u64::from(pause)).await;
    }
}
