// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-fw-core` hardware traits for this chip family.
//!
//! * Clock: TIM2 free-running at [`TICK_HZ`].
//! * Steppers: the board's `stepper`s ([`MotorPins`]); the steps of every
//!   motor for one poll are buffered and emitted together in parallel step
//!   slots, deadline-timed on TIM2, one BSRR write per GPIO port and edge
//!   (timing and slot words in `kiseki_fw_support::step`).
//! * Pins: the exposed output pins ([`OutPin`]: build-chosen spare pins
//!   only; never `led`s, heaters, PWM outputs or `output`s), toggled by fw-core's
//!   pin schedule from the motion interrupt. The status LED is the
//!   firmware's (`status.rs` patterns).
//! * Driver enables: fw-core's `StepOutput::set_enabled` (protocol
//!   `kiseki/motor/enable`); every driver starts released.
//! * Driver register buses: `StepOutput::driver` reads the build-time
//!   driver table (`board::DRIVER`): every entry, soldered or a socket
//!   module, is gated by fw-core from boot until configured; the jobs run
//!   in the one driver task (`drivers.rs`), routed by `DRIVER_ROUTE`.
//! * Sensors: none (`Sensors::SENSORS` false: `kiseki/sensor/cfg` is
//!   answered as an unknown key).
//! * Thermal (`Thermal`): ADC channel i = i-th board `thermistor` (values
//!   from `adc.rs`), heater i = i-th board `heater`, PWM output j = j-th board
//!   `pwm-output`; heater and PWM output pins are the ones held inactive since boot,
//!   now switched by fw-core's thermal logic (still never on until a
//!   heater is configured and commanded). `power_cutoff` does nothing yet
//!   (no PS-ON / safety relay binding; bean). A PWM output with a timer channel
//!   in the board file (`board::HW_PWM`) is driven by that timer's PWM
//!   output instead (`pwm_output_hw`, `set_pwm_output_duty`; `pwm_timer!`).
//!   Heaters are always software PWM.
//!
//! Two halves (ksk-dhie step 3, `motion.rs`): [`BoardHal`], the motion
//! interrupt's (steps, DIR/enable, toggled pins, input reads, heaters and
//! PWM outputs for H, the tick statistics), owned by the motion interrupt alone;
//! and [`BoardLink`], thread mode's (identity, driver and input
//! configuration, the status LED, heater pins forced off on link loss by
//! BSRR writes, the statistics pages read from [`STATS`] without stopping
//! the interrupt). Both implement fw-core's traits; the link half's
//! motion-only methods do nothing (fw-core's link core never calls them).

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Input, Level, Output, Pin, Pull};
#[cfg(not(chip_family = "f1"))]
use embassy_stm32::peripherals::TIM2;
#[cfg(not(chip_family = "f1"))]
use embassy_stm32::time::Hertz;
#[cfg(not(chip_family = "f1"))]
use embassy_stm32::timer::low_level::Timer;
use kiseki_fw_core::{Clock, DeviceIdentity, Pins, Sensors, StepOutput, Thermal};
use kiseki_fw_support::step::{self, StepIo, StepPin, StepTiming};
use kiseki_proto::{DeviceId, DriverInfo, FirmwareVersion, InputPull, Tick};

/// Device tick rate: TIM2 counts at 8 MHz (timer clock / 8 on the G0's
/// 64 MHz, / 25 on the H723's 200 MHz; `chip::rcc_config`).
///
/// 125 ns resolution; the 32-bit counter wraps every 2^32 / 8 MHz = 536.9 s.
/// The wire carries the raw `u32` and the host extends it to 64 bits, which
/// needs two observations less than 2^31 ticks (268 s) apart; clock sync
/// polls far more often than that.
pub const TICK_HZ: u32 = 8_000_000;

/// Free-running device tick counter on TIM2 (32-bit, up-counting, no
/// interrupts). TIM2 is used for nothing else; Embassy's time driver is on
/// TIM4 (G0B1) or TIM3 (H723), chosen by the chip feature. The F103 has
/// no 32-bit timer: its tick is the chip module's cascaded TIM2/TIM3 pair
/// (`chip/f1.rs`), with the same interface.
#[cfg(chip_family = "f1")]
pub use crate::chip::TickTimer;

/// See the F1's: TIM2 as one 32-bit counter.
#[cfg(not(chip_family = "f1"))]
pub struct TickTimer {
    tim: Timer<'static, TIM2>,
}

#[cfg(not(chip_family = "f1"))]
impl TickTimer {
    /// Configure and start TIM2 at [`TICK_HZ`]; the counter starts at 0.
    pub fn new(tim2: Peri<'static, TIM2>) -> Self {
        let mut tim = Timer::new(tim2);
        tim.stop();
        // Count the full 32-bit range: wrap from 0xFFFF_FFFF to 0, which is
        // exactly the wire's wrapping `u32` tick.
        tim.set_max_compare_value(u32::MAX);
        // Sets PSC and issues an update event, which loads PSC and clears CNT.
        tim.set_tick_freq(Hertz(TICK_HZ));
        tim.start();
        Self { tim }
    }

    /// Timer input clock (for the boot log).
    pub fn clock_hz(&self) -> u32 {
        self.tim.get_clock_frequency().0
    }

    /// Current counter value without a handle to the timer: lets the
    /// motion interrupt take its start time as its very first statement,
    /// before it has the device lock. A read of CNT has no side effects.
    pub fn now_raw() -> Tick {
        embassy_stm32::pac::TIM2.cnt().read()
    }

    /// Current counter value.
    pub fn now(&self) -> Tick {
        self.tim.regs_gp32().cnt().read()
    }
}

/// Step pulse timing on the device tick.
#[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
const TIMING: StepTiming = StepTiming::for_tick(TICK_HZ);

fn lvl(high: bool) -> Level {
    if high { Level::High } else { Level::Low }
}

/// A pin by port and number, driven or read by direct register access:
/// one BSRR write (atomic, so the link half can force a heater pin off
/// while the motion interrupt owns the pin's `Output`) or one IDR read.
#[derive(Clone, Copy)]
pub struct RawPin {
    gpio: embassy_stm32::pac::gpio::Gpio,
    n: u8,
    active_low: bool,
}

impl RawPin {
    fn of(pin: &Peri<'static, impl Pin>, active_low: bool) -> Option<Self> {
        Some(Self {
            gpio: crate::chip::gpio_block(pin.port())?,
            n: pin.pin(),
            active_low,
        })
    }

    /// Drive the logical (active) state (one BSRR write).
    pub fn set(&self, active: bool) {
        let high = step::level(active, self.active_low);
        let n = usize::from(self.n);
        self.gpio.bsrr().write(|w| {
            if high {
                w.set_bs(n, true);
            } else {
                w.set_br(n, true);
            }
        });
    }

    /// Electrical level (one IDR read).
    #[inline(always)]
    pub fn is_high(&self) -> bool {
        self.gpio.idr().read().idr(usize::from(self.n)) == embassy_stm32::pac::gpio::vals::Idr::HIGH
    }
}

/// An output pin with its active level.
pub struct OutPin {
    out: Output<'static>,
    active_low: bool,
    raw: Option<RawPin>,
}

impl OutPin {
    /// Configure as push-pull output, inactive.
    pub fn new(pin: Peri<'static, impl Pin>, active_low: bool) -> Self {
        let raw = RawPin::of(&pin, active_low);
        Self {
            out: Output::new(
                pin,
                lvl(step::level(false, active_low)),
                crate::chip::OUT_SPEED,
            ),
            active_low,
            raw,
        }
    }

    /// The pin for direct register writes (`None`: a port this chip
    /// family does not map; none exists).
    pub fn raw(&self) -> Option<RawPin> {
        self.raw
    }

    /// Drive the logical (active) state.
    pub fn set(&mut self, active: bool) {
        self.out
            .set_level(lvl(step::level(active, self.active_low)));
    }

    /// Toggle the pin.
    pub fn toggle(&mut self) {
        self.out.toggle();
    }
}

/// A pin configured as input with the MCU pull off: an `output`
/// deliberately left hi-Z (owned so nothing else can claim it).
pub struct InPin {
    _inp: Input<'static>,
}

impl InPin {
    /// Configure as floating input (the board provides any pull). Unused
    /// on boards without hi-Z `output`s (EBB36).
    #[allow(dead_code)]
    pub fn new(pin: Peri<'static, impl Pin>) -> Self {
        Self {
            _inp: Input::new(pin, Pull::None),
        }
    }
}

/// One input-table slot: a pin the host can configure as a digital input
/// at run time (`kiseki/input/cfg`). It boots released (input, MCU pull
/// off). Reconfiguring rewrites the pin's PUPDR bits through Embassy's
/// `Flex::set_as_input`; a read is one IDR read either way.
///
/// The slot (its `Flex`, the configuration) is the link half's; the
/// motion interrupt reads the level through [`InputSlot::raw`] (IDR only).
/// Configuration writes MODER and PUPDR read-modify-write from thread
/// mode; no interrupt writes either register (the motion interrupt writes
/// only BSRR and reads IDR), so the two never race.
pub struct InputSlot {
    pin: Option<Flex<'static>>,
    raw: Option<RawPin>,
}

impl InputSlot {
    /// A usable slot, released.
    #[allow(dead_code)] // boards without inputs (the Sovol Zero toolhead file so far)
    pub fn new(pin: Peri<'static, impl Pin>) -> Self {
        let raw = RawPin::of(&pin, false);
        let mut f = Flex::new(pin);
        f.set_as_input(Pull::None);
        Self { pin: Some(f), raw }
    }

    /// A slot whose pin this image uses otherwise (a spare output pin).
    #[allow(dead_code)] // generated only when a spare pin is a header pin
    pub fn unavailable() -> Self {
        Self {
            pin: None,
            raw: None,
        }
    }

    /// The pin for the motion interrupt's reads (`None`: unavailable).
    pub fn raw(&self) -> Option<RawPin> {
        self.pin.as_ref().and(self.raw)
    }

    /// Apply `pull` (`None`: released, no pull). `false` if unavailable.
    fn configure(&mut self, pull: Option<InputPull>) -> bool {
        let Some(f) = self.pin.as_mut() else {
            return false;
        };
        f.set_as_input(match pull {
            Some(InputPull::Up) => Pull::Up,
            Some(InputPull::Down) => Pull::Down,
            Some(InputPull::None) | None => Pull::None,
        });
        true
    }

    /// Electrical level (one IDR read); `false` if unavailable.
    fn is_high(&self) -> bool {
        self.pin.as_ref().is_some_and(Flex::is_high)
    }
}

/// Force the board's safe levels (`board::SAFE_LEVELS`: driver enables and
/// STEP inactive, heaters and PWM outputs inactive) with direct BSRR writes, for
/// the panic handler: it cannot take the device lock (the panic may have
/// happened inside it). Writes only the output data; every listed pin is
/// already a push-pull output by the time anything can panic after init.
pub fn force_safe_levels() {
    // Timed step output: no step event once `stop` returns (until reset;
    // on the H7, F4 and F103 its barriers make the mask hold at once),
    // before any pin is forced (an event would raise STEP again).
    #[cfg(step_precise_ring)]
    crate::precise_ring::stop();
    // precise-dma: the gate, the pacer and every ring's stream off.
    #[cfg(step_precise_dma)]
    crate::precise_dma::stop();
    for &(port, n, high) in board::SAFE_LEVELS.iter() {
        write_level(port, n, high);
    }
    // Hardware-PWM outputs: their pins follow the timer, not the output
    // data written above; compare 0 and an update event make the timer
    // output inactive at once.
    board::hw_pwm_safe();
}

/// [`force_safe_levels`], then every hardware-PWM output pin back to a plain
/// GPIO output (`board::hw_pwm_park`): its output data already holds the
/// inactive level, so the pin is inactive whatever state a stray write
/// left its timer in (polarity, mode, main output enable, clock). For the
/// terminal paths only (panic, HardFault, unhandled exception, bootloader
/// entry): the recoverable ones (stall layer 2, overrun guard, lock-outs)
/// keep the pins on the timer so PWM output duty can be re-asserted.
pub fn force_safe_terminal() {
    force_safe_levels();
    board::hw_pwm_park();
    // The LED data line: no further compare write, then the pin back to
    // its GPIO output, whose data the safe levels just wrote low. A frame
    // on the wire is cut short (the LEDs keep what they had latched, the
    // first ones may take the new colours).
    #[cfg(neopixel)]
    crate::neopixel::stop();
    board::neopixel_park();
}

