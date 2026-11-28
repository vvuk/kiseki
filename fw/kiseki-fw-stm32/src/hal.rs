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
use kiseki_fw_support::step::{self, PortWords, StepPin, StepTiming};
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

/// Write each used port's BSRR word (one store per port; a zero word
/// changes nothing).
fn write_words(used: &[(embassy_stm32::pac::gpio::Gpio, usize)], w: &PortWords) {
    for (gpio, port) in used {
        let word = w.0.get(*port).copied().unwrap_or(0);
        gpio.bsrr()
            .write_value(embassy_stm32::pac::gpio::regs::Bsrr(word));
    }
}

fn gpio_block(port: u8) -> Option<embassy_stm32::pac::gpio::Gpio> {
    use embassy_stm32::pac;
    Some(match port {
        0 => pac::GPIOA,
        1 => pac::GPIOB,
        2 => pac::GPIOC,
        3 => pac::GPIOD,
        4 => pac::GPIOE,
        5 => pac::GPIOF,
        _ => return None,
    })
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
    /// STEP as port and bit, for the parallel BSRR writes.
    step_pin: StepPin,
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
        let step_pin = StepPin {
            port: step.port(),
            pin: step.pin(),
            active_low: step_low,
        };
        Self {
            step_pin,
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
    /// Longest motion tick (interrupt body) in device ticks since the last
    /// [`BoardHal::take_tick_cost_max`].
    tick_cost_max: u32,
    /// Expected device-tick time of the next motion tick entry (rebased to
    /// the earliest phase seen), `None` before the first tick.
    tick_expected: Option<u32>,
    /// Largest lateness of a motion tick's entry versus its expected time,
    /// in device ticks, since the last [`BoardHal::take_tick_stats`].
    tick_late_max: u32,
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
            tick_cost_max: 0,
            tick_expected: None,
            tick_late_max: 0,
            handle_hold_max: 0,
            overrun_mon: step::OverrunMonitor::new(),
            inputs,
            held,
            _hiz: hiz,
            uid: embassy_stm32::uid::uid(),
            adc_seen: [0; board::ADC_COUNT],
        }
    }

    /// Busy-wait until the counter is `ticks` past `from` (bounded: TIM2
    /// always runs): at least `ticks - 1` full ticks after the read that
    /// gave `from` (it happened at an unknown phase of a tick).
    fn wait_from(&self, from: Tick, ticks: u32) {
        while self.clock.now().wrapping_sub(from) < ticks {}
    }

    /// Emit every buffered step: DIR of each motor whose direction changes
    /// (then one setup time), then parallel step slots. A motor whose
    /// buffer is empty is untouched.
    fn emit_pending(&mut self) {
        if self.pending.iter().all(|p| *p == 0) {
            return;
        }
        let mut counts = [0u32; board::MOTOR_COUNT];
        let mut pins = [StepPin {
            port: 0,
            pin: 0,
            active_low: false,
        }; board::MOTOR_COUNT];
        let mut dir_changed = false;
        let mut max = 0u32;
        for ((m, p), (c, sp)) in self
            .motors
            .iter_mut()
            .zip(self.pending.iter_mut())
            .zip(counts.iter_mut().zip(pins.iter_mut()))
        {
            *sp = m.step_pin;
            let Some(b) = step::plan(core::mem::take(p), m.forward) else {
                continue;
            };
            if b.dir_change {
                m.dir.set(b.forward);
                m.forward = Some(b.forward);
                dir_changed = true;
            }
            // The evaluator bounds a sample to 128 steps (D1_LIMIT); the cap
            // only keeps the interrupt bounded should that ever be violated
            // (it is then an overrun fault anyway).
            *c = b.count.min(256);
            max = max.max(*c);
        }
        // Slot words for every motor; a motor is dropped after its last
        // pulse. Only the ports that carry a STEP pin are written.
        let (mut on, mut off) = step::slot_words(&pins, &counts, 0);
        let mut used = [(embassy_stm32::pac::GPIOA, 0usize); step::PORTS];
        let mut n_used = 0;
        for (port, w) in on.0.iter().enumerate() {
            if *w != 0
                && let Some(g) = gpio_block(port as u8)
                && let Some(u) = used.get_mut(n_used)
            {
                *u = (g, port);
                n_used += 1;
            }
        }
        let used = used.get(..n_used).unwrap_or(&[]);
        if dir_changed {
            let t = self.clock.now();
            self.wait_from(t, TIMING.dir_setup_ticks);
        }
        // Runs of slots with the same set of motors: between two runs the
        // motors whose count is reached are dropped (inside a low time, which
        // only gets longer).
        let mut k = 0u32;
        while k < max {
            let next = step::next_count(&counts, k);
            self.pulse_run(used, &on, &off, next.saturating_sub(k));
            k = next;
            for (c, p) in counts.iter().zip(pins.iter()) {
                if *c == k {
                    on.remove(*p);
                    off.remove(*p);
                }
            }
        }
    }

    /// `n` step slots with fixed edge words. Each wait is timed from a
    /// counter read after the edge's write, so every high and low time is
    /// at least the wait (`StepTiming`); the low time after the last pulse
    /// is also the DIR hold time before a later DIR change. One port (the
    /// SKR Mini E3: every STEP on GPIOB) is one store per edge.
    fn pulse_run(
        &self,
        used: &[(embassy_stm32::pac::gpio::Gpio, usize)],
        on: &PortWords,
        off: &PortWords,
        n: u32,
    ) {
        use embassy_stm32::pac::gpio::regs::Bsrr;
        if let [(g, port)] = used {
            let w_on = Bsrr(on.0.get(*port).copied().unwrap_or(0));
            let w_off = Bsrr(off.0.get(*port).copied().unwrap_or(0));
            let bsrr = g.bsrr();
            for _ in 0..n {
                bsrr.write_value(w_on);
                let t = self.clock.now();
                self.wait_from(t, TIMING.high_ticks);
                bsrr.write_value(w_off);
                let t = self.clock.now();
                self.wait_from(t, TIMING.low_ticks);
            }
            return;
        }
        for _ in 0..n {
            write_words(used, on);
            let t = self.clock.now();
            self.wait_from(t, TIMING.high_ticks);
            write_words(used, off);
            let t = self.clock.now();
            self.wait_from(t, TIMING.low_ticks);
        }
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

    /// Record a motion tick's entry time (`start`, the interrupt's first
    /// statement, device ticks): its lateness versus the expected time
    /// (previous expected + one period). An entry earlier than expected
    /// rebases the expectation (the first ticks may themselves have been
    /// late), so the maximum is the worst delay seen against the best
    /// phase. Wrapping arithmetic; the timers share the core clock.
    pub fn note_tick_entry(&mut self, start: u32, period: u32) {
        let expected = match self.tick_expected {
            Some(e) => e,
            None => start,
        };
        // Signed distance of this entry from the expectation.
        let late = start.wrapping_sub(expected) as i32;
        let base = if late < 0 { start } else { expected };
        if late > 0 {
            self.tick_late_max = self.tick_late_max.max(late as u32);
        }
        self.tick_expected = Some(base.wrapping_add(period));
    }

    /// Record how long `Device::handle` held the device lock.
    #[cfg_attr(not(link_can), allow(dead_code))]
    pub fn note_handle_hold(&mut self, ticks: u32) {
        self.handle_hold_max = self.handle_hold_max.max(ticks);
    }

    /// Take (and reset) the largest tick entry lateness and the longest
    /// `Device::handle` hold since the last call.
    pub fn take_tick_stats(&mut self) -> (u32, u32) {
        (
            core::mem::take(&mut self.tick_late_max),
            core::mem::take(&mut self.handle_hold_max),
        )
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

    /// Buffer the sample's steps for `flush_steps`. A sample above the
    /// limit is still emitted in full and recorded as an overrun. A second
    /// sample for a motor before the flush (fw-core catching up after a
    /// late tick) first emits what is buffered, so samples stay in order.
    fn step(&mut self, motor: u8, steps: i32) {
        if steps == 0 {
            return;
        }
        if steps.unsigned_abs() > step::MAX_STEPS_PER_TICK && self.overrun.is_none() {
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
        self.emit_pending();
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
