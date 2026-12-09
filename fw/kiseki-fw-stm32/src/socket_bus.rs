// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver register jobs on a dedicated single-wire line: a module
//! socket's (board `driver "socket" { comm-pin }`: Octopus H723 DRIVERn_CS,
//! Manta M8P V2.0 Mn_CS) or a soldered TMC2209's own (`driver "tmc2209" {
//! comm-pin address= }`: Sovol Zero Z on PA6), STM32H7 only (`build.rs`):
//! the H723 and the H750. On a board with soldered SPI drivers as well
//! (Sovol Zero X/Y), this task also runs their jobs (one driver task).
//!
//! The line is moved by hardware, not by the CPU (`docs/tmc2209.md`
//! "Socket lines"; the decoder is host-tested in
//! `kiseki_fw_support::sw_uart`):
//!
//! * transmit: TIM7 at the bit rate raises a DMA request per update
//!   (DIER.UDE); DMA2 stream 0 writes one word per bit from [`TX_BUF`] to
//!   the line's GPIO BSRR (set = high, reset = low: an atomic write that
//!   touches no other pin of the port);
//! * receive: TIM6 at 16 x the bit rate; DMA2 stream 1 copies the port's
//!   IDR (16 bit) into [`RX_BUF`] per update, for the whole transaction
//!   (our transmission is the echo check, then the reply window);
//! * routing: DMAMUX1 channels 8 and 9 feed DMA2 streams 0 and 1 (RM0468
//!   Rev 3 section 17.3.2, p. 672), request inputs TIM7_UP = 70 and
//!   TIM6_UP = 69 (Table 118, p. 673). DMA2 reaches the GPIO ports (AHB4)
//!   and the AXI SRAM that holds the buffers (Table 2, p. 106). The H750
//!   (the H743 die) is the same: DMAMUX1 channels 8 to 15 feed DMA2
//!   streams 0 to 7 (RM0433 Rev 9 section 17.3.2, p. 696), TIM6_UP = 69,
//!   TIM7_UP = 70 (Table 124, p. 697), and DMA2 reaches the GPIO ports and
//!   the AXI SRAM (Table 3, p. 104); its timer clock is the same 200 MHz. No stream
//!   and no timer has an interrupt-enable bit set (TCIE, HTIE, TEIE,
//!   DMEIE, FEIE, DIER.UIE all 0): nothing here runs in an interrupt and
//!   this module adds no handler. Note that embassy-stm32 0.6.0 enables
//!   the NVIC line of every DMA stream in `embassy_stm32::init`, and DMA2
//!   streams 0/1 are bound to no handler: setting one of those enable bits
//!   (an optimisation, bean ksk-jmxg) would land in `DefaultHandler`
//!   (safe levels, halt). Thread mode sees the end of a transfer by
//!   reading the stream's count. The D-cache is off (`chip/h7.rs`), so no
//!   cache maintenance; the buffers are atomics, so the DMA's accesses are
//!   another agent's on shared memory and need no `unsafe`. A DMB
//!   (`fence(SeqCst)`) orders the buffer accesses against the stream's
//!   registers where a buffer is handed to and taken back from the DMA:
//!   on the M7 the buffer (Normal memory, AXI SRAM over AXIM) and the
//!   stream registers (Device memory on AHB1 over AHBP) are separate bus
//!   paths.
//! * TIM6, TIM7 and DMA2 are used for nothing else (PWM can use TIM1, TIM4,
//!   TIM8, TIM15-17; TIM6/TIM7 are basic timers without channels, so no
//!   board file can claim them; TIM3 is the time driver's, TIM2 the device
//!   tick's; the I2C probe uses DMA1). Their `Peri` tokens are taken at
//!   start-up.
//!
//! Masked windows: one, the two timer starts (a few cycles), so the two
//! streams start a fixed few cycles apart. Thread mode busy-waits during
//! the transmission with interrupts enabled (at most about 0.46 ms for a
//! read, 0.81 ms for a write) and releases the line as soon as the count
//! reaches 0. The module replies 8 bit times = 69 us after our last stop
//! bit at SENDDELAY 0..1 (its reset value) and 208 us at the 2 the host
//! writes first in every bring-up. Whatever preempts thread mode at that
//! moment delays the release by its length: a motion tick (at most
//! 43.75 us), a HAL interrupt, or several back to back. At SENDDELAY 2
//! the margin is ample. At SENDDELAY 0..1 (a read right after a module
//! reset, e.g. a motor-supply cycle, before the host rewrites SLAVECONF)
//! a delay of 69 us or more is possible but rare: e.g. on the CAN-link
//! Octopus the FDCAN interrupt runs its whole body (estimated 20..90 us,
//! unmeasured) masked, and a tick that fell due meanwhile follows it.
//! Then our push-pull high overlaps the module's start bit for at most a
//! few tens of us: the read fails (`Bus`, `BadEcho`, `NoReply`, `BadCrc`
//! or `BadReply`), never wrong data (`sw_uart` tests). Open-drain drive
//! would remove both the overlap and the busy-wait: bean ksk-jmxg.
//! It then waits for the capture without blocking the executor.
//!
//! Concurrency: this is an Embassy task in thread mode. It takes a job
//! with `LinkCtx::take_driver_job` under the link lock and runs the
//! transaction without it; fw-core treats a socket job exactly like a
//! board-bus job (a write is refused while its motor is enabled or
//! moving; reads at any time).