/// Set up one timer for hardware PWM (`board::hw_pwm_init!`, init,
/// thread mode, before the motion interrupt): takes the timer (clock on,
/// reset), and if [`kiseki_fw_support::pwm::Timing`] finds a prescaler
/// and period for `$hz`, programs PWM mode 1 with compare preload on each
/// channel at compare 0 (inactive), the polarity from the PWM output's active
/// level, the update event, main output enable where the timer has one,
/// starts it, and only then moves each PWM output pin from its inactive GPIO
/// output to the timer (`pin_to_timer`). Each PWM output's period goes to
/// `$period[output]`; without a timing the PWM outputs stay on software PWM.
///
/// Channels are given 0-based: (output, channel, active_low, port, pin, af);
/// `$ccmr` is `pair` or `single` (the CCMR layout, from
/// `kiseki_fw_support::tables::hw_pwm_render`).
/// The timer is never dropped (Embassy's `Timer` drop would stop its
/// clock): it runs until reset.
#[allow(unused_macros)] // boards without a hardware-PWM output (EBB36)
macro_rules! pwm_timer {
    ($tim:literal, $regs:expr, $peri:expr, $ocm:expr, $moe:tt, $ccmr:tt, $hz:expr, [$(($out:expr, $ch:expr, $low:expr, $port:expr, $pin:expr, $af:expr)),* $(,)?], $period:ident) => {{
        let t = embassy_stm32::timer::low_level::Timer::new($peri);
        let clk = t.get_clock_frequency().0;
        core::mem::forget(t);
        match kiseki_fw_support::pwm::Timing::for_hz(clk, $hz) {
            Some(tm) => {
                let r = $regs;
                r.cr1().modify(|w| {
                    w.set_cen(false);
                    w.set_arpe(true);
                });
                // No timer interrupt, ever: DIER back to its reset value 0.
                // On the G0B1 TIM3 shares the `TIM3_TIM4` vector with
                // Embassy's time driver (TIM4), whose handler must never see
                // a PWM timer's flags (ksk-8syf).
                r.dier().write(|_| {});
                r.psc().write_value(tm.psc);
                r.arr().write(|w| w.set_arr(tm.arr()));
                $(
                    r.ccr($ch).write(|w| w.set_ccr(0));
                    $crate::hal::pwm_timer!(@ccmr $ccmr, r, $ch, $ocm);
                    r.ccer().modify(|w| {
                        w.set_ccp($ch, $low);
                        w.set_cce($ch, true);
                    });
                )*
                r.egr().write(|w| w.set_ug(true));
                $crate::hal::pwm_timer!(@moe $moe, r);
                r.cr1().modify(|w| w.set_cen(true));
                $(
                    $crate::hal::pin_to_timer($port, $pin, $af);
                    if let Some(p) = $period.get_mut($out) {
                        *p = tm.period;
                    }
                )*
                defmt::info!(
                    "hardware PWM on TIM{=u8}: {=u32} mHz from a {=u32} Hz timer clock (prescaler {=u16}, {=u32} counts per period)",
                    $tim,
                    tm.actual_mhz(clk) as u32,
                    clk,
                    tm.psc,
                    tm.period
                );
            }
            // No timing: the timer's clock stays on and `hw_pwm_safe`
            // keeps writing its unconfigured compare/update registers;
            // harmless, its pins stay GPIO (software PWM).
            None => defmt::error!(
                "hardware PWM on TIM{=u8}: no timing for {=u32} Hz from a {=u32} Hz timer clock: its outputs stay on software PWM",
                $tim,
                $hz,
                clk
            ),
        }
    }};
    (@moe true, $r:ident) => {
        $r.bdtr().modify(|w| w.set_moe(true));
    };
    (@moe false, $r:ident) => {};
    // CCMR indexed by channel pair (two channels per register).
    (@ccmr pair, $r:ident, $ch:expr, $ocm:expr) => {
        $r.ccmr_output($ch / 2).modify(|w| {
            w.set_ocm($ch % 2, $ocm);
            w.set_ocpe($ch % 2, true);
        });
    };
    // One CCMR for both channels (TIM15).
    (@ccmr single, $r:ident, $ch:expr, $ocm:expr) => {
        $r.ccmr_output().modify(|w| {
            w.set_ocm($ch, $ocm);
            w.set_ocpe($ch, true);
        });
    };
}
#[allow(unused_imports)] // boards without a hardware-PWM output (EBB36)
pub(crate) use pwm_timer;

/// A hardware-PWM output pin from its inactive GPIO output to the timer:
/// alternate function first, then the mode (init, thread mode, before any
/// interrupt that writes the port's mode registers can run). The output
/// data register keeps the inactive level, so a later switch back to GPIO
/// output would drive it inactive.
#[allow(dead_code)] // boards without a hardware-PWM output (EBB36)
pub fn pin_to_timer(port: u8, n: u8, af: u8) {
    let Some(g) = crate::chip::gpio_block(port) else {
        return;
    };
    crate::chip::pin_alternate(g, usize::from(n), af);
}

/// A hardware-PWM output pin from the timer back to a GPIO output (terminal
/// paths, `board::hw_pwm_park`): one mode write; the output data register
/// holds the inactive level (written by `force_safe_levels` before).
#[allow(dead_code)] // boards without a hardware-PWM output (EBB36)
#[inline(always)]
pub fn pin_to_output(port: u8, n: u8) {
    let Some(g) = crate::chip::gpio_block(port) else {
        return;
    };
    crate::chip::pin_output(g, usize::from(n));
}

/// Bench boot-stage marker (`boot-marker`, test images): drive the
/// marker pin to `high` as a push-pull output (GPIO clocks on first, so it
/// works from the first statement of `main`). Stages in `main.rs`.
#[cfg(boot_marker)]
pub fn boot_marker(high: bool) {
    crate::chip::enable_gpio_clocks();
    let (port, n) = board::BOOT_MARKER;
    write_level(port, n, high);
    if let Some(g) = crate::chip::gpio_block(port) {
        crate::chip::pin_output(g, usize::from(n));
    }
}

/// No marker in this image.
#[cfg(not(boot_marker))]
#[inline(always)]
pub fn boot_marker(_high: bool) {}

/// Light the status LED with a direct BSRR write (panic handler).
pub fn force_status_led_on() {
    #[cfg(status_led)]
    {
        let (port, n, high) = board::STATUS_LED_ON;
        write_level(port, n, high);
    }
}

fn write_level(port: u8, n: u8, high: bool) {
    let Some(gpio) = crate::chip::gpio_block(port) else {
        return;
    };
    let n = usize::from(n);
    gpio.bsrr().write(|w| {
        if high {
            w.set_bs(n, true);
        } else {
            w.set_br(n, true);
        }
    });
}

/// Before `embassy_stm32::init` (which may wait forever on a dead HSE):
/// drive every `SAFE_LEVELS` pin (driver enables, STEP, heaters, PWM outputs) to
/// its inactive level as a push-pull output, by register writes. Until
/// here the pins are in their reset state (G0/H7: analog, hi-Z; F1 and
/// F4: floating input, but on the F4 the debug pins keep their pulls,
/// PA13, PA15 and PB4 up and PA14 down, RM0090 Rev 23, GPIOx_MODER and
/// GPIOx_PUPDR reset values, pp. 283-284; a heater gate is then held only
/// by the board's pull-down, if any). Embassy's init only
/// enables the GPIO clocks again (no port reset, `gpio-init-analog` is
/// off), and every later `Output::new` drives the same inactive level.
pub fn safe_outputs_early() {
    crate::chip::enable_gpio_clocks();
    // Includes `hw_pwm_safe`: the PWM timers' clocks are still off here
    // (enabled by `hw_pwm_init!` after `embassy_stm32::init`), so those
    // writes are ignored by the hardware; harmless, and the pins are GPIO
    // outputs at this point anyway.
    // G0 timed step output: this stops the step event interrupt before
    // its `start()`, which leaves it startable (`step_interval::
    // EventIrqStop`'s boot order); only a stop after `start()` is for good.
    force_safe_levels();
    for &(port, n, _) in board::SAFE_LEVELS.iter() {
        let Some(gpio) = crate::chip::gpio_block(port) else {
            continue;
        };
        crate::chip::pin_output(gpio, usize::from(n));
    }
}

/// Analyser pins (`step-mirror`): drive the marker low and each STEP or
/// DIR mirror at the level its pin has now, as push-pull outputs at the
/// STEP pins' speed (register writes; build.rs checked that nothing else
/// uses them). Runs after the motor pins are set up.
#[cfg(step_mirror)]
fn mirror_init() {
    let marker = board::MIRROR_MARKER.map(|(p, n)| (p, n, None));
    // A followed pin is on the mirror's port, except a precise-ring STEP
    // mirror on another STEP port (`tables::step_mirror_with`).
    let mirrors = board::MIRROR_OUTPUTS
        .iter()
        .map(|&(p, n, fp, f)| (p, n, Some((fp, f))));
    for (port, n, follows) in marker.into_iter().chain(mirrors) {
        let Some(g) = crate::chip::gpio_block(port) else {
            continue;
        };
        let high = follows.is_some_and(|(fp, f)| {
            crate::chip::gpio_block(fp).is_some_and(|fg| {
                fg.odr().read().odr(usize::from(f)) == embassy_stm32::pac::gpio::vals::Odr::HIGH
            })
        });
        write_level(port, n, high);
        let n = usize::from(n);
        crate::chip::pin_high_speed(g, n);
        crate::chip::pin_output(g, n);
    }
}

/// Analyser: toggle the marker pin (one owner: the motion tick's
/// entry, burst and timed output alike). No marker: nothing.
#[cfg(step_mirror)]
#[inline(always)]
pub fn mirror_marker_toggle() {
    let Some((port, n)) = board::MIRROR_MARKER else {
        return;
    };
    if let Some(g) = crate::chip::gpio_block(port) {
        let high = g.odr().read().odr(usize::from(n)) == embassy_stm32::pac::gpio::vals::Odr::HIGH;
        let bit = 1u32 << n;
        g.bsrr()
            .write_value(embassy_stm32::pac::gpio::regs::Bsrr(if high {
                bit << 16
            } else {
                bit
            }));
    }
}

/// Analyser, burst output: a STEP port's BSRR word with the STEP mirror
/// bits of that port added (each mirror follows its STEP pin's level in
/// the same write; `index` is the port's place in `STEP_PORTS`). Called
/// once per run of step slots, before the pulse loop (`StepIo::port_word`).
#[cfg(all(step_mirror, not(step_precise)))]
#[inline(always)]
fn mirror_word(index: usize, w: u32) -> u32 {
    let pairs: &[(u8, u8)] = board::MIRROR_PAIRS.get(index).copied().unwrap_or(&[]);
    step::with_step_mirrors(w, pairs)
}

/// Analyser, burst output: drive motor `motor`'s DIR (`forward`: active)
/// and its DIR mirror in one BSRR write of the DIR port. `false`: the
/// motor has no DIR mirror (the caller drives DIR alone).
#[cfg(all(step_mirror, not(step_precise)))]
#[inline(always)]
fn dir_with_mirror(motor: usize, dir: &OutPin, forward: bool) -> bool {
    let m = board::DIR_MIRROR_BITS.get(motor).copied().unwrap_or(0);
    let Some(raw) = dir.raw() else {
        return false;
    };
    if m == 0 {
        return false;
    }
    let bits = (1u32 << raw.n) | (1u32 << (m - 1));
    let word = if step::level(forward, raw.active_low) {
        bits
    } else {
        bits << 16
    };
    raw.gpio
        .bsrr()
        .write_value(embassy_stm32::pac::gpio::regs::Bsrr(word));
    true
}

/// STEP, DIR and ENABLE of one stepper port, or an unused motor's inert
/// slot (ENABLE only, [`MotorPins::unused`]).
pub struct MotorPins {
    /// `None`: unused motor (STEP stays at the safe level the boot
    /// sequence drove it to).
    step: Option<OutPin>,
    /// STEP as port and bit, for the parallel BSRR writes.
    #[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
    step_pin: StepPin,
    /// `None`: unused motor (DIR never configured). precise-dma: held
    /// (configured output) but never written: the rings own the DIR pins.
    #[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
    dir: Option<OutPin>,
    enable: OutPin,
    /// `false`: unused motor (`unused-motors`): never enabled or
    /// stepped; fw-core refuses every request to it.
    available: bool,
    /// DIR state as driven (`None` until the first step).
    #[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
    forward: Option<bool>,
    enabled: bool,
}

