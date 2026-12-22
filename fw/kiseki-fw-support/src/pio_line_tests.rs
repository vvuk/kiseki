// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the PIO driver line: an interpreter of one PIO state
//! machine as the RP2040 datasheet (chapter 3) describes it runs
//! [`program`]'s words, on a wire with a pull and a modelled TMC2209 that
//! hears the wire itself, and the firmware's own transaction
//! (`tmc_uart_bus::transact`) runs over [`Line`] on embassy-time's mock
//! clock.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

extern crate std;
use super::*;
use crate::MOCK_TIME as SERIAL;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embassy_time::{Duration, Instant, MockDriver, Timer};
use kiseki_fw_core::tmc_uart::{self, Op};
use kiseki_fw_core::tmc_uart_bus::transact;
use kiseki_proto::DriverError;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

const BAUD: u32 = 115_200;
const SYS_HZ: u32 = 125_000_000;
const BIT: f64 = CYCLES_PER_BIT as f64;

// ------------------------------------------------------------ the chip

/// A TMC2209 on the wire.
#[derive(Clone, Debug)]
struct Chip {
    present: bool,
    address: u8,
    /// Reply delay in bit times (SENDDELAY: 8 to 120).
    delay_bits: f64,
    /// Its bit time over ours.
    rate: f64,
    /// Bit times it drives high before its start bit.
    pre_high: f64,
    /// Its reply for a read of `reg`.
    value: u32,
    /// Bits of the reply flipped (0 = the first start bit).
    flips: Vec<usize>,
    /// Receiver: the cycle its byte's start edge came, bits so far.
    start: Option<u64>,
    byte: u8,
    got: Vec<u8>,
    /// The cycle its last byte's start edge came.
    last: u64,
    /// Idle bit times still wanted after an error.
    recover: f64,
    /// Every datagram it accepted.
    heard: Vec<Vec<u8>>,
    /// The reply's first start edge and its levels.
    reply: Option<(f64, Vec<bool>)>,
}

impl Chip {
    fn new() -> Self {
        Self {
            present: true,
            address: 0,
            delay_bits: 24.0,
            rate: 1.0,
            pre_high: 2.0,
            value: 0x2100_0040,
            flips: Vec::new(),
            start: None,
            byte: 0,
            got: Vec::new(),
            last: 0,
            recover: 0.0,
            heard: Vec::new(),
            reply: None,
        }
    }

    /// What it drives at `t` cycles.
    fn drives(&self, t: f64) -> Option<bool> {
        let (at, bits) = self.reply.as_ref()?;
        let bit = (t - at) / (BIT * self.rate);
        if bit < -self.pre_high || bit >= bits.len() as f64 + 4.0 {
            None
        } else if bit < 0.0 {
            Some(true)
        } else {
            Some(bits.get(bit as usize).copied().unwrap_or(true))
        }
    }

    /// The wire at cycle `c`: its receiver, 8N1 from each start edge.
    fn hear(&mut self, c: u64, level: bool) {
        if !self.present {
            return;
        }
        if let Some((at, bits)) = &self.reply {
            // Deaf from the request to its switch-off.
            if (c as f64) < at + (bits.len() as f64 + 4.0) * BIT * self.rate {
                return;
            }
            self.reply = None;
        }
        if self.recover > 0.0 {
            self.recover = if level {
                self.recover - 1.0 / BIT
            } else {
                12.0
            };
            return;
        }
        let Some(s) = self.start else {
            if !level {
                // A pause of more than 63 bit times starts over (p. 18).
                if c - self.last > 63 * 16 {
                    self.got.clear();
                }
                self.last = c;
                self.start = Some(c);
                self.byte = 0;
            }
            return;
        };
        let since = c - s;
        if since % 16 != 8 {
            return;
        }
        match since / 16 {
            0 if level => self.start = None,
            0 => {}
            b @ 1..=8 => self.byte |= u8::from(level) << (b - 1),
            _ if !level => {
                self.start = None;
                self.got.clear();
                self.recover = 12.0;
            }
            _ => {
                self.start = None;
                self.got.push(self.byte);
                self.datagram(c + 8);
            }
        }
    }

