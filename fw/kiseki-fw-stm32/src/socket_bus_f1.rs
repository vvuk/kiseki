// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver register jobs on a soldered TMC2209's own single-wire line,
//! STM32F103: the Sovol Zero toolhead's extruder on PA12 (board
//! `driver "tmc2209" { comm-pin "PA12" address=3 }`). The same jobs as
//! the H7's lines (`socket_bus.rs`), run by the one driver task
//! (`drivers.rs`) for every motor the driver table routes to a line.
//!
//! The F103CB has no basic timer (TIM6/TIM7: high-density and up,
//! RM0008 Rev 21 chapter 17, p. 469) and no DMA2 (section 13.3.7,
//! p. 282), so none of the H7 line's resources; TIM2/TIM3
//! are the device tick and TIM4 the time driver, and its 20 KiB of RAM
//! have no room for the H7's 16-fold capture. So one timer at the bit
//! rate does both directions and the hardware re-synchronises the receiver
//! (the decoder and its model are host-tested in
//! `kiseki_fw_support::sw_uart::resync`):
//!
//! * **TIM1**, the one free timer, counts at its kernel clock (APB2 x 1 =
//!   72 MHz, RM0008 Rev 21 section 7.2, p. 93) with the bit period (625
//!   ticks at 115200 baud). Its capture/compare channels raise DMA
//!   requests at their compare match (DIER.CCxDE, section 14.4.4,
//!   p. 344), and its channels' requests are fixed on DMA1 (Table 78,
//!   p. 282): TIM1_CH1 on channel 2, TIM1_CH3 on channel 6. Channels 4 and 5
//!   (SPI2, I2C2, TIM1_UP, TIM1_CH4) stay the sensors'. The timers'
//!   update requests (TIM2_UP on channel 2, TIM3_UP on 3, TIM4_UP on 7)
//!   would need a timer of their own: TIM2/TIM3 are the device tick, TIM4
//!   the time driver. Channel 2 also takes TIM2_UP and TIM3_CH3, channel
//!   6 TIM3_CH1/TRIG: neither timer enables a DMA request.
//! * **transmit**: CC3 at count 1; DMA1 channel 6 writes one word per bit
//!   from [`TX_BUF`] to the port's BSRR (an atomic set or reset of the one
//!   pin).
//! * **receive**: CC1 half a bit into each period; DMA1 channel 2 reads the
//!   port's IDR (32-bit peripheral read, 16-bit memory write: the low
//!   half, RM0008 Rev 21 Table 76, p. 279) into [`RX_BUF`]: one sample per
//!   bit, at its centre.
//! * **re-synchronisation**: PA12 is TIM1_ETR when TIM1 is not fully
//!   remapped (Table 46, p. 179; the image never remaps TIM1). The slave
//!   mode controller takes ETRF as its trigger (SMCR.TS = 111), inverted
//!   (ETP = 1: a falling edge is the active edge), filtered over 4 timer
//!   clocks (ETF = 0010), section 14.4.3, pp. 342-343. While we transmit
//!   SMS = 000 (the counter runs free, our levels and samples come from
//!   it); once the transmit channel's count reaches 0 SMS = 100, reset
//!   mode (section 14.3.19, p. 334): every falling edge of the reply
//!   restarts the counter, so its next sample is half a bit after the edge.
//!
//! No channel and no timer has an interrupt enable set (TCIE, HTIE, TEIE,
//! DIER.CCxIE and UIE all 0): nothing here runs in an interrupt and this
//! module adds no handler (embassy-stm32 binds the DMA1 channel interrupts
//! itself and they never fire for these channels). Thread mode sees the
//! end of a transfer by reading the channel's count. The Cortex-M3 has no
//! cache and the buffers are atomics, so the DMA's accesses are another
//! agent's on shared memory and need no `unsafe`; a `fence` orders the
//! buffer accesses against the channel registers where a buffer is handed
//! to and taken back from the DMA.
//!
//! The release of the line and the switch to reset mode happen in thread
//! mode as soon as the transmit count reaches 0, the same race as on the H7
//! (`socket_bus.rs`): whatever preempts thread mode then (a motion tick, a
//! HAL interrupt) delays both. At SENDDELAY 2, which the host writes first
//! in every bring-up, the reply comes 208 us after our last stop bit; at
//! the reset value 0..1, 69 us. A later release fails the read, never with
//! wrong data (the resync tests).
//!
//! Masked windows: none. Thread mode busy-waits with interrupts enabled
//! during the transmission (at most about 0.46 ms for a read, 0.81 ms for
//! a write), then waits for the capture without blocking the executor.
//!
//! Concurrency: the one driver task (`drivers.rs`, thread mode) takes a
//! job under the link lock and runs the transaction without it; fw-core
//! refuses a write while its motor is enabled or moving. The line is taken
//! at boot as an input with pull-up (`board::driver_lines!`).