impl MotorPins {
    /// Configure all three pins inactive: driver disabled, STEP idle.
    /// (Unused in an image without motors.)
    #[allow(dead_code)]
    pub fn new(
        step: Peri<'static, impl Pin>,
        step_low: bool,
        dir: Peri<'static, impl Pin>,
        dir_low: bool,
        enable: Peri<'static, impl Pin>,
        enable_low: bool,
    ) -> Self {
        // Index of the STEP port in the build's STEP port list (build.rs
        // derived the list from these same pins, so it is always found).
        let port = board::STEP_PORTS
            .iter()
            .position(|p| *p == step.port())
            .unwrap_or(0) as u8;
        let step_pin = StepPin {
            port,
            pin: step.pin(),
            active_low: step_low,
        };
        Self {
            step_pin,
            step: Some(OutPin::new(step, step_low)),
            dir: Some(OutPin::new(dir, dir_low)),
            enable: OutPin::new(enable, enable_low),
            available: true,
            forward: None,
            enabled: false,
        }
    }

    /// An unused motor's slot (`unused-motors`): its index is kept,
    /// only ENABLE is taken and held inactive (driver released); STEP and
    /// DIR are left alone (on the Octopus, MOTOR7's DIR PA14 stays SWCLK).
    /// (Unused in an image without unused motors.)
    #[allow(dead_code)]
    pub fn unused(enable: Peri<'static, impl Pin>, enable_low: bool) -> Self {
        Self {
            step: None,
            step_pin: StepPin {
                port: 0,
                pin: 0,
                active_low: false,
            },
            dir: None,
            enable: OutPin::new(enable, enable_low),
            available: false,
            forward: None,
            enabled: false,
        }
    }
}

/// The motion interrupt's half of the board (owned by it alone,
/// `motion.rs`): everything M and H drive and the tick statistics.
pub struct BoardHal {
    /// Device tick source.
    pub clock: TickTimer,
    motors: [MotorPins; board::MOTOR_COUNT],
    pins: [OutPin; board::PIN_COUNT],
    /// First step burst above the limit (`MAX_STEPS_PER_TICK`; in a motor
    /// group image the limit of the grouping in force) since the last
    /// check: (motor, steps). Turned into a fault by the motion interrupt.
    overrun: Option<(u8, i32)>,
    /// Steps handed by fw-core this poll and not yet emitted, per motor
    /// (sign = direction); emitted by `flush_steps`.
    #[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
    pending: step::StepBuffer<{ board::MOTOR_COUNT }>,
    /// A burst motor group image (`cfg(burst_groups)`): the grouping in
    /// force (joined groups, inversion) and the limit of every grouping;
    /// each burst's counts are fanned out to the joined members
    /// (`kiseki_fw_support::burst_group`).
    #[cfg(burst_groups)]
    groups: kiseki_fw_support::burst_group::BurstGroups,
    /// Input levels (`Pins::read_input`): IDR reads of the link half's
    /// input slots.
    inputs: [Option<RawPin>; board::INPUT_COUNT],
    /// Heaters and PWM outputs, held inactive; owned here so nothing else can
    /// claim them.
    held: [OutPin; board::HELD_NAMES.len()],
    /// Per PWM output: counts per period of its hardware PWM timer, 0 for a
    /// software-PWM output (`board::hw_pwm_init!`).
    pwm_period: [u32; board::PWM_OUTPUT_COUNT],
    /// Motion tick (interrupt body) cost in device ticks: maximum since the
    /// last snapshot and running mean.
    tick_cost: kiseki_fw_support::tick_guard::CostStats,
    /// `tick-profile`: per-phase costs of the tick.
    #[cfg(feature = "tick-profile")]
    pub profile: Profile,
    /// The SysTick grid: expected device-tick time of the next motion tick
    /// entry, anchored once on the first trigger
    /// (`kiseki_fw_support::tick_grid`).
    #[cfg_attr(feature = "bench-lean", allow(dead_code))]
    tick_grid: kiseki_fw_support::tick_grid::TickGrid,
    /// The scheduled time of the motion tick being run (its place on the
    /// SysTick grid, [`Self::note_tick_entry`]; the entry time on a
    /// `bench-lean` image): `Clock::tick_time`, the time fw-core decides
    /// due samples against (ksk-dphk).
    tick_at: u32,
    /// Largest lateness of a motion tick's entry versus its expected time,
    /// in device ticks, since the last snapshot.
    tick_late_max: u32,
    /// Motion ticks lost since boot (merged triggers, wrapping).
    tick_lost: u32,
    /// Thread-mode site (`sites.rs`) marked at that entry.
    tick_late_site: u8,
    /// `bench-stream`: TIM2 at the end of the previous tick body
    /// ([`BoardHal::note_tick_end`]).
    #[cfg(feature = "bench-stream")]
    tick_prev_end: u32,
    /// `bench-stream`: largest part of an entry's lateness spent while
    /// the previous tick body still ran (the tick's own overrun), since the
    /// last snapshot. [`Self::tick_late_max`] is then the rest: what held
    /// the entry off after the previous body ended (masked sections,
    /// another exception), measured from max(expected, previous end).
    #[cfg(feature = "bench-stream")]
    tick_late_own: u32,
    /// `bench-stream`: burst counters (ksk-dphk, `stat::BURSTS`): this
    /// tick's `emit` calls, the motors that stepped in it (a bit each) and
    /// whether one stepped twice (a two-sample tick); the largest emit
    /// count per tick and the two-sample ticks since the last snapshot.
    #[cfg(feature = "bench-stream")]
    burst: BurstCount,
    /// TIM2 at the end of this tick's fast path (`TickPhase::Reports`).
    #[cfg_attr(feature = "bench-lean", allow(dead_code))]
    fast_end: u32,
    /// Fast-path cost (handler entry to the end of the urgent reports).
    fast_cost: kiseki_fw_support::tick_guard::CostStats,
    /// Housekeeping cost per `kiseki_fw_core::Chore` (end of the fast path
    /// to the end of the chore, board chore included).
    chore_cost: [kiseki_fw_support::tick_guard::CostStats; kiseki_fw_core::Chore::COUNT],
    /// Consecutive-overrun logic of the motion interrupt.
    overrun_mon: step::OverrunMonitor,
    /// Per ADC channel: sequence number of the last conversion taken.
    adc_seen: [u16; board::ADC_COUNT],
    /// precise-ring: the merger side (`precise_ring.rs`).
    #[cfg(step_precise_ring)]
    timed: crate::precise_ring::TimedOut,
    /// precise-dma: the motion tick's side of the playback
    /// (`precise_dma.rs`).
    #[cfg(step_precise_dma)]
    dma: crate::precise_dma::DmaOut,
}

/// The motion interrupt's statistics for thread mode ([`stat`] word
/// layout): requested by the link half, served by the interrupt
/// (`kiseki_fw_support::mailbox`), so reading them never stops it.
pub static STATS: kiseki_fw_support::mailbox::Mailbox<{ stat::WORDS }> =
    kiseki_fw_support::mailbox::Mailbox::new();

/// Word layout of [`STATS`].
pub mod stat {
    /// Whole tick: maximum, running mean.
    pub const TICK: usize = 0;
    /// Fast path: maximum, running mean.
    pub const FAST: usize = 2;
    /// Per chore: maxima (`Chore::COUNT` words), then running means.
    pub const CHORES: usize = 4;
    /// Largest entry lateness, the site marked at it, ticks lost (since
    /// boot), overrunning ticks while moving (since boot).
    pub const LATE: usize = CHORES + 2 * kiseki_fw_core::Chore::COUNT;
    /// Bench split (`motion.rs`): start max, start mean, plain max, plain
    /// mean, segment-start ticks.
    pub const SPLIT: usize = LATE + 4;
    /// `bench-stream`: largest entry lateness from the tick's own overrun
    /// (the previous body still running), see `BoardHal::note_tick_entry`.
    pub const LATE_OWN: usize = SPLIT + 5;
    /// Motor ticks still behind after the catch-up cap, since boot
    /// (fw-core's count, wrapping).
    pub const CATCH_UP: usize = LATE_OWN + 1;
    /// `bench-stream` with precise-ring: the merger's held, merged, lost
    /// (since boot) and high-water words (`precise_ring::TimedOut::stats`),
    /// then the fill cost since the last snapshot: minimum, median,
    /// maximum, ticks.
    pub const STEPS: usize = CATCH_UP + 1;
    #[cfg(all(step_precise_ring, feature = "bench-stream"))]
    pub const STEP_WORDS: usize = 8;
    /// `bench-stream` with precise-dma: the renderer's steps, moved,
    /// late, DIR changes, not placed, dropped and high-water, then gate
    /// trips, re-arms, desyncs (since boot), then the fill cost per tick
    /// with samples: maximum since the last snapshot, mean.
    #[cfg(all(step_precise_dma, feature = "bench-stream"))]
    pub const STEP_WORDS: usize = 12;
    #[cfg(not(all(step_precise, feature = "bench-stream")))]
    pub const STEP_WORDS: usize = 0;
    /// `bench-stream`: most `emit` calls in one tick and ticks with a
    /// motor stepping twice (two samples), since the last snapshot
    /// (ksk-dphk).
    pub const BURSTS: usize = STEPS + STEP_WORDS;
    #[cfg(feature = "bench-stream")]
    pub const BURST_WORDS: usize = 2;
    #[cfg(not(feature = "bench-stream"))]
    pub const BURST_WORDS: usize = 0;
    /// `tick-profile`: per phase maximum and mean.
    pub const PROFILE: usize = BURSTS + BURST_WORDS;
    #[cfg(feature = "tick-profile")]
    const PROFILE_WORDS: usize = 2 * crate::hal::PROFILE_PHASES;
    #[cfg(not(feature = "tick-profile"))]
    const PROFILE_WORDS: usize = 0;
    /// Words in all.
    pub const WORDS: usize = PROFILE + PROFILE_WORDS;
}

/// A snapshot of the motion interrupt's statistics (device ticks).
#[derive(Clone, Copy, Default)]
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub struct Stats {
    /// Whole tick (max since the previous snapshot, running mean).
    pub tick: (u32, u32),
    /// Fast path.
    pub fast: (u32, u32),
    /// Per chore.
    pub chores: [(u32, u32); kiseki_fw_core::Chore::COUNT],
    /// Largest entry lateness and the site marked at it (`bench-stream`:
    /// measured from the end of the previous body when that was later
    /// than the expected time; the rest is [`Stats::late_own`]).
    pub late: (u32, u8),
    /// `bench-stream`: largest entry lateness from the tick's own overrun.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub late_own: u32,
    /// Motion ticks lost since boot.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub lost: u32,
    /// Overrunning ticks while moving since boot.
    pub overruns: u32,
    /// Motor ticks still behind after the catch-up cap, since boot.
    pub catch_up: u32,
    /// The interrupt did not serve this request in time (tripped, locked
    /// out before start, not running): these are the last snapshot's
    /// values again, not live ones.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub stale: bool,
    /// Bench split words (`stat::SPLIT`).
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub split: [u32; 5],
    /// `bench-stream`: burst counters (`stat::BURSTS`): most emits in one
    /// tick, two-sample ticks.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub bursts: [u32; stat::BURST_WORDS],
    /// Timed step output words (`stat::STEPS`).
    #[cfg_attr(not(all(step_precise, feature = "bench-stream")), allow(dead_code))]
    pub steps: [u32; stat::STEP_WORDS],
    /// `tick-profile` phases.
    #[cfg(feature = "tick-profile")]
    pub profile: [(u32, u32); PROFILE_PHASES],
}

