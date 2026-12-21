// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The UART link: a USART carrying the `kiseki_link::cobs` stream framing
//! (the USB link's framing), feeding the link context
//! (`kiseki_fw_core::LinkCtx`). STM32F4 only so far (`build.rs`).
//!
//! * Line: 8 data bits, no parity, one stop bit, no flow control, at
//!   `board::UART_BAUD` (`uart-baud`, the printer config's `baud=`,
//!   default 250 000; build.rs refuses a rate the USART clock misses by
//!   more than 1 %). embassy-stm32 builds a transmit-only USART (TX pin,
//!   BRR, enables) and transmits; the receive side is this module's own
//!   (RX pin, RE, the DMA stream), so embassy's DMA handler is never bound
//!   on the receive stream's interrupt line.
//! * Receive ([`rx_loop`]): the USART's receive DMA stream runs circular
//!   into [`RING`], [`RX_RING`] bytes in main SRAM, programmed here by
//!   register ([`Stream`]). The stream's
//!   interrupt ([`RxDmaIrq`]) counts half-ring passes; the reader
//!   (`kiseki_fw_support::uart_rx`, where the index logic and its tests
//!   are) takes the bytes the DMA wrote from NDTR and that count, at once
//!   while bytes keep coming, and otherwise sleeps until the line wakes it
//!   ([`LineIrq`], below) or [`POLL`] passed.
//!   The USART's data register is never read: the DMA owns it. Bytes ->
//!   frame decoder -> `LinkCtx::handle` on the link side, exactly as on
//!   USB: a request is handled only with a transmit slot free
//!   (`outbox::wait_room`) and once M and H answered what L forwarded
//!   before. A request's arrival tick is when its bytes were read from
//!   the ring.
//! * Woken by the line (`uart_rx::arm`, `uart_rx::on_line_irq`): before
//!   it sleeps on an empty ring the reader enables, from the status
//!   register it read before the ring, IDLEIE (a frame is in progress:
//!   its end wakes it) or RXNEIE (the line is quiet: the next byte's
//!   interrupt, raised though the DMA takes the byte, wakes it, and it
//!   arms IDLEIE once it read that byte), and reads the ring once more
//!   before it sleeps. The USART interrupt turns off each enable that
//!   fired, so a flag that stays set cannot repeat it, and never turns one
//!   on: embassy's USART handler, on the same line after [`LineIrq`],
//!   would take an IDLEIE that met an IDLE rising between the two
//!   handlers' status reads (a motion tick can preempt between them) and
//!   wake only its own wakers. An IDLEIE the reader set is always seen by
//!   [`LineIrq`] first. A half-ring pass wakes it too. No wake-up depends
//!   on a timer; [`POLL`] is the backstop for continuous traffic with no
//!   idle gap and for ORE on a quiet line (RXNEIE would fire at once on
//!   it, so nothing is armed).
//! * Read latency: a request is read one character time after its last
//!   byte when the line goes quiet after it (the idle line), plus the
//!   interrupt and the time other tasks hold the executor; under
//!   continuous traffic with no idle gap, at most [`POLL`] (1 ms).
//! * [`tx_loop`] encodes each datagram of the transmit channel as one frame
//!   and writes it by DMA (embassy). The line always drains at its own
//!   rate (no flow control), so a host that stops reading never stalls it:
//!   what the host does not read is lost on the host's side.
//! * Back-pressure towards the device: none on the wire. While the receive
//!   task waits for a transmit slot it reads nothing; the DMA keeps
//!   writing the ring. Every unread byte is a request or topic the host
//!   has no answer to; the host keeps at most 128 tracked requests in
//!   flight, so the ring holds the most it can have sent
//!   (`kiseki_fw_support::uart_link::RX_RING`, tested against that sum and
//!   the receiver).
//! * Line errors (framing, noise, overrun, parity) are counted by kind
//!   (`sites::LINE_ERRORS`, logged, reported by `kiseki/link/stats`) and
//!   nothing else: the DMA keeps receiving, the framing's CRC drops the one frame a bad byte lands in and the
//!   next delimiter resynchronises. Every status register read, the
//!   reader's and [`LineIrq`]'s, is one look of the one shared count
//!   ([`WATCH`], under a critical section with the write count), so an
//!   error is counted once whoever sees it first; one that rises between
//!   [`LineIrq`]'s status read and embassy's handler's own (a few cycles,
//!   or a motion tick when SysTick preempts between them) can go
//!   uncounted (its flag cleared by the DMA's next byte before anyone
//!   looks again). A ring overrun (the receive task more
//!   than a ring behind) skips the lost bytes, drops the frame in progress
//!   and the tail up to the next delimiter (`sites::RX_OVERRUNS`). The
//!   longest time between two reads of the ring is kept for
//!   `kiseki/link/stats` (`sites::RX_GAP_MAX`), a sleep on an empty ring
//!   counted only past its [`POLL`] backstop: a receive task held off
//!   for tens of milliseconds shows there. A frame that decoded but that
//!   fw-core refused (no message, a body that does not decode, a topic
//!   the motion core had no room for) is logged with its key. A stream
//!   that stopped (a transfer error) is restarted from a clean state. In
//!   no case is a byte delivered twice (`uart_rx`'s tests run every case
//!   against a model DMA). No input can stall the loop or panic it.
//! * Host sessions: a UART has no connect or port-open signal (no DTR) and
//!   the device never ends a session on its own. A host that stops talking
//!   is found by fw-core's host-loss timer (motion halted, drivers
//!   released, heaters off, a `HostLost` fault) and the heater deadlines.
//!   A new host (a daemon restarted or reloaded) stays silent on the port
//!   for longer than that timeout before its first request
//!   (`kiseki-machine`'s `wait_out_uart_hosts`), so it always meets a
//!   device whose old session the timer ended; it then drains what the
//!   old session left (identify drain, random first sequence number).

