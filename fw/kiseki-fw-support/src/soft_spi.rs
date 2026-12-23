// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The driver register bus over SPI (ksk-fu66, ksk-4jik): a bit-banged
//! SPI master on plain GPIO pins ([`SoftSpi`]) and the transaction a
//! driver register job runs ([`datagrams`]), both over the `embedded-hal`
//! 1.0 traits, so the job does not care whether the bus is a hardware SPI
//! peripheral (embassy's blocking `Spi` implements the same
//! [`SpiBus`]) or these pins.
//!
//! **Mode 3** (TMC5160 datasheet Rev. 1.17 section 4.3, p. 25: "Usually
//! this SPI timing is referred to as SPI MODE 3"): SCK idles high; the
//! chip latches SDI on the rising edge and drives SDO after the falling
//! edge (4.2, p. 24). Per bit, most significant first: SCK low, MOSI set,
//! half a period, MISO sampled, SCK high, half a period. The chip's SDO is
//! valid tDO <= tFILT + 5 ns (35 ns at most) after the falling edge and it
//! needs tDU, tDH >= 10 ns around the rising edge (p. 25), far inside half
//! a period of this master.
//!
//! **Clock.** The half period is the caller's ([`SoftSpi::new`]): the
//! firmware passes 500 ns to a delay that waits at least that long, so SCK
//! runs at 1 MHz at most (GPIO writes only make it slower), a quarter of
//! the 4 MHz the TMC5160 allows on its internal clock (p. 25). The master
//! never masks interrupts: an interrupt in the middle of a bit stretches
//! that half period, which a synchronous slave does not mind. It runs in
//! thread mode, outside the motion interrupt, never from it.
//!
//! **Chip select** between datagrams ([`datagrams`]): high for at least
//! [`CS_HIGH_NS`] (the chip needs tCSH > 2 tCLK + 10 ns, about 180 ns at
//! 12 MHz, p. 25) and the command is latched at its rising edge (p. 24).
//!
//! **A sensor's bus** ([`SoftSpiDevice`]): the same master with a chip
//! select as the async `SpiDevice` the accelerometer task takes, for a
//! sensor on pins no SPI peripheral has. Mode 3 is also the ADXL345's and
//! the LIS2DW12's, the only mode built. Its half period comes from the
//! chip's clock ([`half_period_ns`]).

pub use embedded_hal::delay::DelayNs;
pub use embedded_hal::digital::{InputPin, OutputPin};
pub use embedded_hal::spi::{ErrorKind, ErrorType, SpiBus};

use core::task::Poll;
use embedded_hal_async::spi::{Operation, SpiDevice};

/// Half an SCK period the firmware uses, ns (SCK at most 1 MHz).
pub const HALF_PERIOD_NS: u32 = 500;

/// Half an SCK period for a clock of at most `hz`, ns (rounded up).
/// `u32::MAX` for 0.
pub const fn half_period_ns(hz: u32) -> u32 {
    if hz == 0 {
        return u32::MAX;
    }
    500_000_000u32.div_ceil(hz)
}

/// Chip select high time between two datagrams, ns.
pub const CS_HIGH_NS: u32 = 1_000;

/// Wait after chip select falls before the first SCK edge, ns: the chip
/// needs tCC >= 10 ns between a CSN change and an SCK edge (p. 25); two
/// GPIO stores in a row can land closer than that on a fast core.
pub const CS_SETUP_NS: u32 = HALF_PERIOD_NS;

/// The SCK frequency embassy-stm32 0.6.0's hardware SPI runs at for a
/// requested `freq_hz` on a `kernel_hz` kernel clock: its divider choice
/// (`src/spi/mod.rs` `compute_baud_rate`, lines 1204-1218, a power of two
/// from 2 to 256 chosen by bands of `kernel / freq`), which is not always
/// at or below the request (80 MHz kernel, 1 MHz asked: / 64 = 1.25 MHz).
/// `None` for a request above the kernel clock (embassy panics there).
/// The firmware asserts with this at compile time that its bus clock is
/// at most [`HALF_PERIOD_NS`]'s 1 MHz, and checks the peripheral's own
/// figure at start-up.
pub const fn embassy_spi_hz(kernel_hz: u32, freq_hz: u32) -> Option<u32> {
    let ratio = match kernel_hz.checked_div(freq_hz) {
        Some(r) => r,
        None => return None,
    };
    let div = match ratio {
        0 => return None,
        1..=2 => 2,
        3..=5 => 4,
        6..=11 => 8,
        12..=23 => 16,
        24..=39 => 32,
        40..=95 => 64,
        96..=191 => 128,
        _ => 256,
    };
    kernel_hz.checked_div(div)
}