    /// A byte came; `end` is the end of its stop bit.
    fn datagram(&mut self, end: u64) {
        let write = self.got.get(2).is_some_and(|r| r & 0x80 != 0);
        let want = if write { 8 } else { 4 };
        if self.got.len() < want {
            return;
        }
        let d = core::mem::take(&mut self.got);
        if d[0] != 0x05 || tmc_uart::crc8(&d[..want - 1]) != d[want - 1] {
            self.recover = 12.0;
            return;
        }
        if d[1] != self.address {
            return;
        }
        if !write {
            let mut bits = Vec::new();
            for b in tmc_uart::build_reply(d[2], self.value) {
                bits.push(false);
                bits.extend((0..8).map(|i| b >> i & 1 != 0));
                bits.push(true);
            }
            for f in &self.flips {
                bits[*f] ^= true;
            }
            self.reply = Some((end as f64 + self.delay_bits * BIT, bits));
        }
        self.heard.push(d);
    }
}

// ------------------------------------------------- the machine, the wire

struct Pio {
    /// Where the program is loaded.
    origin: u8,
    pc: u8,
    x: u32,
    osr: u32,
    osr_count: u32,
    isr: u32,
    isr_count: u32,
    delay: u32,
    enabled: bool,
    tx: VecDeque<u32>,
    rx: VecDeque<u32>,
    pin: bool,
    oe: bool,
    cycle: u64,
    /// The pull's level, and cycles a released wire keeps its last level.
    pull_up: bool,
    fall: u32,
    level: bool,
    held: u32,
    /// The wire tied to a level (a short), whoever drives it.
    stuck: Option<bool>,
    chip: Chip,
    /// (cycle, output enable, output level) at every change.
    drive: Vec<(u64, bool, bool)>,
    /// Cycles both ends drove the wire.
    fights: u32,
    /// `start` finds a FIFO that does not empty.
    jammed: bool,
}

impl Pio {
    fn new(chip: Chip) -> Self {
        Self {
            origin: ORIGIN,
            pc: 0,
            x: 0,
            osr: 0,
            osr_count: 32,
            isr: 0,
            isr_count: 0,
            delay: 0,
            enabled: false,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            pin: true,
            oe: false,
            cycle: 0,
            pull_up: true,
            fall: 2,
            level: true,
            held: 0,
            stuck: None,
            chip,
            drive: Vec::new(),
            fights: 0,
            jammed: false,
        }
    }

    fn set_drive(&mut self, oe: bool, pin: bool) {
        if (oe, pin) != (self.oe, self.pin) {
            (self.oe, self.pin) = (oe, pin);
            self.drive.push((self.cycle, oe, pin));
        }
    }

    /// Autopull (3.5.4.2), on every cycle that is not an OUT's.
    fn autopull(&mut self) {
        if self.osr_count >= 32
            && let Some(w) = self.tx.pop_front()
        {
            (self.osr, self.osr_count) = (w, 0);
        }
    }

