// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver register jobs on soldered TMC2209s' own single-wire lines,
//! STM32F103 high density (the xD and xE: the Sovol SV08 main board's
//! STM32F103VE, six lines, board `driver "tmc2209" { comm-pin ... }`). The
//! same jobs as the H7's lines (`socket_bus.rs`) and the same design, run
//! by the one driver task (`drivers.rs`) for every motor the driver table
//! routes to a line; the F103CB has its own one-line module
//! (`socket_bus_f1.rs`, no TIM6/TIM7 and no DMA2 there).
//!
//! The line is moved by hardware, not by the CPU (`docs/tmc2209.md`
//! "Socket lines"; the decoder is host-tested in
//! `kiseki_fw_support::sw_uart`, at this module's 72 MHz too):
//!
//! * transmit: TIM7 at the bit rate raises a DMA request per update
//!   (DIER.UDE); DMA2 channel 4 writes one word per bit from [`TX_BUF`] to
//!   the line's GPIO BSRR (set = high, reset = low: an atomic write that
//!   touches no other pin of the port);
//! * receive: TIM6 at 16 x the bit rate; DMA2 channel 3 copies the port's
//!   IDR into [`RX_BUF`] per update, for the whole transaction (our
//!   transmission is the echo check, then the reply window). The GPIO
//!   registers are read as words (RM0008 Rev 21 section 9.1, p. 159), so
//!   the peripheral size is 32 bit and the memory size 16 bit: the channel
//!   writes the low half (Table 76, p. 279), the port's 16 pins.
//! * TIM6 and TIM7 are the basic timers of the high-density parts (RM0008
//!   Rev 21 section 17.2, p. 469), on APB1: at the image's 36 MHz APB1
//!   (prescaler 2) their kernel clock is twice that, 72 MHz (Figure 8,
//!   p. 93), so the bit is 625 ticks and the sample 39 at 115200 baud.
//!   Their update requests are fixed on DMA2: TIM6_UP on channel 3,
//!   TIM7_UP on channel 4 (Table 79, p. 283). DMA2 reaches the GPIO ports
//!   (APB2) and the SRAM through the bus matrix (section 3.1, p. 49).
//! * TIM6, TIM7 and DMA2 are used for nothing else: TIM2/TIM3 are the
//!   device tick, TIM4 the time driver, TIM5 unused on the F1 (the CAN
//!   nonce's LSI capture is not built there, `entropy.rs`); TIM6/TIM7 have no channels, so no board
//!   file can claim them; the other requests of channels 3 and 4 (UART4_RX,
//!   SDIO, TIM5_CH2, TIM8_CH1, DAC) are never enabled by the image. Their
//!   `Peri` tokens are taken at start-up.
//!
//! No channel and no timer has an interrupt enable set (TCIE, HTIE, TEIE,
//! DIER.UIE all 0): nothing here runs in an interrupt and this module adds
//! no handler (embassy-stm32 binds the DMA2 channel interrupts itself, and
//! they never fire for these channels). Thread mode sees the end of a
//! transfer by reading the channel's count. The Cortex-M3 has no cache and
//! the buffers are atomics, so the DMA's accesses are another agent's on
//! shared memory and need no `unsafe`; a `fence` orders the buffer accesses
//! against the channel registers where a buffer is handed to and taken
//! back from the DMA.
//!
//! Masked windows: one, the two timer starts (a few cycles), so the two
//! channels start a fixed few cycles apart. Thread mode busy-waits during
//! the transmission with interrupts enabled (at most about 0.46 ms for a
//! read, 0.81 ms for a write) and releases the line as soon as the count
//! reaches 0; whatever preempts thread mode then delays the release, the
//! same race as on the H7 (`socket_bus.rs`): at SENDDELAY 2, which the
//! host writes first in every bring-up, the reply comes 208 us after our
//! last stop bit; at the reset value 0..1, 69 us. A later release fails the
//! read, never with wrong data (the sw_uart tests at 72 MHz). The lines are
//! never driven between transfers (`idle="driven"` is refused on the
//! STM32F103 by the driver table).
//!
//! Concurrency: the one driver task (`drivers.rs`, thread mode) takes a
//! job under the link lock and runs the transaction without it, one line
//! at a time; fw-core refuses a write while its motor is enabled or
//! moving. The lines are taken at boot as inputs with pull-up
//! (`board::driver_lines!`).

