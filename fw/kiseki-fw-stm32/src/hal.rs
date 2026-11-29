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
//!   only; never `led`s, heaters, fans or `output`s), toggled by fw-core's
//!   pin schedule from the motion interrupt. The status LED is the
//!   firmware's (`status.rs` patterns).
//! * Driver enables: fw-core's `StepOutput::set_enabled` (protocol
//!   `kiseki/motor/enable`); every driver starts released.
//! * Driver register bus: `StepOutput::driver` reports the board file's
//!   TMC2209 addresses; the bus itself runs in `driver_bus.rs`.
//! * Sensors: none yet (`SensorError::NoSuchSensor`).
//! * Thermal (`Thermal`): ADC channel i = i-th board `thermistor` (values
//!   from `adc.rs`), heater i = i-th board `heater`, fan j = j-th board
//!   `fan`; heater and fan pins are the ones held inactive since boot,
//!   now switched by fw-core's thermal logic (still never on until a
//!   heater is configured and commanded). `power_cutoff` does nothing yet
//!   (no PS-ON / safety relay binding; bean).
//!
//! All of this is called with the device locked (see `motion.rs`).

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Input, Level, Output, Pin, Pull, Speed};
use embassy_stm32::peripherals::TIM2;
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::low_level::Timer;
use kiseki_fw_core::{Clock, DeviceIdentity, Pins, Sensors, StepOutput, Thermal};
use kiseki_fw_support::step::{self, StepIo, StepPin, StepTiming};
use kiseki_proto::{DeviceId, DriverInfo, DriverKind, FirmwareVersion, InputPull, Tick};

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
/// TIM3.
pub struct TickTimer {
    tim: Timer<'static, TIM2>,
}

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
const TIMING: StepTiming = StepTiming::for_tick(TICK_HZ);

fn lvl(high: bool) -> Level {
    if high { Level::High } else { Level::Low }
}

/// An output pin with its active level.
pub struct OutPin {
    out: Output<'static>,
    active_low: bool,
}