use crate::motion;
use crate::outbox::{ChannelOutbox, TX_MESSAGE, TxChannel};
use core::cell::Cell;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use defmt::{info, warn};
use embassy_stm32::Peri;
use embassy_stm32::mode::Async;
use embassy_stm32::pac;
use embassy_stm32::usart::{self, UartTx};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use kiseki_fw_support::uart_rx::{
    self, Event, LineFlags, LineState, LineWatch, RxPort, RxRing, WakeEnables,
};
use kiseki_link::cobs::{self, Decoder};

/// Largest message the device accepts on this link, reported at Identify
/// as `max_message` (`outbox::MAX_MESSAGE`: the stream links share it).
pub use crate::outbox::MAX_MESSAGE;

/// Receive ring (DMA, circular), bytes.
pub const RX_RING: usize = kiseki_fw_support::uart_link::RX_RING;
const _: () = assert!(RX_RING.is_power_of_two() && RX_RING <= u16::MAX as usize);
// The ring is sized for this queue depth and at most this many motors
// streaming at once (`kiseki_fw_support::uart_link::RX_RING`).
const _: () = assert!(
    motion::QUEUE_DEPTH == kiseki_fw_support::uart_link::STM32_QUEUE_DEPTH,
    "the UART receive ring is sized for another queue depth"
);
const _: () = assert!(
    crate::board::MOTOR_COUNT <= kiseki_fw_support::uart_link::RING_MOTORS,
    "the UART receive ring is sized for at most RING_MOTORS motors"
);

/// Longest the receive task sleeps on an empty ring without a wake from
/// the line (the backstop: continuous traffic with no idle gap, ORE on a
/// quiet line).
pub const POLL: embassy_time::Duration = embassy_time::Duration::from_millis(1);

/// Wakes [`rx_loop`]: a frame's end, a first byte ([`LineIrq`]), a
/// half-ring pass ([`RxDmaIrq`]).
static LINE_EVENT: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The line error count, one look per status register read
/// ([`look`]; the reader's and [`LineIrq`]'s).
static WATCH: Mutex<CriticalSectionRawMutex, Cell<LineWatch>> =
    Mutex::new(Cell::new(LineWatch::new()));