impl Stats {
    #[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
    fn from_words(w: &[u32; stat::WORDS]) -> Self {
        let g = |i: usize| w.get(i).copied().unwrap_or(0);
        let mut chores = [(0, 0); kiseki_fw_core::Chore::COUNT];
        for (i, c) in chores.iter_mut().enumerate() {
            *c = (
                g(stat::CHORES + i),
                g(stat::CHORES + kiseki_fw_core::Chore::COUNT + i),
            );
        }
        let mut split = [0; 5];
        for (i, x) in split.iter_mut().enumerate() {
            *x = g(stat::SPLIT + i);
        }
        let mut bursts = [0; stat::BURST_WORDS];
        for (i, x) in bursts.iter_mut().enumerate() {
            *x = g(stat::BURSTS + i);
        }
        let mut steps = [0; stat::STEP_WORDS];
        for (i, x) in steps.iter_mut().enumerate() {
            *x = g(stat::STEPS + i);
        }
        #[cfg(feature = "tick-profile")]
        let mut profile = [(0, 0); PROFILE_PHASES];
        #[cfg(feature = "tick-profile")]
        for (i, p) in profile.iter_mut().enumerate() {
            *p = (g(stat::PROFILE + 2 * i), g(stat::PROFILE + 2 * i + 1));
        }
        Self {
            tick: (g(stat::TICK), g(stat::TICK + 1)),
            fast: (g(stat::FAST), g(stat::FAST + 1)),
            chores,
            late: (g(stat::LATE), g(stat::LATE + 1) as u8),
            late_own: g(stat::LATE_OWN),
            lost: g(stat::LATE + 2),
            overruns: g(stat::LATE + 3),
            catch_up: g(stat::CATCH_UP),
            stale: false,
            split,
            bursts,
            steps,
            #[cfg(feature = "tick-profile")]
            profile,
        }
    }
}

/// Thread mode: a fresh snapshot of the motion interrupt's statistics
/// (its maxima restart with this one). Waits for the interrupt to serve
/// the request, at most four motion periods (a busy wait in thread mode:
/// nothing the interrupt needs is held); without an answer (the
/// interrupt tripped, locked out before start, or not running) the last
/// snapshot served is returned again, marked [`Stats::stale`].
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub fn take_stats() -> Stats {
    let g = STATS.request();
    let t0 = TickTimer::now_raw();
    while !STATS.answered(g)
        && TickTimer::now_raw().wrapping_sub(t0) < 4 * crate::motion::MOTION_TICK_TICKS
    {}
    let mut s = Stats::from_words(&STATS.read());
    s.stale = !STATS.answered(g);
    s
}

/// `bench-stream` statistics windows (the link half's).
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy, Default)]
struct BenchWindows {
    /// Window of the 10 s log (`status.rs`).
    log: Window,
    /// Window of `kiseki/system/timing` (reset by the host).
    host: Window,
    /// `status::MOTION_TICKS` when the host window started.
    host_ticks0: u32,
    /// Host window: the fast path of moving ticks by kind.
    split: MotionSplit,
    /// Timed step output: the host window's step statistics.
    #[cfg(step_precise_ring)]
    steps: StepWindow,
}

/// Precise-ring, host window: the counters at its start (the player's
/// and the merger's since boot), the placement cost merged
/// over the snapshots inside it (minimum, last median, maximum, ticks).
#[cfg(all(step_precise_ring, feature = "bench-stream"))]
#[derive(Clone, Copy, Default)]
struct StepWindow {
    play0: kiseki_fw_support::step_interval::PlayStats,
    fill0: [u32; 4],
    cost: [u32; 4],
}

/// Fast path of moving ticks, split by whether a segment started in the
/// tick (host window maxima, running means).
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy, Default)]
struct MotionSplit {
    start_max: u32,
    start_mean: u32,
    plain_max: u32,
    plain_mean: u32,
    start_ticks: u32,
}

/// Maxima of one statistics window (device ticks). The tick keeps
/// recording into its own take-and-reset maxima; [`BoardLink::fold`]
/// moves a snapshot of them into both windows, so the 10 s log and the
/// host's `kiseki/system/timing` each see every tick.
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy, Default)]
pub struct Window {
    pub tick: u32,
    pub fast: u32,
    pub chores: [u32; kiseki_fw_core::Chore::COUNT],
    pub late: u32,
    pub late_site: u8,
    /// Entry lateness from the tick's own overrun (no site).
    pub late_own: u32,
    pub handle: u32,
    pub holds: [u32; crate::sites::SITES],
    pub seg_hold: u32,
    pub seg_work: u32,
    /// Most `emit` calls in one motion tick (ksk-dphk).
    pub emits_max: u32,
    /// Motion ticks with a motor stepping twice (two samples).
    pub doubles: u32,
}

/// `bench-stream`: the burst counters of [`BoardHal`] (ksk-dphk).
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy)]
struct BurstCount {
    emits: u8,
    seen: u32,
    double: bool,
    emits_max: u32,
    doubles: u32,
}

#[cfg(feature = "bench-stream")]
impl Window {
    fn merge(&mut self, o: &Window) {
        self.tick = self.tick.max(o.tick);
        self.fast = self.fast.max(o.fast);
        for (a, b) in self.chores.iter_mut().zip(o.chores) {
            *a = (*a).max(b);
        }
        if o.late > self.late {
            self.late = o.late;
            self.late_site = o.late_site;
        }
        self.late_own = self.late_own.max(o.late_own);
        self.handle = self.handle.max(o.handle);
        for (a, b) in self.holds.iter_mut().zip(o.holds) {
            *a = (*a).max(b);
        }
        self.seg_hold = self.seg_hold.max(o.seg_hold);
        self.seg_work = self.seg_work.max(o.seg_work);
        self.emits_max = self.emits_max.max(o.emits_max);
        self.doubles = self.doubles.wrapping_add(o.doubles);
    }
}

const _: () = {
    assert!(kiseki_fw_core::Chore::COUNT == kiseki_proto::TIMING_CHORES);
    assert!(crate::sites::SITES == kiseki_proto::TIMING_SITES);
};

impl BoardHal {
    /// Assemble from the generated pin tables (`inputs`: the link half's
    /// slots, read here by IDR).
    pub fn new(
        clock: TickTimer,
        motors: [MotorPins; board::MOTOR_COUNT],
        pins: [OutPin; board::PIN_COUNT],
        inputs: &[InputSlot; board::INPUT_COUNT],
        held: [OutPin; board::HELD_NAMES.len()],
        pwm_period: [u32; board::PWM_OUTPUT_COUNT],
    ) -> Self {
        #[cfg(step_mirror)]
        mirror_init();
        Self {
            clock,
            motors,
            pins,
            overrun: None,
            pending: step::StepBuffer::new(),
            #[cfg(burst_groups)]
            groups: kiseki_fw_support::burst_group::BurstGroups::new(
                board::MOTOR_GROUPS,
                board::BURST_GROUP_LIMITS,
            ),
            tick_cost: kiseki_fw_support::tick_guard::CostStats::new(),
            #[cfg(feature = "tick-profile")]
            profile: Profile::new(),
            tick_grid: kiseki_fw_support::tick_grid::TickGrid::new(),
            tick_at: 0,
            tick_late_max: 0,
            tick_lost: 0,
            tick_late_site: 0,
            #[cfg(feature = "bench-stream")]
            tick_prev_end: 0,
            #[cfg(feature = "bench-stream")]
            tick_late_own: 0,
            #[cfg(feature = "bench-stream")]
            burst: BurstCount {
                emits: 0,
                seen: 0,
                double: false,
                emits_max: 0,
                doubles: 0,
            },
            fast_end: 0,
            fast_cost: kiseki_fw_support::tick_guard::CostStats::new(),
            chore_cost: [kiseki_fw_support::tick_guard::CostStats::new();
                kiseki_fw_core::Chore::COUNT],
            overrun_mon: step::OverrunMonitor::new(),
            inputs: inputs.each_ref().map(InputSlot::raw),
            held,
            pwm_period,
            adc_seen: [0; board::ADC_COUNT],
            #[cfg(step_precise_ring)]
            timed: crate::precise_ring::TimedOut::new(),
            #[cfg(step_precise_dma)]
            dma: crate::precise_dma::DmaOut::new(),
        }
    }

    /// precise-dma, at the start of the motion tick (before fw-core's fast
    /// path): the gate and ring checks, the clearing
    /// (`DmaOut::begin`); `Some((code, detail))`: latch that lock-out.
    #[cfg(step_precise_dma)]
    #[inline(always)]
    pub fn dma_begin(
        &mut self,
        streaming: bool,
        locked: bool,
    ) -> Option<(kiseki_proto::FaultCode, u32)> {
        self.dma.begin(streaming, locked)
    }

    /// precise-dma, after the fast path: steps newly not placed.
    #[cfg(step_precise_dma)]
    #[inline(always)]
    pub fn dma_tick_end(&mut self) -> Option<u32> {
        self.dma.tick_end()
    }

    /// precise-dma, the last thing in the motion tick: the gate's
    /// retrigger.
    #[cfg(step_precise_dma)]
    #[inline(always)]
    pub fn dma_retrigger(&mut self) {
        self.dma.retrigger();
    }

    /// Timed step output, every motion tick after the fast path: held
    /// entries out and the pend owed (precise-ring: the merge into the
    /// ring and the compare owed; `TimedOut::tick_end`); `Some(lost)` when
    /// steps were lost.
    #[cfg(step_precise_ring)]
    #[inline(always)]
    pub fn timed_tick_end(&mut self) -> Option<u32> {
        self.timed.tick_end()
    }

    /// The heater pins for the link half's forced-off writes.
    pub fn heater_pins(&self) -> [Option<RawPin>; board::HEATER_COUNT] {
        core::array::from_fn(|i| self.held.get(i).and_then(OutPin::raw))
    }

    /// Serve a snapshot request ([`STATS`]): the words of [`stat`] from
    /// this half's statistics, maxima reset (means kept). Motion
    /// interrupt only.
    pub fn fill_stats(&mut self, w: &mut [u32; stat::WORDS]) {
        let mut put = |i: usize, v: u32| {
            if let Some(x) = w.get_mut(i) {
                *x = v;
            }
        };
        put(stat::TICK, self.tick_cost.take_max());
        put(stat::TICK + 1, self.tick_cost.mean());
        put(stat::FAST, self.fast_cost.take_max());
        put(stat::FAST + 1, self.fast_cost.mean());
        for (i, c) in self.chore_cost.iter_mut().enumerate() {
            put(stat::CHORES + i, c.take_max());
            put(stat::CHORES + kiseki_fw_core::Chore::COUNT + i, c.mean());
        }
        put(stat::LATE, core::mem::take(&mut self.tick_late_max));
        put(
            stat::LATE + 1,
            u32::from(core::mem::take(&mut self.tick_late_site)),
        );
        put(stat::LATE + 2, self.tick_lost);
        put(stat::LATE + 3, self.overrun_mon.singles);
        #[cfg(feature = "bench-stream")]
        put(stat::LATE_OWN, core::mem::take(&mut self.tick_late_own));
        #[cfg(feature = "bench-stream")]
        {
            put(stat::BURSTS, core::mem::take(&mut self.burst.emits_max));
            put(stat::BURSTS + 1, core::mem::take(&mut self.burst.doubles));
        }
        #[cfg(all(step_precise_ring, feature = "bench-stream"))]
        {
            let f = self.timed.stats();
            let c = self.timed.take_cost();
            let q = &f.queue_max;
            let qw = u32::from_le_bytes([
                q.first().copied().unwrap_or(0),
                q.get(1).copied().unwrap_or(0),
                q.get(2).copied().unwrap_or(0),
                q.get(3).copied().unwrap_or(0),
            ]);
            for (i, v) in [f.held, f.merged, f.lost, qw]
                .into_iter()
                .chain(c)
                .enumerate()
            {
                put(stat::STEPS + i, v);
            }
        }
        #[cfg(all(step_precise_dma, feature = "bench-stream"))]
        {
            let r = self.dma.ring_stats();
            let d = self.dma.stats;
            let w = [
                r.steps,
                r.moved,
                r.late,
                r.dir_changes,
                self.dma.lost(),
                r.dropped,
                r.ahead_max,
                d.gate_trips,
                d.rearms,
                d.desyncs,
                self.dma.fill.take_max(),
                self.dma.fill.mean(),
            ];
            for (i, v) in w.into_iter().enumerate() {
                put(stat::STEPS + i, v);
            }
        }
        #[cfg(feature = "tick-profile")]
        for (i, p) in self.profile.phases.iter_mut().enumerate() {
            put(stat::PROFILE + 2 * i, p.take_max());
            put(stat::PROFILE + 2 * i + 1, p.mean());
        }
    }

