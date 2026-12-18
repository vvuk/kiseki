// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver register jobs on a driver's own single-wire line, STM32F4 and
//! the GD32F425 (the Sovol SV06 ACE main board's four TMC2209s on PB7,
//! PB5, PC11 and PB13): the H7's design (`socket_bus.rs`, the same decoder
//! `kiseki_fw_support::sw_uart`) on the F4's DMA, any number of lines on
//! any pins, one transaction at a time. The one driver task (`drivers.rs`)
//! runs [`transact`] for every job the table routes to a line.
//!
//! The F4 has no DMAMUX: every DMA request has a fixed stream and channel
//! (RM0090 Rev 23 Tables 43 and 44, pp. 309-310). Only DMA2 reaches the
//! GPIO ports (AHB1): DMA1's peripheral port is not a bus-matrix master
//! but wired to APB1 alone (section 2.1, p. 59, and Figure 1, p. 60), so
//! the basic timers' requests (TIM6_UP, TIM7_UP: DMA1) cannot move a
//! line, and the timers with requests on DMA2 are TIM1 and TIM8:
//!
//! * transmit: TIM1 at the bit rate; its update request (DIER.UDE) is DMA2
//!   stream 5 channel 6 (TIM1_UP); the stream writes one word per bit from
//!   [`TX_BUF`] to the line's GPIO BSRR (an atomic set or reset of the one
//!   pin);
//! * receive: TIM8 at 16 x the bit rate; TIM8_UP is DMA2 stream 1 channel
//!   7; the stream copies the port's IDR into [`RX_BUF`] per update, for
//!   the whole transaction (our transmission is the echo check, then the
//!   reply window), as 32-bit words: the GD32F425 allows only word access
//!   to its GPIO input register (GPIOx_ISTAT, GD32F4xx User Manual Rev 2.8
//!   section 7.4.5, p. 183), ST's GPIO any width (RM0090 section 8.4,
//!   p. 283).
//! * The GD32F425 has the same requests on the same streams: its DMA1 (ST's
//!   DMA2) channel 5 sub-peripheral 6 is TIMER0_UP (ST's TIM1_UP), channel
//!   1 sub-peripheral 7 TIMER7_UP (ST's TIM8_UP) (User Manual Table 10-3,
//!   p. 202). Its interconnect matrix gives DMA1's peripheral port the
//!   AHB1 bus and the SRAMs (Table 1-1, pp. 35-36).
//! * Other DMA2 users: the UART host link on USART1 or USART6 (receive on
//!   stream 2, transmit on 7 or 6; `kiseki_fw_support::uart_link`, which
//!   keeps clear of streams 1 and 5). The F4 image has no other DMA user
//!   (the step output is the burst one, the ADC is read by register).
//! * **ST's DMA2 erratum** (ES0182 Rev 19 section 2.2.19, p. 13; the same
//!   limitation in the F446's ES0298 and the F429's ES0206): with requests
//!   of AHB and APB2 peripherals concurrent on DMA2, a write to a GPIO
//!   register through the peripheral port can be performed more than once.
//!   The workaround, writing the GPIO through the memory port, is not
//!   needed here: every transfer of the transmit stream is one BSRR word
//!   that sets or resets the line's one pin ([`TX_BUF`] holds no other
//!   bit), so a repeat sets the same pin to the same level again and
//!   touches no other pin of the port; each timer request moves exactly
//!   one word, so a repeat cannot reorder levels. Transfers from GPIO (the
//!   IDR capture) are not affected (ES0182), and USART1 is an APB2
//!   peripheral, not on the erratum's list. On the GD32F425 the workaround
//!   is not even possible: its DMA1 memory port does not reach AHB1 (User
//!   Manual Table 1-1, pp. 35-36). So the line is written through the
//!   peripheral port on both parts, as on the H7.
//!
//! Clocks: TIM1 and TIM8 run at the APB2 timer clock, 144 MHz (APB2
//! 72 MHz, prescaler 2, so x 2; `chip/f4.rs`): at 115200 baud the bit is
//! 1250 ticks exactly, the sample 78 ticks (16.03 per bit), both checked
//! at start-up from embassy's clocks ([`Timing::for_clock`]).
//!
//! No stream and no timer has an interrupt-enable bit set (TCIE, HTIE,
//! TEIE, DMEIE, FEIE, DIER.UIE all 0): nothing here runs in an interrupt
//! and this module adds no handler. embassy-stm32 0.6.0 enables the NVIC
//! line of every DMA stream in `embassy_stm32::init`, and DMA2 streams 1/5
//! are bound to no handler: setting one of those bits would land in
//! `DefaultHandler` (safe levels, halt). Thread mode sees the end of a
//! transfer by reading the stream's count. The Cortex-M4 has no data cache
//! and the buffers are atomics, so the DMA's accesses are another agent's
//! on shared memory and need no `unsafe`; a `fence` orders the buffer
//! accesses against the stream registers where a buffer is handed to and
//! taken back from the DMA.
//!
//! TIM1, TIM8 and DMA2 streams 1 and 5 serve nothing else: `chip::Family`
//! reserves TIM1 and TIM8 from PWM in every F4 image, TIM2 is the device
//! tick's, TIM3 the time driver's. Their `Peri` tokens are taken at
//! start-up.
//!
//! The masked start, the hold of thread mode during the transmission and
//! the concurrency with fw-core's job slot are the H7's (`socket_bus.rs`,
//! `docs/tmc2209.md` "Socket lines"). The release differs: thread mode
//! releases the line as soon as the stop bit of the last byte is on it
//! (the transmit count at 1, the trailing level still to come), one bit
//! time earlier than the H7; the line is high then and the pull-up holds
//! it. Whatever preempts thread mode at that moment still delays the
//! release by its length. The F4's motion tick runs at 10 kHz, and its
//! overrun guard trips at 7/8 of the period, 87.5 us; at SENDDELAY 2 (208
//! us, written first at every bring-up) no tick reaches the reply. At the
//! reset SENDDELAY (8 bit times, 69 us, a read after a module reset before
//! the next bring-up) a preemption longer than about 82 us still overlaps
//! the module's start bit: the read then fails, never with wrong data
//! (`sw_uart` tests at 144 MHz). The lines are taken at boot as inputs
//! with pull-up (`board::driver_lines!`).
//!
//! **Driven lines** (board `comm-pin ... idle="driven"`, a board that pulls
//! the line down; `docs/tmc2209.md`, the STM32F4 lines): taken at boot as
//! push-pull outputs, high (`drivers::line_driven`), and driven through
//! every transmission. A write is never released (thread mode waits for the
//! trailing level). A read's request carries [`sw_uart::HOLD_BITS`] more
//! high levels and is released once the stream has written them, the
//! capture's count read in the same masked cycles as the switch to input
//! (the release time for [`sw_uart::decode_released`], which fails a
//! release later than [`sw_uart::RELEASE_LIMIT_BITS`]). After the capture,
//! whatever its outcome, the line is driven high again no earlier than
//! [`sw_uart::REDRIVE_BITS`] after the request's stop bit (`redrive`). A
//! stalled transmit stream of a write leaves the line driven and sets it
//! high; of a read, it releases the line at once (the request may be out)
//! and drives it again [`sw_uart::REDRIVE_BITS`] later.

