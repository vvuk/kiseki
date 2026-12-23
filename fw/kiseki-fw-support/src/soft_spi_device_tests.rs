// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of [`SoftSpiDevice`] against a pin-level sensor in mode 3
//! (LIS2DW12 DS11811 Rev 9 p. 9, section 6.2: SDI latched on the rising
//! clock edge, SDO driven after the falling one; a first byte with the read
//! bit and the address, then registers with the address incremented).

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used
)]

extern crate std;

use super::*;
use core::convert::Infallible;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Waker};
use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ev {
    Cs(bool),
    Sck(bool),
    Wait(u32),
}

struct Sensor {
    regs: [u8; 128],
    cs: bool,
    sck: bool,
    mosi: bool,
    miso: bool,
    bits: u32,
    shift: u8,
    cmd: u8,
    out: u8,
    /// The CS pin refuses to fall.
    cs_stuck: bool,
    log: Vec<Ev>,
}

type Shared = Rc<RefCell<Sensor>>;

impl Sensor {
    fn addr(&self, byte: u32) -> usize {
        (usize::from(self.cmd & 0x7F) + byte as usize - 1) & 0x7F
    }

    fn set_sck(&mut self, high: bool) {
        self.log.push(Ev::Sck(high));
        let edge = high != self.sck;
        self.sck = high;
        if self.cs || !edge {
            return;
        }
        if high {
            self.shift = (self.shift << 1) | u8::from(self.mosi);
            self.bits += 1;
            if self.bits == 8 {
                self.cmd = self.shift;
            } else if self.bits.is_multiple_of(8) && self.cmd & 0x80 == 0 {
                let a = self.addr(self.bits / 8 - 1);
                self.regs[a] = self.shift;
            }
        } else if self.bits >= 8 && self.cmd & 0x80 != 0 {
            if self.bits.is_multiple_of(8) {
                self.out = self.regs[self.addr(self.bits / 8)];
            }
            self.miso = self.out & 0x80 != 0;
            self.out <<= 1;
        }
    }
}

struct Pin(Shared, u8);
#[derive(Debug)]
struct Stuck;
impl embedded_hal::digital::Error for Stuck {
    fn kind(&self) -> embedded_hal::digital::ErrorKind {
        embedded_hal::digital::ErrorKind::Other
    }
}
impl embedded_hal::digital::ErrorType for Pin {
    type Error = Stuck;
}
impl Pin {
    fn set(&mut self, high: bool) -> Result<(), Stuck> {
        let mut s = self.0.borrow_mut();
        match self.1 {
            0 => s.set_sck(high),
            1 => s.mosi = high,
            _ => {
                if s.cs_stuck && !high {
                    return Err(Stuck);
                }
                s.cs = high;
                s.bits = 0;
                s.log.push(Ev::Cs(high));
            }
        }
        Ok(())
    }
}
impl OutputPin for Pin {
    fn set_low(&mut self) -> Result<(), Stuck> {
        self.set(false)
    }
    fn set_high(&mut self) -> Result<(), Stuck> {
        self.set(true)
    }
}
struct Miso(Shared);
impl embedded_hal::digital::ErrorType for Miso {
    type Error = Infallible;
}
impl InputPin for Miso {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        Ok(self.0.borrow().miso)
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        Ok(!self.0.borrow().miso)
    }
}
struct Wait(Shared);
impl DelayNs for Wait {
    fn delay_ns(&mut self, ns: u32) {
        self.0.borrow_mut().log.push(Ev::Wait(ns));
    }
}

const HALF: u32 = half_period_ns(4_000_000);

fn rig() -> (Shared, SoftSpiDevice<Pin, Pin, Miso, Pin, Wait>) {
    let mut regs = [0u8; 128];
    for (i, r) in regs.iter_mut().enumerate() {
        *r = (i as u8).wrapping_mul(37) ^ 0xA5;
    }
    let s: Shared = Rc::new(RefCell::new(Sensor {
        regs,
        cs: false,
        sck: false,
        mosi: false,
        miso: true,
        bits: 0,
        shift: 0,
        cmd: 0,
        out: 0,
        cs_stuck: false,
        log: Vec::new(),
    }));
    let spi = SoftSpi::new(
        Pin(s.clone(), 0),
        Pin(s.clone(), 1),
        Miso(s.clone()),
        Wait(s.clone()),
        HALF,
    );
    let d = SoftSpiDevice::new(spi, Pin(s.clone(), 2));
    assert!(s.borrow().cs && s.borrow().sck, "idle: CS and SCK high");
    s.borrow_mut().log.clear();
    (s, d)
}