    /// One instruction; `false`: stalled.
    fn execute(&mut self, instr: u16, forced: bool) -> bool {
        let (op, arg) = (instr >> 13, instr & 0xFF);
        let mut next = self.pc + 1;
        match op {
            0 => {
                let taken = match arg >> 5 {
                    0 => true,
                    2 => {
                        let t = self.x != 0;
                        self.x = self.x.wrapping_sub(1);
                        t
                    }
                    6 => self.level,
                    c => panic!("jmp condition {c}"),
                };
                if taken {
                    next = (arg & 31) as u8;
                }
            }
            1 => {
                assert_eq!(arg & 0x7F, 0x20, "wait on something else than pin 0");
                if self.level != (arg & 0x80 != 0) {
                    return false;
                }
            }
            2 => {
                assert_eq!(arg, 1, "in pins, 1 only");
                let isr = self.isr >> 1 | u32::from(self.level) << 31;
                if self.isr_count + 1 >= 32 {
                    if self.rx.len() >= 4 {
                        return false;
                    }
                    self.rx.push_back(isr);
                    (self.isr, self.isr_count) = (0, 0);
                } else {
                    (self.isr, self.isr_count) = (isr, self.isr_count + 1);
                }
            }
            3 => {
                if self.osr_count >= 32 {
                    self.autopull();
                    return false;
                }
                match arg {
                    0x20 => (self.x, self.osr_count) = (self.osr, 32),
                    0x01 => {
                        let l = self.osr & 1 != 0;
                        self.osr >>= 1;
                        self.osr_count += 1;
                        self.set_drive(self.oe, l);
                    }
                    a => panic!("out {a:#x}"),
                }
                self.autopull();
            }
            7 => match arg >> 5 {
                0 => self.set_drive(self.oe, arg & 1 != 0),
                1 => self.x = u32::from(arg & 31),
                4 => self.set_drive(arg & 1 != 0, self.pin),
                d => panic!("set {d}"),
            },
            o => panic!("opcode {o}"),
        }
        if op != 3 {
            self.autopull();
        }
        if !forced {
            self.pc = next;
            self.delay = u32::from(instr >> 8 & 31);
        } else if op == 0 {
            self.pc = next;
        }
        true
    }

    fn step(&mut self) {
        // The wire in this cycle.
        let chip = self.chip.drives(self.cycle as f64);
        self.fights += u32::from(self.oe && chip.is_some());
        let driven = if self.oe { Some(self.pin) } else { chip };
        self.level = match (self.stuck, driven) {
            (Some(l), _) => l,
            (None, Some(l)) => {
                self.held = self.fall;
                l
            }
            (None, None) if self.held > 0 => {
                self.held -= 1;
                self.level
            }
            (None, None) => self.pull_up,
        };
        self.chip.hear(self.cycle, self.level);
        if self.enabled {
            if self.delay > 0 {
                self.delay -= 1;
            } else {
                let i = program(self.origin)[usize::from(self.pc - self.origin)];
                self.execute(i, false);
            }
        }
        self.cycle += 1;
    }

    fn run_to_now(&mut self) {
        let per_s = u64::from(BAUD * CYCLES_PER_BIT);
        let to = Instant::now().as_micros() * per_s / 1_000_000;
        while self.cycle < to {
            self.step();
        }
    }
}

/// The registers as `kiseki-fw-rp`'s `pio_line.rs` uses them.
#[derive(Clone)]
struct Regs(Rc<RefCell<Pio>>);

impl Machine for Regs {
    fn start(&mut self, f: &Frame) -> bool {
        let p = &mut *self.0.borrow_mut();
        p.run_to_now();
        p.enabled = false;
        p.execute(EXEC_RELEASE, true);
        p.tx.clear();
        p.rx.clear();
        if p.jammed {
            return false;
        }
        (p.osr_count, p.isr_count, p.isr, p.delay) = (32, 0, 0, 0);
        p.execute(exec_start(p.origin), true);
        p.tx.push_back(f.count());
        p.tx.extend(f.words());
        assert!(p.tx.len() <= 4, "TX FIFO overrun");
        p.enabled = true;
        true
    }
    fn rx(&mut self) -> Option<u32> {
        let mut p = self.0.borrow_mut();
        p.run_to_now();
        p.rx.pop_front()
    }
}

struct Bench {
    pio: Rc<RefCell<Pio>>,
    line: Line<Regs>,
    /// Mock time per poll of the task, us.
    step_us: u64,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Bench {
    fn new(chip: Chip) -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        MockDriver::get().reset();
        let pio = Rc::new(RefCell::new(Pio::new(chip)));
        Self {
            line: Line::new(Regs(pio.clone())),
            pio,
            step_us: 10,
            _serial: serial,
        }
    }