use crate::hal::{TICK_HZ, TickTimer};
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering, fence};
use defmt::{debug, error, info};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::pac;
use embassy_stm32::peripherals::{DMA2_CH3, DMA2_CH4, TIM6, TIM7};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, Timing};
use kiseki_proto::DriverError;

/// Line baud rate, as on the other lines and the board driver bus.
pub const BAUD: u32 = 115_200;

/// DMA2 channels, 0-based: channel 4 (TIM7_UP, transmit) and channel 3
/// (TIM6_UP, receive).
const TX_CH: usize = 3;
const RX_CH: usize = 2;

/// Transmit words: the longest datagram (a write).
const TX_CAP: usize = sw_uart::tx_len(tmc_uart::WRITE_LEN);
/// Receive samples: the longest capture (a read and its reply).
const RX_CAP: usize = sw_uart::rx_samples_bound(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN);
const _: () =
    assert!(sw_uart::rx_samples_bound(tmc_uart::WRITE_LEN, 0) <= RX_CAP && RX_CAP <= 65_535);

/// BSRR words, one per bit (read by DMA2 channel 4).
static TX_BUF: [AtomicU32; TX_CAP] = [const { AtomicU32::new(0) }; TX_CAP];
/// IDR samples, the port's low 16 bits (written by DMA2 channel 3).
static RX_BUF: [AtomicU16; RX_CAP] = [const { AtomicU16::new(0) }; RX_CAP];

/// The timers and DMA channels of the lines.
pub struct Hw {
    timing: Timing,
    clk: u32,
}

impl Hw {
    /// Take TIM6, TIM7 and DMA2 channels 3 and 4 (clocks on, timers
    /// reset). `None` when the timer clock gives no usable timing.
    pub fn new(
        tim6: Peri<'static, TIM6>,
        tim7: Peri<'static, TIM7>,
        _rx: Peri<'static, DMA2_CH3>,
        _tx: Peri<'static, DMA2_CH4>,
    ) -> Option<Self> {
        // Clock on and peripheral reset; the timers are never dropped.
        let t6 = embassy_stm32::timer::low_level::Timer::new(tim6);
        let clk = t6.get_clock_frequency().0;
        core::mem::forget(t6);
        let t7 = embassy_stm32::timer::low_level::Timer::new(tim7);
        let clk7 = t7.get_clock_frequency().0;
        core::mem::forget(t7);
        pac::RCC.ahbenr().modify(|w| w.set_dma2en(true));
        let timing = Timing::for_clock(clk, BAUD).filter(|_| clk7 == clk);
        let Some(timing) = timing else {
            error!(
                "driver lines: no line timing from timer clocks {=u32}/{=u32} Hz: every line job fails",
                clk, clk7
            );
            return None;
        };
        stop_all();
        info!(
            "driver lines: TIM7 {=u32} and TIM6 {=u32} ticks at {=u32} Hz, DMA2 channels 4/3",
            timing.bit, timing.sample, clk
        );
        Some(Self { timing, clk })
    }

    /// Timer-clock ticks to device ticks (rounded up).
    fn device_ticks(&self, ticks: u32) -> u32 {
        let clk = u64::from(self.clk.max(1));
        let d = (u64::from(ticks) * u64::from(TICK_HZ)).div_ceil(clk);
        u32::try_from(d).unwrap_or(u32::MAX)
    }

    /// Program both channels (enabled, waiting for requests) and both
    /// timers (stopped, update DMA requests on).
    fn arm(&self, g: pac::gpio::Gpio, tx_len: usize, samples: usize) {
        use pac::bdma::vals::{Dir, Pl, Size};
        stop_all();
        let tx = pac::DMA2.ch(TX_CH);
        tx.par().write_value(g.bsrr().as_ptr() as u32);
        tx.mar().write_value(TX_BUF.as_ptr() as u32);
        tx.ndtr()
            .write(|w| w.set_ndt(u16::try_from(tx_len).unwrap_or(0)));
        let rx = pac::DMA2.ch(RX_CH);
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
        for (t, period) in [
            (pac::TIM6, self.timing.sample),
            (pac::TIM7, self.timing.bit),
        ] {
            t.psc().write_value(0);
            t.arr()
                .write(|w| w.set_arr(u16::try_from(period.saturating_sub(1)).unwrap_or(u16::MAX)));
            // Load the prescaler before the DMA request is enabled: this
            // update raises none.
            t.egr().write(|w| w.set_ug(true));
            t.cnt().write(|w| w.set_cnt(0));
            t.sr().write(|_| {});
            t.dier().write(|w| w.set_ude(true));
        }
    }