/// New line errors [`LineIrq`]'s looks found, for the reader to log
/// (bits: framing 1, noise 2, overrun 4, parity 8).
static IRQ_NEW: AtomicU8 = AtomicU8::new(0);

/// [`POLL`] in device ticks.
const POLL_TICKS: u32 = crate::hal::TICK_HZ / 1000;
const _: () = assert!(POLL.as_micros() == 1000, "POLL_TICKS is 1 ms");

use crate::sites::{LINE_ERRORS, RX_GAP_MAX, RX_OVERRUNS};

/// The receive ring. The DMA writes it, [`rx_loop`] reads it; atomics,
/// since the DMA is a writer the compiler cannot see. A static in main
/// SRAM: the F4's DMA cannot reach the CCM RAM or a stack's future.
static RING: [AtomicU8; RX_RING] = [const { AtomicU8::new(0) }; RX_RING];

/// Half-ring passes of the receive stream since its last start, counted
/// by [`RxDmaIrq`] (`uart_rx::RxPort::halves`).
static HALVES: AtomicU32 = AtomicU32::new(0);

/// The UART link has no session signal: always "open", so the status LED
/// shows a host session exactly while the host is heard (the supervisor
/// ANDs this with fw-core's `host_active`).
pub fn session_open() -> bool {
    true
}

/// The receive stream's interrupt, the only handler on its line
/// (`build.rs`, `UartLinkIrqs`; embassy never gets the receive channel):
/// each HTIF and TCIF is one half-ring pass; every flag of the stream is
/// cleared. Should a flag still be cleared uncounted, the reader sees a
/// count behind its own and restarts the stream (`uart_rx`,
/// `Event::Resynced`).
pub struct RxDmaIrq;

impl embassy_stm32::interrupt::typelevel::Handler<crate::board::UartLinkRxIrq> for RxDmaIrq {
    // SAFETY: the trait's method is `unsafe` because embassy calls handlers
    // only from the interrupt vector `bind_interrupts!` generates; this one
    // does nothing that needs it (safe register accesses of its own stream
    // and an atomic add), so calling it at any time would be sound.
    #[allow(unsafe_code)]
    unsafe fn on_interrupt() {
        rx_dma_irq();
    }
}

fn rx_dma_irq() {
    let (dma, n) = (crate::board::UART_RX_DMA, crate::board::UART_RX_STREAM);
    let i = n % 4;
    let isr = dma.isr(n / 4).read();
    let mut clear = pac::dma::regs::Ixr(0);
    let mut passes = 0u32;
    if isr.htif(i) {
        clear.set_htif(i, true);
        passes = passes.wrapping_add(1);
    }
    if isr.tcif(i) {
        clear.set_tcif(i, true);
        passes = passes.wrapping_add(1);
    }
    // A transfer error leaves EN cleared, which the reader sees; the
    // others are FIFO and direct mode conditions that lose nothing.
    clear.set_teif(i, true);
    clear.set_dmeif(i, true);
    clear.set_feif(i, true);
    dma.ifcr(n / 4).write_value(clear);
    // The clear is a posted write on the bus: read the controller back so
    // it has landed before the handler returns. Otherwise the still
    // raised line could pend the interrupt again and its second run read
    // a flag already counted, counting a half pass twice.
    let _ = dma.isr(n / 4).read();
    if passes != 0 {
        HALVES.fetch_add(passes, Ordering::Release);
        LINE_EVENT.signal(());
    }
}

/// The USART's interrupt, ahead of embassy's handler on the same line
/// (`build.rs`, `UartLinkIrqs`): the reader's wake enables
/// (`uart_rx::on_line_irq`). Only RXNEIE and IDLEIE are this module's;
/// with neither set the interrupt is embassy's and nothing is read.
pub struct LineIrq;

