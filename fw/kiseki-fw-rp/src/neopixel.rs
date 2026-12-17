// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chain (WS2812B / SK6812 type) on a PIO state machine,
//! fed by DMA (RP2040). Thread mode only; no interrupt, no code per bit.
//!
//! * PIO1 state machine 0 runs the four-instruction program of
//!   `kiseki_fw_support::neopixel::pio_program`: one pass per bit, the
//!   bit timing in the instructions' delays, at an integer clock divider
//!   (`Timing::for_pio`; at 125 MHz: divider 3, 24 ns per cycle, a bit
//!   of 52 cycles = 1 248 ns, high 15 cycles = 360 ns for a 0 and 29 =
//!   696 ns for a 1). Autopull at 8 bits, shifting left: each TX FIFO word
//!   carries one colour byte in its top 8 bits. Between frames the state
//!   machine stalls on its `out` with the line low. PIO0 is left free for
//!   a PIO step output (designed in the proposal).
//! * DMA channel 0 copies a frame's bytes from a static buffer to the
//!   state machine's TX FIFO, one byte per transfer, paced by the FIFO's
//!   request (DREQ_PIO1_TX0 = 8: RP2040 datasheet 2.5.3.1, Table 120,
//!   printed p. 98). A byte write reaches the FIFO replicated on all four
//!   byte lanes (datasheet 2.1.4, printed p. 18), so the top 8 bits are
//!   the byte. The channel is not chained, its interrupt is quiet
//!   (`IRQ_QUIET`) and its INTE0 bit stays clear, so it never interrupts;
//!   thread mode sees the end by reading `BUSY` and the FIFO's `TXEMPTY`
//!   ([`Chain::busy`]).
//! * The joined TX FIFO holds 8 bytes, 80 µs of bits: the DMA refills it
//!   within a few bus cycles of each pull, so a frame cannot stall part
//!   way (a stall would hold the line low and latch a partial frame).
//!
//! Effect on the motion interrupt: none by code (nothing here runs in an
//! interrupt; the motion interrupt never touches the chain). While a
//! frame is on the wire the DMA takes the bus for one byte read and one
//! FIFO write per 10 µs; a frame of 256 bytes lasts 2.56 ms.
//!
//! Forcing: the recoverable force (`safe::force_recoverable`) leaves the
//! chain alone: SIO does not reach a pin on the PIO function, so a frame
//! in progress finishes and the chain keeps its colours, as on the STM32
//! images. The terminal force (`safe::force_terminal`) overrides the pad
//! low (OUTOVER beats the PIO function) and then [`stop`]s the DMA and
//! the state machine.

use embassy_rp::pac;
use kiseki_fw_core::MAX_LED_BYTES;
use kiseki_fw_support::neopixel::{
    PIO_JMP_0, PIO_OUT_SHIFT_RIGHT, PIO_PULL_BITS, PIO_SET_PINDIRS_1, PIO_SET_PINS_LOW, Timing,
};

/// The state machine (of PIO1).
const SM: usize = 0;
/// The DMA channel.
const CH: usize = 0;
/// FUNCSEL of PIO1 (datasheet 2.19.2, Table 280: F7).
const FUNCSEL_PIO1: u8 = 7;

static FRAME_BUF: static_cell::StaticCell<[u8; MAX_LED_BYTES]> = static_cell::StaticCell::new();

/// Wakes [`run`]: a frame was handed to the DMA.
static WORK: embassy_sync::signal::Signal<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    (),
> = embassy_sync::signal::Signal::new();

/// The chain's driver (owned by the link half of the board).
pub struct Chain {
    buf: &'static mut [u8; MAX_LED_BYTES],
    timing: Timing,
}

