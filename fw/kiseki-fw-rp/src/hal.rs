// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! fw-core's board traits for an RP2040 device.
//!
//! Motors (with `cfg(motors)`) through `stepper.rs`; heaters and PWM
//! outputs (`cfg(power)`) through `power.rs`; inputs (`cfg(inputs)`)
//! through `inputs.rs`. No toggle pins: that trait takes its "nothing
//! here" default, as every trait of a resource the image does not have
//! (the `motors-only` bench image has neither `power` nor `inputs`). The
//! eddy probe count comes from the board file (`cfg(eddy_probe_bus)`), the
//! ADC channels are the board's `thermistor`s (values from the ADC task,
//! `adc.rs`, shared with the STM32 image). The motion interrupt's half
//! ([`MotionHal`]) and thread mode's half ([`LinkHal`]) are two types of
//! one generic struct; neither holds a peripheral (the LED and the I2C
//! bus belong to their own tasks; the link half lends fw-core the LED
//! port, `neopixel.rs`). As on the STM32 images, the link half
//! drives heaters only off and sets no PWM output: that is fixed by its
//! type (`LINK` is a constant, checked below), and `motion.rs` stores
//! only a [`LinkHal`] on the link side.
//!
//! Device tick: the RP2040 system timer's raw low word (TIMERAWL), 1 MHz
//! from the watchdog tick generator, which embassy-rp's clock set-up feeds
//! from the crystal (RP2040 datasheet section 4.6.1). 1 µs per tick, a
//! 32-bit wrap every 2^32 µs = 71.6 min.

use kiseki_fw_core::{Clock, DeviceIdentity, EddyProbes, Leds, Pins, Sensors, StepOutput, Thermal};
use kiseki_proto::{FirmwareVersion, Tick};

/// Device tick rate (the system timer: 1 MHz).
pub const TICK_HZ: u32 = 1_000_000;

/// The device tick.
pub struct TickTimer;

impl TickTimer {
    /// The current device tick: the timer's raw low word (a single read,
    /// no latching, so safe from any context; datasheet 4.6.3 TIMERAWL).
    #[inline(always)]
    pub fn now_raw() -> u32 {
        embassy_rp::pac::TIMER.timerawl().read()
    }
}

/// The `motors-only` bench image's firmware version in identify.
const MOTORS_ONLY_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-motors");
/// The `bench-stream` image's firmware version in identify.
const BENCH_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-bench");
// They must fit the identify field (a longer one would be reported empty).
const _: () = assert!(
    MOTORS_ONLY_VERSION.len() <= kiseki_proto::identity::FIRMWARE_MAX
        && BENCH_VERSION.len() <= kiseki_proto::identity::FIRMWARE_MAX
);

/// The board as fw-core sees it: `LINK` false for the motion
/// interrupt's half, true for thread mode's (heaters only off, no PWM
/// output writes).
pub struct Hal<const LINK: bool> {
    /// The flash chip's 64-bit unique id (read once at boot).
    uid: [u8; 8],
    /// Per channel of the thermal report: sequence number of the last reading
    /// taken.
    #[cfg_attr(not(any(adc, rtd)), allow(dead_code))]
    adc_seen: [u16; crate::board::CHANNEL_COUNT],
    /// The burst step output (the motion interrupt's half uses it; the
    /// link half's stays empty).
    #[cfg(motors)]
    pub steps: crate::stepper::Steps,
    /// The LED port (`neopixel.rs`; the link half's only, its buffers in
    /// a static). Only in an image with the LED chain.
    #[cfg(neopixel)]
    leds: Option<&'static mut kiseki_fw_core::LedPort<crate::neopixel::Driver>>,
    /// The accelerometer's stream state (`accel.rs`; the link half's only,
    /// in a static). Only in an image with the accelerometer.
    #[cfg(accelerometer)]
    accel: Option<&'static mut kiseki_fw_core::AccelPort>,
}

/// The accelerometer stream state's storage ([`LinkHal::set_accel`]).
#[cfg(accelerometer)]
static ACCEL_PORT: static_cell::StaticCell<kiseki_fw_core::AccelPort> =
    static_cell::StaticCell::new();

/// The motion interrupt's half.
pub type MotionHal = Hal<false>;
/// Thread mode's half (fw-core's link core): heaters only off, no PWM
/// output writes.
pub type LinkHal = Hal<true>;

impl<const LINK: bool> Hal<LINK> {
    /// This half may turn a heater on or write a PWM output.
    const DRIVES_OUTPUTS: bool = !LINK;