impl embassy_stm32::interrupt::typelevel::Handler<crate::board::UartLinkIrq> for LineIrq {
    // SAFETY: as `RxDmaIrq`'s: embassy calls handlers only from the vector
    // `bind_interrupts!` generates; this one does register accesses of its
    // own USART and stream, a critical section and atomics, so calling it
    // at any time would be sound.
    #[allow(unsafe_code)]
    unsafe fn on_interrupt() {
        line_irq();
    }
}

fn line_irq() {
    let usart = crate::board::UART_LINK_REGS;
    let cr1 = usart.cr1().read();
    let enabled = WakeEnables {
        byte: cr1.rxneie(),
        idle: cr1.idleie(),
    };
    if !enabled.byte && !enabled.idle {
        return;
    }
    let port = Stream {
        dma: crate::board::UART_RX_DMA,
        n: crate::board::UART_RX_STREAM,
        request: 0,
        usart,
    };
    let (new, line, _) = look(&port);
    let bits = flag_bits(new);
    if bits != 0 {
        IRQ_NEW.fetch_or(bits, Ordering::Relaxed);
    }
    let step = uart_rx::on_line_irq(enabled, line);
    if step.enables != enabled {
        usart.cr1().modify(|w| {
            w.set_rxneie(step.enables.byte);
            w.set_idleie(step.enables.idle);
        });
        // Landed before the return (a posted write), so the line is not
        // still raised by the enable just turned off; a second run would
        // only find nothing enabled, but costs an entry.
        let _ = usart.cr1().read();
    }
    if step.wake {
        LINE_EVENT.signal(());
    }
}

/// One look at the line: the status register, then the write count, into
/// the shared count ([`WATCH`]) in one critical section. The new errors,
/// the line state for the wake enables, and the count after the look.
fn look(port: &Stream) -> (LineFlags, LineState, LineWatch) {
    WATCH.lock(|cell| {
        let sr = port.usart.sr().read();
        let t = uart_rx::write_count(port, RX_RING as u32);
        let mut w = cell.get();
        let new = w.observe_at(flags_of(sr), t);
        cell.set(w);
        if new.any() {
            // The reported totals follow the shared count in the same
            // critical section, so they cannot lag a look another
            // context made (the reader's copy may be older).
            for (a, v) in LINE_ERRORS.iter().zip(w.counts()) {
                a.store(v, Ordering::Relaxed);
            }
        }
        (
            new,
            LineState {
                idle: sr.idle(),
                overrun: sr.ore(),
            },
            w,
        )
    })
}

/// A restarted stream counts from 0 again (`LineWatch::rebase`).
fn rebase_watch() {
    WATCH.lock(|cell| {
        let mut w = cell.get();
        w.rebase();
        cell.set(w);
    });
}

fn flag_bits(f: LineFlags) -> u8 {
    u8::from(f.framing)
        | u8::from(f.noise) << 1
        | u8::from(f.overrun) << 2
        | u8::from(f.parity) << 3
}

fn bits_flags(b: u8) -> LineFlags {
    LineFlags {
        framing: b & 1 != 0,
        noise: b & 2 != 0,
        overrun: b & 4 != 0,
        parity: b & 8 != 0,
    }
}

/// Set the wake enables for the line as last looked at
/// (`uart_rx::arm`). Masked: [`LineIrq`] read-modify-writes CR1 too.
fn arm_wake(line: LineState) {
    let e = uart_rx::arm(line);
    cortex_m::interrupt::free(|_| {
        crate::board::UART_LINK_REGS.cr1().modify(|w| {
            w.set_rxneie(e.byte);
            w.set_idleie(e.idle);
        });
    });
}

/// What the receiver owns and never hands to embassy: the RX pin (in its
/// alternate function) and the receive DMA channel.
struct RxParts {
    _pin: embassy_stm32::gpio::Flex<'static>,
    _dma: Peri<'static, crate::board::UartLinkRxDma>,
}