impl Chain {
    /// Load the program into PIO1, configure state machine 0 for the data
    /// pin `pin` (GPIOn) at `timing`, make the pin a PIO output at low,
    /// start the state machine (it stalls at once on its empty FIFO), and
    /// only then move the pin from its low SIO output to PIO1, so the line
    /// stays low throughout. Takes PIO1, DMA channel 0 and the pin for
    /// good. `None` when called twice or when the timing has no program.
    /// Init, thread mode, before the motion interrupt.
    pub fn new(
        timing: Timing,
        pin: u8,
        _pio: embassy_rp::Peri<'static, embassy_rp::peripherals::PIO1>,
        _dma: embassy_rp::Peri<'static, embassy_rp::peripherals::DMA_CH0>,
        _pin_token: embassy_rp::Peri<'static, impl embassy_rp::gpio::Pin>,
    ) -> Option<Self> {
        let prog = kiseki_fw_support::neopixel::pio_program(&timing)?;
        let div = u16::try_from(timing.pio_div()).ok()?;
        let buf = FRAME_BUF.try_init([0; MAX_LED_BYTES])?;
        let pio = pac::PIO1;
        let sm = pio.sm(SM);
        // PIO1 and the DMA are out of reset (`embassy_rp::init`); the
        // state machine is disabled until its configuration is complete.
        pio.ctrl()
            .modify(|w| w.set_sm_enable(w.sm_enable() & !(1 << SM)));
        for (i, w) in prog.iter().enumerate() {
            pio.instr_mem(i).write(|r| r.set_instr_mem(*w));
        }
        sm.clkdiv().write(|w| {
            w.set_int(div);
            w.set_frac(0);
        });
        sm.execctrl().write(|w| {
            w.set_wrap_bottom(0);
            // The program's last instruction (`pio_program` has four).
            w.set_wrap_top(3);
        });
        sm.shiftctrl().write(|w| {
            w.set_autopull(true);
            w.set_pull_thresh(PIO_PULL_BITS);
            // Shift left: `out` takes the most significant bits first.
            w.set_out_shiftdir(PIO_OUT_SHIFT_RIGHT);
            w.set_fjoin_tx(true);
        });
        sm.pinctrl().write(|w| {
            w.set_out_base(pin);
            w.set_out_count(1);
            w.set_set_base(pin);
            w.set_set_count(1);
            w.set_sideset_count(0);
        });
        pio.ctrl().modify(|w| {
            w.set_sm_restart(1 << SM);
            w.set_clkdiv_restart(1 << SM);
        });
        // Executed at once although the state machine is disabled
        // (datasheet 3.7, CTRL SM_ENABLE, printed p. 356): the PIO's level
        // of the pin low, the pin a PIO output, the program counter to 0.
        for i in [PIO_SET_PINS_LOW, PIO_SET_PINDIRS_1, PIO_JMP_0] {
            sm.instr().write(|w| w.set_instr(i));
        }
        pio.ctrl()
            .modify(|w| w.set_sm_enable(w.sm_enable() | (1 << SM)));
        let ch = pac::DMA.ch(CH);
        ch.ctrl_trig().write(|_| {});
        ch.write_addr().write_value(pio.txf(SM).as_ptr() as u32);
        // The pin leaves SIO (low) for PIO1 (low): no edge.
        pac::IO_BANK0
            .gpio(usize::from(pin))
            .ctrl()
            .modify(|w| w.set_funcsel(FUNCSEL_PIO1));
        Some(Self { buf, timing })
    }

    /// A frame is still being clocked out: the DMA channel runs or the
    /// FIFO holds bytes. When this turns false the state machine still
    /// has the rest of one bit and the whole last byte to send (about
    /// 11.3 µs), which [`Driver::gap_ticks`] adds to the reset gap.
    pub fn busy(&self) -> bool {
        // The DMA first: once it is done every byte is in the FIFO or
        // beyond, so an empty FIFO read after it means at most the OSR.
        pac::DMA.ch(CH).ctrl_trig().read().busy()
            || pac::PIO1.fstat().read().txempty() & (1 << SM) == 0
    }

