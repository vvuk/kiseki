// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The TMC2209 single-wire UART bus (`uart-bus` with mode
//! `"single-wire-resistor"` in the board file).
//!
//! Electrical: the MCU's TX joins the drivers' shared PDN_UART line through
//! a resistor (SKR Mini E3 V3.0: 100R + 1K), RX taps the line (100R). This
//! is the datasheet's figure 4.1 (TMC2209 datasheet Rev. 1.08, p. 20). So
//! the USART runs in ordinary full-duplex mode: TX idles high through the
//! resistor, a replying driver overrides it, and RX receives **every byte we
//! transmit** as well as the reply ("all transmitted data also is received
//! by the RXD input", section 4.4, p. 21). Each transaction therefore reads
//! back its own bytes first and compares them ([`tmc_uart::check_echo`]):
//! a missing or wrong echo is a wiring fault or a collision (`BadEcho`).
//!
//! Timing (chapter 4, pp. 18-19): 8N1 at [`BAUD`] (datasheet range 9000 ..
//! fCLK/16 = 750 kBaud at 12 MHz); bytes of one datagram go out back to
//! back from the interrupt-driven TX buffer (a pause above 63 bit times
//! would reset the driver's receiver); before each datagram the line is
//! left idle for [`tmc_uart::RECOVERY_BITS`] bit times, the recovery time
//! the datasheet requires after an error, so a failed transaction never
//! spoils the next. The reply comes SENDDELAY after the request (8 to 120
//! bit times); [`tmc_uart::read_timeout_us`] covers the longest.
//!
//! The datagram exchange itself is shared with the RP2040
//! (`kiseki_fw_core::tmc_uart_bus::transact`, generic over `embedded-io-async`).
//!
//! Concurrency: the one driver task (`drivers.rs`) takes a job from fw-core
//! (`LinkCtx::take_driver_job`, a few microseconds under the link lock),
//! runs [`transact`] **without** the lock, then hands the result back
//! (`LinkCtx::finish_driver_job`, under the lock), which sends the reply.
//! The motion interrupt is never blocked by the bus. The UART's
//! own interrupt is masked while the device lock is held (critical
//! section); a motion tick costs well under one byte time (87 us at 115200),
//! so the RX register does not overrun; if it did, the transaction fails
//! with `Bus` and the host retries.

use kiseki_fw_core::{tmc_uart, tmc_uart_bus};
use kiseki_proto::DriverError;

/// Bus baud rate. PROPOSED: well inside the datasheet range, with margin
/// for the RC of the series resistors and the line; hardware test queue.
pub const BAUD: u32 = 115_200;

/// The bus as the driver task holds it: the buffered USART, or on the
/// STM32F103's single wire the USART with its pin switching
/// ([`F1HalfDuplex`]).
#[cfg(not(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx")))]
pub type Bus<'d> = embassy_stm32::usart::BufferedUart<'d>;
/// See above.
#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
pub type Bus<'d> = F1HalfDuplex<'d>;

/// One datagram, its echo and (for a read) the reply.
/// Not an `async fn`: the shared future is returned as it is, so the
/// driver task's state is the transaction's alone.
pub fn transact<'a>(
    uart: &'a mut Bus<'_>,
    address: u8,
    op: tmc_uart::Op,
) -> impl core::future::Future<Output = Result<u32, DriverError>> + 'a {
    tmc_uart_bus::transact::<_, BAUD>(uart, address, op)
}

#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
pub use f1::F1HalfDuplex;

