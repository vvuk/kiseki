// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bullet-fw-core` hardware traits for this chip family.
//!
//! Only the clock is real so far. Pins, step output and sensors report zero
//! resources, so fw-core answers every request for them with its typed "no
//! such ..." error (`PinError::NoSuchPin`, `SensorError::NoSuchSensor`,
//! `MotorError::NoSuchMotor` / `EnqueueError::NoSuchMotor`). Scheduled pin
//! toggles (blt-8ygf), the motion interrupt (blt-dram) and steppers
//! (blt-2twi) replace these stubs; nothing here assumes they stay empty.

use bullet_fw_core::{Clock, Pins, Sensors, StepOutput};
use bullet_proto::Tick;
use embassy_stm32::Peri;
use embassy_stm32::peripherals::TIM2;
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::low_level::Timer;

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

/// Everything fw-core needs from the board.
pub struct BoardHal {
    /// Device tick source.
    pub clock: TickTimer,
}

impl Clock for BoardHal {
    fn now(&self) -> Tick {
        self.clock.now()
    }
}

impl Pins for BoardHal {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}

impl StepOutput for BoardHal {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}

impl Sensors for BoardHal {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}
