// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Driver register jobs on a module socket's dedicated line (board
//! `driver "socket" { comm-pin }`, BTT Octopus DRIVERn_CS).
//!
//! One software single-wire UART (`kiseki_fw_support::sw_uart`) serves
//! every socket, one line at a time (fw-core runs one driver job at a
//! time). Why software and why the byte timing runs with interrupts masked:
//! `docs/tmc2209.md` "Socket lines". Lines idle as inputs with the MCU
//! pull-up (the board file names no resistor on DRIVERn_CS); a line is
//! driven only during a job, and fw-core issues jobs only for a socket the
//! host attached a module to (`kiseki/driver/attach`), so an SPI module or
//! a plain stepstick in another socket is never driven against.
//!
//! Concurrency: this is an Embassy task in thread mode. It takes a job
//! with `Device::take_socket_job` under the device lock, which refuses it
//! unless the device is quiet (`Device::socket_quiet`: no stream running
//! or queued, no stop group slot, no pin toggle scheduled; fw-core checks
//! the same at request time, and the check at take closes the gap). It
//! then runs the transaction busy-waiting **without** the device lock.
//! While the job is taken fw-core itself refuses stream starts, group
//! joins, trigger arms and pin toggles (`SocketBusy`), so the transaction
//! never overlaps anything timed by the motion tick, whichever task calls
//! `Device::handle`. Executor tasks (USB) wait for one transaction (under
//! 3 ms); the motion interrupt waits at most one masked section (one byte,
//! 87 us, or the final section of a read, at most
//! `Timing::masked_read_ticks` = 1.41 ms) while nothing is tick-timed.

use crate::board;
use crate::hal::{TICK_HZ, TickTimer};
use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::{debug, info};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pin, Pull, Speed};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, Line, Timing};
use kiseki_proto::DriverError;

/// Line baud rate. PROPOSED: the board bus's 115200 (datasheet range 9000
/// .. fCLK/16, p. 18); hardware test queue.
pub const BAUD: u32 = 115_200;

const TIMING: Timing = Timing {
    tick_hz: TICK_HZ,
    baud: BAUD,
};

/// How often the task looks for a job while idle.
const POLL: Duration = Duration::from_micros(500);

/// A socket line at rest: input with pull-up.
pub fn idle_line(pin: Peri<'static, impl Pin>) -> Flex<'static> {
    let mut f = Flex::new(pin);
    f.set_as_input(Pull::Up);
    f
}

/// One line during a job.
struct SocketLine<'a> {
    pin: &'a mut Flex<'static>,
    output: bool,
}

impl Line for SocketLine<'_> {
    fn now(&self) -> u32 {
        TickTimer::now_raw()
    }
    fn drive(&mut self, high: bool) {
        // Level first, then the mode: no glitch at the switch.
        if high {
            self.pin.set_high();
        } else {
            self.pin.set_low();
        }
        if !self.output {
            self.pin.set_as_output(Speed::Low);
            self.output = true;
        }
    }
    fn release(&mut self) {
        self.pin.set_as_input(Pull::Up);
        self.output = false;
    }
    fn is_high(&self) -> bool {
        self.pin.is_high()
    }
    fn masked<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        cortex_m::interrupt::free(|_| f(self))
    }
}

/// Run the socket lines forever.
pub async fn run(mut lines: [Option<Flex<'static>>; board::MOTOR_COUNT]) -> ! {
    info!(
        "socket driver lines {} at {} baud (software UART)",
        board::SOCKET_LINE_PINS,
        BAUD
    );
    loop {
        // Take and quiet check under one link lock: no request handled
        // in between (`LinkCtx::take_socket_job`).
        // A session end only ends the wait early (the queue is empty then).
        let _ = crate::outbox::wait_room(&motion::TX).await;
        let job = motion::with_link_at(crate::sites::Site::SocketBus, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.take_socket_job(&mut out)
        })
        .flatten();
        let Some(job) = job else {
            Timer::after(POLL).await;
            continue;
        };
        let r = match lines
            .get_mut(usize::from(job.motor))
            .and_then(Option::as_mut)
        {
            Some(pin) if job.socket => transact(pin, job.driver.address, job.op()),
            // A board-bus job in a socket-only build, or a motor without a
            // line: fw-core never issues these.
            _ => Err(DriverError::NoBus),
        };
        if let Err(e) = r {
            debug!(
                "socket line: motor {} reg {:#x}: {}",
                job.motor, job.reg, &e
            );
        }
        // A session end cancelled the job: finishing it is then a no-op.
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link_at(crate::sites::Site::SocketBus, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_driver_job(&l.hal, r, &mut out);
        });
    }
}

/// One datagram and, for a read, the reply.
fn transact(pin: &mut Flex<'static>, address: u8, op: tmc_uart::Op) -> Result<u32, DriverError> {
    let d = tmc_uart::build(address, op)?;
    let mut line = SocketLine { pin, output: false };
    let mut reply = [0u8; tmc_uart::REPLY_LEN];
    let rx: &mut [u8] = match op {
        tmc_uart::Op::Read { .. } => &mut reply,
        tmc_uart::Op::Write { .. } => &mut [],
    };
    let r = sw_uart::transact(&mut line, &TIMING, d.bytes(), rx);
    // Released on every path (sw_uart releases after transmitting; this
    // covers a future early return).
    line.release();
    r?;
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => tmc_uart::parse_reply(reg, &reply),
    }
}
