// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one driver task: every
//! stepper driver register job of the image, whatever its transport.
//!
//! The build-time driver table (`board::DRIVER_ROUTE`, from the board file
//! and the printer config's socket modules) says per motor how its driver
//! is reached; the task takes fw-core's single driver job, looks the motor
//! up ([`kiseki_fw_support::driver_route::job_route`]) and runs the job on
//! that transport. It owns every transport the image builds, each only
//! when an entry uses it (`build.rs`):
//!
//! | route | transport | transaction |
//! |---|---|---|
//! | `Uart` (`cfg(driver_uart)`, STM32G0; STM32F103 single wire) | the board's USART driver bus | `driver_bus::transact` |
//! | `Line` (`cfg(driver_lines)`, STM32H7) | TIM6, TIM7, DMA2 streams 0/1 and the motor's line | `socket_bus::transact` |
//! | `Line` (`cfg(driver_lines)`, STM32F103CB) | TIM1, DMA1 channels 2/6 and the PA12 line | `socket_bus::transact` (`socket_bus_f1.rs`) |
//! | `Line` (`cfg(driver_lines)`, STM32F103xD/xE) | TIM6, TIM7, DMA2 channels 3/4 and the motor's line | `socket_bus::transact` (`socket_bus_f1hd.rs`) |
//! | `Line` (`cfg(driver_lines)`, STM32F4) | TIM1, TIM8, DMA2 streams 5/1 and the motor's line | `socket_bus::transact` (`socket_bus_f4.rs`) |
//! | `Spi` (`cfg(driver_spi)`) | the declared SPI bus and the motor's chip select | `driver_spi::transact` |
//!
//! So any mix of UART, line and SPI drivers on one device runs in one task,
//! one job at a time (fw-core has one job slot). A transport that could not
//! be set up (the UART's configuration refused, no line timing from the
//! timer clocks, a hardware SPI clock above 1 MHz) answers its jobs `Bus`:
//! those motors are never configured and stay gated. A job whose motor the
//! table does not route, or whose chip the route cannot carry, is answered
//! `NoBus` (fw-core takes every job's chip from the same table, so it
//! never issues one).
//!
//! Pins (taken at boot, before any driver traffic, and held for the life of
//! the image; `main.rs`): lines idle as inputs with pull-up, or driven
//! high where the board file says `idle="driven"`; SPI chip
//! selects (a soldered driver's `cs=` or a socket module's comm pin)
//! push-pull high (user decision 2026-12-08); a comm pin with no entry (a
//! socket without a module, an unused motor's) input with pull-up (user
//! decision 2026-12-08, the default of section 2.4); unused soldered SPI
//! drivers' chip selects push-pull high.
//!
//! Concurrency: thread mode. The job is taken and finished under the link
//! lock (`motion::with_link_at`, a few microseconds); the transaction runs
//! without it. Nothing here runs in the motion interrupt.

use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Level, Output, Pin, Pull, Speed};