    fn go(&mut self, op: Op) -> Result<u32, DriverError> {
        self.go_stalled(op, 0, 0)
    }

    /// The gap and the transaction, as the firmware's `drivers.rs` `serve`
    /// runs them, polled every `step_us`, but for one stall of `stall` us
    /// at the first poll `at` us or more after the start.
    fn go_stalled(&mut self, op: Op, at: u64, stall: u64) -> Result<u32, DriverError> {
        let line = &mut self.line;
        let mut f = pin!(async move {
            Timer::after_micros(bits_us(GAP_BITS, BAUD)).await;
            transact::<_, BAUD>(line, 0, op).await
        });
        let mut cx = Context::from_waker(Waker::noop());
        let from = Instant::now().as_micros();
        let mut stall = Some(stall).filter(|s| *s > 0);
        for _ in 0..100_000 {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            let us = if Instant::now().as_micros() - from >= at {
                stall.take().unwrap_or(self.step_us)
            } else {
                self.step_us
            };
            MockDriver::get().advance(Duration::from_micros(us));
        }
        panic!("the transaction did not end");
    }

    /// Let `us` pass on the wire.
    fn idle(&self, us: u64) {
        MockDriver::get().advance(Duration::from_micros(us));
        self.pio.borrow_mut().run_to_now();
    }
}

const READ: Op = Op::Read { reg: 0x06 };
const WRITE: Op = Op::Write {
    reg: 0x10,
    value: 0x0001_0F04,
};

// ------------------------------------------------------------ the tests

#[test]
fn the_divider_at_125_mhz_is_within_ten_ppm() {
    let (int, frac) = clkdiv(SYS_HZ, BAUD).unwrap();
    assert_eq!((int, frac), (67, 209));
    let div = f64::from(int) + f64::from(frac) / 256.0;
    let baud = f64::from(SYS_HZ) / div / BIT;
    assert!((baud / f64::from(BAUD) - 1.0).abs() < 10e-6, "{baud}");
    // Too fast, too slow, no baud rate.
    assert_eq!(clkdiv(1_000_000, BAUD), None);
    assert_eq!(clkdiv(SYS_HZ, 100), None);
    assert_eq!(clkdiv(SYS_HZ, 0), None);
}

/// Every datagram length: whole words, at least the recovery time of
/// idle first, and 8N1 as the socket lines' encoder writes it.
#[test]
fn frames_are_idle_then_8n1() {
    let bytes = [0x05, 0x00, 0x86, 0xFF, 0x5A, 0xA5, 0x01, 0x80];
    for n in 1..=MAX_BYTES {
        let f = Frame::new(&bytes[..n]).unwrap();
        let bits: Vec<bool> = f
            .words()
            .iter()
            .flat_map(|w| (0..32).map(move |i| w >> i & 1 != 0))
            .collect();
        assert_eq!(f.count() as usize, bits.len() - 1);
        assert!(f.words().len() <= MAX_WORDS);
        let lead = bits.len() - 10 * n;
        assert!(lead >= LEAD_BITS as usize, "{n}: {lead}");
        assert!(bits[..lead].iter().all(|b| *b));
        let mut want = Vec::new();
        crate::sw_uart::tx_levels(&bytes[..n], |l| want.push(l));
        let from = crate::sw_uart::RECOVERY_BITS as usize;
        assert_eq!(bits[lead..], want[from..want.len() - 1]);
    }
    assert_eq!(Frame::new(&[]), None);
    assert_eq!(Frame::new(&[0; 9]), None);
}