/// Runs one transaction; how often it was pending.
fn xfer<S: SpiDevice>(d: &mut S, ops: &mut [Operation<'_, u8>]) -> (Result<(), S::Error>, u32) {
    let mut f = pin!(d.transaction(ops));
    let mut cx = Context::from_waker(Waker::noop());
    for pending in 0..10 {
        if let Poll::Ready(r) = f.as_mut().poll(&mut cx) {
            return (r, pending);
        }
    }
    panic!("the transaction never ends");
}

#[test]
fn half_period_is_never_too_short() {
    assert_eq!(half_period_ns(4_000_000), 125);
    assert_eq!(half_period_ns(1_000_000), HALF_PERIOD_NS);
    assert_eq!(half_period_ns(3_000_000), 167);
    assert_eq!(half_period_ns(0), u32::MAX);
}

#[test]
fn an_entry_reads_and_a_register_writes() {
    let (s, mut d) = rig();
    let mut b = [0x80 | 0x28, 0, 0, 0, 0, 0, 0];
    let (r, pending) = xfer(&mut d, &mut [Operation::TransferInPlace(&mut b)]);
    r.unwrap();
    // The other tasks run once per transaction.
    assert_eq!(pending, 1);
    assert_eq!(b[1..], s.borrow().regs[0x28..0x2E]);
    let mut b = [0x20, 0x96];
    xfer(&mut d, &mut [Operation::TransferInPlace(&mut b)])
        .0
        .unwrap();
    assert_eq!(s.borrow().regs[0x20], 0x96);
}

#[test]
fn chip_select_frames_the_clock_with_its_waits() {
    let (s, mut d) = rig();
    let mut b = [0x8F, 0];
    xfer(&mut d, &mut [Operation::TransferInPlace(&mut b)])
        .0
        .unwrap();
    let s = s.borrow();
    let w = Ev::Wait(HALF);
    let mut want = std::vec![Ev::Cs(false), w];
    for _ in 0..16 {
        want.extend([Ev::Sck(false), w, Ev::Sck(true), w]);
    }
    // High for a whole period before the next can start (the ADXL345's
    // tCS,DIS of 250 ns, Rev. 0 p. 8).
    want.extend([Ev::Cs(true)]);
    let n = want.len();
    assert_eq!(s.log[..n], want);
    // The guard raises CS once more; then the two waits.
    assert_eq!(s.log[n..], [Ev::Cs(true), w, w]);
    const { assert!(2 * HALF >= 250) };
}

#[test]
fn every_failure_leaves_chip_select_high() {
    let (s, mut d) = rig();
    let r = xfer(&mut d, &mut [Operation::Write(&[1, 2])]).0;
    assert_eq!(r, Err(ErrorKind::Other));
    assert!(s.borrow().cs);
    s.borrow_mut().cs_stuck = true;
    let mut b = [0x8F, 0];
    let r = xfer(&mut d, &mut [Operation::TransferInPlace(&mut b)]).0;
    assert_eq!(r, Err(ErrorKind::ChipSelectFault));
    assert!(s.borrow().cs);
    assert!(!s.borrow().log.contains(&Ev::Sck(false)), "no clock");
}

/// A transaction dropped at its yield (the task's timeout) is complete.
#[test]
fn a_dropped_transaction_leaves_chip_select_high() {
    let (s, mut d) = rig();
    let mut b = [0x8F, 0];
    {
        let mut ops = [Operation::TransferInPlace(&mut b)];
        let mut f = pin!(d.transaction(&mut ops));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    assert!(s.borrow().cs);
    assert_eq!(b[1], s.borrow().regs[0x0F]);
}