use crate::hal::{TICK_HZ, TickTimer};
use core::sync::atomic::{AtomicU32, Ordering, fence};
use defmt::{debug, error, info, warn};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::pac;
use embassy_stm32::peripherals::{DMA2_CH1, DMA2_CH5, TIM1, TIM8};
use embassy_stm32::timer::UpDma;
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, Timing};
use kiseki_proto::DriverError;

/// Line baud rate, as on the H7 lines.
pub const BAUD: u32 = 115_200;

/// DMA2 streams (RM0090 Rev 23 Table 44, p. 310): TIM1_UP on stream 5
/// (transmit), TIM8_UP on stream 1 (receive). Their request channels (6
/// and 7) come from embassy's `UpDma` pairing in [`Hw::new`], which only
/// compiles for a stream that carries that timer's update request on the
/// part.
const TX_STREAM: usize = 5;
const RX_STREAM: usize = 1;

/// Transmit words: the longest datagram (a write).
const TX_CAP: usize = sw_uart::tx_len(tmc_uart::WRITE_LEN);
/// Receive samples: the longest capture (a read and its reply).
const RX_CAP: usize = sw_uart::rx_samples_bound(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN);
const _: () =
    assert!(sw_uart::rx_samples_bound(tmc_uart::WRITE_LEN, 0) <= RX_CAP && RX_CAP <= 65_535);