/// The waveform: high before it is driven, every bit 16 cycles, released
/// exactly at the end of the last stop bit and not driven again.
#[test]
fn the_line_is_driven_for_the_frame_only() {
    for op in [READ, WRITE] {
        let mut chip = Chip::new();
        chip.present = false;
        let mut b = Bench::new(chip);
        let _ = b.go(op);
        let p = b.pio.borrow();
        let d = tmc_uart::build(0, op).unwrap();
        let f = Frame::new(d.bytes()).unwrap();
        let on = p.drive.first().unwrap();
        assert!(on.1 && on.2, "driven from a high: {on:?}");
        let off = p.drive.last().unwrap();
        assert!(!off.1 && off.2, "released from a high: {off:?}");
        assert_eq!(p.drive.iter().filter(|e| !e.1).count(), 1);
        let bits = f.words().len() as u64 * 32;
        // The first bit starts one cycle after the output enable.
        assert_eq!(off.0 - on.0, 1 + 16 * bits);
        for e in &p.drive[1..p.drive.len()] {
            assert_eq!((e.0 - on.0 - 1) % 16, 0, "{e:?}");
        }
        assert!(!p.oe);
    }
}

/// Loaded beside the step output on PIO0 it is the same program: every
/// jump moved, nothing else, and the same frames and replies.
#[test]
fn the_program_runs_at_either_place() {
    let (a, b) = (program(ORIGIN), program(ORIGIN_PIO0));
    for (x, y) in a.iter().zip(&b) {
        let moved = if x >> 13 == 0 {
            u16::from(ORIGIN_PIO0 - ORIGIN)
        } else {
            0
        };
        assert_eq!(x + moved, *y);
        assert!(*y >> 13 != 0 || (ORIGIN_PIO0..32).contains(&((y & 31) as u8)));
    }
    let run = |origin| {
        let mut b = Bench::new(Chip::new());
        b.pio.borrow_mut().origin = origin;
        assert_eq!(b.go(WRITE), Ok(0x0001_0F04));
        assert_eq!(b.go(READ), Ok(0x2100_0040));
        let p = b.pio.borrow();
        assert_eq!(p.fights, 0);
        (p.drive.clone(), p.chip.heard.clone())
    };
    assert_eq!(run(ORIGIN), run(ORIGIN_PIO0));
}

/// Reads and writes over the chip's whole SENDDELAY range, a bit time 4 %
/// off either way, any phase, on a line that rests high or low: right
/// value, right datagram, and never both ends driving.
#[test]
fn transactions_and_turnaround() {
    for pull_up in [true, false] {
        for delay in [8.0, 24.0, 120.0] {
            for rate in [0.96, 0.99, 1.0, 1.01, 1.04] {
                for phase in [0.0, 0.03, 0.07] {
                    let mut chip = Chip::new();
                    (chip.delay_bits, chip.rate) = (delay + phase, rate);
                    let mut b = Bench::new(chip);
                    b.pio.borrow_mut().pull_up = pull_up;
                    b.step_us = 1;
                    let what = (pull_up, delay, rate, phase);
                    for _ in 0..2 {
                        assert_eq!(b.go(WRITE), Ok(0x0001_0F04), "{what:?}");
                        assert_eq!(b.go(READ), Ok(0x2100_0040), "{what:?}");
                    }
                    let p = b.pio.borrow();
                    assert_eq!(p.fights, 0, "{what:?}");
                    let w = tmc_uart::build(0, WRITE).unwrap();
                    let r = tmc_uart::build(0, READ).unwrap();
                    assert_eq!(
                        p.chip.heard,
                        [w.bytes(), r.bytes(), w.bytes(), r.bytes()],
                        "{what:?}"
                    );
                }
            }
        }
    }
}

