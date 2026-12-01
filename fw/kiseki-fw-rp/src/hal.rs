// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! fw-core's board traits for a probe-only RP2040 device.
//!
//! No motors, toggle pins, inputs, heaters, fans or ADC sensors: every
//! trait takes its "nothing here" default; the probe count comes from the
//! board file (`cfg(probe_bus)`). The same type serves the motion
//! interrupt's half and thread mode's half (two instances; neither holds
//! a peripheral: the LED and the I2C bus belong to their own tasks).
//!
//! Device tick: the RP2040 system timer's raw low word (TIMERAWL), 1 MHz
//! from the watchdog tick generator, which embassy-rp's clock set-up feeds
//! from the crystal (RP2040 datasheet section 4.6.1). 1 µs per tick, a
//! 32-bit wrap every 2^32 µs = 71.6 min.

use kiseki_fw_core::{Clock, DeviceIdentity, Leds, Pins, Probes, Sensors, StepOutput, Thermal};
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

/// The board as fw-core sees it.
pub struct Hal {
    /// The flash chip's 64-bit unique id (read once at boot).
    uid: [u8; 8],
}

impl Hal {
    /// A half with the device's unique id.
    pub const fn new(uid: [u8; 8]) -> Self {
        Self { uid }
    }
}

impl Clock for Hal {
    #[inline(always)]
    fn now(&self) -> Tick {
        TickTimer::now_raw()
    }
}

impl Pins for Hal {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}

impl StepOutput for Hal {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}

impl Sensors for Hal {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}

impl Thermal for Hal {}

impl Leds for Hal {}

impl Probes for Hal {
    fn probe_count(&self) -> u8 {
        u8::from(cfg!(probe_bus))
    }
}

impl DeviceIdentity for Hal {
    fn unique_id(&self) -> &[u8] {
        &self.uid
    }

    fn device_id(&self) -> kiseki_proto::DeviceId {
        // The build script validated the override.
        match crate::board::DEVICE_ID_OVERRIDE.and_then(kiseki_proto::DeviceId::new) {
            Some(id) => id,
            None => kiseki_proto::identity::derive_device_id(&self.uid),
        }
    }

    fn firmware_version(&self) -> FirmwareVersion {
        // A test image from a placeholder board file says so.
        let v = if crate::board::PLACEHOLDER {
            concat!(env!("CARGO_PKG_VERSION"), "-placeholder")
        } else {
            env!("CARGO_PKG_VERSION")
        };
        FirmwareVersion::new(v).unwrap_or_default()
    }
}