impl OutPin {
    /// Configure as push-pull output, inactive.
    pub fn new(pin: Peri<'static, impl Pin>, active_low: bool) -> Self {
        Self {
            out: Output::new(pin, lvl(step::level(false, active_low)), Speed::High),
            active_low,
        }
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
pub struct InputSlot {
    pin: Option<Flex<'static>>,
}

impl InputSlot {
    /// A usable slot, released.
    pub fn new(pin: Peri<'static, impl Pin>) -> Self {
        let mut f = Flex::new(pin);
        f.set_as_input(Pull::None);
        Self { pin: Some(f) }
    }

    /// A slot whose pin this image uses otherwise (a spare output pin).
    #[allow(dead_code)] // generated only when a spare pin is a header pin
    pub fn unavailable() -> Self {
        Self { pin: None }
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
/// STEP inactive, heaters and fans inactive) with direct BSRR writes, for
/// the panic handler: it cannot take the device lock (the panic may have
/// happened inside it). Writes only the output data; every listed pin is
/// already a push-pull output by the time anything can panic after init.
pub fn force_safe_levels() {
    for &(port, n, high) in board::SAFE_LEVELS.iter() {
        write_level(port, n, high);
    }
}

/// Light the status LED with a direct BSRR write (panic handler).
pub fn force_status_led_on() {
    let (port, n, high) = board::STATUS_LED_ON;
    write_level(port, n, high);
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
/// drive every `SAFE_LEVELS` pin (driver enables, STEP, heaters, fans) to
/// its inactive level as a push-pull output, by register writes. Until
/// here the pins are in their reset state (analog, hi-Z: a heater gate is
/// then held only by the board's pull-down, if any). Embassy's init only
/// enables the GPIO clocks again (no port reset, `gpio-init-analog` is
/// off), and every later `Output::new` drives the same inactive level.
pub fn safe_outputs_early() {
    use embassy_stm32::pac::gpio::vals::Moder;
    crate::chip::enable_gpio_clocks();
    force_safe_levels();
    for &(port, n, _) in board::SAFE_LEVELS.iter() {
        let Some(gpio) = crate::chip::gpio_block(port) else {
            continue;
        };
        let n = usize::from(n);
        if n < 16 {
            gpio.moder().modify(|w| w.set_moder(n, Moder::OUTPUT));
        }
    }
}

/// STEP, DIR and ENABLE of one stepper port, or an unused motor's inert
/// slot (ENABLE only, [`MotorPins::unused`]).
pub struct MotorPins {
    /// `None`: unused motor (STEP stays at the safe level the boot
    /// sequence drove it to).
    step: Option<OutPin>,
    /// STEP as port and bit, for the parallel BSRR writes.
    step_pin: StepPin,
    /// `None`: unused motor (DIR never configured).
    dir: Option<OutPin>,
    enable: OutPin,
    /// `false`: unused motor (`KISEKI_UNUSED_MOTORS`): never enabled or
    /// stepped; fw-core refuses every request to it.
    available: bool,
    /// DIR state as driven (`None` until the first step).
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

    /// An unused motor's slot (`KISEKI_UNUSED_MOTORS`): its index is kept,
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

/// Everything fw-core needs from the board.
pub struct BoardHal {
    /// Device tick source.
    pub clock: TickTimer,
    motors: [MotorPins; board::MOTOR_COUNT],
    pins: [OutPin; board::PIN_COUNT],
    /// First step burst above `MAX_STEPS_PER_TICK` since the last check:
    /// (motor, steps). Turned into a fault by the motion interrupt.
    overrun: Option<(u8, i32)>,
    /// Steps handed by fw-core this poll and not yet emitted, per motor
    /// (sign = direction); emitted by `flush_steps`.
    pending: [i32; board::MOTOR_COUNT],
    /// Status LED (firmware-owned, `status.rs`).
    status: OutPin,
    /// Input table (`Pins::read_input`, `Pins::configure_input`).
    inputs: [InputSlot; board::INPUT_COUNT],
    /// Heaters and fans, held inactive; owned here so nothing else can
    /// claim them.
    held: [OutPin; board::HELD_NAMES.len()],
    /// `output`s kept hi-Z.
    _hiz: [InPin; board::HIZ_NAMES.len()],
    /// Motion tick (interrupt body) cost in device ticks: maximum since the
    /// last [`BoardHal::take_tick_cost_max`] and running mean.
    tick_cost: kiseki_fw_support::tick_guard::CostStats,
    /// `tick-profile`: per-phase costs of the tick.
    #[cfg(feature = "tick-profile")]
    pub profile: Profile,
    /// Expected device-tick time of the next motion tick entry (rebased to
    /// the earliest phase seen), `None` before the first tick.
    tick_expected: Option<u32>,
    /// Largest lateness of a motion tick's entry versus its expected time,
    /// in device ticks, since the last [`BoardHal::take_tick_stats`].
    tick_late_max: u32,
    /// Motion ticks lost since boot (merged triggers, wrapping).
    tick_lost: u32,
    /// Thread-mode site (`sites.rs`) marked at that entry.
    tick_late_site: u8,
    /// TIM2 at the end of this tick's fast path (`TickPhase::Reports`).
    fast_end: u32,
    /// Fast-path cost (handler entry to the end of the urgent reports).
    fast_cost: kiseki_fw_support::tick_guard::CostStats,
    /// Housekeeping cost per `kiseki_fw_core::Chore` (end of the fast path
    /// to the end of the chore, board chore included).
    chore_cost: [kiseki_fw_support::tick_guard::CostStats; kiseki_fw_core::Chore::COUNT],
    /// Longest `Device::handle` (run in a critical section by the CAN
    /// receive task) in device ticks, since the last take.
    handle_hold_max: u32,
    /// Consecutive-overrun logic of the motion interrupt.
    overrun_mon: step::OverrunMonitor,
    /// The MCU's 96-bit unique id.
    uid: [u8; 12],
    /// Per ADC channel: sequence number of the last conversion taken.
    adc_seen: [u16; board::ADC_COUNT],
}

/// `bench-stream` statistics windows, outside [`BoardHal`] so the bench
/// image's `BoardHal` layout (and with it the tick's code) is the normal
/// image's. Touched only in thread mode under the device lock.
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy, Default)]
struct BenchWindows {
    /// Window of the 10 s log (`status.rs`).
    log: Window,
    /// Window of `kiseki/system/timing` (reset by the host).
    host: Window,
    /// `status::MOTION_TICKS` when the host window started.
    host_ticks0: u32,
    /// Host window: the fast path of moving ticks by kind, folded from
    /// [`SPLIT`].
    split: MotionSplit,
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

#[cfg(feature = "bench-stream")]
impl MotionSplit {
    const ZERO: MotionSplit = MotionSplit {
        start_max: 0,
        start_mean: 0,
        plain_max: 0,
        plain_mean: 0,
        start_ticks: 0,
    };
}

/// What the tick records for [`MotionSplit`] (take-and-reset maxima,
/// running means), outside [`BoardHal`] like the windows.
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy)]
struct SplitStats {
    start: kiseki_fw_support::tick_guard::CostStats,
    plain: kiseki_fw_support::tick_guard::CostStats,
    start_ticks: u32,
}

#[cfg(feature = "bench-stream")]
static SPLIT: embassy_sync::blocking_mutex::Mutex<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    core::cell::Cell<SplitStats>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(SplitStats {
    start: kiseki_fw_support::tick_guard::CostStats::new(),
    plain: kiseki_fw_support::tick_guard::CostStats::new(),
    start_ticks: 0,
}));

/// Bench image, from the motion tick (inside the device lock): one moving
/// tick's fast-path cost, `start` when a segment started in it.
#[cfg(feature = "bench-stream")]
pub fn note_moving_fast(fast: u32, start: bool) {
    SPLIT.lock(|c| {
        let mut s = c.get();
        if start {
            s.start.note(fast);
            s.start_ticks = s.start_ticks.wrapping_add(1);
        } else {
            s.plain.note(fast);
        }
        c.set(s);
    });
}

#[cfg(feature = "bench-stream")]
static BENCH_WINDOWS: embassy_sync::blocking_mutex::Mutex<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    core::cell::Cell<BenchWindows>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(BenchWindows {
    log: Window::ZERO,
    host: Window::ZERO,
    host_ticks0: 0,
    split: MotionSplit::ZERO,
}));

#[cfg(feature = "bench-stream")]
fn bench_windows<R>(f: impl FnOnce(&mut BenchWindows) -> R) -> R {
    // Already inside the device lock's critical section (nesting is
    // free); the copy in and out is a few dozen words.
    BENCH_WINDOWS.lock(|c| {
        let mut w = c.get();
        let r = f(&mut w);
        c.set(w);
        r
    })
}

/// Maxima of one statistics window (device ticks). The tick keeps
/// recording into its own take-and-reset maxima; [`BoardHal::fold`]
/// moves them into both windows (thread mode, under the lock), so the
/// 10 s log and the host's `kiseki/system/timing` each see every tick
/// without the tick doing anything extra.
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy, Default)]
pub struct Window {
    pub tick: u32,
    pub fast: u32,
    pub chores: [u32; kiseki_fw_core::Chore::COUNT],
    pub late: u32,
    pub late_site: u8,
    pub handle: u32,
    pub holds: [u32; crate::sites::SITES],
    pub seg_hold: u32,
    pub seg_work: u32,
}