/// A task held up once, at any of its waits (the gap, the recovery idle,
/// the frame, the turnaround, the reply), for less than the timeouts or
/// far more, or late at every poll: every transaction is right, so is the
/// one after it, and the two ends never drive the line together. For the
/// shortest, the host's and the longest SENDDELAY.
#[test]
fn a_late_task_loses_nothing() {
    for op in [READ, WRITE] {
        for delay in [8.0, 24.0, 120.0] {
            let chip = || {
                let mut c = Chip::new();
                c.delay_bits = delay;
                c
            };
            for at in (0..2_600).step_by(50) {
                for stall in [500, 1_600, 2_400, 3_000, 5_200, 20_000] {
                    let mut b = Bench::new(chip());
                    let what = (op, delay, at, stall);
                    assert!(b.go_stalled(op, at, stall).is_ok(), "{what:?}");
                    assert_eq!(b.go(READ), Ok(0x2100_0040), "{what:?}");
                    let p = b.pio.borrow();
                    assert_eq!((p.fights, p.chip.heard.len()), (0, 2), "{what:?}");
                }
            }
            for step_us in [1_600, 3_000, 5_200] {
                let mut b = Bench::new(chip());
                b.step_us = step_us;
                assert!(b.go(op).is_ok(), "{op:?} {delay} {step_us}");
                assert!(b.go(READ).is_ok(), "{op:?} {delay} {step_us}");
                assert_eq!(b.pio.borrow().fights, 0);
            }
        }
    }
}

/// The same for a read whose reply is broken: it fails, whenever the task
/// was late, and the next frame starts after the reply is over.
#[test]
fn a_late_task_after_a_failure_keeps_off_the_reply() {
    for delay in [8.0, 120.0] {
        // A stop bit (`NoReply` at the deadline), a data bit (`BadCrc`).
        for flip in [9, 33] {
            for at in (0..2_600).step_by(100) {
                for stall in [1_600, 3_000, 5_200] {
                    let mut chip = Chip::new();
                    (chip.delay_bits, chip.flips) = (delay, std::vec![flip]);
                    let mut b = Bench::new(chip);
                    let what = (delay, flip, at, stall);
                    assert!(b.go_stalled(READ, at, stall).is_err(), "{what:?}");
                    b.pio.borrow_mut().chip.flips.clear();
                    b.idle(bits_us(QUIET_BITS, BAUD));
                    assert_eq!(b.go(READ), Ok(0x2100_0040), "{what:?}");
                    assert_eq!(b.pio.borrow().fights, 0, "{what:?}");
                }
            }
        }
    }
}

/// What an interrupt between the deadline and the frame's start may take
/// (the module doc's numbers): the timeouts less the frame, the longest
/// reply and one poll.
#[test]
fn the_room_between_the_deadline_and_the_frame() {
    let us = |bits| bits_us(bits, BAUD);
    let reply = tmc_uart::MAX_SENDDELAY_BITS + 80 + 4;
    let write = u64::from(tmc_uart::write_timeout_us(BAUD)) - us(96);
    let read = u64::from(tmc_uart::read_timeout_us(BAUD));
    assert!(write - 100 >= 1_400, "{write}");
    assert!(read - us(64 + reply) - 100 >= 2_700, "{read}");
    // After a failure at the deadline and the quiet time.
    assert!(read + us(QUIET_BITS) - us(64 + reply) >= 4_600, "{read}");
}

#[test]
fn no_chip_or_another_address_is_no_reply() {
    let mut chip = Chip::new();
    chip.present = false;
    assert_eq!(Bench::new(chip).go(READ), Err(DriverError::NoReply));
    let mut chip = Chip::new();
    chip.address = 3;
    assert_eq!(Bench::new(chip).go(READ), Err(DriverError::NoReply));
}

/// A line that does not follow the pin: the echo fails, for a write too,
/// and the pin is released.
#[test]
fn a_stuck_line_is_a_bad_echo() {
    for level in [false, true] {
        for op in [READ, WRITE] {
            let mut b = Bench::new(Chip::new());
            b.pio.borrow_mut().stuck = Some(level);
            assert_eq!(b.go(op), Err(DriverError::BadEcho), "{level} {op:?}");
            assert!(!b.pio.borrow().oe);
            // The short gone, the next transaction is clean.
            b.pio.borrow_mut().stuck = None;
            b.idle(bits_us(QUIET_BITS, BAUD));
            assert!(b.go(op).is_ok(), "{level} {op:?}");
        }
    }
}