    /// Emit every buffered step (`kiseki_fw_support::step::emit`: DIR of
    /// each motor whose direction changes, one setup time, then parallel
    /// step slots over the board's STEP ports). A motor whose buffer is
    /// empty is untouched.
    #[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
    fn emit_pending(&mut self, mut pending: [i32; board::MOTOR_COUNT]) {
        #[cfg(feature = "bench-stream")]
        {
            self.burst.emits = self.burst.emits.saturating_add(1);
        }
        let mut pins = [StepPin {
            port: 0,
            pin: 0,
            active_low: false,
        }; board::MOTOR_COUNT];
        let mut forward = [None; board::MOTOR_COUNT];
        for ((m, p), f) in self
            .motors
            .iter()
            .zip(pins.iter_mut())
            .zip(forward.iter_mut())
        {
            *p = m.step_pin;
            *f = m.forward;
        }
        // A burst motor group image: every joined member gets its
        // leader's count (negated when inverted relative to it); its STEP
        // bit and its own DIR then follow in `emit` as for any motor.
        #[cfg(burst_groups)]
        self.groups.fan_out(&mut pending);
        // An inert slot's `step_pin` is a placeholder (port 0, pin 0):
        // never let a count reach `emit` for it, whatever happens above.
        for (m, p) in self.motors.iter().zip(pending.iter_mut()) {
            if !m.available {
                *p = 0;
            }
        }
        let mut io = Io {
            clock: &self.clock,
            ports: STEP_GPIO,
            motors: &mut self.motors,
        };
        step::emit::<{ board::MOTOR_COUNT }, { board::STEP_PORTS.len() }, _>(
            &mut io,
            &pins,
            &mut pending,
            &mut forward,
            TIMING,
        );
        for (m, f) in self.motors.iter_mut().zip(forward) {
            m.forward = f;
        }
    }

    /// Safe state before a reset: every driver released, STEP idle, every
    /// exposed output pin inactive, heaters and PWM outputs inactive (the status
    /// LED is the link half's: [`force_status_led_off`]).
    pub fn all_off(&mut self) {
        #[cfg(step_precise_ring)]
        crate::precise_ring::stop();
        #[cfg(step_precise_dma)]
        crate::precise_dma::stop();
        for m in &mut self.motors {
            m.enable.set(false);
            m.enabled = false;
            if let Some(p) = &mut m.step {
                p.set(false);
            }
        }
        for p in &mut self.pins {
            p.set(false);
        }
        for h in &mut self.held {
            h.set(false);
        }
        board::hw_pwm_safe();
    }

    /// Record one motion tick's cost.
    pub fn note_tick_cost(&mut self, ticks: u32) {
        self.tick_cost.note(ticks);
    }

    /// Record a motion tick's entry time (`start`, the interrupt's first
    /// statement, device ticks): its lateness versus the expected time
    /// (previous expected + one period), on the SysTick grid anchored once
    /// at the first trigger (`kiseki_fw_support::tick_grid`, read from the
    /// SysTick counter; ksk-dphk fix round: entry jitter never moves the
    /// grid, so the scheduled time `tick_at` advances by exactly one period
    /// per tick that loses no trigger). An entry a whole period or more late answers several
    /// triggers at once (SysTick keeps one pending bit): the later ones
    /// are counted as lost and the expectation moves past them, so the
    /// next entries are measured against the trigger they answer (before,
    /// the baseline never recovered and the maximum grew by a period per
    /// lost tick: hardware 2026-11-29 showed 1.3 M device ticks). The
    /// maximum is the longest single delay: from the oldest trigger
    /// pending to the entry. Wrapping arithmetic; the timers share the
    /// core clock.
    /// `site`: the thread-mode site marked at entry, kept with the maximum.
    ///
    /// `bench-stream`: the lateness is split at the end of the previous
    /// body ([`Self::note_tick_end`]). The part before it is the tick's
    /// own overrun (the trigger came while the previous body still ran;
    /// the entry tail-chains): kept apart as `late_own`, no site. The
    /// part after it is what held the entry off once the core was free
    /// (an interrupt-masked section in thread mode, or another exception):
    /// the maximum with its site. Without the feature (normal image, no
    /// extra tick cost) the maximum is the whole lateness.
    #[cfg_attr(feature = "bench-lean", allow(dead_code))]
    pub fn note_tick_entry(&mut self, start: u32, period: u32, site: u8) {
        // The grid (`kiseki_fw_support::tick_grid`): anchored once on the
        // SysTick trigger, never moved by entry jitter.
        let p = self.tick_grid.place(start, period, || {
            let (now, cur) = (
                TickTimer::now_raw(),
                cortex_m::peripheral::SYST::get_current(),
            );
            kiseki_fw_support::tick_grid::systick_trigger(
                now,
                crate::motion::systick_reload(),
                cur,
                crate::motion::sysclk_hz() / TICK_HZ,
            )
        });
        if p.late > 0 {
            #[cfg_attr(not(feature = "bench-stream"), allow(unused_mut))]
            let mut l = p.late;
            #[cfg(feature = "bench-stream")]
            {
                // The previous body ended this far after the expected
                // time (signed; at most the whole lateness).
                let expected = p.at.wrapping_sub(p.lost.wrapping_mul(period));
                let own = self.tick_prev_end.wrapping_sub(expected) as i32;
                if own > 0 {
                    let own = (own as u32).min(l);
                    self.tick_late_own = self.tick_late_own.max(own);
                    l -= own;
                }
            }
            if l > self.tick_late_max {
                self.tick_late_max = l;
                self.tick_late_site = site;
            }
        }
        if p.lost > 0 {
            self.tick_lost = self.tick_lost.wrapping_add(p.lost);
        }
        self.tick_at = p.at;
    }

    /// The scheduled time of this motion tick (see `tick_at`): set from the
    /// entry `start` before [`Self::note_tick_entry`] places it on the grid.
    #[inline(always)]
    pub fn set_tick_entry(&mut self, start: u32) {
        self.tick_at = start;
        // `bench-stream`: the previous tick's burst counters.
        #[cfg(feature = "bench-stream")]
        {
            let b = &mut self.burst;
            b.emits_max = b.emits_max.max(u32::from(b.emits));
            if b.double {
                b.doubles = b.doubles.wrapping_add(1);
            }
            (b.emits, b.seen, b.double) = (0, 0, false);
        }
    }

    /// `bench-stream`: the tick body ended at TIM2 `end` (the base of the
    /// next entry's lateness split, [`Self::note_tick_entry`]).
    #[cfg(feature = "bench-stream")]
    pub fn note_tick_end(&mut self, end: u32) {
        self.tick_prev_end = end;
    }

    /// Record this tick's split: fast path from `start` to the fast-path
    /// mark, chore `chore` from there to `chore_end`.
    /// Returns the fast-path cost.
    #[cfg_attr(feature = "bench-lean", allow(dead_code))]
    pub fn note_split(&mut self, start: u32, chore: kiseki_fw_core::Chore, chore_end: u32) -> u32 {
        let fast = self.fast_end.wrapping_sub(start);
        self.fast_cost.note(fast);
        if let Some(c) = self.chore_cost.get_mut(chore.index()) {
            c.note(chore_end.wrapping_sub(self.fast_end));
        }
        fast
    }

    /// Record one tick's cost; true when the overrun fault must be raised
    /// (`step::OVERRUN_FAULT_TICKS` overruns in a row while moving).
    pub fn note_overrun(&mut self, cost: u32, period: u32, moving: bool) -> bool {
        self.overrun_mon.tick(cost, period, moving)
    }

    /// Take the recorded step overrun, if any.
    pub fn take_overrun(&mut self) -> Option<(u8, i32)> {
        self.overrun.take()
    }
}

/// Status LED off with a direct BSRR write (bootloader entry).
pub fn force_status_led_off() {
    #[cfg(status_led)]
    {
        let (port, n, high) = board::STATUS_LED_ON;
        write_level(port, n, !high);
    }
}

/// Core clock cycles of at least `ns`, for a busy wait.
#[cfg(any(load_cell, accel_spi_gpio))]
pub const fn cycles(ns: u32) -> u32 {
    let c = (ns as u64 * crate::chip::SYSCLK_HZ as u64).div_ceil(1_000_000_000);
    if c == 0 { 1 } else { c as u32 }
}

/// The accelerometer stream state's storage, taken once at start-up
/// (`BoardLink::new`; a second take panics like any `StaticCell` reuse,
/// which cannot happen after init).
#[cfg(accelerometer)]
static ACCEL_PORT: static_cell::StaticCell<kiseki_fw_core::AccelPort> =
    static_cell::StaticCell::new();

/// Thread mode's half of the board (`motion.rs`, under the link lock).
pub struct BoardLink {
    /// Status LED (firmware-owned, `status.rs`); `None`: the board has none.
    status: Option<OutPin>,
    /// Input table (`Pins::configure_input`; the motion half reads the
    /// same pins by IDR).
    inputs: [InputSlot; board::INPUT_COUNT],
    /// Heater pins, forced off here by BSRR writes (link loss, a fault
    /// raised by L) while the motion half owns them.
    heaters: [Option<RawPin>; board::HEATER_COUNT],
    /// `output`s kept hi-Z.
    _hiz: [InPin; board::HIZ_NAMES.len()],
    /// The MCU's 96-bit unique id.
    uid: [u8; 12],
    /// Longest `LinkCtx::handle` of the CAN receive task (device ticks),
    /// since the last take.
    handle_hold_max: u32,
    /// The addressable LED chain's driver (`neopixel.rs`); `None`: the
    /// timer clock cannot make the waveform.
    /// Its RAM (two frame buffers and the waveform) exists only in an
    /// image with the LED code (`cfg(neopixel)`), in a static (not in
    /// this struct, which the main task's future would carry too).
    #[cfg(neopixel)]
    leds: &'static mut kiseki_fw_core::LedPort<crate::neopixel::Driver>,
    /// The accelerometer stream state (`accel.rs`), in a static like
    /// the LED port's; only in an image with the accelerometer.
    #[cfg(accelerometer)]
    accel: &'static mut kiseki_fw_core::AccelPort,
    /// The last snapshot of the motion interrupt's statistics (means).
    #[cfg(feature = "bench-stream")]
    last: Stats,
    #[cfg(feature = "bench-stream")]
    windows: BenchWindows,
}

impl BoardLink {
    /// Assemble (`heaters`: [`BoardHal::heater_pins`]).
    pub fn new(
        status: Option<OutPin>,
        inputs: [InputSlot; board::INPUT_COUNT],
        heaters: [Option<RawPin>; board::HEATER_COUNT],
        hiz: [InPin; board::HIZ_NAMES.len()],
    ) -> Self {
        Self {
            status,
            inputs,
            heaters,
            _hiz: hiz,
            uid: embassy_stm32::uid::uid(),
            handle_hold_max: 0,
            #[cfg(neopixel)]
            leds: crate::neopixel::port(),
            #[cfg(accelerometer)]
            accel: ACCEL_PORT.init_with(kiseki_fw_core::AccelPort::new),
            #[cfg(feature = "bench-stream")]
            last: Stats::default(),
            #[cfg(feature = "bench-stream")]
            windows: BenchWindows::default(),
        }
    }

    /// Install the LED chain's driver (`board::neopixel_init!`).
    #[cfg(neopixel)]
    pub fn set_leds(&mut self, chain: Option<crate::neopixel::Chain>) {
        self.leds.drv_mut().0 = chain;
    }

    /// Drive the status LED (lit = `true`).
    pub fn set_status(&mut self, on: bool) {
        if let Some(s) = &mut self.status {
            s.set(on);
        }
    }

    /// Record how long `LinkCtx::handle` took (CAN receive task).
    #[cfg_attr(not(link_can), allow(dead_code))]
    pub fn note_handle_hold(&mut self, ticks: u32) {
        self.handle_hold_max = self.handle_hold_max.max(ticks);
    }

    /// Take (and reset) the longest `LinkCtx::handle` (CAN).
    #[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
    pub fn take_handle_hold(&mut self) -> u32 {
        core::mem::take(&mut self.handle_hold_max)
    }