/// BSRR words, one per bit (read by DMA2 stream 5).
static TX_BUF: [AtomicU32; TX_CAP] = [const { AtomicU32::new(0) }; TX_CAP];
/// IDR samples, 32 bit (written by DMA2 stream 1).
static RX_BUF: [AtomicU32; RX_CAP] = [const { AtomicU32::new(0) }; RX_CAP];

/// The pacing timers: TIM1 (transmit) and TIM8 (receive), both advanced
/// timers with the same registers.
const TX_TIM: pac::timer::TimAdv = pac::TIM1;
const RX_TIM: pac::timer::TimAdv = pac::TIM8;

/// The timers and DMA streams of the driver lines.
pub struct Hw {
    timing: Timing,
    clk: u32,
    /// Request channels (CR.CHSEL) of the transmit and receive streams.
    tx_chsel: u8,
    rx_chsel: u8,
}

impl Hw {
    /// Take TIM1, TIM8 and DMA2 streams 1 and 5 (clocks on, timers reset).
    /// `None` when the timer clocks give no usable timing.
    pub fn new(
        tim1: Peri<'static, TIM1>,
        tim8: Peri<'static, TIM8>,
        tx: Peri<'static, DMA2_CH5>,
        rx: Peri<'static, DMA2_CH1>,
    ) -> Option<Self> {
        // The pairing is embassy's chip data: these calls compile only
        // where stream 5 carries TIM1_UP and stream 1 TIM8_UP.
        let tx_chsel = UpDma::<TIM1>::request(&*tx);
        let rx_chsel = UpDma::<TIM8>::request(&*rx);
        // Clock on and peripheral reset; the timers are never dropped.
        let t1 = embassy_stm32::timer::low_level::Timer::new(tim1);
        let clk = t1.get_clock_frequency().0;
        core::mem::forget(t1);
        let t8 = embassy_stm32::timer::low_level::Timer::new(tim8);
        let clk8 = t8.get_clock_frequency().0;
        core::mem::forget(t8);
        pac::RCC.ahb1enr().modify(|w| w.set_dma2en(true));
        let timing = Timing::for_clock(clk, BAUD).filter(|_| clk8 == clk);
        let Some(timing) = timing else {
            error!(
                "driver lines: no line timing from timer clocks {=u32}/{=u32} Hz: every line job fails",
                clk, clk8
            );
            return None;
        };
        stop_all();
        info!(
            "driver lines: TIM1 {=u32} and TIM8 {=u32} ticks at {=u32} Hz, DMA2 streams 5/1 channels {=u8}/{=u8}",
            timing.bit, timing.sample, clk, tx_chsel, rx_chsel
        );
        Some(Self {
            timing,
            clk,
            tx_chsel,
            rx_chsel,
        })
    }

    /// Timer-clock ticks to device ticks (rounded up).
    fn device_ticks(&self, ticks: u32) -> u32 {
        let clk = u64::from(self.clk.max(1));
        let d = (u64::from(ticks) * u64::from(TICK_HZ)).div_ceil(clk);
        u32::try_from(d).unwrap_or(u32::MAX)
    }