/// One or two wrong bits anywhere in the reply, start and stop bits
/// included, or a bit time far off: an error, never data; and the
/// transaction after the quiet time is right again.
#[test]
fn a_broken_reply_is_never_data() {
    let mut errors = [0u32; 3];
    for a in 0..80usize {
        for gap in [0usize, 1, 2, 7, 9, 23] {
            let mut chip = Chip::new();
            chip.flips = if gap == 0 {
                std::vec![a]
            } else {
                std::vec![a, (a + gap) % 80]
            };
            let flips = chip.flips.clone();
            let mut b = Bench::new(chip);
            match b.go(READ) {
                Err(DriverError::NoReply) => errors[0] += 1,
                Err(DriverError::BadCrc) => errors[1] += 1,
                Err(DriverError::BadReply) => errors[2] += 1,
                // The last stop bit alone: every data bit was already in.
                Ok(0x2100_0040) if flips == [79] => {}
                r => panic!("{flips:?}: {r:?}"),
            }
            b.pio.borrow_mut().chip.flips.clear();
            b.idle(bits_us(QUIET_BITS, BAUD));
            assert_eq!(b.go(READ), Ok(0x2100_0040), "{flips:?}");
            assert_eq!(b.pio.borrow().fights, 0, "{flips:?}");
        }
    }
    assert!(errors[0] > 0 && errors[1] > 0, "{errors:?}");
    for rate in [0.88, 0.92, 1.08, 1.12] {
        let mut chip = Chip::new();
        chip.rate = rate;
        let r = Bench::new(chip).go(READ);
        assert!(r.is_err(), "{rate}: {r:?}");
    }
}

/// The quiet time after a failure outlasts anything the chip may still
/// send: its longest SENDDELAY, an 8-byte reply, its switch-off.
#[test]
fn the_quiet_time_covers_the_longest_reply() {
    const { assert!(QUIET_BITS > tmc_uart::MAX_SENDDELAY_BITS + 80 + 4) };
}

/// A new frame in the middle of one: the line is released first, the old
/// frame's bits and echo are gone.
#[test]
fn a_frame_cut_short_leaves_the_line_released() {
    let d = tmc_uart::build(0, WRITE).unwrap();
    let mut b = Bench::new(Chip::new());
    for cut_us in [5u64, 140, 300, 555, 801] {
        b.line.send(d.bytes()).unwrap();
        b.idle(cut_us);
        assert!(b.pio.borrow().oe, "{cut_us}");
        b.pio.borrow_mut().jammed = true;
        assert_eq!(b.line.send(d.bytes()), Err(LineError));
        assert!(!b.pio.borrow().oe, "{cut_us}");
        assert!(!b.line.ready());
        // The transaction reports it as a bus error.
        assert_eq!(b.go(READ), Err(DriverError::Bus));
        b.pio.borrow_mut().jammed = false;
        b.idle(bits_us(QUIET_BITS, BAUD));
        assert_eq!(b.go(READ), Ok(0x2100_0040), "{cut_us}");
    }
}

/// The program lies clear of PIO1's other users: the LED chain's four
/// instructions, the mirrors' one, the bench counter's 28 to 30.
#[test]
fn the_program_fits_between_the_others() {
    let t = crate::neopixel::Timing::for_pio(SYS_HZ).unwrap();
    let led = crate::neopixel::pio_program(&t).unwrap().len();
    assert!(led <= usize::from(ORIGIN));
    assert!(usize::from(ORIGIN) + LEN <= usize::from(crate::pio_run::MIRROR_AT));
    // Every jump stays inside the program.
    for i in program(ORIGIN).iter().filter(|i| **i >> 13 == 0) {
        let to = (*i & 31) as u8;
        assert!((ORIGIN..ORIGIN + LEN as u8).contains(&to), "{i:#06x}");
    }
}