    /// Move a fresh snapshot (and the thread-mode maxima) into both
    /// windows.
    #[cfg(feature = "bench-stream")]
    fn fold(&mut self) {
        let s = take_stats();
        self.last = s;
        let mut w = Window {
            tick: s.tick.0,
            fast: s.fast.0,
            late: s.late.0,
            late_site: s.late.1,
            late_own: s.late_own,
            handle: self.take_handle_hold(),
            emits_max: s.bursts.first().copied().unwrap_or(0),
            doubles: s.bursts.get(1).copied().unwrap_or(0),
            holds: crate::sites::take_holds(),
            ..Window::default()
        };
        (w.seg_hold, w.seg_work) = crate::sites::take_segment();
        for (o, c) in w.chores.iter_mut().zip(s.chores) {
            *o = c.0;
        }
        let b = &mut self.windows;
        b.log.merge(&w);
        b.host.merge(&w);
        #[cfg(step_precise_ring)]
        {
            let w = &mut b.steps.cost;
            let [mn, med, mx, n] = [s.steps[4], s.steps[5], s.steps[6], s.steps[7]];
            if n > 0 {
                w[0] = if w[3] == 0 { mn } else { w[0].min(mn) };
                w[1] = med;
                w[2] = w[2].max(mx);
                w[3] = w[3].wrapping_add(n);
            }
        }
        let t = &mut b.split;
        let [start_max, start_mean, plain_max, plain_mean, start_ticks] = s.split;
        t.start_max = t.start_max.max(start_max);
        t.plain_max = t.plain_max.max(plain_max);
        t.start_mean = start_mean;
        t.plain_mean = plain_mean;
        t.start_ticks = t.start_ticks.wrapping_add(start_ticks);
    }

    /// The 10 s log's window since its last take (and reset), with the
    /// snapshot it ends with (means, counters).
    #[cfg(feature = "bench-stream")]
    #[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
    pub fn take_log_window(&mut self) -> (Window, Stats) {
        self.fold();
        (core::mem::take(&mut self.windows.log), self.last)
    }
}

/// The GPIO blocks of the build's STEP ports (`board::STEP_PORTS`).
#[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
const STEP_GPIO: [embassy_stm32::pac::gpio::Gpio; board::STEP_PORTS.len()] = {
    let mut g = [embassy_stm32::pac::GPIOA; board::STEP_PORTS.len()];
    let mut i = 0;
    while i < g.len() {
        g[i] = match crate::chip::gpio_block(board::STEP_PORTS[i]) {
            Some(b) => b,
            None => panic!("STEP port not handled by this chip family"),
        };
        i += 1;
    }
    g
};

/// The step output's view of the board for `step::emit`.
#[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built
struct Io<'a> {
    clock: &'a TickTimer,
    ports: [embassy_stm32::pac::gpio::Gpio; board::STEP_PORTS.len()],
    motors: &'a mut [MotorPins; board::MOTOR_COUNT],
}

impl StepIo for Io<'_> {
    #[inline(always)]
    fn now(&self) -> u32 {
        self.clock.now()
    }
    /// The F103's waits inside a burst read TIM2 alone, the tick's low 16
    /// bits (one APB1 load; the whole tick is three and a retry rule):
    /// TIM2's reload, so that the reading is the tick modulo 2^16.
    #[cfg(chip_family = "f1")]
    const SHORT_MASK: u32 = TickTimer::LOW_ARR as u32;
    #[cfg(chip_family = "f1")]
    #[inline(always)]
    fn now_short(&self) -> u32 {
        TickTimer::now_low()
    }
    /// The F103's several-port loop stores every STEP port by constant
    /// index: no port list and no per-edge load of a port's GPIO base from
    /// the table in flash. A zero word stored to BSRR changes no pin
    /// (RM0008 Rev 21, section 9.2.5, p. 173).
    #[cfg(chip_family = "f1")]
    const EVERY_PORT: bool = true;
    #[inline(always)]
    fn write_port(&mut self, index: usize, word: u32) {
        // The const table, not `self.ports`: a constant index is a
        // constant address.
        if let Some(g) = STEP_GPIO.get(index) {
            g.bsrr()
                .write_value(embassy_stm32::pac::gpio::regs::Bsrr(word));
        }
    }
    #[inline(always)]
    fn settle(&mut self, index: usize) {
        if let Some(g) = self.ports.get(index) {
            crate::chip::settle_gpio(*g);
        }
    }
    #[inline(always)]
    fn set_dir(&mut self, motor: usize, forward: bool) {
        if let Some(m) = self.motors.get_mut(motor)
            && let Some(d) = &mut m.dir
        {
            #[cfg(all(step_mirror, not(step_precise)))]
            if dir_with_mirror(motor, d, forward) {
                return;
            }
            d.set(forward);
        }
    }
    /// The STEP mirrors of port `index`, added once per run of slots
    /// (`step::pulse_run`), not per store.
    #[cfg(all(step_mirror, not(step_precise)))]
    const PORT_WORD: bool = true;
    #[cfg(all(step_mirror, not(step_precise)))]
    #[inline(always)]
    fn port_word(&self, index: usize, word: u32) -> u32 {
        mirror_word(index, word)
    }
}

impl Clock for BoardHal {
    fn now(&self) -> Tick {
        self.clock.now()
    }

    /// One line per expiry, from the motion interrupt (once per arming;
    /// the motors have stopped): what the motion core saw of the arming
    /// and the link's receive counters, as `kiseki/link/stats` reports
    /// them (the receive gap is not taken).
    #[cold]
    fn keepalive_lost(&mut self, k: &kiseki_fw_core::KeepaliveLost) {
        let c = crate::sites::link_counters(false);
        defmt::warn!(
            "keepalive lost: group {} seq {}: {} alives taken, last at tick {}, deadline {}, expired at {} ({} ticks after the last); link: line errors overrun {} framing {} noise {} parity {}, ring overruns {}, frames dropped {}, longest receive gap {} ticks",
            k.group.group,
            k.group.seq,
            k.alives,
            k.last_alive,
            k.deadline,
            k.expired,
            k.expired.wrapping_sub(k.last_alive),
            c.line_overrun,
            c.line_framing,
            c.line_noise,
            c.line_parity,
            c.rx_overruns,
            c.frames_dropped,
            c.rx_gap_max
        );
        // The UART receive task's wait in progress at the expiry and its
        // longest completed one (the UART link only: its receive task is
        // the one that marks its waits).
        #[cfg(link_uart)]
        {
            let at = crate::sites::RX_AT.load(core::sync::atomic::Ordering::Acquire);
            let start = crate::sites::RX_AT_START.load(core::sync::atomic::Ordering::Relaxed);
            let key = crate::sites::RX_AT_KEY.load(core::sync::atomic::Ordering::Relaxed);
            let [max, site, mkey] = &crate::sites::RX_STALL_MAX;
            defmt::warn!(
                "keepalive lost: receive task now {=str} since tick {} ({} ticks before the expiry), frame key {=u32:#x} (0x100: none); longest completed wait {} ticks at {=str}, key {=u32:#x}",
                crate::sites::rx_at_name(at),
                start,
                k.expired.wrapping_sub(start),
                key,
                max.load(core::sync::atomic::Ordering::Relaxed),
                crate::sites::rx_at_name(site.load(core::sync::atomic::Ordering::Relaxed)),
                mkey.load(core::sync::atomic::Ordering::Relaxed)
            );
        }
    }

    #[inline(always)]
    fn tick_time(&self) -> Tick {
        self.tick_at
    }

    /// Always: the end of the fast path for the split statistics;
    /// `tick-profile`: every phase.
    #[inline]
    fn mark(&mut self, phase: kiseki_fw_core::TickPhase) {
        #[cfg(feature = "tick-profile")]
        {
            let now = self.clock.now();
            self.profile.mark(1 + phase.index(), now);
        }
        #[cfg(not(feature = "bench-lean"))]
        if phase == kiseki_fw_core::TickPhase::Reports {
            self.fast_end = self.clock.now();
        }
        #[cfg(feature = "bench-lean")]
        let _ = phase;
    }
}

/// `tick-profile` phases: entry (liveness note, tripped check, lock
/// entry), fw-core's [`kiseki_fw_core::TickPhase`]s (the last is the
/// chore of the tick; per-chore costs are in the always-on split
/// statistics), then the wrapper's board chore and statistics.
#[cfg(feature = "tick-profile")]
pub const PROFILE_PHASES: usize = kiseki_fw_core::TickPhase::COUNT + 2;

/// Names of the [`PROFILE_PHASES`], for the log.
#[cfg(feature = "tick-profile")]
pub const PROFILE_NAMES: [&str; PROFILE_PHASES] = [
    "entry", "m-intake", "pins", "motion", "groups", "h-intake", "reports", "chore", "stats",
];

/// Per-phase cost of the motion tick (device ticks, 125 ns), from TIM2.
#[cfg(feature = "tick-profile")]
pub struct Profile {
    last: u32,
    /// Per phase: maximum since the last take and running mean.
    pub phases: [kiseki_fw_support::tick_guard::CostStats; PROFILE_PHASES],
}

#[cfg(feature = "tick-profile")]
impl Profile {
    const fn new() -> Self {
        Self {
            last: 0,
            phases: [kiseki_fw_support::tick_guard::CostStats::new(); PROFILE_PHASES],
        }
    }

    /// The tick started at `start`; the entry phase ends now.
    pub fn begin(&mut self, start: u32, now: u32) {
        self.last = start;
        self.mark(0, now);
    }

    /// Phase `i` ended at `now`.
    pub fn mark(&mut self, i: usize, now: u32) {
        let d = now.wrapping_sub(self.last);
        self.last = now;
        if let Some(p) = self.phases.get_mut(i) {
            p.note(d);
        }
    }
}

impl Pins for BoardHal {
    fn pin_count(&self) -> u8 {
        board::PIN_COUNT as u8
    }

    fn toggle(&mut self, pin: u8) {
        if let Some(p) = self.pins.get_mut(usize::from(pin)) {
            p.toggle();
        }
    }

    fn input_count(&self) -> u8 {
        board::INPUT_COUNT as u8
    }

    /// Electrical level (one IDR read); the host's trigger condition holds
    /// the active level. Configuration is the link half's.
    fn read_input(&mut self, input: u8) -> bool {
        self.inputs
            .get(usize::from(input))
            .is_some_and(|p| p.is_some_and(|p| p.is_high()))
    }
}

impl StepOutput for BoardHal {
    /// A motor group image (`motor-groups`, `cfg(motor_groups)`):
    /// fw-core's group code is compiled in; without it compiled out.
    #[cfg(motor_groups)]
    const MOTOR_GROUPS: bool = true;

    /// The image's group table (`board::MOTOR_GROUPS`, checked at build
    /// time: disjoint, driven, leader the lowest bit).
    #[cfg(motor_groups)]
    fn motor_groups(&self) -> [u8; kiseki_proto::MAX_MOTOR_GROUPS] {
        board::MOTOR_GROUPS
    }