    /// Program both streams (enabled, waiting for requests) and both
    /// timers (stopped, update DMA requests on).
    fn arm(&self, g: pac::gpio::Gpio, tx_len: usize, samples: usize) {
        use pac::dma::vals::{Dir, Pl, Size};
        stop_all();
        let tx = pac::DMA2.st(TX_STREAM);
        tx.par().write_value(g.bsrr().as_ptr() as u32);
        tx.m0ar().write_value(TX_BUF.as_ptr() as u32);
        tx.ndtr()
            .write(|w| w.set_ndt(u16::try_from(tx_len).unwrap_or(0)));
        let rx = pac::DMA2.st(RX_STREAM);
        rx.par().write_value(g.idr().as_ptr() as u32);
        rx.m0ar().write_value(RX_BUF.as_ptr() as u32);
        rx.ndtr()
            .write(|w| w.set_ndt(u16::try_from(samples).unwrap_or(0)));
        // The words were written with ordinary atomic stores; the
        // transmit stream may load its first word as soon as EN is set.
        fence(Ordering::SeqCst);
        // Direct mode (FCR.DMDIS = 0): PSIZE = MSIZE.
        tx.fcr().write(|_| {});
        rx.fcr().write(|_| {});
        // Configuration first, EN in a write of its own: the GD32F425
        // locks the configuration fields while CHEN is 1 (User Manual Rev
        // 2.8 section 10.6.5, pp. 221-224), and RM0090's stream procedure
        // sets EN last (as `uart_link.rs` does).
        tx.cr().write(|w| {
            w.set_chsel(self.tx_chsel);
            w.set_dir(Dir::MEMORY_TO_PERIPHERAL);
            w.set_minc(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS32);
            w.set_pl(Pl::VERY_HIGH);
        });
        rx.cr().write(|w| {
            w.set_chsel(self.rx_chsel);
            w.set_dir(Dir::PERIPHERAL_TO_MEMORY);
            w.set_minc(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS32);
            w.set_pl(Pl::VERY_HIGH);
        });
        tx.cr().modify(|w| w.set_en(true));
        rx.cr().modify(|w| w.set_en(true));
        for (t, period) in [(RX_TIM, self.timing.sample), (TX_TIM, self.timing.bit)] {
            // PSC is not written: it is 0 from the peripheral reset in
            // `Hw::new` and nothing else uses these timers. stm32-metapac
            // types it as a 16-bit register, and the GD32F425's timer
            // registers take word access only (GD32F4xx User Manual Rev
            // 2.8 section 18.1.4, e.g. TIMERx_DMAINTEN, p. 399); every
            // register written here is a 32-bit one.
            t.arr()
                .write(|w| w.set_arr(u16::try_from(period.saturating_sub(1)).unwrap_or(u16::MAX)));
            // Every update raises a request (RCR = 0, its reset value).
            t.rcr().write(|w| w.set_rep(0));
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
            RX_TIM.cr1().write(|w| w.set_cen(true));
            TX_TIM.cr1().write(|w| w.set_cen(true));
        });
    }
}

fn clear_flags(st: usize) {
    pac::DMA2.ifcr(st / 4).write(|w| {
        w.set_tcif(st % 4, true);
        w.set_htif(st % 4, true);
        w.set_teif(st % 4, true);
        w.set_dmeif(st % 4, true);
        w.set_feif(st % 4, true);
    });
}

/// A transfer error (TEIF: a bus error) or a FIFO error (FEIF) on stream
/// `st`. On an ST part, in direct mode, FEIF reports a capture sample the
/// memory port did not take in time (overrun) or a transmit word not
/// loaded before its request (underrun: a late or missing bit on the
/// line) (RM0090 Rev 23 section 10.3.18, p. 325). On the GD32F425 a FIFO
/// overrun or underrun is an "exception" with no effect on the transfer
/// (the request waits; User Manual Rev 2.8 section 10.5.2, p. 215), and a
/// late single-data transfer sets SDEIF, which is not read here: the
/// check stays conservative (any flag read fails the transaction), and a
/// late sample shows in the decode. DMEIF cannot be set here: it needs
/// MINC = 0, and both streams increment. Either flag fails the
/// transaction.
fn stream_error(st: usize) -> bool {
    let isr = pac::DMA2.isr(st / 4).read();
    isr.teif(st % 4) || isr.feif(st % 4)
}