#[cfg(feature = "bench-stream")]
impl Window {
    const ZERO: Window = Window {
        tick: 0,
        fast: 0,
        chores: [0; kiseki_fw_core::Chore::COUNT],
        late: 0,
        late_site: 0,
        handle: 0,
        holds: [0; crate::sites::SITES],
        seg_hold: 0,
        seg_work: 0,
    };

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
        self.handle = self.handle.max(o.handle);
        for (a, b) in self.holds.iter_mut().zip(o.holds) {
            *a = (*a).max(b);
        }
        self.seg_hold = self.seg_hold.max(o.seg_hold);
        self.seg_work = self.seg_work.max(o.seg_work);
    }
}

const _: () = {
    assert!(kiseki_fw_core::Chore::COUNT == kiseki_proto::TIMING_CHORES);
    assert!(crate::sites::SITES == kiseki_proto::TIMING_SITES);
};

impl BoardHal {
    /// Assemble from the generated pin tables.
    pub fn new(
        clock: TickTimer,
        motors: [MotorPins; board::MOTOR_COUNT],
        pins: [OutPin; board::PIN_COUNT],
        status: OutPin,
        inputs: [InputSlot; board::INPUT_COUNT],
        held: [OutPin; board::HELD_NAMES.len()],
        hiz: [InPin; board::HIZ_NAMES.len()],
    ) -> Self {
        Self {
            clock,
            motors,
            pins,
            overrun: None,
            pending: [0; board::MOTOR_COUNT],
            status,
            tick_cost: kiseki_fw_support::tick_guard::CostStats::new(),
            #[cfg(feature = "tick-profile")]
            profile: Profile::new(),
            tick_expected: None,
            tick_late_max: 0,
            tick_lost: 0,
            tick_late_site: 0,
            fast_end: 0,
            fast_cost: kiseki_fw_support::tick_guard::CostStats::new(),
            chore_cost: [kiseki_fw_support::tick_guard::CostStats::new();
                kiseki_fw_core::Chore::COUNT],
            handle_hold_max: 0,
            overrun_mon: step::OverrunMonitor::new(),
            inputs,
            held,
            _hiz: hiz,
            uid: embassy_stm32::uid::uid(),
            adc_seen: [0; board::ADC_COUNT],
        }
    }