/// Bytes in one TMC5160 datagram (40 bits, p. 23).
pub const DATAGRAM_LEN: usize = 5;

/// A bit-banged SPI master, mode 3, MSB first.
pub struct SoftSpi<Sck, Mosi, Miso, D> {
    sck: Sck,
    mosi: Mosi,
    miso: Miso,
    delay: D,
    half_ns: u32,
}

impl<Sck: OutputPin, Mosi: OutputPin, Miso: InputPin, D: DelayNs> SoftSpi<Sck, Mosi, Miso, D> {
    /// Master on the pins; SCK is driven high (idle in mode 3) at once.
    /// `half_ns`: half an SCK period ([`HALF_PERIOD_NS`]).
    pub fn new(mut sck: Sck, mosi: Mosi, miso: Miso, delay: D, half_ns: u32) -> Self {
        let _ = sck.set_high();
        Self {
            sck,
            mosi,
            miso,
            delay,
            half_ns,
        }
    }

    fn byte(&mut self, out: u8) -> Result<u8, ErrorKind> {
        let mut inp = 0u8;
        for bit in (0..8).rev() {
            self.sck.set_low().map_err(|_| ErrorKind::Other)?;
            if out & (1 << bit) != 0 {
                self.mosi.set_high()
            } else {
                self.mosi.set_low()
            }
            .map_err(|_| ErrorKind::Other)?;
            self.delay.delay_ns(self.half_ns);
            let high = self.miso.is_high().map_err(|_| ErrorKind::Other)?;
            self.sck.set_high().map_err(|_| ErrorKind::Other)?;
            inp = (inp << 1) | u8::from(high);
            self.delay.delay_ns(self.half_ns);
        }
        Ok(inp)
    }
}

impl<Sck, Mosi, Miso, D> ErrorType for SoftSpi<Sck, Mosi, Miso, D> {
    type Error = ErrorKind;
}

impl<Sck: OutputPin, Mosi: OutputPin, Miso: InputPin, D: DelayNs> SpiBus
    for SoftSpi<Sck, Mosi, Miso, D>
{
    fn read(&mut self, words: &mut [u8]) -> Result<(), ErrorKind> {
        for w in words.iter_mut() {
            *w = self.byte(0)?;
        }
        Ok(())
    }

    fn write(&mut self, words: &[u8]) -> Result<(), ErrorKind> {
        for &w in words {
            self.byte(w)?;
        }
        Ok(())
    }

    fn transfer(&mut self, read: &mut [u8], write: &[u8]) -> Result<(), ErrorKind> {
        let n = read.len().max(write.len());
        for i in 0..n {
            let r = self.byte(write.get(i).copied().unwrap_or(0))?;
            if let Some(slot) = read.get_mut(i) {
                *slot = r;
            }
        }
        Ok(())
    }

    fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), ErrorKind> {
        for w in words.iter_mut() {
            *w = self.byte(*w)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// Why a transaction failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusFault {
    /// The SPI bus reported an error (hardware: mode fault, overrun).
    Spi,
    /// The chip select pin reported an error.
    Cs,
}

/// Run `out` as consecutive datagrams on `bus`, each with `cs` low for the
/// whole datagram (the first clock edge at least [`CS_SETUP_NS`] after it
/// falls) and high at least [`CS_HIGH_NS`] after it (also after the last
/// one). Returns what the chip shifted back for each, in order. `cs` is
/// high again on every return, error or not.
pub fn datagrams<B: SpiBus<u8>, C: OutputPin, D: DelayNs, const N: usize>(
    bus: &mut B,
    cs: &mut C,
    delay: &mut D,
    out: [[u8; DATAGRAM_LEN]; N],
) -> Result<[[u8; DATAGRAM_LEN]; N], BusFault> {
    let mut back = out;
    for d in back.iter_mut() {
        if cs.set_low().is_err() {
            let _ = cs.set_high();
            return Err(BusFault::Cs);
        }
        delay.delay_ns(CS_SETUP_NS);
        let r = bus.transfer_in_place(d).and_then(|()| bus.flush());
        let up = cs.set_high();
        delay.delay_ns(CS_HIGH_NS);
        r.map_err(|_| BusFault::Spi)?;
        up.map_err(|_| BusFault::Cs)?;
    }
    Ok(back)
}

/// Chip select back high when dropped.
struct Deselect<'a, Cs: OutputPin>(&'a mut Cs);