fn left(st: usize) -> u16 {
    pac::DMA2.st(st).ndtr().read().ndt()
}

/// Timers stopped (no more requests), streams disabled and their flags
/// cleared. A stream stops after its current transfer: wait for EN to read
/// 0, bounded.
fn stop_all() {
    for t in [RX_TIM, TX_TIM] {
        t.cr1().write(|_| {});
        t.dier().write(|_| {});
    }
    for st in [TX_STREAM, RX_STREAM] {
        let s = pac::DMA2.st(st);
        s.cr().modify(|w| w.set_en(false));
        for _ in 0..1000 {
            if !s.cr().read().en() {
                break;
            }
        }
        clear_flags(st);
    }
}

/// One datagram and, for a read, the reply. `driven`: the line is held
/// high between transfers and released only for a read's reply (module
/// docs, "Driven lines").
pub async fn transact(
    hw: &Hw,
    line: &mut Flex<'static>,
    (port, n): (u8, u8),
    driven: bool,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    let d = tmc_uart::build(address, op)?;
    let tx = d.bytes();
    let rx_n = match op {
        tmc_uart::Op::Read { .. } => tmc_uart::REPLY_LEN,
        tmc_uart::Op::Write { .. } => 0,
    };
    let read = rx_n != 0;
    // A driven read holds the line HOLD_BITS past its last stop bit.
    let hold = if driven && read {
        sw_uart::HOLD_BITS
    } else {
        0
    };
    let g = crate::chip::gpio_block(port).ok_or(DriverError::NoBus)?;
    if n > 15 {
        return Err(DriverError::NoBus);
    }
    let (set, reset) = (1u32 << n, 1u32 << (n + 16));
    let mut k = 0usize;
    let tx_len = sw_uart::tx_levels_held(tx, hold, |high| {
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
    // Line driven high: level first, then the mode (no glitch). A driven
    // line already is.
    line.set_high();
    line.set_as_output(Speed::Low);
    hw.start();
    let t0 = TickTimer::now_raw();
    // Transmit: wait (interrupts enabled) until the last stop bit is on the
    // line (one word left: the trailing level), then release at once: the
    // line is high and the pull-up holds it, a bit time earlier than the
    // trailing level would end it (module docs). A driven line waits for
    // every word (the trailing level and the hold included) and is
    // released only for a read. Bounded at twice the nominal time.
    let tx_limit = hw
        .device_ticks(sw_uart::tx_ticks(&t, tx.len()))
        .saturating_mul(2);
    let last = if driven { 0 } else { 1 };
    let mut sent = true;
    while left(TX_STREAM) > last {
        if TickTimer::now_raw().wrapping_sub(t0) > tx_limit {
            sent = false;
            break;
        }
    }
    // A preemption between the count and the time read can end the loop
    // on a stream that has finished meanwhile.
    if !sent && left(TX_STREAM) <= last {
        sent = true;
    }
    if !sent {
        // A stalled stream must not write BSRR after the release.
        stop_all();
    }
    // A driven read: the time of the last sample taken while the line was
    // still ours (`sw_uart::decode_released`), read in the same few
    // masked cycles as the release.
    let mut released_at = None;
    // A driven read whose stream stalled: released at once (whether the
    // request is out cannot be told, and a complete one gets a reply), and
    // driven again REDRIVE_BITS from now.
    let mut stalled_release = None;
    if !driven {
        line.set_as_input(Pull::Up);
    } else if read && !sent {
        line.set_as_input(Pull::Up);
        stalled_release = Some(TickTimer::now_raw());
    } else if read {
        let left_rx = cortex_m::interrupt::free(|_| {
            let l = left(RX_STREAM);
            line.set_as_input(Pull::Up);
            l
        });
        let taken = samples.saturating_sub(usize::from(left_rx));
        released_at = Some(
            t.sample
                .saturating_mul(u32::try_from(taken).unwrap_or(u32::MAX)),
        );
    } else {
        // A write (stalled or not): stays driven, high. A write datagram
        // gets no reply.
        line.set_high();
    }
    // The trailing word (if TIM1 still reaches it) only sets ODR of an
    // input pin; `stop_all` below or before the next transaction ends it.
    TX_TIM.cr1().write(|_| {});
    let tx_fault = stream_error(TX_STREAM);
    if !sent || tx_fault {
        stop_all();
        if released_at.is_some() {
            redrive(
                line,
                t0,
                hw.device_ticks(sw_uart::redrive_ticks(&t, tx.len())),
            )
            .await;
        }
        if let Some(from) = stalled_release {
            redrive(line, from, hw.device_ticks(t.bits(sw_uart::REDRIVE_BITS))).await;
        }
        debug!("driver line: transmit sent {} DMA error {}", sent, tx_fault);
        return Err(DriverError::Bus);
    }
    if let Some(at) = released_at
        && sw_uart::release_late(&t, tx.len(), at)
    {
        // The decoder fails the read too (`Bus`).
        warn!(
            "driver line P{=char}{=u8}: released {=u32} timer ticks after the request (limit {=u32}): the reply may have met the line still driven",
            char::from(b'A'.saturating_add(port)),
            n,
            at,
            sw_uart::tx_ticks(&t, tx.len()).saturating_add(t.bits(sw_uart::RELEASE_LIMIT_BITS))
        );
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
        if left(RX_STREAM) == 0 {
            break true;
        }
        if TickTimer::now_raw().wrapping_sub(t0) > total.saturating_mul(2) {
            break false;
        }
        embassy_futures::yield_now().await;
    };
    let dma_fault = stream_error(RX_STREAM);
    stop_all();
    if released_at.is_some() {
        redrive(
            line,
            t0,
            hw.device_ticks(sw_uart::redrive_ticks(&t, tx.len())),
        )
        .await;
    }
    if !done || dma_fault {
        debug!("driver line: capture done {} DMA error {}", done, dma_fault);
        return Err(DriverError::Bus);
    }
    // The count read 0; the samples are read after it.
    fence(Ordering::SeqCst);
    let mask = 1u32 << n;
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
    match (driven, released_at) {
        (false, _) => sw_uart::decode(&t, 0, end, first, edges, tx, rx)?,
        // A driven write: never released.
        (true, None) => sw_uart::decode_released(&t, 0, end, first, edges, tx, rx, end)?,
        (true, Some(at)) => sw_uart::decode_released(&t, 0, end, first, edges, tx, rx, at)?,
    }
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => tmc_uart::parse_reply(reg, &reply),
    }
}

/// Drive a released line high again `at` device ticks after `t0`: no
/// earlier than [`sw_uart::REDRIVE_BITS`] after the request's last stop
/// bit (the module may still drive it until then, whatever the read's
/// outcome), or after a stalled stream's release.
async fn redrive(line: &mut Flex<'static>, t0: u32, at: u32) {
    let elapsed = TickTimer::now_raw().wrapping_sub(t0);
    if elapsed < at {
        let rest_us = u64::from(at - elapsed) * 1_000_000 / u64::from(TICK_HZ);
        Timer::after(Duration::from_micros(rest_us.saturating_add(1))).await;
    }
    // Bounded: the timer above already waited the rest.
    for _ in 0..10_000 {
        if TickTimer::now_raw().wrapping_sub(t0) >= at {
            break;
        }
        embassy_futures::yield_now().await;
    }
    line.set_high();
    line.set_as_output(Speed::Low);
}