    /// The half, with the device's unique id.
    pub const fn new(uid: [u8; 8]) -> Self {
        Self {
            uid,
            adc_seen: [0; crate::board::CHANNEL_COUNT],
            #[cfg(motors)]
            steps: crate::stepper::Steps::new(),
            #[cfg(neopixel)]
            leds: None,
            #[cfg(accelerometer)]
            accel: None,
        }
    }
}

// The link half can never turn a heater on or set a PWM output; the
// motion half can.
const _: () = assert!(!LinkHal::DRIVES_OUTPUTS && MotionHal::DRIVES_OUTPUTS);

impl<const LINK: bool> Clock for Hal<LINK> {
    #[inline(always)]
    fn now(&self) -> Tick {
        TickTimer::now_raw()
    }

    /// precise-pio: the motion tick's place on the SysTick grid
    /// (`pio_step::Steps::begin`), so that entry jitter and the intake's
    /// time never make one tick evaluate no sample and the next two (as
    /// the STM32 images). Every other image keeps the default (`now`).
    #[cfg(all(motors, step_precise_pio))]
    #[inline(always)]
    fn tick_time(&self) -> Tick {
        if LINK {
            TickTimer::now_raw()
        } else {
            self.steps.tick_at()
        }
    }

    /// `kiseki/link/stats`: the CAN controller's counters (the link half
    /// only: request handling, core 0's thread mode).
    #[cfg(link_can)]
    fn link_counters(&mut self) -> kiseki_proto::LinkStats {
        if LINK {
            crate::can_link::link_counters()
        } else {
            Default::default()
        }
    }

    /// `bench-stream`: the fast path's and the chore's ends for the tick
    /// statistics (the motion half only: fw-core marks only on core 1).
    #[cfg(feature = "bench-stream")]
    #[inline(always)]
    fn mark(&mut self, phase: kiseki_fw_core::TickPhase) {
        if !LINK {
            crate::tick_stats::mark(phase);
        }
    }

    /// `bench-stream`: `kiseki/system/timing` (the link half only: fw-core
    /// asks from request handling, core 0's thread mode).
    #[cfg(feature = "bench-stream")]
    fn timing(&mut self, page: u8, reset: bool) -> Option<kiseki_proto::TickTiming> {
        if LINK {
            crate::tick_stats::timing(page, reset)
        } else {
            None
        }
    }
}

impl<const LINK: bool> Pins for Hal<LINK> {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}

    #[cfg(inputs)]
    fn input_count(&self) -> u8 {
        crate::board::INPUTS.len() as u8
    }

    /// Electrical level (one SIO `GPIO_IN` load); the host's trigger
    /// condition holds the active level.
    #[cfg(inputs)]
    fn read_input(&mut self, input: u8) -> bool {
        crate::inputs::read(input)
    }

    /// Called by fw-core's request handling (thread mode) only.
    #[cfg(inputs)]
    fn configure_input(&mut self, input: u8, pull: Option<kiseki_proto::InputPull>) -> bool {
        crate::inputs::configure(input, pull)
    }
}

#[cfg(not(motors))]
impl<const LINK: bool> StepOutput for Hal<LINK> {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}

/// The motors (`stepper.rs`). Both halves answer `driver` and
/// `motor_available` from the build-time tables; only the motion half
/// steps and enables.
#[cfg(motors)]
impl<const LINK: bool> StepOutput for Hal<LINK> {
    /// A motor group image (`motor-groups`, `cfg(motor_groups)`): fw-core's
    /// group code compiled in on both halves (the link half forwards the
    /// requests to the motion half).
    #[cfg(motor_groups)]
    const MOTOR_GROUPS: bool = true;

    /// The image's group table (`board::MOTOR_GROUPS`, checked at build
    /// time: disjoint, driven, leader the lowest bit).
    #[cfg(motor_groups)]
    fn motor_groups(&self) -> [u8; kiseki_proto::MAX_MOTOR_GROUPS] {
        crate::board::MOTOR_GROUPS
    }