/// The receive DMA stream and the USART's status register.
struct Stream {
    dma: pac::dma::Dma,
    n: usize,
    request: u8,
    usart: pac::usart::Usart,
}

/// Spins for EN to read 0 after a clear (RM0090 10.3.17: the current
/// transfer finishes first, a byte here; GD32F4xx 10.4.8 likewise).
const STOP_SPINS: u32 = 10_000;

impl RxPort for Stream {
    fn remaining(&self) -> u32 {
        u32::from(self.dma.st(self.n).ndtr().read().ndt())
    }
    fn halves(&self) -> u32 {
        HALVES.load(Ordering::Acquire)
    }
    fn enabled(&self) -> bool {
        self.dma.st(self.n).cr().read().en()
    }
    fn stop(&mut self) -> bool {
        let cr = self.dma.st(self.n).cr();
        cr.modify(|w| w.set_en(false));
        (0..STOP_SPINS).any(|_| !cr.read().en())
    }
    fn start(&mut self) {
        let st = self.dma.st(self.n);
        let i = self.n % 4;
        let mut clear = pac::dma::regs::Ixr(0);
        clear.set_htif(i, true);
        clear.set_tcif(i, true);
        clear.set_teif(i, true);
        clear.set_dmeif(i, true);
        clear.set_feif(i, true);
        self.dma.ifcr(self.n / 4).write_value(clear);
        HALVES.store(0, Ordering::Release);
        st.par().write_value(self.usart.dr().as_ptr() as u32);
        st.m0ar().write_value(RING.as_ptr() as u32);
        st.ndtr().write(|w| w.set_ndt(RX_RING as u16));
        // Direct mode: each byte goes to memory as it comes.
        st.fcr()
            .write(|w| w.set_dmdis(pac::dma::vals::Dmdis::ENABLED));
        st.cr().write(|w| {
            w.set_chsel(self.request);
            w.set_dir(pac::dma::vals::Dir::PERIPHERAL_TO_MEMORY);
            w.set_circ(true);
            w.set_minc(true);
            w.set_pinc(false);
            w.set_psize(pac::dma::vals::Size::BITS8);
            w.set_msize(pac::dma::vals::Size::BITS8);
            w.set_pl(pac::dma::vals::Pl::HIGH);
            w.set_htie(true);
            w.set_tcie(true);
        });
        st.cr().modify(|w| w.set_en(true));
    }
    fn line_flags(&self) -> LineFlags {
        flags_of(self.usart.sr().read())
    }
}

/// The line error flags of a status register value.
fn flags_of(sr: pac::usart::regs::Sr) -> LineFlags {
    LineFlags {
        framing: sr.fe(),
        noise: sr.ne(),
        overrun: sr.ore(),
        parity: sr.pe(),
    }
}