    /// Copy `frame` and start clocking it out. Only while not
    /// [`Chain::busy`] (fw-core's LED core guarantees it; checked again
    /// here because the DMA reads the buffer).
    pub fn send(&mut self, frame: &[u8]) {
        use pac::dma::vals::{DataSize, TreqSel};
        let n = frame.len().min(MAX_LED_BYTES);
        if self.busy() || n == 0 {
            return;
        }
        let (Some(dst), Some(src)) = (self.buf.get_mut(..n), frame.get(..n)) else {
            return;
        };
        dst.copy_from_slice(src);
        // The DMA reads the buffer as soon as the channel is triggered
        // below; the stores above are ordinary, the register writes
        // volatile, and the compiler orders volatile accesses only against
        // each other: without this fence it may move the copy after the
        // trigger. The M0+ has no cache and no reordering write buffer, so
        // a compiler fence is all the ordering needed (embassy-rp does the
        // same before it triggers a channel).
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        let ch = pac::DMA.ch(CH);
        ch.read_addr().write_value(self.buf.as_ptr() as u32);
        ch.trans_count().write_value(n as u32);
        ch.ctrl_trig().write(|w| {
            w.set_treq_sel(TreqSel::PIO1_TX0);
            w.set_data_size(DataSize::SIZE_BYTE);
            w.set_incr_read(true);
            w.set_incr_write(false);
            // Chained to itself: no chain.
            w.set_chain_to(CH as u8);
            w.set_irq_quiet(true);
            w.set_en(true);
        });
        WORK.signal(());
    }
}

/// The chain as fw-core's LED port drives it (`None`: no chain).
pub struct Driver(pub Option<Chain>);

impl kiseki_fw_core::LedDriver for Driver {
    fn chains(&self) -> u8 {
        u8::from(self.0.is_some())
    }
    fn busy(&self) -> bool {
        self.0.as_ref().is_some_and(Chain::busy)
    }
    fn send(&mut self, frame: &[u8]) {
        if let Some(c) = self.0.as_mut() {
            c.send(frame);
        }
    }
    /// The reset gap, plus what the state machine still has to send when
    /// [`Chain::busy`] turns false (the rest of one bit and the last
    /// byte, covered with two bytes' time), plus one tick for rounding
    /// (`Timing::pio_reset_gap_us`).
    fn gap_ticks(&self) -> u32 {
        let us = self
            .0
            .as_ref()
            .map_or(kiseki_fw_support::neopixel::RESET_GAP_US, |c| {
                c.timing.pio_reset_gap_us()
            });
        (crate::hal::TICK_HZ / 1_000_000).saturating_mul(us)
    }
}

static PORT: static_cell::StaticCell<kiseki_fw_core::LedPort<Driver>> =
    static_cell::StaticCell::new();

/// The port's static storage (the frame buffers), taken once at start-up
/// (`main`; a second call returns `None`). No chain until
/// `LinkHal::set_leds`.
pub fn port() -> Option<&'static mut kiseki_fw_core::LedPort<Driver>> {
    PORT.try_init_with(|| kiseki_fw_core::LedPort::new(Driver(None)))
}

/// Stop the DMA channel and the state machine (terminal paths, after the
/// pad override: no further FIFO write, no further pin write by the PIO).
/// Register writes only, any context; nothing waits for the abort.
#[inline(always)]
pub fn stop() {
    pac::DMA.chan_abort().write(|w| w.set_chan_abort(1 << CH));
    pac::PIO1
        .ctrl()
        .modify(|w| w.set_sm_enable(w.sm_enable() & !(1 << SM)));
}

/// Thread mode: advance the chain's transmit state (`LinkCtx::led_poll`:
/// frame done, reset gap, the next waiting frame) while one is in
/// progress; asleep otherwise.
pub async fn run() {
    loop {
        WORK.wait().await;
        loop {
            embassy_time::Timer::after_micros(250).await;
            let more = crate::motion::with_link(|l| {
                l.ctx.led_poll(&mut l.hal, crate::hal::TickTimer::now_raw())
            });
            // `None`: the link half is not up yet; poll again.
            if more == Some(false) {
                break;
            }
        }
    }
}