    /// Join or split in the step output (the motion half on core 1, in
    /// the motion tick's intake, every motor idle; the link half never
    /// gets the call).
    #[cfg(motor_groups)]
    fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        if LINK {
            return Err(kiseki_proto::MotorGroupError::NoSuchGroup);
        }
        self.steps.switch(group, join)
    }

    /// The limit with the groups of `joined` joined (the build-time
    /// table).
    #[cfg(motor_groups)]
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        Some(self.steps.grouping_limit(joined))
    }

    #[cfg(not(step_precise_pio))]
    fn step(&mut self, motor: u8, steps: i32) {
        self.steps.step(motor, steps);
    }

    #[cfg(not(step_precise_pio))]
    fn flush_steps(&mut self) {
        self.steps.flush();
    }

    /// precise-pio: never called (a timed back end gets `step_timed`).
    #[cfg(step_precise_pio)]
    fn step(&mut self, _motor: u8, _steps: i32) {}

    /// precise-pio: samples are evaluated `LEAD_TICKS` motion ticks
    /// ahead, as on the STM32 precise outputs (`pio_step.rs`).
    #[cfg(step_precise_pio)]
    #[inline(always)]
    fn step_lead(&self) -> u32 {
        kiseki_fw_support::step_interval::LEAD_TICKS * crate::motion::MOTION_TICK_TICKS
    }

    /// precise-pio: the sample encoded into its machine's FIFO at once
    /// (the motion half only; the link half never steps).
    #[cfg(step_precise_pio)]
    fn step_timed(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        if !LINK {
            self.steps.push(motor, steps, at, eval);
        }
    }

    /// precise-pio: a lock-out or `Shutdown`: the exact halt if the
    /// machines run, what they held dropped and counted
    /// (`pio_step::Steps::discard`).
    #[cfg(step_precise_pio)]
    fn discard_steps(&mut self) {
        if !LINK {
            self.steps.discard();
        }
    }

    fn set_enabled(&mut self, motor: u8, on: bool) {
        crate::stepper::set_enabled(motor, on);
    }

    fn driver(&self, motor: u8) -> Option<kiseki_proto::DriverInfo> {
        crate::stepper::driver(motor)
    }

    fn motor_available(&self, motor: u8) -> bool {
        crate::stepper::motor_available(motor)
    }

    fn step_both_edges(&self) -> bool {
        crate::board::STEP_BOTH_EDGES
    }
}

impl<const LINK: bool> Sensors for Hal<LINK> {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}

impl<const LINK: bool> Thermal for Hal<LINK> {
    fn adc_count(&self) -> u8 {
        crate::board::CHANNEL_COUNT as u8
    }
    fn adc_bits(&self) -> u8 {
        12
    }
    #[cfg(any(adc, rtd))]
    fn adc_read(&mut self, channel: u8) -> Option<u16> {
        let channel = usize::from(channel);
        let seen = self.adc_seen.get_mut(channel)?;
        #[cfg(rtd)]
        if let Some(i) = channel.checked_sub(crate::board::ADC_COUNT) {
            return crate::rtd::take(i, seen);
        }
        #[cfg(adc)]
        return crate::adc::take(channel, seen);
        #[cfg(not(adc))]
        None
    }
    /// The RTD converters' channels, after the ADC's.
    #[cfg(rtd)]
    fn adc_paced(&self, channel: u8) -> bool {
        usize::from(channel)
            .checked_sub(crate::board::ADC_COUNT)
            .is_some()
    }
    #[cfg(power)]
    fn heat_without_watchdog(&self) -> bool {
        crate::board::HEAT_WITHOUT_WATCHDOG
    }
    #[cfg(power)]
    fn heater_count(&self) -> u8 {
        crate::board::HEATERS.len() as u8
    }
    /// One SIO store. The link half drives only off (fw-core's link core
    /// forces heaters off on link loss and on a fault it raises; the
    /// motion half owns every other write).
    #[cfg(power)]
    fn set_heater(&mut self, heater: u8, on: bool) {
        if !on || Self::DRIVES_OUTPUTS {
            crate::power::set_heater(heater, on);
        }
    }
    #[cfg(power)]
    fn pwm_output_count(&self) -> u8 {
        crate::board::PWM_OUTPUTS.len() as u8
    }
    /// Software-PWM outputs: one SIO store (the motion half only).
    #[cfg(power)]
    fn set_pwm_output(&mut self, output: u8, on: bool) {
        if Self::DRIVES_OUTPUTS {
            crate::power::set_output(output, on);
        }
    }
    /// Fixed at build time (`board::PWM_OUTPUTS`).
    #[cfg(power)]
    fn pwm_output_hw(&self, output: u8) -> bool {
        crate::power::output_hw(output)
    }
    /// The slice channel's compare, from the next wrap (the motion half
    /// only).
    #[cfg(power)]
    fn set_pwm_output_duty(&mut self, output: u8, duty: u16) {
        if Self::DRIVES_OUTPUTS {
            crate::power::set_duty(output, duty);
        }
    }
}

/// The motion half has no LED chain: fw-core's LED requests are the link
/// core's.
impl Leds for MotionHal {}

