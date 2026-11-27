// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-fw-core` hardware traits for this chip family.
//!
//! * Clock: TIM2 free-running at [`TICK_HZ`].
//! * Steppers: the board's `stepper`s ([`MotorPins`]), step bursts with
//!   busy-waits on TIM2 (timing in `kiseki_fw_support::step`).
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
use kiseki_fw_support::step::{self, StepTiming};
use kiseki_proto::{DeviceId, DriverInfo, DriverKind, FirmwareVersion, InputPull, Tick};

/// Device tick rate: TIM2 counts at 8 MHz (64 MHz timer clock / 8).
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
    /// Configure as floating input (the board provides any pull).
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
    use embassy_stm32::pac;
    {
        let gpio = match port {
            0 => pac::GPIOA,
            1 => pac::GPIOB,
            2 => pac::GPIOC,
            3 => pac::GPIOD,
            4 => pac::GPIOE,
            5 => pac::GPIOF,
            _ => return,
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
}

/// Before `embassy_stm32::init` (which may wait forever on a dead HSE):
/// drive every `SAFE_LEVELS` pin (driver enables, STEP, heaters, fans) to
/// its inactive level as a push-pull output, by register writes. Until
/// here the pins are in their reset state (analog, hi-Z: a heater gate is
/// then held only by the board's pull-down, if any). Embassy's init only
/// enables the GPIO clocks again (no port reset, `gpio-init-analog` is
/// off), and every later `Output::new` drives the same inactive level.
pub fn safe_outputs_early() {
    use embassy_stm32::pac;
    use embassy_stm32::pac::gpio::vals::Moder;
    pac::RCC.gpioenr().modify(|w| {
        w.set_gpioaen(true);
        w.set_gpioben(true);
        w.set_gpiocen(true);
        w.set_gpioden(true);
        w.set_gpiofen(true);
    });
    force_safe_levels();
    for &(port, n, _) in board::SAFE_LEVELS.iter() {
        let gpio = match port {
            0 => pac::GPIOA,
            1 => pac::GPIOB,
            2 => pac::GPIOC,
            3 => pac::GPIOD,
            5 => pac::GPIOF,
            _ => continue,
        };
        let n = usize::from(n);
        if n < 16 {
            gpio.moder().modify(|w| w.set_moder(n, Moder::OUTPUT));
        }
    }
}

/// STEP, DIR and ENABLE of one stepper port.
pub struct MotorPins {
    step: OutPin,
    dir: OutPin,
    enable: OutPin,
    /// DIR state as driven (`None` until the first step).
    forward: Option<bool>,
    enabled: bool,
}

impl MotorPins {
    /// Configure all three pins inactive: driver disabled, STEP idle.
    pub fn new(
        step: Peri<'static, impl Pin>,
        step_low: bool,
        dir: Peri<'static, impl Pin>,
        dir_low: bool,
        enable: Peri<'static, impl Pin>,
        enable_low: bool,
    ) -> Self {
        Self {
            step: OutPin::new(step, step_low),
            dir: OutPin::new(dir, dir_low),
            enable: OutPin::new(enable, enable_low),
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
    /// Status LED (firmware-owned, `status.rs`).
    status: OutPin,
    /// Input table (`Pins::read_input`, `Pins::configure_input`).
    inputs: [InputSlot; board::INPUT_COUNT],
    /// Heaters and fans, held inactive; owned here so nothing else can
    /// claim them.
    held: [OutPin; board::HELD_NAMES.len()],
    /// `output`s kept hi-Z.
    _hiz: [InPin; board::HIZ_NAMES.len()],
    /// Longest motion tick (interrupt body) in device ticks since the last
    /// [`BoardHal::take_tick_cost_max`].
    tick_cost_max: u32,
    /// The MCU's 96-bit unique id.
    uid: [u8; 12],
    /// Per ADC channel: sequence number of the last conversion taken.
    adc_seen: [u16; board::ADC_COUNT],
}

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
            status,
            tick_cost_max: 0,
            inputs,
            held,
            _hiz: hiz,
            uid: embassy_stm32::uid::uid(),
            adc_seen: [0; board::ADC_COUNT],
        }
    }

    /// Busy-wait `ticks` device ticks (bounded: TIM2 always runs).
    fn wait(&self, ticks: u32) {
        let start = self.clock.now();
        while self.clock.now().wrapping_sub(start) < ticks {}
    }

    /// Safe state before a reset: every driver released, STEP idle, every
    /// exposed output pin and the status LED inactive, heaters and fans
    /// inactive.
    pub fn all_off(&mut self) {
        for m in &mut self.motors {
            m.enable.set(false);
            m.enabled = false;
            m.step.set(false);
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
        self.tick_cost_max = self.tick_cost_max.max(ticks);
    }

    /// Longest motion tick since the last call, then reset.
    pub fn take_tick_cost_max(&mut self) -> u32 {
        core::mem::take(&mut self.tick_cost_max)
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

impl Clock for BoardHal {
    fn now(&self) -> Tick {
        self.clock.now()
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
    /// Energise or release a motor's driver (ENABLE pin).
    fn set_enabled(&mut self, motor: u8, on: bool) {
        if let Some(m) = self.motors.get_mut(usize::from(motor))
            && m.enabled != on
        {
            m.enable.set(on);
            m.enabled = on;
        }
    }

    /// TMC2209 address from the board file (`driver "tmc2209" { uart-bus ... }`).
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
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

    /// Emit the whole burst inside the current motion tick: DIR (+ setup
    /// time) if it changed, then back-to-back pulses. A burst above the
    /// limit is emitted in full and recorded as an overrun.
    fn step(&mut self, motor: u8, steps: i32) {
        let Some(m) = self.motors.get(usize::from(motor)) else {
            return;
        };
        let Some(b) = step::plan(steps, m.forward) else {
            return;
        };
        if b.over_limit && self.overrun.is_none() {
            self.overrun = Some((motor, steps));
        }
        if b.dir_change {
            if let Some(m) = self.motors.get_mut(usize::from(motor)) {
                m.dir.set(b.forward);
                m.forward = Some(b.forward);
            }
            self.wait(TIMING.dir_setup_ticks);
        }
        // The evaluator bounds a sample to 128 steps (D1_LIMIT); the cap
        // only keeps the interrupt bounded should that ever be violated
        // (it is then an overrun fault anyway).
        for _ in 0..b.count.min(256) {
            if let Some(m) = self.motors.get_mut(usize::from(motor)) {
                m.step.set(true);
            }
            self.wait(TIMING.high_ticks);
            if let Some(m) = self.motors.get_mut(usize::from(motor)) {
                m.step.set(false);
            }
            self.wait(TIMING.low_ticks);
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
        FirmwareVersion::new(env!("CARGO_PKG_VERSION")).unwrap_or_default()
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
    fn set_fan(&mut self, fan: u8, on: bool) {
        if usize::from(fan) < board::FAN_COUNT
            && let Some(p) = self.held.get_mut(board::HEATER_COUNT + usize::from(fan))
        {
            p.set(on);
        }
    }
}