impl<Cs: OutputPin> Drop for Deselect<'_, Cs> {
    fn drop(&mut self) {
        let _ = self.0.set_high();
    }
}

/// A [`SoftSpi`] and one chip select as an async `SpiDevice`.
///
/// A transaction runs to its end without waiting (the core clocks every
/// bit, in thread mode, interrupts on), then yields once: the executor's
/// other tasks run between two transactions, so what holds them up is one
/// transaction (7 bytes for a FIFO entry), not a whole FIFO. A caller's
/// timeout can only drop it at that yield, with chip select already high:
/// when interrupts stretched the clocking itself past the timeout.
/// Chip select is low for one transaction, half a period or more before
/// the first clock edge and after the last, and high a whole period or
/// more after it.
///
/// Only `TransferInPlace` is served (the accelerometer task uses nothing
/// else); any other operation is `ErrorKind::Other`.
pub struct SoftSpiDevice<Sck, Mosi, Miso, Cs, D> {
    spi: SoftSpi<Sck, Mosi, Miso, D>,
    cs: Cs,
}

impl<Sck, Mosi, Miso, Cs, D> SoftSpiDevice<Sck, Mosi, Miso, Cs, D>
where
    Sck: OutputPin,
    Mosi: OutputPin,
    Miso: InputPin,
    Cs: OutputPin,
    D: DelayNs,
{
    /// The device on `spi`; `cs` is driven high at once.
    pub fn new(spi: SoftSpi<Sck, Mosi, Miso, D>, mut cs: Cs) -> Self {
        let _ = cs.set_high();
        Self { spi, cs }
    }

    fn run(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let Self { spi, cs } = self;
        let half = spi.half_ns;
        let cs = Deselect(cs);
        cs.0.set_low().map_err(|_| ErrorKind::ChipSelectFault)?;
        spi.delay.delay_ns(half);
        for op in ops.iter_mut() {
            match op {
                // Ends half a period after the last rising edge.
                Operation::TransferInPlace(buf) => spi.transfer_in_place(buf)?,
                _ => return Err(ErrorKind::Other),
            }
        }
        cs.0.set_high().map_err(|_| ErrorKind::ChipSelectFault)
    }
}

impl<Sck, Mosi, Miso, Cs, D> ErrorType for SoftSpiDevice<Sck, Mosi, Miso, Cs, D> {
    type Error = ErrorKind;
}

impl<Sck, Mosi, Miso, Cs, D> SpiDevice for SoftSpiDevice<Sck, Mosi, Miso, Cs, D>
where
    Sck: OutputPin,
    Mosi: OutputPin,
    Miso: InputPin,
    Cs: OutputPin,
    D: DelayNs,
{
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let r = self.run(ops);
        self.spi.delay.delay_ns(self.spi.half_ns);
        self.spi.delay.delay_ns(self.spi.half_ns);
        yield_once().await;
        r
    }
}