/// The single-wire bus on the STM32F103 (`uart-bus` mode `"single-wire"`
/// on a USART's TX pin; the Sovol SV06 ACE toolhead's extruder on USART3,
/// PB10).
///
/// The USART runs half duplex (CR3.HDSEL: RX is taken from the TX pin,
/// and TX "is always released when no data is transmitted", RM0008 Rev
/// 21, section 27.3.10, p. 807). The same section requires the pin to be
/// "a floating input (or output high open-drain) when not driven by the
/// USART". An F1 pin has no pull-up in its output modes (CNF/MODE, RM0008
/// Table 20, p. 161), so an open-drain line would float between datagrams
/// unless the board pulls it up, which is not known for any board here.
/// So the pin is an **input with pull-up** (CNF 10, ODR 1) whenever we
/// do not send, which the USART's receiver reads through the pin's input
/// path, and **alternate function push-pull** (MODE 11, CNF 10) only while
/// a datagram goes out:
///
/// * `write`: pin to alternate function, the bytes into the USART, wait
///   for the transmission to complete (TC, bounded by
///   [`tmc_uart::write_timeout_us`]), pin back to input with pull-up;
/// * `read`, `read_ready`: the USART's, unchanged. The receiver stays on
///   (`HalfDuplexReadback::Readback`), so our own bytes come back as the
///   echo ([`tmc_uart::check_echo`]).
///
/// The transmitter is enabled once at construction, while the pin is still
/// an input (TE sends one idle frame, RM0008 section 27.3.2, p. 793, which
/// then reaches nobody), so a datagram never starts from a disabled
/// transmitter's level.
///
/// **Release.** `write` does not yield between queueing the datagram and
/// releasing the pin: thread mode polls the transmission in a loop
/// ([`kiseki_fw_support::spin_poll`], interrupts enabled) until the
/// USART's interrupt has seen TC, then releases the pin at once. So only
/// interrupts delay the release, never other thread-mode work (the 1 ms
/// ADC read busy-waits about 21 us per channel, the link's frame handling,
/// USB packets): those cannot run while the driver task spins. Figures on
/// the STM32F103 at 72 MHz and 115200 baud:
///
/// * the module replies SENDDELAY after our last stop bit: 8 bit times =
///   69 us at the reset value 0..1, 24 = 208 us at the 2 the host writes
///   first in every bring-up;
/// * without preemption the release comes a few us after the stop bit
///   (the USART interrupt's entry and body, one poll, the CRH write;
///   estimated, hwtest 443 measures it);
/// * the motion tick (SysTick, above the HAL level) can delay it by one
///   tick body, at most 87.5 us at 10 kHz before the overrun guard trips
///   (`tick_guard`); the HAL interrupts (USB, the time driver, the USART)
///   run one at a time at one level, so the USART's own waits behind
///   at most the one running.
///
/// At SENDDELAY 2 a whole tick body plus HAL interrupts leaves over
/// 100 us of margin. At the reset SENDDELAY (a read after a module reset,
/// e.g. a motor-supply cycle, before the host rewrites SLAVECONF) a tick
/// body longer than about 65 us at the moment of TC still overlaps the
/// module's start bit with our push-pull high for up to about 20 us: the
/// read fails (`NoReply`, `BadCrc`, `BadReply`), never with wrong data
/// (CRC), and the host retries. This is the bound of the F4's socket lines
/// (`socket_bus_f4.rs`), which also spin in thread mode.
///
/// Cost: the driver task holds thread mode while a datagram goes out,
/// 0.35 ms for a read request and 0.69 ms for a write (plus preemption),
/// at most [`tmc_uart::write_timeout_us`] (2.39 ms) if TC never comes.
#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
mod f1 {
    use super::{BAUD, tmc_uart};
    use crate::board;
    use embassy_stm32::pac;
    use embassy_stm32::usart::{BufferedUart, Error};
    use kiseki_fw_support::spin_poll;

    /// The bus pin's port block (a board pin is on a port the chip has:
    /// checked when the image is compiled).
    const PORT: pac::gpio::Gpio = match crate::chip::gpio_block(board::DRIVER_UART_PIN.0) {
        Some(g) => g,
        None => panic!("driver bus pin on a port the F103 build does not map"),
    };

    /// The USART (on [`board::DRIVER_UART_PIN`]).
    pub struct F1HalfDuplex<'d> {
        uart: BufferedUart<'d>,
        port: pac::gpio::Gpio,
        n: usize,
    }

    impl<'d> F1HalfDuplex<'d> {
        /// Take the half-duplex USART built on the bus pin: pin to input
        /// with pull-up, transmitter on.
        pub fn new(uart: BufferedUart<'d>) -> Self {
            let s = Self {
                uart,
                port: PORT,
                n: usize::from(board::DRIVER_UART_PIN.1),
            };
            s.release();
            board::DRIVER_UART_REGS.cr1().modify(|w| w.set_te(true));
            s
        }

        /// Input with pull-up (CNF 10 with ODR 1; RM0008 Table 20, p. 161).
        fn release(&self) {
            if self.n < 16 {
                self.port.bsrr().write(|w| w.set_bs(self.n, true));
                self.port.cr(self.n / 8).modify(|w| {
                    w.set_mode(self.n % 8, pac::gpio::vals::Mode::INPUT);
                    w.set_cnf_in(self.n % 8, pac::gpio::vals::CnfIn::PULL);
                });
            }
        }

        /// Alternate function push-pull, to the USART's TX.
        fn drive(&self) {
            crate::chip::pin_alternate(self.port, self.n, 0);
        }
    }

    impl embedded_io_async::ErrorType for F1HalfDuplex<'_> {
        type Error = Error;
    }

    impl embedded_io_async::Read for F1HalfDuplex<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
            embedded_io_async::Read::read(&mut self.uart, buf).await
        }
    }

    impl embedded_io_async::ReadReady for F1HalfDuplex<'_> {
        fn read_ready(&mut self) -> Result<bool, Error> {
            embedded_io_async::ReadReady::read_ready(&mut self.uart)
        }
    }

    impl embedded_io_async::Write for F1HalfDuplex<'_> {
        /// The whole of `buf` (one datagram, at most the TX buffer) out and
        /// complete, the pin released again whatever happened.
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Error> {
            self.drive();
            let deadline = embassy_time::Instant::now()
                + embassy_time::Duration::from_micros(u64::from(tmc_uart::write_timeout_us(BAUD)));
            // Thread mode spins (interrupts enabled) until TC: see the
            // module docs, "Release".
            let uart = &mut self.uart;
            let sent = spin_poll::until_ready(
                async {
                    uart.write_all(buf).await?;
                    uart.flush().await
                },
                || embassy_time::Instant::now() >= deadline,
            );
            self.release();
            match sent {
                Some(Ok(())) => Ok(buf.len()),
                Some(Err(e)) => Err(e),
                // TC never came: report it as a framing fault (the task
                // answers `Bus`). Bytes still in the TX ring drain while
                // the pin is an input and reach nobody; the next datagram
                // queues behind any that remain and fails its echo at
                // worst (`BadEcho`), then the bus is clean again.
                None => Err(Error::Framing),
            }
        }

        async fn flush(&mut self) -> Result<(), Error> {
            Ok(())
        }
    }
}
