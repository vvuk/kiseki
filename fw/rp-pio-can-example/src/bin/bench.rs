// SPDX-License-Identifier: MIT OR Apache-2.0

//! The image for measurements on a real bus at 1 Mbit/s. It reports over
//! the bus itself, so a USB-CAN adapter is all it takes; also over RTT.
//!
//! A transceiver is on GPIO0 (TX) and GPIO1 (RX). `n` is the number of the
//! node, 0 unless `CAN_NODE` is set at build time (0 to 7).
//!
//! | identifier | from | contents, little endian |
//! |---|---|---|
//! | `0x010 + n` | others | u32: send a load frame every so many microseconds; 0: without a pause; `0xFFFF_FFFF`: none |
//! | `0x100 + n` | node | load: u32 frame number, u32 of its complement |
//! | `0x200 + n` | others | to be echoed |
//! | `0x300 + n` | node | the echo |
//! | `0x700 + n` | node | every second. Interrupt handler: u16 longest, u16 mean, in 8 ns; u32 number of interrupts |
//! | `0x710 + n` | node | every second. u16 transmit, u16 receive error counter; u8 state (0 active, 1 passive, 2 off), u8 overruns, u8 late acknowledges, u8 refused |
//! | `0x720 + n` | node | every second. u32 frames received, u32 sent |
//! | `0x730 + n` | node | every second. u32 receive errors, u32 transmit errors |
//!
//! The times count from the last report, everything else from the start.

#![no_std]
#![no_main]

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};
use cortex_m::peripheral::{SYST, syst::SystClkSource};
use critical_section::Mutex;
use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::join3;
use embassy_rp::interrupt;
use embassy_rp::interrupt::typelevel::{Binding, Handler, PIO1_IRQ_1};
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::PIO1;
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;
use rp_pio_can::{BusState, Can, Config, Frame, Id, InterruptHandler, StandardId};

const NODE: u16 = match option_env!("CAN_NODE") {
    None => 0,
    Some(n) => match n.as_bytes() {
        [c @ b'0'..=b'7'] => (*c - b'0') as u16,
        _ => panic!("CAN_NODE is 0 to 7"),
    },
};

/// Interrupts since the last report: how many, the longest, all together,
/// in system clocks.
static TIMES: Mutex<Cell<(u32, u32, u32)>> = Mutex::new(Cell::new((0, 0, 0)));
/// The time between two load frames, in microseconds.
static PERIOD: AtomicU32 = AtomicU32::new(u32::MAX);

/// Binds the driver's handler with a stopwatch around it.
#[derive(Clone, Copy)]
struct Irqs;

// SAFETY: `PIO1_IRQ_1` below calls it every time.
unsafe impl Binding<PIO1_IRQ_1, InterruptHandler<PIO1>> for Irqs {}

#[interrupt]
fn PIO1_IRQ_1() {
    let start = SYST::get_current();
    // SAFETY: this is the interrupt handler of `PIO1_IRQ_1`.
    unsafe { <InterruptHandler<PIO1> as Handler<PIO1_IRQ_1>>::on_interrupt() };
    let took = start.wrapping_sub(SYST::get_current()) & 0xFF_FFFF;
    critical_section::with(|cs| {
        let times = TIMES.borrow(cs);
        let (n, longest, sum) = times.get();
        times.set((n + 1, longest.max(took), sum.wrapping_add(took)));
    });
}

fn id(base: u16) -> StandardId {
    StandardId::new(base + NODE).unwrap_or(StandardId::MAX)
}

fn pair(base: u16, a: u32, b: u32) -> Frame {
    let mut data = [0; 8];
    data[..4].copy_from_slice(&a.to_le_bytes());
    data[4..].copy_from_slice(&b.to_le_bytes());
    defmt::unwrap!(Frame::new_data(id(base), &data))
}

async fn serve(can: &Can<'_>) {
    loop {
        let frame = can.receive().await;
        if frame.id() == Id::Standard(id(0x200)) {
            if let Some(echo) = Frame::new_data(id(0x300), frame.data()) {
                let _ = can.send(&echo).await;
            }
        } else if frame.id() == Id::Standard(id(0x010))
            && let Ok(period) = frame.data().try_into()
        {
            PERIOD.store(u32::from_le_bytes(period), Ordering::Relaxed);
        }
    }
}

async fn load(can: &Can<'_>) {
    let mut n = 0u32;
    loop {
        match PERIOD.load(Ordering::Relaxed) {
            u32::MAX => {
                Timer::after_millis(10).await;
                continue;
            }
            0 => {}
            // A long period must not keep a new one waiting.
            us => Timer::after_micros(us.min(1_000_000).into()).await,
        }
        let _ = can.send(&pair(0x100, n, !n)).await;
        n = n.wrapping_add(1);
    }
}

async fn report(can: &Can<'_>) {
    let mut second = Ticker::every(Duration::from_secs(1));
    let mut handled = 0u32;
    loop {
        second.next().await;
        let (n, longest, sum) = critical_section::with(|cs| TIMES.borrow(cs).take());
        let mean = sum.checked_div(n).unwrap_or(0);
        handled = handled.wrapping_add(n);
        let c = can.counters();
        let (tec, rec) = can.error_counters();
        let state = can.state();
        info!(
            "handler: {} clocks at most, {} on average, {} times; {} ({}, {}); {}; {}",
            longest,
            mean,
            n,
            state,
            tec,
            rec,
            c,
            can.take_last_error()
        );
        if state == BusState::Off {
            can.recover();
            continue;
        }
        let limit = |v: u32| v.min(0xFF);
        let frames = [
            pair(0x700, longest.min(0xFFFF) | mean.min(0xFFFF) << 16, handled),
            pair(
                0x710,
                u32::from(tec) | u32::from(rec) << 16,
                state as u32
                    | limit(c.overruns) << 8
                    | limit(c.late_acknowledges) << 16
                    | limit(c.refused) << 24,
            ),
            pair(0x720, c.received, c.sent),
            pair(0x730, c.receive_errors, c.transmit_errors),
        ];
        for frame in &frames {
            // Alone on the bus a frame waits for good.
            let _ = embassy_time::with_timeout(Duration::from_millis(50), can.send(frame)).await;
        }
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    let mut core = defmt::unwrap!(cortex_m::Peripherals::take());
    core.SYST.set_clock_source(SystClkSource::Core);
    core.SYST.set_reload(0xFF_FFFF);
    core.SYST.clear_current();
    core.SYST.enable_counter();
    interrupt::TIMER_IRQ_0.set_priority(Priority::P1);
    interrupt::PIO1_IRQ_1.set_priority(Priority::P0);

    let dma = (p.DMA_CH0, p.DMA_CH1);
    let can = Can::new(
        p.PIO1,
        p.PIN_1,
        p.PIN_0,
        dma,
        Irqs,
        1_000_000,
        Config::default(),
    );
    let can = defmt::unwrap!(can);
    info!("node {} on the bus", NODE);
    join3(serve(&can), load(&can), report(&can)).await;
}