use crate::board;
use crate::hal::{TICK_HZ, TickTimer};
use crate::motion;
use crate::outbox::ChannelOutbox;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering, fence};
use defmt::{debug, error, info};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pin, Pull, Speed};
use embassy_stm32::pac;
use embassy_stm32::peripherals::{DMA2_CH0, DMA2_CH1, TIM6, TIM7};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, Timing};
use kiseki_proto::DriverError;

/// Line baud rate. PROPOSED: the board bus's 115200 (datasheet range 9000
/// .. fCLK/16, p. 18); hardware test queue.
pub const BAUD: u32 = 115_200;

/// How often the task looks for a job while idle.
const POLL: Duration = Duration::from_micros(500);

/// DMA2 streams (0-based) and their DMAMUX1 channels (8 + stream).
const TX_STREAM: usize = 0;
const RX_STREAM: usize = 1;
const DMAMUX_DMA2: usize = 8;
/// DMAMUX1 request inputs (RM0468 Rev 3 Table 118, p. 673).
const REQ_TIM6_UP: u8 = 69;
const REQ_TIM7_UP: u8 = 70;

/// Transmit words: the longest datagram (a write).
const TX_CAP: usize = sw_uart::tx_len(tmc_uart::WRITE_LEN);
/// Receive samples: the longest capture (a read and its reply).
const RX_CAP: usize = sw_uart::rx_samples_bound(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN);
const _: () =
    assert!(sw_uart::rx_samples_bound(tmc_uart::WRITE_LEN, 0) <= RX_CAP && RX_CAP <= 65_535);

/// BSRR words, one per bit (read by DMA2 stream 0).
static TX_BUF: [AtomicU32; TX_CAP] = [const { AtomicU32::new(0) }; TX_CAP];
/// IDR samples (written by DMA2 stream 1).
static RX_BUF: [AtomicU16; RX_CAP] = [const { AtomicU16::new(0) }; RX_CAP];

/// A socket line at rest: input with pull-up.
pub fn idle_line(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_as_input(Pull::Up);
    f
}

/// The timers and DMA streams of the socket lines.
pub struct Hw {
    timing: Timing,
    clk: u32,
}