    /// Move the maxima recorded since the last fold into both windows.
    #[cfg(feature = "bench-stream")]
    fn fold(&mut self) {
        let (late, late_site, handle) = self.take_tick_stats();
        let mut w = Window {
            tick: self.take_tick_cost_max(),
            fast: self.fast_cost.take_max(),
            late,
            late_site,
            handle,
            holds: crate::sites::take_holds(),
            ..Window::default()
        };
        (w.seg_hold, w.seg_work) = crate::sites::take_segment();
        for (o, c) in w.chores.iter_mut().zip(self.chore_cost.iter_mut()) {
            *o = c.take_max();
        }
        let (start_max, plain_max, start_mean, plain_mean, start_ticks) = SPLIT.lock(|c| {
            let mut s = c.get();
            let r = (
                s.start.take_max(),
                s.plain.take_max(),
                s.start.mean(),
                s.plain.mean(),
                core::mem::take(&mut s.start_ticks),
            );
            c.set(s);
            r
        });
        bench_windows(|b| {
            b.log.merge(&w);
            b.host.merge(&w);
            let t = &mut b.split;
            t.start_max = t.start_max.max(start_max);
            t.plain_max = t.plain_max.max(plain_max);
            t.start_mean = start_mean;
            t.plain_mean = plain_mean;
            t.start_ticks = t.start_ticks.wrapping_add(start_ticks);
        });
    }

    /// The 10 s log's window since its last take (and reset).
    #[cfg(feature = "bench-stream")]
    pub fn take_log_window(&mut self) -> Window {
        self.fold();
        bench_windows(|b| core::mem::take(&mut b.log))
    }

