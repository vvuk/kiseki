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
//! Bounded everywhere: every await on the bus is one `Bus::read16` or
//! `write16` (`i2c_bus.rs`, 1 ms deadline each). A hung bus (SDA held low,
//! chip unpowered) costs at most 1 ms per attempt; a timed-out transfer is
//! treated as a bus failure (driver dropped, bus cleared). VERIFY on
//! hardware (hardware test queue, probe CPU budget): the busy-wait parts
//! run in the same executor as the supervisor and delay it by at most
//! about 1 ms per transfer and ~110 µs per recovery. After a failure the task drops the driver, clears the bus
//! with GPIO (`i2c_bus::clear_bus`, `i2c::recover`), waits 10 ms, builds the
//! driver again and rewrites the chip's configuration (a chip that lost
//! power comes back in its reset state). If the task stalls entirely,
//! fw-core's stale rule stops an armed trigger (`stale_ticks`).

use crate::board;
use crate::hal::TickTimer;
use crate::i2c_bus::{Bus, Failed, Parts, clear_bus};
use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::{info, warn};
use embassy_time::{Duration, Instant, Timer};
use kiseki_fw_support::i2c as bus_logic;
use kiseki_fw_support::ldc1612::{self as ldc, StatusAction, StatusLatch};
use kiseki_proto::{ProbeChipId, ProbeConfig, ProbeError, ProbeReading};

/// Probe index this task samples.
const PROBE: u8 = 0;

/// Ids, reset, registers (sleep first, wake last).
async fn configure(bus: &mut Bus<'_>, c: &ProbeConfig) -> Result<ProbeChipId, ProbeError> {
    let e = |f: Failed| bus_logic::config_error(f.nack);
    let a = c.address;
    let m = bus.read16(a, ldc::reg::MANUFACTURER_ID).await.map_err(e)?;
    let d = bus.read16(a, ldc::reg::DEVICE_ID).await.map_err(e)?;
    let id = ldc::check_ids(m, d)?;
    bus.write16(a, ldc::reg::RESET_DEV, ldc::RESET_VALUE)
        .await
        .map_err(e)?;
    Timer::after_micros(u64::from(ldc::RESET_DELAY_US)).await;
    for (r, v) in ldc::init_writes(c) {
        bus.write16(a, r, v).await.map_err(e)?;
    }
    Ok(id)
}

fn push(reading: ProbeReading) {
    // The read tick is taken before the lock: waiting for it (a motion
    // tick in progress) neither lengthens the hold nor skews the stamp.
    let tick = TickTimer::now_raw();
    motion::with_link_at(crate::sites::Site::Probe, |l| {
        l.ctx.probe_sample(PROBE, tick, reading)
    });
}

/// One poll: STATUS, and DATA on a new conversion.
async fn poll(bus: &mut Bus<'_>, c: &ProbeConfig, latch: &mut StatusLatch) -> Result<(), Failed> {
    let s = bus.read16(c.address, ldc::reg::STATUS).await?;
    match latch.on_status(s, c.channel, c.far_status) {
        StatusAction::Idle => {}
        StatusAction::Error(r) => push(r),
        StatusAction::ReadData => {
            let msb = bus.read16(c.address, ldc::reg::data_msb(c.channel)).await?;
            let lsb = bus.read16(c.address, ldc::reg::data_lsb(c.channel)).await?;
            push(latch.reading(msb, lsb));
        }
    }
    Ok(())
}

/// Runs until a transfer fails (the caller recovers the bus). `restore`:
/// the configuration fw-core still holds after a recovery, written again
/// before polling.
async fn session(bus: &mut Bus<'_>, health: &mut bus_logic::BusHealth, mut restore: bool) {
    let period = Duration::from_micros(u64::from(ldc::poll_us(board::PROBE_BUILT.mode.khz)));
    let mut next = Instant::now();
    let mut latch = StatusLatch::default();
    loop {
        if let Some(job) =
            motion::with_link_at(crate::sites::Site::Probe, |l| l.ctx.take_probe_job()).flatten()
        {
            // The bus is fixed at build time: a config naming another bus is
            // refused with no bus traffic (and no recovery).
            if let Err(e) = bus_logic::check_bus(&board::PROBE_BUILT, job.cfg.bus, job.cfg.bus_mode)
            {
                warn!(
                    "probe: config names another bus than this image's (built for SCL 0x{=u8:x} SDA 0x{=u8:x}, board bus {}, {} kHz, internal pull-ups {}); rebuild with KISEKI_PROBE=<the config's pins> and KISEKI_PROBE_KHZ / KISEKI_PROBE_PULLUPS matching `i2c-khz` / `i2c-internal-pull-ups`",
                    board::PROBE_BUILT.scl,
                    board::PROBE_BUILT.sda,
                    board::PROBE_BUILT.board_index,
                    board::PROBE_BUILT.mode.khz,
                    board::PROBE_BUILT.mode.internal_pull_ups
                );
                // A session end cancelled the job: finishing it is then a no-op.
                let _ = crate::outbox::wait_room(&motion::TX).await;
                motion::with_link_at(crate::sites::Site::Probe, |l| {
                    let mut out = ChannelOutbox::new(&motion::TX);
                    l.ctx.finish_probe_job(Err(e), &mut out);
                });
                continue;
            }
            let r = configure(bus, &job.cfg).await;
            match &r {
                Ok(id) => info!(
                    "probe: LDC1612 at {=u8:#x} ({=u16:#x}/{=u16:#x}), channel {}",
                    job.cfg.address, id.manufacturer, id.device, job.cfg.channel
                ),
                Err(e) => warn!("probe: configuration failed: {}", e),
            }
            let bus_failed = matches!(r, Err(ProbeError::Bus));
            // A session end cancelled the job: finishing it is then a no-op.
            let _ = crate::outbox::wait_room(&motion::TX).await;
            motion::with_link_at(crate::sites::Site::Probe, |l| {
                let mut out = ChannelOutbox::new(&motion::TX);
                l.ctx.finish_probe_job(r, &mut out);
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
                motion::with_link_at(crate::sites::Site::Probe, |l| l.ctx.probe_config(PROBE))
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
            motion::with_link_at(crate::sites::Site::Probe, |l| l.ctx.probe_config(PROBE)).flatten()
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

/// The sampling task (never returns).
pub async fn run(parts: Parts) -> ! {
    let (mut periph, mut scl, mut sda, mut tx, mut rx) = parts;
    let (name, scl_name, sda_name) = board::PROBE_BUS;
    info!(
        "probe bus {} (SCL {}, SDA {}) at {} kHz, internal pull-ups {}",
        name,
        scl_name,
        sda_name,
        board::PROBE_BUILT.mode.khz,
        board::PROBE_BUILT.mode.internal_pull_ups
    );
    let mut health = bus_logic::BusHealth::default();
    let mut restore = false;
    loop {
        let rec = clear_bus(scl.reborrow(), sda.reborrow());
        if rec != bus_logic::Recovery::Free && health.should_log() {
            warn!("probe bus: {} ({} failures)", &rec, health.failures);
        }
        {
            let mut bus = Bus::new(
                periph.reborrow(),
                scl.reborrow(),
                sda.reborrow(),
                tx.reborrow(),
                rx.reborrow(),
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
