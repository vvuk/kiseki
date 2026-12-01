// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chain (WS2812B / SK6812 type) on a timer output, fed
//! by DMA (STM32G0B1). Thread mode only; no interrupt, no code per bit.
//!
//! * The timer (`board::neopixel_init!`: TIM1, TIM16 or TIM17) runs all
//!   the time in PWM mode 1 with one bit per period (1.25 µs) and compare
//!   preload; compare 0 keeps the line low. Its update event raises a DMA
//!   request (DIER.UDE); nothing else in DIER is ever set, so the timer
//!   never interrupts.
//! * A frame is one compare byte per bit (`kiseki_fw_support::neopixel`:
//!   the high time of a 0 or a 1) and a final 0, in a static buffer. DMA1
//!   channel 3 copies one byte to the compare register per update event
//!   (memory 8 bit to peripheral 32 bit, zero-extended: RM0444 Rev 6
//!   Table 51, p. 283); the preload makes each value take effect at the
//!   next period boundary, so every bit is a whole period and the final 0
//!   leaves the line low. The channel is not circular and has no
//!   interrupt enabled: when its count reaches 0 it stops by itself, and
//!   thread mode sees that by reading the count ([`Chain::busy`]).
//! * DMA request routing: DMAMUX channel 2 feeds DMA1 channel 3 (RM0444
//!   section 11.3.2, p. 297); the request input of `TIMx_UP` is from
//!   Table 55 (p. 298; `kiseki_fw_support::tables::stm32g0_tim_up_request`).
//! * Other DMA users: the eddy probe's I2C on DMA1 channels 1 and 2
//!   (Embassy). Channel 3 shares the `DMA1_Channel2_3` vector with
//!   channel 2; Embassy's handler acts on a channel only when its
//!   interrupt enable bits are set (none is here) or on a transfer error
//!   (a bus error on the access, which a static buffer and a timer
//!   register cannot produce).
//!
//! Effect on the motion interrupt: none by code (nothing here runs in an
//! interrupt; thread mode takes only Embassy's own short critical
//! sections, in `WORK.signal`/`wait` and the timer wait, a few cycles each, the same
//! as every other task). While a frame is on the wire the DMA takes
//! the bus for one transfer per bit, 800 000 per second, each a read and
//! a write; a frame of 256 bytes lasts 2.56 ms. The motion tick may lose
//! those bus cycles to the DMA (a few per cent of the tick's time while a
//! frame is sent); measured on the bench, `docs/hardware-test-queue.md`.

use embassy_stm32::pac;
use kiseki_fw_core::MAX_LED_BYTES;
use kiseki_fw_support::neopixel::{Timing, encode, words};

/// Compare bytes of the longest frame, with the final 0.
const WAVE: usize = words(MAX_LED_BYTES);

/// DMA1 channel 3, 0-based (also its DMAMUX channel).
const CH: usize = 2;

static WAVE_BUF: static_cell::StaticCell<[u8; WAVE]> = static_cell::StaticCell::new();

/// Wakes [`run`]: a frame was handed to the DMA.
static WORK: embassy_sync::signal::Signal<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    (),
> = embassy_sync::signal::Signal::new();

/// The chain's driver (owned by the link half of the board).
pub struct Chain {
    wave: &'static mut [u8; WAVE],
    timing: Timing,
}

impl Chain {
    /// Route the timer's update request (`request`: its DMAMUX input) to
    /// DMA1 channel 3, which writes to the compare register at
    /// `ccr_addr`. `None` when called twice.
    pub fn new(
        timing: Timing,
        ccr_addr: u32,
        request: u8,
        _dma: embassy_stm32::Peri<'static, embassy_stm32::peripherals::DMA1_CH3>,
    ) -> Option<Self> {
        let wave = WAVE_BUF.try_init([0; WAVE])?;
        // Embassy's init enabled the DMA clock already; this keeps the
        // driver independent of that.
        pac::RCC.ahbenr().modify(|w| w.set_dma1en(true));
        let ch = pac::DMA1.ch(CH);
        ch.cr().write(|_| {});
        ch.par().write_value(ccr_addr);
        pac::DMAMUX1.ccr(CH).write(|w| w.set_dmareq_id(request));
        Some(Self { wave, timing })
    }

    /// A frame is still being clocked out.
    pub fn busy(&self) -> bool {
        let ch = pac::DMA1.ch(CH);
        ch.cr().read().en() && ch.ndtr().read().ndt() != 0
    }

    /// Encode `frame` and start clocking it out. Only while not
    /// [`Chain::busy`] (fw-core's LED core guarantees it; checked again
    /// here because the DMA reads the buffer).
    pub fn send(&mut self, frame: &[u8]) {
        use pac::bdma::vals::{Dir, Pl, Size};
        if self.busy() {
            return;
        }
        let ch = pac::DMA1.ch(CH);
        ch.cr().modify(|w| w.set_en(false));
        let n = encode(frame, &self.timing, self.wave);
        // The waveform was written with ordinary stores and the DMA reads
        // it as soon as the channel is enabled below. The register accesses
        // that follow are volatile, and the compiler orders volatile
        // accesses only against each other: without this fence it may move
        // the buffer stores after the enable, and the DMA would clock out
        // stale words. The M0+ has no cache and no write buffer that
        // reorders, so a compiler fence is all the ordering needed
        // (embassy-stm32 does the same before it enables a channel).
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        pac::DMA1.ifcr().write(|w| {
            w.set_gif(CH, true);
        });
        ch.mar().write_value(self.wave.as_ptr() as u32);
        ch.ndtr()
            .write(|w| w.set_ndt(u16::try_from(n).unwrap_or(0)));
        ch.cr().write(|w| {
            w.set_dir(Dir::FROM_MEMORY);
            w.set_minc(true);
            w.set_msize(Size::BITS8);
            w.set_psize(Size::BITS32);
            // Above the I2C channels: a late transfer would stretch a bit.
            w.set_pl(Pl::VERY_HIGH);
            w.set_en(true);
        });
        WORK.signal(());
    }
}