    /// Typical (running mean) costs: whole tick, fast path, per chore.
    #[cfg(feature = "bench-stream")]
    pub fn typicals(&self) -> (u32, u32, [u32; kiseki_fw_core::Chore::COUNT]) {
        let mut c = [0; kiseki_fw_core::Chore::COUNT];
        for (o, s) in c.iter_mut().zip(self.chore_cost.iter()) {
            *o = s.mean();
        }
        (self.tick_cost.mean(), self.fast_cost.mean(), c)
    }

    /// Emit every buffered step (`kiseki_fw_support::step::emit`: DIR of
    /// each motor whose direction changes, one setup time, then parallel
    /// step slots over the board's STEP ports). A motor whose buffer is
    /// empty is untouched.
    fn emit_pending(&mut self) {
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
        let mut pending = core::mem::replace(&mut self.pending, [0; board::MOTOR_COUNT]);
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
    /// exposed output pin and the status LED inactive, heaters and fans
    /// inactive.
    pub fn all_off(&mut self) {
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
        self.status.set(false);
        for h in &mut self.held {
            h.set(false);
        }
    }

    /// Record one motion tick's cost.
    pub fn note_tick_cost(&mut self, ticks: u32) {
        self.tick_cost.note(ticks);
    }

    /// Running mean of the motion tick cost (device ticks).
    #[cfg(not(feature = "bench-stream"))]
    pub fn tick_cost_mean(&self) -> u32 {
        self.tick_cost.mean()
    }

    /// Record a motion tick's entry time (`start`, the interrupt's first
    /// statement, device ticks): its lateness versus the expected time
    /// (previous expected + one period). An entry earlier than expected
    /// rebases the expectation (the first ticks may themselves have been
    /// late), so the maximum is the worst delay seen against the best
    /// phase. An entry a whole period or more late answers several
    /// triggers at once (SysTick keeps one pending bit): the later ones
    /// are counted as lost and the expectation moves past them, so the
    /// next entries are measured against the trigger they answer (before,
    /// the baseline never recovered and the maximum grew by a period per
    /// lost tick: hardware 2026-11-29 showed 1.3 M device ticks). The
    /// maximum is the longest single delay: from the oldest trigger
    /// pending to the entry. Wrapping arithmetic; the timers share the
    /// core clock.
    /// `site`: the thread-mode site marked at entry, kept with the maximum.
    pub fn note_tick_entry(&mut self, start: u32, period: u32, site: u8) {
        let expected = match self.tick_expected {
            Some(e) => e,
            None => start,
        };
        // Signed distance of this entry from the expectation.
        let late = start.wrapping_sub(expected) as i32;
        let mut base = if late < 0 { start } else { expected };
        if late > 0 {
            let l = late as u32;
            if l > self.tick_late_max {
                self.tick_late_max = l;
                self.tick_late_site = site;
            }
            if l >= period && period > 0 {
                // Rare (a lost tick): the 32-bit division is fine here.
                let k = l / period;
                self.tick_lost = self.tick_lost.wrapping_add(k);
                base = base.wrapping_add(k.wrapping_mul(period));
            }
        }
        self.tick_expected = Some(base.wrapping_add(period));
    }

    /// Record how long `Device::handle` held the device lock.
    #[cfg_attr(not(link_can), allow(dead_code))]
    pub fn note_handle_hold(&mut self, ticks: u32) {
        self.handle_hold_max = self.handle_hold_max.max(ticks);
    }

    /// Take (and reset) the largest tick entry lateness, the site marked
    /// at that entry and the longest `Device::handle` hold since the last
    /// call.
    pub fn take_tick_stats(&mut self) -> (u32, u8, u32) {
        (
            core::mem::take(&mut self.tick_late_max),
            core::mem::take(&mut self.tick_late_site),
            core::mem::take(&mut self.handle_hold_max),
        )
    }

    /// Record this tick's split: fast path from `start` to the fast-path
    /// mark, chore `chore` from there to `chore_end`.
    /// Returns the fast-path cost.
    pub fn note_split(&mut self, start: u32, chore: kiseki_fw_core::Chore, chore_end: u32) -> u32 {
        let fast = self.fast_end.wrapping_sub(start);
        self.fast_cost.note(fast);
        if let Some(c) = self.chore_cost.get_mut(chore.index()) {
            c.note(chore_end.wrapping_sub(self.fast_end));
        }
        fast
    }

    /// Take the fast-path (max, typical) and each chore's (max, typical)
    /// since the last call (maxima reset, means kept).
    #[cfg(not(feature = "bench-stream"))]
    pub fn take_split_stats(&mut self) -> ((u32, u32), [(u32, u32); kiseki_fw_core::Chore::COUNT]) {
        let fast = (self.fast_cost.take_max(), self.fast_cost.mean());
        let mut chores = [(0, 0); kiseki_fw_core::Chore::COUNT];
        for (o, c) in chores.iter_mut().zip(self.chore_cost.iter_mut()) {
            *o = (c.take_max(), c.mean());
        }
        (fast, chores)
    }

    /// Record one tick's cost; true when the overrun fault must be raised
    /// (`step::OVERRUN_FAULT_TICKS` overruns in a row while moving).
    pub fn note_overrun(&mut self, cost: u32, period: u32, moving: bool) -> bool {
        self.overrun_mon.tick(cost, period, moving)
    }

    /// Overrunning ticks seen while moving (saturating), for the log.
    pub fn overruns(&self) -> u32 {
        self.overrun_mon.singles
    }

    /// Take the largest tick cost since the last call.
    pub fn take_tick_cost_max(&mut self) -> u32 {
        self.tick_cost.take_max()
    }

    /// Take the recorded step overrun, if any.
    pub fn take_overrun(&mut self) -> Option<(u8, i32)> {
        self.overrun.take()
    }

    /// Drive the status LED (lit = `true`).
    pub fn set_status(&mut self, on: bool) {
        self.status.set(on);
    }
}

/// The GPIO blocks of the build's STEP ports (`board::STEP_PORTS`).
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
            d.set(forward);
        }
    }
}