use crate::hal::{TICK_HZ, TickTimer};
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering, fence};
use defmt::{debug, error, info};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::pac;
use embassy_stm32::peripherals::{DMA1_CH2, DMA1_CH6, TIM1};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, resync};
use kiseki_proto::DriverError;

/// Line baud rate, as on the H7 lines and the board driver bus.
pub const BAUD: u32 = 115_200;

/// The line's pin, (port, pin): PA12, TIM1_ETR (`tables::socket_lines`
/// refuses any other on the F103).
const ETR_PIN: (u8, u8) = (0, 12);

/// DMA1 channels, 0-based: channel 2 (TIM1_CH1, receive) and channel 6
/// (TIM1_CH3, transmit).
const RX_CH: usize = 1;
const TX_CH: usize = 5;
/// TIM1 compare channels, 0-based: CC1 (receive) and CC3 (transmit).
const RX_CC: usize = 0;
const TX_CC: usize = 2;

/// Transmit words: the longest datagram (a write).
const TX_CAP: usize = sw_uart::tx_len(tmc_uart::WRITE_LEN);
/// Receive samples: the longest capture (a read and its reply).
const RX_CAP: usize = resync::samples(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN);
const _: () = assert!(resync::samples(tmc_uart::WRITE_LEN, 0) <= RX_CAP && RX_CAP <= 65_535);

/// BSRR words, one per bit (read by DMA1 channel 6).
static TX_BUF: [AtomicU32; TX_CAP] = [const { AtomicU32::new(0) }; TX_CAP];
/// IDR samples, one per bit (written by DMA1 channel 2).
static RX_BUF: [AtomicU16; RX_CAP] = [const { AtomicU16::new(0) }; RX_CAP];

/// TIM1 and DMA1 channels 2 and 6.
pub struct Hw {
    /// Bit period, TIM1 ticks.
    bit: u32,
    /// TIM1's clock, Hz.
    clk: u32,
}

impl Hw {
    /// Take TIM1 and DMA1 channels 2 and 6 (clocks on, timer reset).
    /// `None` when the timer clock gives no usable bit period or TIM1 is
    /// remapped away from PA12.
    pub fn new(
        tim1: Peri<'static, TIM1>,
        _tx: Peri<'static, DMA1_CH6>,
        _rx: Peri<'static, DMA1_CH2>,
    ) -> Option<Self> {
        // Clock on and peripheral reset; the timer is never dropped.
        let t = embassy_stm32::timer::low_level::Timer::new(tim1);
        let clk = t.get_clock_frequency().0;
        core::mem::forget(t);
        pac::RCC.ahbenr().modify(|w| w.set_dma1en(true));
        let remap = pac::AFIO.mapr().read().tim1_remap();
        let Some(bit) = resync::bit_ticks(clk, BAUD).filter(|_| remap != 0b11) else {
            error!(
                "driver line: no line timing from TIM1 at {=u32} Hz (remap {=u8}): every line job fails",
                clk, remap
            );
            return None;
        };
        stop_all();
        let t = pac::TIM1;
        // The trigger set up while the slave mode is off (SMCR.TS must
        // change only then, RM0008 Rev 21 p. 343).
        t.smcr().write(|w| {
            use pac::timer::vals::{Etp, Etps, FilterValue, Sms, Ts};
            w.set_etp(Etp::INVERTED);
            w.set_etps(Etps::DIV1);
            w.set_etf(FilterValue::FCK_INT_N4);
            w.set_ts(Ts::ETRF);
            w.set_sms(Sms::DISABLED);
        });
        info!(
            "driver line: TIM1 bit {=u32} ticks at {=u32} Hz, DMA1 channels 2/6, resync on ETR (PA12)",
            bit, clk
        );
        Some(Self { bit, clk })
    }