    /// Start the sampling timer, then the transmit timer, a fixed few
    /// cycles apart (the only masked section here).
    fn start(&self) {
        cortex_m::interrupt::free(|_| {
            pac::TIM6.cr1().write(|w| w.set_cen(true));
            pac::TIM7.cr1().write(|w| w.set_cen(true));
        });
    }
}

/// A transfer error (TEIF: a bus error) on channel `ch`: the transaction
/// fails, its capture is never decoded.
fn channel_error(ch: usize) -> bool {
    pac::DMA2.isr().read().teif(ch)
}

fn left(ch: usize) -> u16 {
    pac::DMA2.ch(ch).ndtr().read().ndt()
}

/// Timers stopped (no more requests), both channels disabled and their
/// flags cleared.
fn stop_all() {
    for t in [pac::TIM6, pac::TIM7] {
        t.cr1().write(|_| {});
        t.dier().write(|_| {});
    }
    for ch in [TX_CH, RX_CH] {
        pac::DMA2.ch(ch).cr().write(|_| {});
        pac::DMA2.ifcr().write(|w| {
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
    let d = tmc_uart::build(address, op)?;
    let tx = d.bytes();
    let rx_n = match op {
        tmc_uart::Op::Read { .. } => tmc_uart::REPLY_LEN,
        tmc_uart::Op::Write { .. } => 0,
    };
    let g = crate::chip::gpio_block(port).ok_or(DriverError::NoBus)?;
    if n > 15 {
        return Err(DriverError::NoBus);
    }
    let (set, reset) = (1u32 << n, 1u32 << (n + 16));
    let mut k = 0usize;
    let tx_len = sw_uart::tx_levels(tx, |high| {
        if let Some(w) = TX_BUF.get(k) {
            w.store(if high { set } else { reset }, Ordering::Relaxed);
        }
        k = k.saturating_add(1);
    });
    let t = hw.timing;
    let samples = sw_uart::rx_samples(&t, tx.len(), rx_n);
    if tx_len > TX_CAP || samples > RX_CAP {
        return Err(DriverError::Bus);
    }
    hw.arm(g, tx_len, samples);
    // Line driven high: level first, then the mode (no glitch).
    line.set_high();
    line.set_as_output(Speed::Low);
    hw.start();
    let t0 = TickTimer::now_raw();
    // Transmit: wait (interrupts enabled) for the trailing level, then
    // release at once. Bounded at twice the nominal time.
    let tx_limit = hw
        .device_ticks(sw_uart::tx_ticks(&t, tx.len()))
        .saturating_mul(2);
    let mut sent = true;
    while left(TX_CH) != 0 {
        if TickTimer::now_raw().wrapping_sub(t0) > tx_limit {
            sent = false;
            break;
        }
    }
    // A preemption between the count and the time read can end the loop
    // on a channel that has finished meanwhile.
    if !sent && left(TX_CH) == 0 {
        sent = true;
    }
    if !sent {
        // A stalled channel must not write BSRR after the release.
        stop_all();
    }
    line.set_as_input(Pull::Up);
    pac::TIM7.cr1().write(|_| {});
    let tx_fault = channel_error(TX_CH);
    if !sent || tx_fault {
        stop_all();
        debug!("driver line: transmit sent {} DMA error {}", sent, tx_fault);
        return Err(DriverError::Bus);
    }
    // Receive: the capture runs on; wait for it without blocking the
    // executor, bounded at twice the nominal time.
    let total = hw.device_ticks(
        t.sample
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
    let (first, edges) = sw_uart::sample_edges(levels, t.sample);
    let end = t
        .sample
        .saturating_mul(u32::try_from(samples).unwrap_or(u32::MAX));
    let mut reply = [0u8; tmc_uart::REPLY_LEN];
    let rx: &mut [u8] = match op {
        tmc_uart::Op::Read { .. } => &mut reply,
        tmc_uart::Op::Write { .. } => &mut [],
    };
    sw_uart::decode(&t, 0, end, first, edges, tx, rx)?;
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => tmc_uart::parse_reply(reg, &reply),
    }
}