/// The chain as fw-core's LED port drives it (`None`: no chain, the timer
/// clock could not make the waveform).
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
    fn gap_ticks(&self) -> u32 {
        // Rounded up, plus one tick for the last bit's own period.
        (crate::hal::TICK_HZ / 1_000_000)
            .saturating_mul(kiseki_fw_support::neopixel::RESET_GAP_US)
            .saturating_add(crate::hal::TICK_HZ / 500_000)
    }
}

static PORT: static_cell::StaticCell<kiseki_fw_core::LedPort<Driver>> =
    static_cell::StaticCell::new();

/// The port's static storage (the frame buffers), taken once at start-up
/// (`BoardLink::new`; a second call panics like any `StaticCell` reuse,
/// which cannot happen after init). No chain until `set_leds`.
pub fn port() -> &'static mut kiseki_fw_core::LedPort<Driver> {
    PORT.init_with(|| kiseki_fw_core::LedPort::new(Driver(None)))
}

/// Stop the DMA channel (terminal paths, before the pin is parked: no
/// further compare write). Register writes only, any context.
#[inline(always)]
pub fn stop() {
    pac::DMA1.ch(CH).cr().modify(|w| w.set_en(false));
}

/// The data pin's output speed: "high" (OSPEEDR 10). At the reset speed
/// (00) an edge may take up to 100 ns at 50 pF, at 10 it is at most
/// 11 ns (DS13560 Rev 6 Table 58 "Non-FT_c I/O output timing
/// characteristics", p. 97), against a shortest high time of 344 ns.
pub fn pin_fast(port: u8, n: u8) {
    use pac::gpio::vals::Ospeedr;
    let n = usize::from(n);
    if let Some(g) = crate::chip::gpio_block(port)
        && n < 16
    {
        g.ospeedr()
            .modify(|w| w.set_ospeedr(n, Ospeedr::HIGH_SPEED));
    }
}

/// Set the LED timer up (`board::neopixel_init!`, init, thread mode):
/// takes the timer (clock on, reset); if the timer clock can make the
/// waveform ([`Timing::for_clock`]), programs one bit per period, PWM
/// mode 1 with compare preload at compare 0 (line low), the output
/// (`$n`: the complementary output, which follows the PWM reference with
/// the main output alone disabled, RM0444 Rev 6 Table 120, p. 596),
/// main output enable, the update DMA request, starts it, and only then
/// moves the pin from its low GPIO output to the timer ([`pin_fast`]
/// first). The timer is
/// never dropped. Evaluates to `Option<Chain>`.
macro_rules! timer_init {
    ($tim:literal, $regs:expr, $peri:expr, $ocm:expr, $ch:expr, $n:expr, $port:expr, $pin:expr, $af:expr, $req:expr, $dma:expr) => {{
        let t = embassy_stm32::timer::low_level::Timer::new($peri);
        let clk = t.get_clock_frequency().0;
        core::mem::forget(t);
        match kiseki_fw_support::neopixel::Timing::for_clock(clk) {
            Some(tm) => {
                let r = $regs;
                r.cr1().modify(|w| {
                    w.set_cen(false);
                    w.set_arpe(true);
                });
                // No timer interrupt, ever; the update event requests DMA.
                r.dier().write(|w| w.set_ude(true));
                r.psc().write_value(tm.psc);
                r.arr().write(|w| w.set_arr(tm.arr()));
                r.ccr($ch).write(|w| w.set_ccr(0));
                r.ccmr_output($ch / 2).modify(|w| {
                    w.set_ocm($ch % 2, $ocm);
                    w.set_ocpe($ch % 2, true);
                });
                r.ccer().modify(|w| {
                    if $n {
                        w.set_ccnp($ch, false);
                        w.set_ccne($ch, true);
                    } else {
                        w.set_ccp($ch, false);
                        w.set_cce($ch, true);
                    }
                });
                r.egr().write(|w| w.set_ug(true));
                r.bdtr().modify(|w| w.set_moe(true));
                r.cr1().modify(|w| w.set_cen(true));
                $crate::neopixel::pin_fast($port, $pin);
                $crate::hal::pin_to_timer($port, $pin, $af);
                defmt::info!(
                    "neopixel on TIM{=u8}: {=u16} counts per bit at {=u32} Hz (0: {=u8}, 1: {=u8} counts high), up to {=usize} bytes per frame",
                    $tim,
                    tm.period,
                    tm.count_hz,
                    tm.t0h,
                    tm.t1h,
                    kiseki_fw_core::MAX_LED_BYTES
                );
                $crate::neopixel::Chain::new(tm, r.ccr($ch).as_ptr() as u32, $req, $dma)
            }
            None => {
                defmt::error!(
                    "neopixel on TIM{=u8}: no bit timing from a {=u32} Hz timer clock: no chain",
                    $tim,
                    clk
                );
                None
            }
        }
    }};
}
pub(crate) use timer_init;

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