impl Hw {
    /// Take TIM6, TIM7 and DMA2 streams 0 and 1 (clocks on, timers
    /// reset). `None` when the timer clock gives no usable timing.
    pub fn new(
        tim6: Peri<'static, TIM6>,
        tim7: Peri<'static, TIM7>,
        _tx: Peri<'static, DMA2_CH0>,
        _rx: Peri<'static, DMA2_CH1>,
    ) -> Option<Self> {
        // Clock on and peripheral reset; the timers are never dropped.
        let t6 = embassy_stm32::timer::low_level::Timer::new(tim6);
        let clk = t6.get_clock_frequency().0;
        core::mem::forget(t6);
        let t7 = embassy_stm32::timer::low_level::Timer::new(tim7);
        let clk7 = t7.get_clock_frequency().0;
        core::mem::forget(t7);
        pac::RCC.ahb1enr().modify(|w| w.set_dma2en(true));
        let timing = Timing::for_clock(clk, BAUD).filter(|_| clk7 == clk);
        let Some(timing) = timing else {
            error!(
                "socket lines: no line timing from timer clocks {=u32}/{=u32} Hz: every socket job fails",
                clk, clk7
            );
            return None;
        };
        for (st, req) in [(TX_STREAM, REQ_TIM7_UP), (RX_STREAM, REQ_TIM6_UP)] {
            pac::DMA2.st(st).cr().write(|_| {});
            pac::DMAMUX1
                .ccr(DMAMUX_DMA2 + st)
                .write(|w| w.set_dmareq_id(req));
        }
        for t in [pac::TIM6, pac::TIM7] {
            t.cr1().write(|_| {});
            t.dier().write(|_| {});
        }
        info!(
            "socket lines: TIM7 {=u32} and TIM6 {=u32} ticks at {=u32} Hz, DMA2 streams 0/1",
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

    /// Program both streams (enabled, waiting for requests) and both
    /// timers (stopped, update DMA requests on).
    fn arm(&self, g: pac::gpio::Gpio, tx_len: usize, samples: usize) {
        use pac::dma::vals::{Dir, Pl, Size};
        stop_all();
        clear_flags(TX_STREAM);
        clear_flags(RX_STREAM);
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
        // The words were written with ordinary atomic stores (Normal
        // memory, AXIM); the enables below are register writes (Device
        // memory, AHBP), and the transmit stream preloads its first word
        // as soon as EN is set (RM0468 Rev 3 section 15.3.8, p. 619). A
        // DMB (not just a compiler fence) makes the stores visible first.
        fence(Ordering::SeqCst);
        // Direct mode (FCR.DMDIS = 0): PSIZE = MSIZE.
        tx.fcr().write(|_| {});
        rx.fcr().write(|_| {});
        tx.cr().write(|w| {
            w.set_dir(Dir::MEMORY_TO_PERIPHERAL);
            w.set_minc(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS32);
            w.set_pl(Pl::VERY_HIGH);
            w.set_en(true);
        });
        rx.cr().write(|w| {
            w.set_dir(Dir::PERIPHERAL_TO_MEMORY);
            w.set_minc(true);
            w.set_psize(Size::BITS16);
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
/// `st`. In direct mode FEIF reports a capture sample the memory port did
/// not take in time (overrun) or a transmit word not loaded before its
/// request (underrun: a late or missing bit on the line) (RM0468 Rev 3
/// section 15.3.20, p. 632). DMEIF cannot be set here: it needs MINC = 0,
/// and both streams increment. Either flag fails the transaction: a
/// capture or a transmission it marks is never decoded or trusted.
fn stream_error(st: usize) -> bool {
    let isr = pac::DMA2.isr(st / 4).read();
    isr.teif(st % 4) || isr.feif(st % 4)
}

fn left(st: usize) -> u16 {
    pac::DMA2.st(st).ndtr().read().ndt()
}

/// Timers stopped (no more requests), streams disabled. A stream stops
/// after its current transfer: wait for EN to read 0, bounded.
fn stop_all() {
    for t in [pac::TIM6, pac::TIM7] {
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
    }
}

/// Run the socket lines forever (`hw`: `None` answers every job `Bus`).
///
/// `spi`: the sockets' SPI bus (board `driver "socket" { spi-bus }`), on
/// which an attached SPI module's jobs run with its line as the chip
/// select (`driver_spi::transact_socket`); UART modules' jobs run on the
/// line as before.
///
/// `cs`: the soldered SPI drivers' chip selects (board `driver "tmc5160"
/// { spi-bus cs= }`), whose jobs run here on the same bus.
pub async fn run(
    mut lines: [Option<Flex<'static>>; board::MOTOR_COUNT],
    hw: Option<Hw>,
    #[cfg(driver_spi)] mut spi: crate::driver_spi::Bus,
    #[cfg(driver_spi_board)] mut cs: [Option<crate::driver_spi::Cs>; board::MOTOR_COUNT],
) -> ! {
    info!(
        "socket driver lines {} at {} baud (timer-paced DMA)",
        board::SOCKET_LINE_PINS,
        BAUD
    );
    #[cfg(driver_spi)]
    info!(
        "socket SPI modules on {}",
        crate::driver_spi::Bus::describe()
    );
    loop {
        // A session end only ends the wait early (the queue is empty then).
        let _ = crate::outbox::wait_room(&motion::TX).await;
        let job = motion::with_link_at(crate::sites::Site::SocketBus, |l| l.ctx.take_driver_job());
        let Some(job) = job.flatten() else {
            Timer::after(POLL).await;
            continue;
        };
        // The label is only broken out of with soldered SPI drivers.
        #[allow(unused_labels)]
        let r = 'job: {
            // A soldered SPI driver's job: on the bus with its own chip
            // select (no line).
            #[cfg(driver_spi_board)]
            if !job.socket && job.driver.kind.spi() {
                break 'job match cs.get_mut(usize::from(job.motor)).and_then(Option::as_mut) {
                    Some(pin) => crate::driver_spi::transact(&mut spi, pin, job.spi_op()),
                    None => Err(DriverError::NoBus),
                };
            }
            let line = lines
                .get_mut(usize::from(job.motor))
                .and_then(Option::as_mut);
            let at = board::SOCKET_LINE_PORT_PIN
                .get(usize::from(job.motor))
                .copied()
                .flatten();
            match (line, at, hw.as_ref()) {
                #[cfg(driver_spi)]
                (Some(pin), Some(_), _) if job.socket && job.driver.kind.spi() => {
                    let ok = board::SOCKET_SPI
                        .get(usize::from(job.motor))
                        .copied()
                        .unwrap_or(false);
                    if ok {
                        crate::driver_spi::transact_socket(&mut spi, pin, job.spi_op())
                    } else {
                        Err(DriverError::NoBus)
                    }
                }
                (Some(pin), Some(at), Some(hw)) if job.socket && !job.driver.kind.spi() => {
                    transact(hw, pin, at, job.driver.address, job.op()).await
                }
                (Some(_), Some(_), None) if job.socket && !job.driver.kind.spi() => {
                    Err(DriverError::Bus)
                }
                // A UART board-bus job in a socket-line build, or a motor
                // without a line: fw-core never issues these.
                _ => Err(DriverError::NoBus),
            }
        };
        if let Err(e) = r {
            debug!(
                "socket line: motor {} reg {:#x}: {}",
                job.motor, job.reg, &e
            );
        }
        // A session end cancelled the job: finishing it is then a no-op.
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link_at(crate::sites::Site::SocketBus, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_driver_job(&l.hal, r, &mut out);
        });
    }
}

/// One datagram and, for a read, the reply.
async fn transact(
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
    while left(TX_STREAM) != 0 {
        if TickTimer::now_raw().wrapping_sub(t0) > tx_limit {
            sent = false;
            break;
        }
    }
    line.set_as_input(Pull::Up);
    pac::TIM7.cr1().write(|_| {});
    let tx_fault = stream_error(TX_STREAM);
    if !sent || tx_fault {
        stop_all();
        debug!("socket line: transmit sent {} DMA error {}", sent, tx_fault);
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
    if !done || dma_fault {
        debug!("socket line: capture done {} DMA error {}", done, dma_fault);
        return Err(DriverError::Bus);
    }
    // The count read 0 (a register, AHBP); the samples are Normal memory
    // (AXIM): a DMB keeps their loads after it.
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
