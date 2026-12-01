// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy probe (LDC1612) sampling task on the RP2040's I2C
//! (`docs/eddy-probe.md`, `docs/rp2040.md`).
//!
//! The chip logic is fw-support's, host-tested and shared with the STM32
//! image unchanged: register values and order (`ldc1612::init_writes`),
//! the id check, the STATUS latch that decides when to read DATA
//! (`StatusLatch`), the 9-clock bus clear (`i2c::recover`), retry pacing
//! (`BusHealth`) and the build-time bus check (`i2c::check_bus`). This
//! file is the same loop as the STM32 `probe.rs` over embassy-rp's I2C:
//! configure on a host job, then poll STATUS every `ldc1612::poll_us` of
//! the built bus clock (2 ms at 100 kHz, 1 ms at 400 kHz) and read DATA
//! on a new conversion; each reading is stamped with
//! the device tick right after the read and handed to fw-core
//! (`LinkCtx::probe_sample`), whose motion tick checks the trigger.
//!
//! Duplicated rather than shared: the STM32 module is written against
//! its own `i2c_bus` (embassy-stm32 types, DMA channels) and the STM32
//! lateness sites; the RP-specific part is the bus below.

use crate::board;
use crate::hal::TickTimer;
use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::{info, warn};
use embassy_rp::Peri;
use embassy_rp::gpio::{Level, OutputOpenDrain, Pin};
use embassy_rp::i2c::{self, I2c, Instance, SclPin, SdaPin};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use kiseki_fw_support::i2c::{self as bus_logic, OpenDrainPair};
use kiseki_fw_support::ldc1612::{self as ldc, StatusAction, StatusLatch};
use kiseki_proto::{ProbeChipId, ProbeConfig, ProbeError, ProbeReading};

/// Probe index this task samples.
const PROBE: u8 = 0;

/// A failed transfer (`nack`: the address or a byte was not acknowledged).
#[derive(Debug, Clone, Copy)]
struct Failed {
    nack: bool,
}

/// The bus for one session (between recoveries).
struct Bus<'d, T: Instance> {
    i2c: I2c<'d, T, i2c::Async>,
}

/// Bound of one transaction at the built clock (1 ms at 400 kHz, 4 ms at
/// 100 kHz; `kiseki_proto::probe_timing`).
const TRANSACTION_TIMEOUT_US: u32 =
    kiseki_proto::probe_timing::transaction_timeout_us(board::PROBE_BUILT.mode.khz);

impl<T: Instance> Bus<'_, T> {
    async fn bounded<R>(
        f: impl core::future::Future<Output = Result<R, i2c::Error>>,
    ) -> Result<R, Failed> {
        match with_timeout(Duration::from_micros(u64::from(TRANSACTION_TIMEOUT_US)), f).await {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(i2c::Error::Abort(i2c::AbortReason::NoAcknowledge))) => {
                Err(Failed { nack: true })
            }
            _ => Err(Failed { nack: false }),
        }
    }

    async fn read16(&mut self, addr: u8, reg: u8) -> Result<u16, Failed> {
        let mut b = [0u8; 2];
        Self::bounded(self.i2c.write_read_async(u16::from(addr), [reg], &mut b)).await?;
        Ok(bus_logic::read_value(b))
    }

    async fn write16(&mut self, addr: u8, reg: u8, v: u16) -> Result<(), Failed> {
        let f = bus_logic::write_frame(reg, v);
        Self::bounded(self.i2c.write_async(u16::from(addr), f)).await
    }
}

/// The two lines as open-drain GPIOs for the bus clear.
struct Lines<'a> {
    scl: OutputOpenDrain<'a>,
    sda: OutputOpenDrain<'a>,
}

impl OpenDrainPair for Lines<'_> {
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
        embassy_time::block_for(Duration::from_micros(5));
    }
}

/// Bus clear on the pins as GPIOs (the I2C block not attached).
fn clear_bus(scl: Peri<'_, impl Pin>, sda: Peri<'_, impl Pin>) -> bus_logic::Recovery {
    let mut l = Lines {
        scl: OutputOpenDrain::new(scl, Level::High),
        sda: OutputOpenDrain::new(sda, Level::High),
    };
    l.scl.set_pullup(board::PROBE_BUILT.mode.internal_pull_ups);
    l.sda.set_pullup(board::PROBE_BUILT.mode.internal_pull_ups);
    bus_logic::recover(&mut l)
}

/// Ids, reset, registers (sleep first, wake last).
async fn configure<T: Instance>(
    bus: &mut Bus<'_, T>,
    c: &ProbeConfig,
) -> Result<ProbeChipId, ProbeError> {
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
    let tick = TickTimer::now_raw();
    motion::with_link(|l| l.ctx.probe_sample(PROBE, tick, reading));
}