    /// Timer ticks to device ticks (rounded up).
    fn device_ticks(&self, ticks: u32) -> u32 {
        let clk = u64::from(self.clk.max(1));
        let d = (u64::from(ticks) * u64::from(TICK_HZ)).div_ceil(clk);
        u32::try_from(d).unwrap_or(u32::MAX)
    }

    /// Program both channels (enabled, waiting for requests) and the timer
    /// (stopped, compare DMA requests on, free-running).
    fn arm(&self, g: pac::gpio::Gpio, tx_len: usize, samples: usize) {
        use pac::bdma::vals::{Dir, Pl, Size};
        stop_all();
        let tx = pac::DMA1.ch(TX_CH);
        tx.par().write_value(g.bsrr().as_ptr() as u32);
        tx.mar().write_value(TX_BUF.as_ptr() as u32);
        tx.ndtr()
            .write(|w| w.set_ndt(u16::try_from(tx_len).unwrap_or(0)));
        let rx = pac::DMA1.ch(RX_CH);
        rx.par().write_value(g.idr().as_ptr() as u32);
        rx.mar().write_value(RX_BUF.as_ptr() as u32);
        rx.ndtr()
            .write(|w| w.set_ndt(u16::try_from(samples).unwrap_or(0)));
        // The words were written with ordinary stores; the channel may
        // read its first word as soon as it is enabled.
        fence(Ordering::SeqCst);
        tx.cr().write(|w| {
            w.set_dir(Dir::FROM_MEMORY);
            w.set_minc(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS32);
            w.set_pl(Pl::VERY_HIGH);
            w.set_en(true);
        });
        rx.cr().write(|w| {
            w.set_dir(Dir::FROM_PERIPHERAL);
            w.set_minc(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS16);
            w.set_pl(Pl::VERY_HIGH);
            w.set_en(true);
        });
        let t = pac::TIM1;
        t.psc().write_value(0);
        t.arr()
            .write(|w| w.set_arr(u16::try_from(self.bit.saturating_sub(1)).unwrap_or(u16::MAX)));
        t.ccr(RX_CC)
            .write(|w| w.set_ccr(u16::try_from(resync::sample_compare(self.bit)).unwrap_or(0)));
        t.ccr(TX_CC)
            .write(|w| w.set_ccr(u16::try_from(resync::TX_COMPARE).unwrap_or(1)));
        // Load the prescaler; no DMA request is enabled yet.
        t.egr().write(|w| w.set_ug(true));
        t.cnt().write(|w| w.set_cnt(0));
        t.sr().write(|_| {});
        t.dier().write(|w| {
            w.set_ccde(RX_CC, true);
            w.set_ccde(TX_CC, true);
        });
    }
}

/// A transfer error (TEIF: a bus error) on channel `ch`: the transaction
/// fails, its capture is never decoded.
fn channel_error(ch: usize) -> bool {
    pac::DMA1.isr().read().teif(ch)
}

fn left(ch: usize) -> u16 {
    pac::DMA1.ch(ch).ndtr().read().ndt()
}

/// Timer stopped, its requests and the reset mode off, both channels
/// disabled and their flags cleared.
fn stop_all() {
    let t = pac::TIM1;
    t.cr1().write(|_| {});
    t.dier().write(|_| {});
    t.smcr()
        .modify(|w| w.set_sms(pac::timer::vals::Sms::DISABLED));
    for ch in [TX_CH, RX_CH] {
        pac::DMA1.ch(ch).cr().write(|_| {});
        pac::DMA1.ifcr().write(|w| {
            w.set_gif(ch, true);
            w.set_tcif(ch, true);
            w.set_htif(ch, true);
            w.set_teif(ch, true);
        });
    }
}