impl Clock for BoardHal {
    fn now(&self) -> Tick {
        self.clock.now()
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

    /// `kiseki/system/timing`: the host window (request handling, under
    /// the lock; nothing of it runs in the tick).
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
        let (w, ticks0, split) = bench_windows(|b| (b.host, b.host_ticks0, b.split));
        let now = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
        let (tick_typical, fast_typical, chore_typical) = self.typicals();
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
            lost: self.tick_lost,
            rx_dropped: crate::sites::RX_DROPPED.load(Ordering::Relaxed),
            late_site: w.late_site,
            holds: w.holds,
            overruns: self.overruns(),
            tripped: crate::motion::TICK_TRIPPED.load(Ordering::Relaxed),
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
        };
        if reset {
            bench_windows(|b| {
                b.host = Window::ZERO;
                b.split = MotionSplit::ZERO;
                b.host_ticks0 = now;
            });
        }
        Some(t)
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

    /// Electrical level; the host's trigger condition holds the active level.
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

impl StepOutput for BoardHal {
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

    /// `false` for an unused motor (`board::MOTOR_AVAILABLE`).
    fn motor_available(&self, motor: u8) -> bool {
        board::MOTOR_AVAILABLE
            .get(usize::from(motor))
            .copied()
            .unwrap_or(false)
    }

    /// TMC2209 address from the board file (`driver "tmc2209" { uart-bus ... }`).
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        // `bench-stream`: no driver bus (no UART traffic; the configured
        // gate does not apply to a motor without one).
        if cfg!(feature = "bench-stream") {
            return None;
        }
        board::DRIVER_ADDRESS
            .get(usize::from(motor))
            .copied()
            .flatten()
            .map(|address| DriverInfo {
                kind: DriverKind::Tmc2209,
                address,
                // Filled in by fw-core.
                configured: false,
            })
    }