/// Bring up the USART with its DMA and run the link forever. A
/// configuration the USART refuses (cannot happen: build.rs checked the
/// rate against the same clock) leaves the link down and says so; the
/// device's timers still act.
pub async fn run(
    periph: Peri<'static, crate::board::UartLinkPeriph>,
    rx: Peri<'static, crate::board::UartLinkRx>,
    tx: Peri<'static, crate::board::UartLinkTx>,
    tx_dma: Peri<'static, crate::board::UartLinkTxDma>,
    rx_dma: Peri<'static, crate::board::UartLinkRxDma>,
) {
    let mut cfg = usart::Config::default();
    cfg.baudrate = crate::board::UART_BAUD;
    // The stream's request (channel) number and the RX pin's alternate
    // function, as embassy's tables give them for this USART.
    let request =
        <crate::board::UartLinkRxDma as usart::RxDma<crate::board::UartLinkPeriph>>::request(
            &rx_dma,
        );
    let rx_af =
        <crate::board::UartLinkRx as usart::RxPin<crate::board::UartLinkPeriph>>::af_num(&rx);
    // embassy builds the transmitter only: its receiver would need its DMA
    // handler bound on the receive stream's line, where it could clear a
    // flag ours has not counted. The receiver is this module's: the RX pin
    // in its alternate function with the pull-up (a floating line, host
    // off or cable out, reads as noise and framing errors), RE set by
    // register, the stream programmed by `Stream`.
    let tx = match UartTx::new(periph, tx, tx_dma, crate::board::UartLinkIrqs, cfg) {
        Ok(t) => t,
        Err(_) => {
            defmt::error!("UART link: the USART refused its configuration; link down");
            return core::future::pending().await;
        }
    };
    let mut rx_pin = embassy_stm32::gpio::Flex::new(rx);
    rx_pin.set_as_af_unchecked(
        rx_af,
        embassy_stm32::gpio::AfType::input(embassy_stm32::gpio::Pull::Up),
    );
    crate::board::UART_LINK_REGS
        .cr1()
        .modify(|w| w.set_re(true));
    log_start();
    let rx_half = RxParts {
        _pin: rx_pin,
        _dma: rx_dma,
    };
    let stream = Stream {
        dma: crate::board::UART_RX_DMA,
        n: crate::board::UART_RX_STREAM,
        request,
        usart: crate::board::UART_LINK_REGS,
    };
    embassy_futures::join::join(
        rx_loop(stream, rx_half, &motion::TX),
        tx_loop(tx, &motion::TX),
    )
    .await;
}