/// The addressable LED chain is thread mode's (`neopixel.rs`); `None`
/// until `set_leds` (an image whose port could not be taken answers as
/// one without a chain).
#[cfg(neopixel)]
impl Leds for LinkHal {
    const LEDS: bool = true;
    fn led_info(&mut self) -> kiseki_proto::LedInfo {
        match self.leds.as_mut() {
            Some(p) => p.info(),
            None => kiseki_proto::LedInfo {
                chains: 0,
                max_bytes: 0,
                frames: 0,
                refused: 0,
            },
        }
    }
    fn led_write(&mut self, w: &kiseki_proto::LedWrite, now: Tick) -> bool {
        self.leds.as_mut().is_some_and(|p| p.write(w, now))
    }
    fn led_poll(&mut self, now: Tick) -> bool {
        self.leds.as_mut().is_some_and(|p| p.poll(now))
    }
}
/// No chain in this image: fw-core's LED requests are compiled out.
#[cfg(not(neopixel))]
impl Leds for LinkHal {}

#[cfg(neopixel)]
impl LinkHal {
    /// Install the LED port with its chain (`None`: the PIO program could
    /// not be made; the device then reports no chain).
    pub fn set_leds(
        &mut self,
        port: Option<&'static mut kiseki_fw_core::LedPort<crate::neopixel::Driver>>,
        chain: Option<crate::neopixel::Chain>,
    ) {
        self.leds = port;
        if let Some(p) = self.leds.as_mut() {
            p.drv_mut().0 = chain;
        }
    }
}

#[cfg(accelerometer)]
impl LinkHal {
    /// Install the accelerometer's stream state (once; without it the
    /// device reports no accelerometer).
    pub fn set_accel(&mut self) {
        self.accel = ACCEL_PORT.try_init_with(kiseki_fw_core::AccelPort::new);
    }
}

/// The accelerometer's stream is thread mode's, as the LED chain.
impl kiseki_fw_core::Accelerometers for MotionHal {}
#[cfg(accelerometer)]
impl kiseki_fw_core::Accelerometers for LinkHal {
    const ACCEL: bool = true;
    fn accel_count(&self) -> u8 {
        u8::from(self.accel.is_some())
    }
    fn accel_port(&mut self) -> Option<&mut kiseki_fw_core::AccelPort> {
        self.accel.as_deref_mut()
    }
    /// The CAN bit rate the image is built for: fw-core holds the stream to
    /// its share of it. A USB image shares no bus: 0.
    fn accel_bus_bit_rate(&self) -> u32 {
        #[cfg(link_can)]
        return crate::board::CAN_BITRATE;
        #[cfg(not(link_can))]
        0
    }
}
/// No accelerometer in this image: its requests are compiled out.
#[cfg(not(accelerometer))]
impl kiseki_fw_core::Accelerometers for LinkHal {}
/// No load-cell reader in the RP2040 images.
impl<const LINK: bool> kiseki_fw_core::LoadCells for Hal<LINK> {}

impl<const LINK: bool> EddyProbes for Hal<LINK> {
    const EDDY_PROBE: bool = cfg!(eddy_probe_bus);
    fn eddy_probe_count(&self) -> u8 {
        u8::from(cfg!(eddy_probe_bus))
    }
}

impl<const LINK: bool> DeviceIdentity for Hal<LINK> {
    fn unique_id(&self) -> &[u8] {
        &self.uid
    }

    fn device_id(&self) -> kiseki_proto::DeviceId {
        // The build script validated the override; matching the const
        // directly drops the derivation from an image with a baked id.
        // A chip-suffixed image appends `-xxxx` from the UID hash (the
        // first 4 hex digits of the Katapult CAN UUID; `-none` without one).
        match crate::board::DEVICE_ID_OVERRIDE {
            Some(s) if crate::board::DEVICE_ID_CHIP_SUFFIX => {
                kiseki_proto::identity::chip_suffixed_id(
                    s,
                    kiseki_proto::identity::uid_hash(&self.uid),
                )
            }
            Some(s) => kiseki_proto::DeviceId::new(s).unwrap_or_default(),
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
        // A test image from a placeholder board file says so, and so
        // does the `motors-only` bench image (heaters, fans and LEDs held
        // off, inputs not read): `0.1.0-motors`; the `bench-stream` image
        // (always `motors-only` as well): `0.1.0-bench`.
        let v = if crate::board::PLACEHOLDER {
            concat!(env!("CARGO_PKG_VERSION"), "-placeholder")
        } else if cfg!(feature = "bench-stream") {
            BENCH_VERSION
        } else if crate::board::MOTORS_ONLY {
            MOTORS_ONLY_VERSION
        } else if cfg!(rtd) {
            // Its channels are not the board's thermistors in order
            // (`kiseki_board::rtd::VERSION_SUFFIX`).
            concat!(env!("CARGO_PKG_VERSION"), "-rtd")
        } else {
            env!("CARGO_PKG_VERSION")
        };
        FirmwareVersion::new(v).unwrap_or_default()
    }
}