/// One poll: STATUS, and DATA on a new conversion.
async fn poll<T: Instance>(
    bus: &mut Bus<'_, T>,
    c: &ProbeConfig,
    latch: &mut StatusLatch,
) -> Result<(), Failed> {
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

/// Finish the pending job with `r` once there is room for the reply.
async fn finish(r: Result<ProbeChipId, ProbeError>) {
    let _ = crate::outbox::wait_room(&motion::TX).await;
    motion::with_link(|l| {
        let mut out = ChannelOutbox::new(&motion::TX);
        l.ctx.finish_probe_job(r, &mut out);
    });
}

/// Runs until a transfer fails (the caller recovers the bus).
async fn session<T: Instance>(
    bus: &mut Bus<'_, T>,
    health: &mut bus_logic::BusHealth,
    mut restore: bool,
) {
    let period = Duration::from_micros(u64::from(kiseki_proto::probe_timing::poll_us(
        board::PROBE_BUILT.mode.khz,
    )));
    let mut next = Instant::now();
    let mut latch = StatusLatch::default();
    loop {
        if let Some(job) = motion::with_link(|l| l.ctx.take_probe_job()).flatten() {
            if let Err(e) = bus_logic::check_bus(&board::PROBE_BUILT, job.cfg.bus, job.cfg.bus_mode)
            {
                warn!(
                    "probe: config does not match this image (board i2c-bus {}, {} kHz, internal pull-ups {}); set `i2c-khz` / `i2c-internal-pull-ups` to match or rebuild with KISEKI_PROBE_KHZ / KISEKI_PROBE_PULLUPS",
                    board::PROBE_BUS.0,
                    board::PROBE_BUILT.mode.khz,
                    board::PROBE_BUILT.mode.internal_pull_ups
                );
                finish(Err(e)).await;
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
            finish(r).await;
            if bus_failed {
                return;
            }
            restore = false;
            latch = StatusLatch::default();
            next = Instant::now();
            continue;
        }
        if restore {
            restore = false;
            if let Some(c) = motion::with_link(|l| l.ctx.probe_config(PROBE)).flatten() {
                if configure(bus, &c).await.is_err() {
                    push(ProbeReading::Bus);
                    return;
                }
                info!("probe: configuration restored after a bus recovery");
            }
        }
        if let Some(c) = motion::with_link(|l| l.ctx.probe_config(PROBE)).flatten() {
            if poll(bus, &c, &mut latch).await.is_err() {
                push(ProbeReading::Bus);
                return;
            }
            health.ok();
        }
        next += period;
        let now = Instant::now();
        if next < now {
            next = now;
        }
        Timer::at(next).await;
    }
}

/// The sampling task (never returns).
pub async fn run<T: Instance>(
    mut periph: Peri<'static, T>,
    mut scl: Peri<'static, impl SclPin<T>>,
    mut sda: Peri<'static, impl SdaPin<T>>,
    irqs: impl embassy_rp::interrupt::typelevel::Binding<T::Interrupt, i2c::InterruptHandler<T>>,
) -> ! {
    let (name, scl_name, sda_name) = board::PROBE_BUS;
    info!(
        "probe bus {} (SCL {}, SDA {}) at {} kHz, internal pull-ups {}",
        name,
        scl_name,
        sda_name,
        board::PROBE_BUILT.mode.khz,
        board::PROBE_BUILT.mode.internal_pull_ups
    );
    {
        // The idle line levels with this build's pull-ups, before any
        // traffic (hardware test #217: high with internal pull-ups off
        // means the board has external ones).
        let mut l = Lines {
            scl: OutputOpenDrain::new(scl.reborrow(), Level::High),
            sda: OutputOpenDrain::new(sda.reborrow(), Level::High),
        };
        l.scl.set_pullup(board::PROBE_BUILT.mode.internal_pull_ups);
        l.sda.set_pullup(board::PROBE_BUILT.mode.internal_pull_ups);
        l.half_bit();
        info!(
            "probe bus idle levels: SCL high {}, SDA high {} (internal pull-ups {})",
            l.scl_high(),
            l.sda_high(),
            board::PROBE_BUILT.mode.internal_pull_ups
        );
    }
    let mut health = bus_logic::BusHealth::default();
    let mut restore = false;
    loop {
        let rec = clear_bus(scl.reborrow(), sda.reborrow());
        if rec != bus_logic::Recovery::Free && health.should_log() {
            warn!("probe bus: {} ({} failures)", &rec, health.failures);
        }
        {
            let mut cfg = i2c::Config::default();
            cfg.frequency = u32::from(board::PROBE_BUILT.mode.khz) * 1_000;
            // KISEKI_PROBE_PULLUPS (default internal on this crate: the
            // Eddy USB's external pull-ups are unconfirmed, test #217).
            cfg.sda_pullup = board::PROBE_BUILT.mode.internal_pull_ups;
            cfg.scl_pullup = board::PROBE_BUILT.mode.internal_pull_ups;
            let mut bus = Bus {
                i2c: I2c::new_async(periph.reborrow(), scl.reborrow(), sda.reborrow(), irqs, cfg),
            };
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