/// A chip select: push-pull, high (deselected) from the start.
#[allow(dead_code)] // a board with no SPI driver has none
pub fn cs(pin: Peri<'static, impl Pin>) -> Output<'static> {
    Output::new(pin, Level::High, Speed::Medium)
}

/// A comm pin at rest: input with pull-up.
#[allow(dead_code)] // a board with no comm pin has none
pub fn idle(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_as_input(Pull::Up);
    f
}

/// A comm pin at rest: input with pull-down (`comm-pin-idle`).
#[allow(dead_code)] // only a config's `comm-pin-idle` names it
pub fn idle_pull_down(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_as_input(Pull::Down);
    f
}

/// A comm pin at rest: input, no pull (`comm-pin-idle`).
#[allow(dead_code)] // only a config's `comm-pin-idle` names it
pub fn idle_float(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_as_input(Pull::None);
    f
}

/// A comm pin at rest: push-pull output, low (`comm-pin-idle`).
#[allow(dead_code)] // only a config's `comm-pin-idle` names it
pub fn idle_low(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_low();
    f.set_as_output(Speed::Medium);
    f
}

/// A comm pin at rest: push-pull output, high (`comm-pin-idle`).
#[allow(dead_code)] // only a config's `comm-pin-idle` names it
pub fn idle_high(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_high();
    f.set_as_output(Speed::Medium);
    f
}

/// A driver's own single-wire line and its (port, pin), port A = 0 (the
/// line's DMA addresses its port's BSRR and IDR).
#[cfg(driver_lines)]
pub struct Line {
    pin: Flex<'static>,
    at: (u8, u8),
    /// Driven high between transfers (board `comm-pin ... idle="driven"`;
    /// the table builds it on the STM32F4 only).
    driven: bool,
}

/// The line on `pin`, idle (input with pull-up).
#[cfg(driver_lines)]
#[allow(dead_code)] // a board whose lines are all driven names none
pub fn line(pin: Peri<'static, impl Pin>, at: (u8, u8)) -> Line {
    Line {
        pin: idle(pin),
        at,
        driven: false,
    }
}

/// The line on `pin` of a board that pulls it down: driven high
/// (push-pull) from boot, released only for a read's reply
/// (`socket_bus_f4.rs`).
#[cfg(driver_lines)]
#[allow(dead_code)] // only a board with `idle="driven"` lines names it
pub fn line_driven(pin: Peri<'static, impl Pin>, at: (u8, u8)) -> Line {
    let mut f = Flex::new(pin);
    f.set_high();
    f.set_as_output(Speed::Low);
    Line {
        pin: f,
        at,
        driven: true,
    }
}

/// Log a line's state at rest as the port's registers hold it: mode and
/// pull (MODER: 0 input, 1 output; PUPDR: 1 pull-up), and the level read.
/// A pull-up line low at rest is held down from outside the MCU (an
/// unpowered driver or a pull-down on the board); its jobs then fail. A
/// driven line reading low is shorted or fought.
#[cfg(driver_lines)]
fn report_line(m: usize, l: &Line) {
    let (port, n) = l.at;
    let name = char::from(b'A'.saturating_add(port));
    let high = l.pin.is_high();
    #[cfg(any(chip_family = "h7", chip_family = "f4"))]
    if let Some(g) = crate::chip::gpio_block(port) {
        let i = usize::from(n);
        let mode = g.moder().read().moder(i).to_bits();
        let pull = g.pupdr().read().pupdr(i).to_bits();
        defmt::info!(
            "driver line of motor {=usize} (P{=char}{=u8}): MODER {=u8} PUPDR {=u8}, driven {=bool}, reads {=bool} at rest",
            m,
            name,
            n,
            mode,
            pull,
            l.driven,
            high
        );
    }
    #[cfg(not(any(chip_family = "h7", chip_family = "f4")))]
    defmt::info!(
        "driver line of motor {=usize} (P{=char}{=u8}): reads {=bool} at rest",
        m,
        name,
        n,
        high
    );
    if !high && l.driven {
        defmt::warn!(
            "driver line of motor {=usize} (P{=char}{=u8}) driven high but reads low: shorted or held down hard",
            m,
            name,
            n
        );
    } else if !high {
        defmt::warn!(
            "driver line of motor {=usize} (P{=char}{=u8}) low at rest with the pull-up on: driver unpowered (motor supply off) or pulled down on the board",
            m,
            name,
            n
        );
    }
}

#[cfg(drivers)]
pub use task::{Transports, run};

#[cfg(drivers)]
mod task {
    use crate::board;
    use crate::motion;
    use crate::outbox::ChannelOutbox;
    use embassy_time::{Duration, Timer};
    use kiseki_fw_core::DriverJob;
    use kiseki_fw_support::driver_route::dispatch;
    use kiseki_proto::DriverError;

    /// How often the task looks for a job while idle. A request then waits
    /// at most this long before its transaction starts.
    const POLL: Duration = Duration::from_micros(500);

    /// Every transport of the image's drivers.
    pub struct Transports<'d> {
        /// The UART driver bus; `None`: its configuration failed.
        #[cfg(driver_uart)]
        pub uart: Option<crate::driver_bus::Bus<'d>>,
        /// The lines' timers and DMA streams; `None`: no usable timing.
        #[cfg(driver_lines)]
        pub line_hw: Option<crate::socket_bus::Hw>,
        /// Per motor, its line (`Line` entries).
        #[cfg(driver_lines)]
        pub lines: &'d mut [Option<super::Line>; board::MOTOR_COUNT],
        /// The declared SPI bus.
        #[cfg(driver_spi)]
        pub spi: crate::driver_spi::Bus,
        /// Per motor, its chip select (`Spi` entries).
        #[cfg(driver_spi)]
        pub cs: [Option<embassy_stm32::gpio::Output<'static>>; board::MOTOR_COUNT],
        /// Ties `'d` when the UART is not built.
        #[cfg(not(driver_uart))]
        pub _d: core::marker::PhantomData<&'d ()>,
    }

    impl kiseki_fw_support::driver_route::Transports<DriverJob> for Transports<'_> {
        async fn uart(&mut self, _m: usize, job: &DriverJob) -> Result<u32, DriverError> {
            #[cfg(driver_uart)]
            return match self.uart.as_mut() {
                Some(u) => crate::driver_bus::transact(u, job.driver.address, job.op()).await,
                None => Err(DriverError::Bus),
            };
            #[cfg(not(driver_uart))]
            {
                let _ = job;
                Err(DriverError::NoBus)
            }
        }

        async fn line(&mut self, m: usize, job: &DriverJob) -> Result<u32, DriverError> {
            #[cfg(driver_lines)]
            return match (
                self.lines.get_mut(m).and_then(Option::as_mut),
                self.line_hw.as_ref(),
            ) {
                (Some(l), Some(hw)) => {
                    // A line at rest must read high (the module's idle
                    // level). Low with the MCU pull-up on: the driver is
                    // unpowered or the board pulls the line down, and the
                    // transaction fails (`BadEcho`: the line falls at
                    // release).
                    let rests_low = l.pin.is_low();
                    #[cfg(chip_family = "f4")]
                    let r = crate::socket_bus::transact(
                        hw,
                        &mut l.pin,
                        l.at,
                        l.driven,
                        job.driver.address,
                        job.op(),
                    )
                    .await;
                    #[cfg(not(chip_family = "f4"))]
                    let r = crate::socket_bus::transact(
                        hw,
                        &mut l.pin,
                        l.at,
                        job.driver.address,
                        job.op(),
                    )
                    .await;
                    if rests_low && r.is_err() {
                        defmt::warn!(
                            "driver line of motor {=usize} (P{=char}{=u8}) was low at rest: driver unpowered, pulled down on the board (`idle=\"driven\"`) or shorted",
                            m,
                            char::from(b'A'.saturating_add(l.at.0)),
                            l.at.1
                        );
                    }
                    r
                }
                (Some(_), None) => Err(DriverError::Bus),
                (None, _) => Err(DriverError::NoBus),
            };
            #[cfg(not(driver_lines))]
            {
                let _ = (m, job);
                Err(DriverError::NoBus)
            }
        }

        async fn spi(&mut self, m: usize, job: &DriverJob) -> Result<u32, DriverError> {
            #[cfg(driver_spi)]
            return match self.cs.get_mut(m).and_then(Option::as_mut) {
                Some(cs) => crate::driver_spi::transact(&mut self.spi, cs, job.spi_op()),
                None => Err(DriverError::NoBus),
            };
            #[cfg(not(driver_spi))]
            {
                let _ = (m, job);
                Err(DriverError::NoBus)
            }
        }
    }

    /// Run every driver job forever.
    pub async fn run(mut t: Transports<'_>) -> ! {
        defmt::info!(
            "driver task: routes {=[?]} on pins {=[?]}",
            board::DRIVER_ROUTE.map(|r| r as u8),
            board::DRIVER_PINS
        );
        #[cfg(driver_uart)]
        defmt::info!(
            "driver bus {} at {} baud",
            board::DRIVER_BUS,
            crate::driver_bus::BAUD
        );
        #[cfg(driver_lines)]
        {
            defmt::info!(
                "driver lines at {} baud (timer-paced DMA)",
                crate::socket_bus::BAUD
            );
            for (m, l) in t.lines.iter().enumerate() {
                if let Some(l) = l {
                    super::report_line(m, l);
                }
            }
        }
        #[cfg(driver_spi)]
        defmt::info!("driver SPI bus {}", crate::driver_spi::Bus::describe());
        loop {
            // A session end only ends the wait early (the queue is empty then).
            let _ = crate::outbox::wait_room(&motion::TX).await;
            let job =
                motion::with_link_at(crate::sites::Site::DriverBus, |l| l.ctx.take_driver_job())
                    .flatten();
            let Some(job) = job else {
                Timer::after(POLL).await;
                continue;
            };
            let r = dispatch(
                &mut t,
                &board::DRIVER_ROUTE,
                job.motor,
                job.driver.kind.spi(),
                &job,
            )
            .await;
            if let Err(e) = r {
                defmt::debug!("driver: motor {} reg {:#x}: {}", job.motor, job.reg, &e);
            }
            // A session end cancelled the job: finishing it is then a no-op.
            let _ = crate::outbox::wait_room(&motion::TX).await;
            motion::with_link_at(crate::sites::Site::DriverBus, |l| {
                let mut out = ChannelOutbox::new(&motion::TX);
                l.ctx.finish_driver_job(&l.hal, r, &mut out);
            });
        }
    }
}