/// Receive loop: ring -> frame decoder -> device.
async fn rx_loop(mut port: Stream, _rx: RxParts, ch: &'static TxChannel) -> ! {
    let mut dec: Decoder<{ cobs::decoder_capacity(MAX_MESSAGE) }> = Decoder::new(MAX_MESSAGE);
    let mut out = ChannelOutbox::new(ch);
    let mut chunk = [0u8; 64];
    let mut frame_errors: u32 = 0;
    let mut prep = motion::Prep::new();
    let mut ring = RxRing::new(RX_RING);
    // The wake enables were set for the ring as last read empty.
    let mut armed = false;
    // When the ring was last read, or was due to be: the receive gap
    // (`sites::RX_GAP_MAX`).
    let mut last_read = crate::hal::TickTimer::now_raw();
    if ring.begin(&mut port) {
        // Requests to the stream only once it runs.
        port.usart.cr3().modify(|w| w.set_dmar(true));
    } else {
        defmt::error!("UART link: the receive stream did not stop; retrying");
    }
    loop {
        // Status register first, then the count (`LineWatch::observe`).
        let (new, line, watch) = look(&port);
        let t = crate::hal::TickTimer::now_raw();
        let gap = t.wrapping_sub(last_read);
        last_read = t;
        // Thread mode is the only writer (this task and the stats request).
        if gap > RX_GAP_MAX.load(Ordering::Relaxed) {
            RX_GAP_MAX.store(gap, Ordering::Relaxed);
        }
        let rd = ring.read(&mut port, &RING, &mut chunk);
        // The arrival tick of every frame these bytes end.
        let read_at = crate::hal::TickTimer::now_raw();
        match rd.event {
            Event::None => {}
            Event::Overrun { lost } => {
                dec.skip_to_delimiter();
                let n = RX_OVERRUNS.load(Ordering::Relaxed).wrapping_add(1);
                RX_OVERRUNS.store(n, Ordering::Relaxed);
                note_reset(&dec);
                if logs(n) {
                    warn!(
                        "UART link: receive ring overran, {} bytes lost ({} so far)",
                        lost, n
                    );
                }
            }
            Event::Restarted | Event::Resynced | Event::Stuck => {
                dec.skip_to_delimiter();
                rebase_watch();
                port.usart.cr3().modify(|w| w.set_dmar(true));
                let n = RX_OVERRUNS.load(Ordering::Relaxed).wrapping_add(1);
                RX_OVERRUNS.store(n, Ordering::Relaxed);
                if logs(n) {
                    if rd.event == Event::Stuck {
                        warn!(
                            "UART link: the receive stream stopped and does not reset ({} so far)",
                            n
                        );
                    } else if rd.event == Event::Resynced {
                        warn!(
                            "UART link: receive count behind the reader (an uncounted half pass); stream restarted ({} so far)",
                            n
                        );
                    } else {
                        warn!(
                            "UART link: the receive stream stopped; restarted ({} so far)",
                            n
                        );
                    }
                }
            }
        }
        let irq_new = bits_flags(IRQ_NEW.swap(0, Ordering::Relaxed));
        let new = LineFlags {
            framing: new.framing || irq_new.framing,
            noise: new.noise || irq_new.noise,
            overrun: new.overrun || irq_new.overrun,
            parity: new.parity || irq_new.parity,
        };
        if new.any() {
            line_error(&watch, new);
        }
        if rd.n == 0 {
            if !armed {
                // Arm, then read once more: a byte that came between the
                // status read and the enable raised no interrupt.
                arm_wake(line);
                armed = true;
                continue;
            }
            let w = crate::sites::rx_wait(crate::sites::RX_AT_LINE, crate::sites::NO_KEY);
            let _ = embassy_futures::select::select(
                LINE_EVENT.wait(),
                embassy_time::Timer::after(POLL),
            )
            .await;
            crate::sites::rx_wait_end(w, 0);
            // A quiet line is no gap: the gap counts from when the
            // backstop was due, if the task woke after it.
            let now = crate::hal::TickTimer::now_raw();
            last_read = if now.wrapping_sub(w) > POLL_TICKS {
                w.wrapping_add(POLL_TICKS)
            } else {
                now
            };
            armed = false;
            continue;
        }
        armed = false;
        for &b in chunk.get(..rd.n).unwrap_or(&[]) {
            match dec.push(b) {
                Some(Ok(msg)) => {
                    // As on USB (`usb_link::rx_loop`): arrival time first
                    // (when the frame's bytes were read from the ring),
                    // then room for the reply and L ready, then the request
                    // with no await in between. No session end can cut the
                    // wait short here (`outbox::end_session` is never
                    // called on this link), so it always ends with room.
                    let arrived = read_at;
                    let key = kiseki_proto::split(msg)
                        .map_or(crate::sites::NO_KEY, |(h, _)| u32::from(h.key.0));
                    let w = crate::sites::rx_wait(crate::sites::RX_AT_ROOM, key);
                    let mut room = 0u32;
                    loop {
                        crate::sites::rx_wait_site(crate::sites::RX_AT_ROOM);
                        let r0 = crate::hal::TickTimer::now_raw();
                        let _ = crate::outbox::wait_room(ch).await;
                        room = room.wrapping_add(crate::hal::TickTimer::now_raw().wrapping_sub(r0));
                        crate::sites::rx_wait_site(crate::sites::RX_AT_READY);
                        if motion::link_ready(crate::sites::Site::UsbHandle) && !ch.is_full() {
                            break;
                        }
                        embassy_futures::yield_now().await;
                    }
                    crate::sites::rx_wait_end(w, room);
                    let w = crate::sites::rx_wait(crate::sites::RX_AT_PREP, key);
                    let t0 = crate::hal::TickTimer::now_raw();
                    let work = prep.work(msg);
                    let t1 = crate::hal::TickTimer::now_raw();
                    crate::sites::rx_wait_site(crate::sites::RX_AT_HANDLE);
                    let r = motion::with_link_at(crate::sites::Site::UsbHandle, |l| {
                        let bad = l.ctx.bad_messages();
                        let h0 = crate::hal::TickTimer::now_raw();
                        l.ctx
                            .handle_prepared(&mut l.hal, msg, arrived, work, &mut prep, &mut out);
                        let held = crate::hal::TickTimer::now_raw().wrapping_sub(h0);
                        (held, l.ctx.bad_messages() != bad)
                    });
                    crate::sites::rx_wait_end(w, 0);
                    let head = msg.get(..msg.len().min(4)).unwrap_or(&[]);
                    match r {
                        None => warn!(
                            "UART link: a received frame was dropped, the link context is not installed (header {=[u8]:02x})",
                            head
                        ),
                        Some((_, true)) => warn!(
                            "UART link: a received frame was refused by the link core: no message, a body that does not decode, or no room for the motion core ({} bytes, header {=[u8]:02x})",
                            msg.len(),
                            head
                        ),
                        Some(_) => {}
                    }
                    if work.is_some() {
                        crate::sites::note_segment(r.map_or(0, |r| r.0), t1.wrapping_sub(t0));
                    }
                }
                Some(Err(e)) => {
                    frame_errors = frame_errors.wrapping_add(1);
                    // Thread mode is the only writer.
                    let n = crate::sites::RX_DROPPED.load(Ordering::Relaxed);
                    crate::sites::RX_DROPPED.store(n.wrapping_add(1), Ordering::Relaxed);
                    if logs(frame_errors) {
                        warn!("dropped frame: {} ({} so far)", &e, frame_errors);
                    }
                }
                None => {}
            }
        }
    }
}