    /// The socket's dedicated line (`board::SOCKET_LINE`, `socket_bus.rs`).
    fn comm_line(&self, motor: u8) -> bool {
        if cfg!(feature = "bench-stream") {
            return false;
        }
        board::SOCKET_LINE
            .get(usize::from(motor))
            .copied()
            .unwrap_or(false)
    }

    /// Buffer the sample's steps for `flush_steps`. A sample above the
    /// limit is still emitted in full and recorded as an overrun. A second
    /// sample for a motor before the flush (fw-core catching up after a
    /// late tick) first emits what is buffered, so samples stay in order.
    fn step(&mut self, motor: u8, steps: i32) {
        // fw-core never streams an unavailable motor; this keeps the inert
        // slot's (unconfigured) STEP/DIR out of `emit` regardless.
        if steps == 0 || !self.motor_available(motor) {
            return;
        }
        if steps.unsigned_abs() > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        if self
            .pending
            .get(usize::from(motor))
            .is_some_and(|p| *p != 0)
        {
            self.emit_pending();
        }
        if let Some(p) = self.pending.get_mut(usize::from(motor)) {
            *p = steps;
        }
    }

    fn flush_steps(&mut self) {
        // Nothing buffered (every idle tick): no table copies, no `emit`.
        if self.pending.iter().any(|p| *p != 0) {
            self.emit_pending();
        }
    }
}

impl DeviceIdentity for BoardHal {
    fn unique_id(&self) -> &[u8] {
        &self.uid
    }
    fn device_id(&self) -> DeviceId {
        // The build script validated the override.
        match board::DEVICE_ID_OVERRIDE.and_then(DeviceId::new) {
            Some(id) => id,
            None => kiseki_proto::identity::derive_device_id(&self.uid),
        }
    }
    fn firmware_version(&self) -> FirmwareVersion {
        // A bench image says so in identify (`kiseki-cli identify`).
        #[cfg(feature = "bench-stream")]
        let v = concat!(env!("CARGO_PKG_VERSION"), "-bench");
        #[cfg(not(feature = "bench-stream"))]
        let v = env!("CARGO_PKG_VERSION");
        FirmwareVersion::new(v).unwrap_or_default()
    }
}

/// One LDC1612 probe when the build has a probe bus (`KISEKI_PROBE`,
/// `probe.rs`); none otherwise (every probe request is `NoSuchProbe`).
impl kiseki_fw_core::Probes for BoardHal {
    fn probe_count(&self) -> u8 {
        u8::from(cfg!(probe_bus))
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
    fn set_heater(&mut self, heater: u8, on: bool) {
        if usize::from(heater) < board::HEATER_COUNT
            && let Some(p) = self.held.get_mut(usize::from(heater))
            && core::hint::black_box(false)
        {
            p.set(on);
        }
    }
    #[cfg(not(feature = "bench-stream"))]
    fn set_heater(&mut self, heater: u8, on: bool) {
        if usize::from(heater) < board::HEATER_COUNT
            && let Some(p) = self.held.get_mut(usize::from(heater))
        {
            p.set(on);
        }
    }
    fn fan_count(&self) -> u8 {
        board::FAN_COUNT as u8
    }
    /// `bench-stream`: no pin write (as `set_heater`).
    #[cfg(feature = "bench-stream")]
    fn set_fan(&mut self, fan: u8, on: bool) {
        if usize::from(fan) < board::FAN_COUNT
            && let Some(p) = self.held.get_mut(board::HEATER_COUNT + usize::from(fan))
            && core::hint::black_box(false)
        {
            p.set(on);
        }
    }
    #[cfg(not(feature = "bench-stream"))]
    fn set_fan(&mut self, fan: u8, on: bool) {
        if usize::from(fan) < board::FAN_COUNT
            && let Some(p) = self.held.get_mut(board::HEATER_COUNT + usize::from(fan))
        {
            p.set(on);
        }
    }
}