/// Pending once, woken at once: every other ready task runs first.
async fn yield_once() {
    let mut yielded = false;
    core::future::poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

#[cfg(test)]
#[path = "soft_spi_device_tests.rs"]
mod device_tests;

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::cell::RefCell;
    use core::convert::Infallible;
    use std::rc::Rc;
    use std::vec::Vec;

    /// A pin-level TMC5160 SPI slave (datasheet Rev. 1.17 pp. 23-25): a
    /// 40-bit shift register that latches SDI on rising SCK edges while
    /// CSN is low and shifts SDO out after falling edges; at CSN rising it
    /// takes the last 40 bits as the command and prepares the next reply
    /// (status byte + the data of this command: the register for a read,
    /// the written value for a write). Records protocol violations.
    #[derive(Default)]
    struct Chip {
        sck: bool,
        cs_low: bool,
        mosi: bool,
        shift_in: u64,
        bits_in: u32,
        shift_out: u64,
        regs: std::collections::BTreeMap<usize, u32>,
        status: u8,
        /// Commands latched, as (address byte, data).
        commands: Vec<(u8, u32)>,
        /// Rising edges seen while CSN was high, falling SCK while CSN
        /// rose, mode errors.
        violations: Vec<&'static str>,
        /// MISO forced high (no chip).
        absent: bool,
    }

    impl Chip {
        fn miso(&self) -> bool {
            if self.absent {
                return true;
            }
            self.cs_low && (self.shift_out >> 39) & 1 != 0
        }
        fn set_sck(&mut self, high: bool) {
            if high == self.sck {
                return;
            }
            self.sck = high;
            if !self.cs_low {
                return;
            }
            if high {
                self.shift_in = (self.shift_in << 1) | u64::from(self.mosi);
                self.bits_in += 1;
            } else if self.bits_in > 0 {
                // SDO follows the falling edge: next bit.
                self.shift_out <<= 1;
            }
        }
        fn set_cs(&mut self, low: bool) {
            if low == self.cs_low {
                return;
            }
            if low && !self.sck {
                self.violations.push("CS fell with SCK low (not mode 3)");
            }
            self.cs_low = low;
            if low {
                self.bits_in = 0;
            } else {
                if !self.sck {
                    self.violations.push("CS rose with SCK low");
                }
                if self.bits_in < 40 {
                    self.violations.push("short datagram");
                    return;
                }
                let cmd = self.shift_in & 0xFF_FFFF_FFFF;
                let addr = (cmd >> 32) as u8;
                let data = cmd as u32;
                self.commands.push((addr, data));
                let reg = usize::from(addr & 0x7F);
                let next = if addr & 0x80 != 0 {
                    self.regs.insert(reg, data);
                    data
                } else {
                    self.regs.get(&reg).copied().unwrap_or(0)
                };
                self.shift_out = (u64::from(self.status) << 32) | u64::from(next);
            }
        }
    }

    type Shared = Rc<RefCell<Chip>>;
    struct Pin(Shared, u8);
    impl embedded_hal::digital::ErrorType for Pin {
        type Error = Infallible;
    }
    impl OutputPin for Pin {
        fn set_low(&mut self) -> Result<(), Infallible> {
            let mut c = self.0.borrow_mut();
            match self.1 {
                0 => c.set_sck(false),
                1 => c.mosi = false,
                _ => c.set_cs(true),
            }
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            let mut c = self.0.borrow_mut();
            match self.1 {
                0 => c.set_sck(true),
                1 => c.mosi = true,
                _ => c.set_cs(false),
            }
            Ok(())
        }
    }
    impl InputPin for Pin {
        fn is_high(&mut self) -> Result<bool, Infallible> {
            Ok(self.0.borrow().miso())
        }
        fn is_low(&mut self) -> Result<bool, Infallible> {
            Ok(!self.0.borrow().miso())
        }
    }
    /// Delay that records the requested waits.
    #[derive(Default)]
    struct Waits(Vec<u32>);
    impl DelayNs for Waits {
        fn delay_ns(&mut self, ns: u32) {
            self.0.push(ns);
        }
    }

    fn rig() -> (Shared, SoftSpi<Pin, Pin, Pin, Waits>, Pin) {
        let c: Shared = Rc::default();
        let spi = SoftSpi::new(
            Pin(c.clone(), 0),
            Pin(c.clone(), 1),
            Pin(c.clone(), 3),
            Waits::default(),
            HALF_PERIOD_NS,
        );
        // CS starts high (deselected).
        let cs = Pin(c.clone(), 2);
        (c, spi, cs)
    }

    #[test]
    fn a_write_is_latched_and_mirrored_and_a_read_is_pipelined() {
        let (c, mut spi, mut cs) = rig();
        c.borrow_mut().status = 0x09;
        c.borrow_mut().regs.insert(4, 0x3000_0011);
        let mut d = Waits::default();
        // Write IHOLD_IRUN (datasheet p. 116 example), then the check read.
        let back = datagrams(
            &mut spi,
            &mut cs,
            &mut d,
            [[0x90, 0x00, 0x06, 0x1F, 0x0A], [0x10, 0, 0, 0, 0]],
        )
        .unwrap();
        assert_eq!(back[1], [0x09, 0x00, 0x06, 0x1F, 0x0A]);
        // Read IOIN twice: the second reply carries it.
        let back = datagrams(
            &mut spi,
            &mut cs,
            &mut d,
            [[0x04, 0, 0, 0, 0], [0x04, 0, 0, 0, 0]],
        )
        .unwrap();
        assert_eq!(back[1], [0x09, 0x30, 0x00, 0x00, 0x11]);
        let chip = c.borrow();
        assert_eq!(chip.regs[&0x10], 0x0006_1F0A);
        assert_eq!(
            chip.commands,
            [(0x90, 0x0006_1F0A), (0x10, 0), (0x04, 0), (0x04, 0)]
        );
        assert!(chip.violations.is_empty(), "{:?}", chip.violations);
        // SCK idles high and CS is high after the job.
        assert!(chip.sck && !chip.cs_low);
        // Every datagram starts with the CS setup wait (tCC, p. 25) and
        // ends with the CS high time.
        assert_eq!(d.0, [CS_SETUP_NS, CS_HIGH_NS].repeat(4));
    }

    #[test]
    fn embassy_hardware_clock() {
        // per_ck = HSI 64 MHz (the H723's SPI123 kernel clock) and the
        // G0B1's 64 MHz PCLK: / 64, exactly 1 MHz.
        assert_eq!(embassy_spi_hz(64_000_000, 1_000_000), Some(1_000_000));
        // The band table can come out above the request.
        assert_eq!(embassy_spi_hz(80_000_000, 1_000_000), Some(1_250_000));
        assert_eq!(embassy_spi_hz(100_000_000, 1_000_000), Some(781_250));
        assert_eq!(embassy_spi_hz(2_000_000, 1_000_000), Some(1_000_000));
        assert_eq!(embassy_spi_hz(1_000_000, 4_000_000), None);
        assert_eq!(embassy_spi_hz(1_000_000, 0), None);
        assert_eq!(embassy_spi_hz(400_000_000, 1_000_000), Some(1_562_500));
    }

    #[test]
    fn the_clock_is_never_faster_than_the_half_period() {
        let (_c, mut spi, _cs) = rig();
        let mut b = [0xA5u8; DATAGRAM_LEN];
        spi.transfer_in_place(&mut b).unwrap();
        // Two waits of half a period per bit, nothing shorter.
        assert_eq!(spi.delay.0.len(), 80);
        assert!(spi.delay.0.iter().all(|&ns| ns == HALF_PERIOD_NS));
    }

    #[test]
    fn no_chip_reads_all_ones() {
        let (c, mut spi, mut cs) = rig();
        c.borrow_mut().absent = true;
        let back = datagrams(
            &mut spi,
            &mut cs,
            &mut Waits::default(),
            [[0x04, 0, 0, 0, 0], [0x04, 0, 0, 0, 0]],
        )
        .unwrap();
        assert_eq!(back[1], [0xFF; DATAGRAM_LEN]);
    }

    #[test]
    fn spi_errors_leave_cs_high() {
        struct Broken;
        impl ErrorType for Broken {
            type Error = ErrorKind;
        }
        impl SpiBus for Broken {
            fn read(&mut self, _: &mut [u8]) -> Result<(), ErrorKind> {
                Err(ErrorKind::Overrun)
            }
            fn write(&mut self, _: &[u8]) -> Result<(), ErrorKind> {
                Err(ErrorKind::Overrun)
            }
            fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), ErrorKind> {
                Err(ErrorKind::Overrun)
            }
            fn transfer_in_place(&mut self, _: &mut [u8]) -> Result<(), ErrorKind> {
                Err(ErrorKind::Overrun)
            }
            fn flush(&mut self) -> Result<(), ErrorKind> {
                Ok(())
            }
        }
        let c: Shared = Rc::default();
        c.borrow_mut().sck = true;
        let mut cs = Pin(c.clone(), 2);
        let r = datagrams(
            &mut Broken,
            &mut cs,
            &mut Waits::default(),
            [[0; DATAGRAM_LEN]; 2],
        );
        assert_eq!(r, Err(BusFault::Spi));
        assert!(!c.borrow().cs_low);
    }
}