/// Log the first 16 of a kind of error, then every 1024th (noise on the
/// line must not flood the log).
fn logs(n: u32) -> bool {
    n <= 16 || n.is_multiple_of(1024)
}

/// A frame in progress dropped by an overrun.
fn note_reset<const N: usize>(dec: &Decoder<N>) {
    if dec.partial() {
        let r = crate::sites::RX_RESET.load(Ordering::Relaxed);
        crate::sites::RX_RESET.store(r.wrapping_add(1), Ordering::Relaxed);
    }
}

/// New line errors: counted and logged; the receiver goes on (the CRC
/// drops the frame a bad byte landed in).
fn line_error(watch: &LineWatch, new: LineFlags) {
    // The totals in `sites::LINE_ERRORS` are stored by `look`. The log
    // line takes the shared count as it is now.
    let watch = &WATCH.lock(|cell| cell.get());
    if logs(watch.total()) {
        warn!(
            "UART link line error (overrun {}, framing {}, noise {}, parity {}): so far {} overrun, {} framing, {} noise, {} parity",
            new.overrun,
            new.framing,
            new.noise,
            new.parity,
            watch.overrun,
            watch.framing,
            watch.noise,
            watch.parity
        );
    }
}

/// Transmit loop: frames queued datagrams onto the line by DMA.
pub async fn tx_loop(mut tx: UartTx<'static, Async>, ch: &'static TxChannel) -> ! {
    let mut frame = [0u8; cobs::max_frame_len(TX_MESSAGE)];
    loop {
        let d = crate::outbox::receive(ch).await;
        let Ok(n) = cobs::encode(d.bytes(), &mut frame) else {
            continue;
        };
        // A DMA write of a few dozen bytes; the line drains whatever the
        // host does, so this always ends (at 250 000 baud, 64 bytes take
        // 2.6 ms). No error is reported for a transmit.
        if tx.write(frame.get(..n).unwrap_or(&[])).await.is_err() {
            warn!("UART link: transmit failed");
        }
    }
}

/// Log the link's line settings once, and the USART's clock as the RCC
/// registers give it against the one the rate was built for.
pub fn log_start() {
    let (periph, tx, rx) = crate::board::UART_LINK;
    info!(
        "UART link on {} (TX {}, RX {}) at {} baud (USART runs {}, {} ppm off)",
        periph,
        tx,
        rx,
        crate::board::UART_BAUD,
        crate::board::UART_BAUD_ACTUAL,
        crate::board::UART_BAUD_ERROR_PPM
    );
    match crate::chip::apb_clock_from_registers(crate::board::UART_KERNEL_APB2) {
        Some(hz) if hz == crate::board::UART_KERNEL_HZ => {}
        other => defmt::error!(
            "UART link: {} runs from {} Hz, the image was built for {} Hz: the baud rate is off",
            periph,
            other,
            crate::board::UART_KERNEL_HZ
        ),
    }
}