/// One datagram and, for a read, the reply.
pub async fn transact(
    hw: &Hw,
    line: &mut Flex<'static>,
    (port, n): (u8, u8),
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    if (port, n) != ETR_PIN {
        return Err(DriverError::NoBus);
    }
    let d = tmc_uart::build(address, op)?;
    let tx = d.bytes();
    let rx_n = match op {
        tmc_uart::Op::Read { .. } => tmc_uart::REPLY_LEN,
        tmc_uart::Op::Write { .. } => 0,
    };
    let g = crate::chip::gpio_block(port).ok_or(DriverError::NoBus)?;
    let (set, reset) = (1u32 << n, 1u32 << (n + 16));
    let mut k = 0usize;
    let tx_len = sw_uart::tx_levels(tx, |high| {
        if let Some(w) = TX_BUF.get(k) {
            w.store(if high { set } else { reset }, Ordering::Relaxed);
        }
        k = k.saturating_add(1);
    });
    let samples = resync::samples(tx.len(), rx_n);
    if tx_len > TX_CAP || samples > RX_CAP {
        return Err(DriverError::Bus);
    }
    hw.arm(g, tx_len, samples);
    // Line driven high: level first, then the mode (no glitch).
    line.set_high();
    line.set_as_output(Speed::Low);
    pac::TIM1.cr1().write(|w| w.set_cen(true));
    let t0 = TickTimer::now_raw();
    // Transmit: wait (interrupts enabled) for the trailing level, bounded
    // at twice the nominal time.
    let bits = u32::try_from(tx_len).unwrap_or(u32::MAX);
    let tx_limit = hw
        .device_ticks(hw.bit.saturating_mul(bits))
        .saturating_mul(2);
    let mut sent = true;
    while left(TX_CH) != 0 {
        if TickTimer::now_raw().wrapping_sub(t0) > tx_limit {
            sent = false;
            break;
        }
    }
    // Reset mode on, the transmit requests off, then the line released.
    let t = pac::TIM1;
    t.smcr()
        .modify(|w| w.set_sms(pac::timer::vals::Sms::RESET_MODE));
    t.dier().modify(|w| w.set_ccde(TX_CC, false));
    if !sent {
        // A stalled channel must not write BSRR after the release.
        stop_all();
    }
    line.set_as_input(Pull::Up);
    let tx_fault = channel_error(TX_CH);
    if !sent || tx_fault {
        stop_all();
        debug!("driver line: transmit sent {} DMA error {}", sent, tx_fault);
        return Err(DriverError::Bus);
    }
    // Receive: wait for the capture without blocking the executor,
    // bounded at twice the nominal time (the re-synchronisation can only
    // shorten periods by under one bit per falling edge, and lengthen
    // none).
    let total = hw.device_ticks(
        hw.bit
            .saturating_mul(u32::try_from(samples).unwrap_or(u32::MAX)),
    );
    let elapsed = TickTimer::now_raw().wrapping_sub(t0);
    let rest_us = u64::from(total.saturating_sub(elapsed)) * 1_000_000 / u64::from(TICK_HZ);
    Timer::after(Duration::from_micros(rest_us)).await;
    let done = loop {
        if left(RX_CH) == 0 {
            break true;
        }
        if TickTimer::now_raw().wrapping_sub(t0) > total.saturating_mul(2) {
            break false;
        }
        embassy_futures::yield_now().await;
    };
    let dma_fault = channel_error(RX_CH);
    stop_all();
    if !done || dma_fault {
        debug!("driver line: capture done {} DMA error {}", done, dma_fault);
        return Err(DriverError::Bus);
    }
    // The count read 0; the samples are read after it.
    fence(Ordering::SeqCst);
    let mask = 1u16 << n;
    let levels = RX_BUF
        .iter()
        .take(samples)
        .map(|s| s.load(Ordering::Relaxed) & mask != 0);
    let mut reply = [0u8; tmc_uart::REPLY_LEN];
    let rx: &mut [u8] = match op {
        tmc_uart::Op::Read { .. } => &mut reply,
        tmc_uart::Op::Write { .. } => &mut [],
    };
    resync::decode(levels, tx, rx)?;
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => tmc_uart::parse_reply(reg, &reply),
    }
}