    /// Join or split in the precise-ring output's group merger (the
    /// motion core's intake, this context, every motor idle;
    /// `precise_ring::TimedOut::switch`).
    #[cfg(all(motor_groups, step_precise_ring))]
    fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        self.timed.switch(group, join)
    }

    /// The limit with the groups of `joined` joined (the merger's table,
    /// the build-time `precise_ring::GROUP_LIMITS`).
    #[cfg(all(motor_groups, step_precise_ring))]
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        self.timed.grouping_limit(joined)
    }

    /// Join or split in the burst output (the motion core's intake, this
    /// context, every motor idle): two bytes of `BurstGroups`. Refused
    /// `Busy` with anything buffered (never between ticks: every poll
    /// that steps flushes).
    #[cfg(burst_groups)]
    fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        let idle = self.pending == step::StepBuffer::new();
        self.groups.switch(group, join, idle).map(|_| ())
    }

    /// The limit with the groups of `joined` joined (the build-time
    /// `board::BURST_GROUP_LIMITS`).
    #[cfg(burst_groups)]
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        Some(self.groups.grouping_limit(joined))
    }

    /// Join or split in the precise-dma output (the motion core's intake,
    /// this context, every motor idle; `precise_dma::DmaOut::switch`).
    #[cfg(dma_groups)]
    fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        self.dma.switch(group, join)
    }

    /// The limit with the groups of `joined` joined (the build-time
    /// `precise_dma::GROUP_LIMITS`).
    #[cfg(dma_groups)]
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        Some(self.dma.grouping_limit(joined))
    }

    /// `bench-stream`: the ENABLE pin keeps the inactive level it was
    /// given at boot (`safe_outputs_early`, `MotorPins::new`); nothing here
    /// writes it, whatever the host asked. The only other writers drive
    /// it inactive (`all_off`, `force_safe_levels`).
    #[cfg(feature = "bench-stream")]
    fn set_enabled(&mut self, _motor: u8, _on: bool) {}

    /// Energise or release a motor's driver (ENABLE pin).
    #[cfg(not(feature = "bench-stream"))]
    fn set_enabled(&mut self, motor: u8, on: bool) {
        if let Some(m) = self.motors.get_mut(usize::from(motor))
            && m.available
            && m.enabled != on
        {
            m.enable.set(on);
            m.enabled = on;
        }
    }

    fn motor_available(&self, motor: u8) -> bool {
        motor_available(motor)
    }

    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        driver(motor)
    }

    /// Buffer the sample's steps for `flush_steps`. A sample above the
    /// limit is still emitted in full and recorded as an overrun. A second
    /// sample for a motor before the flush (fw-core catching up after a
    /// late tick) joins the buffered count when its direction is the same
    /// (`step::StepBuffer::push`, the logic its tests run); in the other
    /// direction it goes to a second burst emitted after the first, so a
    /// catch-up tick is at most two `emit` calls (ksk-dphk) and samples
    /// stay in order per motor.
    fn step(&mut self, motor: u8, steps: i32) {
        // fw-core never streams an unavailable motor; this keeps the inert
        // slot's (unconfigured) STEP/DIR out of `emit` regardless.
        if steps == 0 || !self.motor_available(motor) {
            return;
        }
        #[cfg(not(burst_groups))]
        if steps.unsigned_abs() > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        // A burst motor group image: the limit of the grouping in force
        // (a joined group's leader carries every member's steps).
        #[cfg(burst_groups)]
        if steps.unsigned_abs() > u32::from(self.groups.limit()) && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        #[cfg(feature = "bench-stream")]
        {
            let bit = 1u32.checked_shl(u32::from(motor)).unwrap_or(0);
            self.burst.double |= self.burst.seen & bit != 0;
            self.burst.seen |= bit;
        }
        #[cfg(not(step_precise_dma))]
        if let Some(old) = self.pending.push(usize::from(motor), steps) {
            self.emit_pending(old);
        }
        // precise-dma: fw-core hands every sample to `step_timed` (the
        // lead is non-zero) and the burst path, which would write DIR
        // pins the rings own, is not built: a call here cannot reach the
        // pins, so its steps count as not placed (`StepRingOverflow`).
        #[cfg(step_precise_dma)]
        self.dma.not_placed(steps.unsigned_abs());
    }

    #[cfg(not(step_precise))]
    fn flush_steps(&mut self) {
        // Nothing buffered (every idle tick): no table copies, no `emit`.
        // At most two bursts: every motor's first sample, then the second
        // samples that reverse (`StepBuffer`, ksk-dphk).
        while let Some(p) = self.pending.take() {
            self.emit_pending(p);
        }
    }

    /// Timed step output: fw-core evaluates every sample two motion ticks
    /// ahead (`precise_ring::LEAD`).
    #[cfg(step_precise_ring)]
    #[inline(always)]
    fn step_lead(&self) -> u32 {
        crate::precise_ring::LEAD
    }

    /// Timed step output: the sample's entry into its motor's queue
    /// (precise-ring: staged for the merge at the tick's end). A sample
    /// above the limit is still queued in full and recorded as an overrun
    /// (as the burst output).
    #[cfg(step_precise_ring)]
    #[inline(always)]
    fn step_timed(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        if steps == 0 || !motor_available(motor) {
            return;
        }
        #[cfg(not(motor_groups))]
        if steps.unsigned_abs() > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        // A motor group image: the limit of the grouping in force (a
        // joined group's leader carries every member's steps).
        #[cfg(motor_groups)]
        if steps.unsigned_abs() > self.timed.limit() && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        self.timed.push(motor, steps, at, eval);
    }

    /// Timed step output: nothing to flush (each sample was queued by
    /// `step_timed`; the pend owed, and precise-ring's merge into the
    /// ring, are made at the tick's end, `timed_tick_end`).
    #[cfg(step_precise_ring)]
    #[inline(always)]
    fn flush_steps(&mut self) {}

    /// Timed step output: lock-out or `Shutdown` fault: every step not yet
    /// on the pins is dropped (precise-ring: the ring's events and the
    /// staged entries; every motor's next entry writes DIR first).
    #[cfg(step_precise_ring)]
    fn discard_steps(&mut self) {
        self.timed.discard();
    }

    /// precise-dma: fw-core evaluates every sample two motion ticks ahead
    /// (`step_interval::LEAD_TICKS`).
    #[cfg(step_precise_dma)]
    #[inline(always)]
    fn step_lead(&self) -> u32 {
        kiseki_fw_support::step_interval::LEAD_TICKS * crate::motion::MOTION_TICK_TICKS
    }

    /// precise-dma: the sample's steps rendered into the rings. A sample
    /// above the limit is still placed in full and recorded as an overrun
    /// (as the burst output).
    #[cfg(step_precise_dma)]
    #[inline(always)]
    fn step_timed(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        if steps == 0 || !motor_available(motor) {
            return;
        }
        #[cfg(not(dma_groups))]
        if steps.unsigned_abs() > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        // A motor group image: the limit of the grouping in force (a
        // joined group's leader carries every member's steps).
        #[cfg(dma_groups)]
        if steps.unsigned_abs() > self.dma.limit() && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        self.dma.push(motor, steps, at, eval);
    }

    /// precise-dma: nothing to flush (each sample was rendered by
    /// `step_timed`).
    #[cfg(step_precise_dma)]
    #[inline(always)]
    fn flush_steps(&mut self) {}

    /// precise-dma: lock-out or `Shutdown` fault: playback stops, every
    /// step not yet on the pins is dropped (counted).
    #[cfg(step_precise_dma)]
    fn discard_steps(&mut self) {
        self.dma.discard();
    }
}

/// One LDC1612 eddy probe when the build has an I2C bus (`i2c-bus`,
/// `ldc1612.rs`); none otherwise (the eddy probe endpoints answer `UnknownKey`).
/// The motion half has no part in the LED chain.
impl kiseki_fw_core::Leds for BoardHal {}
impl kiseki_fw_core::Accelerometers for BoardHal {}
/// The HX711 reader when the build has a load cell (`load-cell`,
/// `load_cell.rs`); none otherwise.
impl kiseki_fw_core::LoadCells for BoardHal {
    const LOAD_CELL: bool = cfg!(load_cell);
    fn load_cell_count(&self) -> u8 {
        u8::from(cfg!(load_cell))
    }
}

impl kiseki_fw_core::EddyProbes for BoardHal {
    const EDDY_PROBE: bool = cfg!(eddy_probe_bus);
    fn shares_dma_with_accel(&self) -> bool {
        cfg!(shared_sensor_dma)
    }
    fn eddy_probe_count(&self) -> u8 {
        u8::from(cfg!(eddy_probe_bus))
    }
}

impl Sensors for BoardHal {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}

impl Thermal for BoardHal {
    fn heat_without_watchdog(&self) -> bool {
        board::HEAT_WITHOUT_WATCHDOG
    }
    fn adc_count(&self) -> u8 {
        board::ADC_COUNT as u8
    }
    fn adc_bits(&self) -> u8 {
        12
    }
    fn adc_read(&mut self, channel: u8) -> Option<u16> {
        let seen = self.adc_seen.get_mut(usize::from(channel))?;
        crate::adc::take(usize::from(channel), seen)
    }
    fn heater_count(&self) -> u8 {
        board::HEATER_COUNT as u8
    }
    /// `bench-stream`: everything as in the normal image except the pin
    /// write itself, which is skipped: the heater pin keeps its safe boot
    /// level (`safe_outputs_early`). The skip hangs on
    /// `core::hint::black_box(false)` so the optimiser cannot fold the
    /// thermal chore's PWM and level bookkeeping away: the tick measured
    /// is the normal one minus one GPIO store. fw-core also refuses every
    /// heater request (`Config::bench`), so the duty is 0 anyway.
    #[cfg(feature = "bench-stream")]
    // A board without heaters or PWM outputs has a count of 0.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn set_heater(&mut self, heater: u8, on: bool) {
        if usize::from(heater) < board::HEATER_COUNT
            && let Some(p) = self.held.get_mut(usize::from(heater))
            && core::hint::black_box(false)
        {
            p.set(on);
        }
    }
    #[cfg(not(feature = "bench-stream"))]
    // A board without heaters or PWM outputs has a count of 0.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn set_heater(&mut self, heater: u8, on: bool) {
        if usize::from(heater) < board::HEATER_COUNT
            && let Some(p) = self.held.get_mut(usize::from(heater))
        {
            p.set(on);
        }
    }
    fn pwm_output_count(&self) -> u8 {
        board::PWM_OUTPUT_COUNT as u8
    }
    /// `bench-stream`: no pin write (as `set_heater`).
    #[cfg(feature = "bench-stream")]
    // A board without heaters or PWM outputs has a count of 0.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn set_pwm_output(&mut self, output: u8, on: bool) {
        if usize::from(output) < board::PWM_OUTPUT_COUNT
            && let Some(p) = self.held.get_mut(board::HEATER_COUNT + usize::from(output))
            && core::hint::black_box(false)
        {
            p.set(on);
        }
    }
    #[cfg(not(feature = "bench-stream"))]
    // A board without heaters or PWM outputs has a count of 0.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn set_pwm_output(&mut self, output: u8, on: bool) {
        if usize::from(output) < board::PWM_OUTPUT_COUNT
            && let Some(p) = self.held.get_mut(board::HEATER_COUNT + usize::from(output))
        {
            p.set(on);
        }
    }
    /// Set up at init only (`pwm_period` never changes afterwards); never
    /// in a `bench-stream` image (all 0).
    fn pwm_output_hw(&self, output: u8) -> bool {
        self.pwm_period
            .get(usize::from(output))
            .is_some_and(|p| *p > 0)
    }
    /// One compare store (preloaded: takes effect at the next period
    /// start, so a change never cuts or doubles a pulse).
    fn set_pwm_output_duty(&mut self, output: u8, duty: u16) {
        if let Some(&period) = self.pwm_period.get(usize::from(output))
            && period > 0
        {
            board::hw_pwm_write(output, kiseki_fw_support::pwm::compare(duty, period));
        }
    }
}

/// `false` for an unused motor (`board::MOTOR_AVAILABLE`).
fn motor_available(motor: u8) -> bool {
    board::MOTOR_AVAILABLE
        .get(usize::from(motor))
        .copied()
        .unwrap_or(false)
}

/// The motor's entry in the driver table (`board::DRIVER`): a soldered
/// TMC2209 on the UART bus or its own line, a soldered TMC5160 on the SPI
/// bus, or a socket module the printer config names. `None` in a
/// `bench-stream` image (no driver traffic; the configured gate does not
/// apply to a motor without one).
fn driver(motor: u8) -> Option<DriverInfo> {
    if cfg!(feature = "bench-stream") {
        return None;
    }
    let (kind, address) = board::DRIVER.get(usize::from(motor)).copied().flatten()?;
    Some(DriverInfo {
        kind,
        address,
        // Filled in by fw-core.
        configured: false,
    })
}

impl Clock for BoardLink {
    fn now(&self) -> Tick {
        TickTimer::now_raw()
    }

    /// `kiseki/link/stats` (request handling, thread mode).
    fn link_counters(&mut self) -> kiseki_proto::LinkStats {
        crate::sites::link_counters(true)
    }

    /// `kiseki/system/timing`: the host window (request handling, thread
    /// mode; the tick only serves the snapshot, `STATS`).
    #[cfg(feature = "bench-stream")]
    fn timing(&mut self, page: u8, reset: bool) -> Option<kiseki_proto::TickTiming> {
        use core::sync::atomic::Ordering;
        // Fold on the first page only (fw-core passes `reset` with the
        // last page): every page then comes from one snapshot, and maxima
        // recorded between the reads stay in the tick's own maxima for
        // the next window instead of being cleared unseen.
        if page == 0 {
            self.fold();
        }
        let (w, ticks0, split) = (
            self.windows.host,
            self.windows.host_ticks0,
            self.windows.split,
        );
        let now = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
        let s = self.last;
        let mut chore_typical = [0; kiseki_fw_core::Chore::COUNT];
        for (o, c) in chore_typical.iter_mut().zip(s.chores) {
            *o = c.1;
        }
        let (tick_typical, fast_typical) = (s.tick.1, s.fast.1);
        let t = kiseki_proto::TickTiming {
            period: crate::motion::MOTION_TICK_TICKS,
            ticks: now.wrapping_sub(ticks0),
            tick_max: w.tick,
            tick_typical,
            fast_max: w.fast,
            fast_typical,
            chore_max: w.chores,
            chore_typical,
            late_max: w.late,
            lost: s.lost,
            rx_dropped: crate::sites::RX_DROPPED.load(Ordering::Relaxed),
            late_site: w.late_site,
            late_own: w.late_own,
            holds: w.holds,
            overruns: s.overruns,
            tripped: crate::motion::tick_tripped(),
            stale: s.stale,
            start_fast_max: split.start_max,
            start_fast_typical: split.start_mean,
            plain_fast_max: split.plain_max,
            plain_fast_typical: split.plain_mean,
            start_ticks: split.start_ticks,
            seg_hold: w.seg_hold,
            seg_work: w.seg_work,
            // fw-core fills in the bad-message and transmit-drop counts.
            rx_bad: 0,
            tx_dropped: 0,
            rx_reset: crate::sites::RX_RESET.load(Ordering::Relaxed),
            catch_up: s.catch_up,
            ..Default::default()
        };
        #[cfg(step_precise_ring)]
        let t = {
            let mut t = t;
            let p = crate::precise_ring::PLAY_STATS.read();
            let w = &self.windows.steps;
            let (p0, f0) = (w.play0, w.fill0);
            t.precise_interrupt = true;
            // One consistent snapshot (`SharedPlayStats::read`): entries,
            // writes, steps and busy belong together.
            t.step_entries = p.entries.wrapping_sub(p0.entries);
            t.step_pulses = p.pulses.wrapping_sub(p0.pulses);
            t.step_steps = p.steps.wrapping_sub(p0.steps);
            t.step_busy = p.busy.wrapping_sub(p0.busy);
            t.step_run_max = p.run_max;
            t.step_late_max = p.late_max;
            for ((o, a), b) in t
                .step_late_hist
                .iter_mut()
                .zip(p.late_hist)
                .zip(p0.late_hist)
            {
                *o = a.wrapping_sub(b);
            }
            t.step_late_steps = p.late_steps.wrapping_sub(p0.late_steps);
            t.step_dirs = p.dirs.wrapping_sub(p0.dirs);
            t.step_capped = p.capped.wrapping_sub(p0.capped);
            let f = [s.steps[0], s.steps[1], s.steps[2], s.steps[3]];
            t.step_held = f[0].wrapping_sub(f0[0]);
            t.step_merged = f[1].wrapping_sub(f0[1]);
            t.step_lost = f[2].wrapping_sub(f0[2]);
            t.step_queue_max = f[3].to_le_bytes();
            let c = w.cost;
            t.step_fill = [c[0], c[1], c[2]];
            t.step_fill_ticks = c[3];
            t
        };
        // precise-dma: the counters since boot and the fill cost of the
        // last snapshot (`stat::STEPS`, 12 words).
        #[cfg(step_precise_dma)]
        let t = {
            let mut t = t;
            let w = |i: usize| s.steps.get(i).copied().unwrap_or(0);
            t.dma = kiseki_proto::DmaTiming {
                on: true,
                steps: w(0),
                moved: w(1),
                late: w(2),
                dir_changes: w(3),
                lost: w(4),
                dropped: w(5),
                ahead_max: w(6),
                gate_trips: w(7),
                rearms: w(8),
                desyncs: w(9),
                fill: [w(10), w(11)],
            };
            t
        };
        if reset {
            let b = &mut self.windows;
            b.host = Window::default();
            b.split = MotionSplit::default();
            b.host_ticks0 = now;
            #[cfg(step_precise_ring)]
            {
                b.steps = StepWindow {
                    play0: crate::precise_ring::PLAY_STATS.read(),
                    fill0: [s.steps[0], s.steps[1], s.steps[2], s.steps[3]],
                    cost: [0; 4],
                };
                crate::precise_ring::PLAY_STATS.request_reset();
            }
        }
        Some(t)
    }
}

/// The link half: counts and configuration; the motion-only methods do
/// nothing (fw-core's link core never calls them).
impl Pins for BoardLink {
    fn pin_count(&self) -> u8 {
        board::PIN_COUNT as u8
    }

    fn toggle(&mut self, _pin: u8) {}

    fn input_count(&self) -> u8 {
        board::INPUT_COUNT as u8
    }

    /// Electrical level (`kiseki/input/read`).
    fn read_input(&mut self, input: u8) -> bool {
        self.inputs
            .get(usize::from(input))
            .is_some_and(InputSlot::is_high)
    }

    fn configure_input(&mut self, input: u8, pull: Option<InputPull>) -> bool {
        self.inputs
            .get_mut(usize::from(input))
            .is_some_and(|s| s.configure(pull))
    }
}

impl StepOutput for BoardLink {
    /// Never called by the link core (M emits steps).
    fn step(&mut self, _motor: u8, _steps: i32) {}

    /// A motor group image: the link core's follower paths are compiled
    /// in (it forwards both motor-group requests to the motion core).
    #[cfg(motor_groups)]
    const MOTOR_GROUPS: bool = true;

    /// The image's group table (constant; the link core reads it only).
    #[cfg(motor_groups)]
    fn motor_groups(&self) -> [u8; kiseki_proto::MAX_MOTOR_GROUPS] {
        board::MOTOR_GROUPS
    }

    fn motor_available(&self, motor: u8) -> bool {
        motor_available(motor)
    }

    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        driver(motor)
    }
}

// fw-core compiles its group paths in by each half's `MOTOR_GROUPS`: both
// halves carry them exactly in a motor group image (dropping either would
// compile one core's group code out).
const _: () = assert!(
    <BoardHal as StepOutput>::MOTOR_GROUPS == cfg!(motor_groups)
        && <BoardLink as StepOutput>::MOTOR_GROUPS == cfg!(motor_groups)
);

// A burst motor group image's limit table (`build.rs` checks it too): the
// boot grouping's entry is the advertised limit, every grouping can step
// within the step buffer's cap, and a join never lowers the limit.
#[cfg(burst_groups)]
const _: () = {
    let t = board::BURST_GROUP_LIMITS;
    assert!(t[0] as u32 == board::MAX_STEPS_PER_TICK);
    let mut j = 0;
    while j < t.len() {
        assert!(t[j] >= 1 && t[j] as u32 <= step::MAX_STEPS_PER_TICK);
        let mut g = 0;
        while g < kiseki_proto::MAX_MOTOR_GROUPS {
            if board::MOTOR_GROUPS[g] != 0 {
                assert!(t[j | (1 << g)] >= t[j]);
            }
            g += 1;
        }
        j += 1;
    }
};

impl DeviceIdentity for BoardLink {
    fn unique_id(&self) -> &[u8] {
        &self.uid
    }
    fn device_id(&self) -> DeviceId {
        // The build script validated the override; matching the const
        // directly (no fallback after a failed parse) lets a baked id
        // drop both the derivation and the validation from the image
        // (ksk-i0s8 review finding 1).
        // A chip-suffixed image appends `-xxxx` from the UID hash (the
        // first 4 hex digits of the Katapult CAN UUID; `-none` without a
        // UID, never a real-looking suffix).
        match board::DEVICE_ID_OVERRIDE {
            Some(s) if board::DEVICE_ID_CHIP_SUFFIX => kiseki_proto::identity::chip_suffixed_id(
                s,
                kiseki_proto::identity::uid_hash(&self.uid),
            ),
            Some(s) => DeviceId::new(s).unwrap_or_default(),
            None => kiseki_proto::identity::derive_device_id(&self.uid),
        }
    }
    fn image_id(&self) -> kiseki_proto::ImageId {
        // Written after the link (K-475): loaded, not folded.
        kiseki_proto::ImageId::from_u32(
            core::hint::black_box(&crate::IMAGE_ID).load(core::sync::atomic::Ordering::Relaxed),
        )
    }
    fn firmware_version(&self) -> FirmwareVersion {
        // A bench image says so in identify (`ks-device identify`).
        #[cfg(feature = "bench-stream")]
        let v = concat!(env!("CARGO_PKG_VERSION"), "-bench");
        #[cfg(not(feature = "bench-stream"))]
        let v = env!("CARGO_PKG_VERSION");
        FirmwareVersion::new(v).unwrap_or_default()
    }
}

/// The addressable LED chain is thread mode's (`neopixel.rs`).
#[cfg(neopixel)]
impl kiseki_fw_core::Leds for BoardLink {
    const LEDS: bool = true;
    fn led_info(&mut self) -> kiseki_proto::LedInfo {
        self.leds.info()
    }
    fn led_write(&mut self, w: &kiseki_proto::LedWrite, now: kiseki_proto::Tick) -> bool {
        self.leds.write(w, now)
    }
    fn led_poll(&mut self, now: kiseki_proto::Tick) -> bool {
        self.leds.poll(now)
    }
}
/// No chain in this image: fw-core's LED requests are compiled out.
#[cfg(not(neopixel))]
impl kiseki_fw_core::Leds for BoardLink {}

/// The accelerometer (`accelerometer`, `accel.rs`): its stream
/// state lives in a static the link half lends to fw-core.
#[cfg(accelerometer)]
impl kiseki_fw_core::Accelerometers for BoardLink {
    const ACCEL: bool = true;
    fn accel_count(&self) -> u8 {
        1
    }
    fn accel_port(&mut self) -> Option<&mut kiseki_fw_core::AccelPort> {
        Some(self.accel)
    }
    /// The CAN bit rate the image is built for (`can-bitrate`):
    /// fw-core holds the stream to its share of it. A USB image shares no
    /// bus: 0.
    fn accel_bus_bit_rate(&self) -> u32 {
        if cfg!(link_can) {
            board::CAN_BITRATE
        } else {
            0
        }
    }
}
/// No accelerometer in this image: its requests are compiled out (they
/// answer like any unknown key).
#[cfg(not(accelerometer))]
impl kiseki_fw_core::Accelerometers for BoardLink {}

/// The HX711 reader when the build has a load cell (`load-cell`); without
/// it the load-cell requests are compiled out (`docs/load-cell.md`).
impl kiseki_fw_core::LoadCells for BoardLink {
    const LOAD_CELL: bool = cfg!(load_cell);
    fn load_cell_count(&self) -> u8 {
        u8::from(cfg!(load_cell))
    }
}

impl kiseki_fw_core::EddyProbes for BoardLink {
    const EDDY_PROBE: bool = cfg!(eddy_probe_bus);
    fn eddy_probe_count(&self) -> u8 {
        u8::from(cfg!(eddy_probe_bus))
    }
    /// The F103 image with both sensors: I2C2 and SPI2 share DMA1
    /// channels 4 and 5 (K-553, `i2c_bus.rs`, `spi_bus.rs`).
    fn shares_dma_with_accel(&self) -> bool {
        cfg!(shared_sensor_dma)
    }
}

impl Sensors for BoardLink {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}

/// The link half drives heaters only off (fw-core's link core forces them
/// off on link loss and on a fault it raises; H owns every other write).
impl Thermal for BoardLink {
    fn heat_without_watchdog(&self) -> bool {
        board::HEAT_WITHOUT_WATCHDOG
    }
    fn adc_count(&self) -> u8 {
        board::ADC_COUNT as u8
    }
    fn heater_count(&self) -> u8 {
        board::HEATER_COUNT as u8
    }
    /// Off: one BSRR write (atomic against the motion half's writes of the
    /// same pin); on: ignored (never asked by the link core).
    // A board without heaters or PWM outputs has a count of 0.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn set_heater(&mut self, heater: u8, on: bool) {
        if !on && let Some(Some(p)) = self.heaters.get(usize::from(heater)) {
            p.set(false);
        }
    }
    fn pwm_output_count(&self) -> u8 {
        board::PWM_OUTPUT_COUNT as u8
    }
}
