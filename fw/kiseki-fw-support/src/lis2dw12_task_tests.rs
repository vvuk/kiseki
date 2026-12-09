// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the accelerometer task with the LIS2DW12
//! (`accel_task::run::<Lis2dw12, ..>`, what the firmware runs) against a
//! mock `SpiDevice` that models the chip at register level from DS11811
//! Rev 9: the register file with its reset values, WHO_AM_I, CTRL1 power
//! and rate, the FIFO in bypass or continuous mode (32 slots, FIFO_SAMPLES
//! with Diff and FIFO_OVR), the output registers giving the oldest FIFO
//! sample with the address incremented by IF_ADD_INC, and the first
//! samples after power-up marked unsettled (Table 13 p. 22). A mock fw-core
//! hand-off; embassy-time's mock driver (every test holds
//! [`crate::MOCK_TIME`]).

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used
)]

extern crate std;

use crate::accel_chip::poll_us;
use crate::accel_task::{AccelLink, Run, run};
use crate::lis2dw12::{self as chip, Lis2dw12};
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Waker};
use embassy_time::{Duration, Instant, MockDriver};
use embedded_hal_async::spi::{ErrorKind, ErrorType, Operation, SpiDevice};
use kiseki_proto::{
    AccelChipId, AccelConfig, AccelConfigResult, AccelError, AccelKind, AccelRange, AccelRate,
    AccelStatus,
};
use std::boxed::Box;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec;
use std::vec::Vec;

/// Samples the model marks unsettled after power-up (Table 13 p. 22: 2 at
/// 1600 Hz; one more for the FIFO switch, section 5.3 p. 23).
const UNSETTLED: u32 = 3;

/// One transaction as the chip saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Xfer {
    at: Instant,
    end: Instant,
    mosi: Vec<u8>,
}

/// The simulated chip.
struct Chip {
    regs: [u8; 0x40],
    who: u8,
    /// Every byte read back is this (a floating or stuck MISO line).
    miso: Option<u8>,
    /// The chip ignores writes.
    deaf: bool,
    /// Every transaction fails from now on.
    dead: bool,
    /// Faults of the next transactions, in order (`true`: an error).
    faults: VecDeque<bool>,
    /// The FIFO (sample numbers), newest last.
    fifo: VecDeque<u32>,
    /// FIFO_OVR: a slot was overwritten and the FIFO is still full.
    ovr: bool,
    next_k: u32,
    next_ns: Option<u64>,
    /// First sample number of the current power-up (the next
    /// [`UNSETTLED`] are not settled).
    on_k: u32,
    lost: u32,
    made: Vec<(u32, u64)>,
    violations: Vec<std::string::String>,
    log: Vec<Xfer>,
}

impl Chip {
    fn new() -> Self {
        let mut regs = [0u8; 0x40];
        regs[usize::from(chip::REG_CTRL2)] = 0x04; // reset value, Table 21 p. 33
        Self {
            regs,
            who: kiseki_proto::lis2dw12::WHO_AM_I,
            miso: None,
            deaf: false,
            dead: false,
            faults: VecDeque::new(),
            fifo: VecDeque::new(),
            ovr: false,
            next_k: 0,
            next_ns: None,
            on_k: 0,
            lost: 0,
            made: Vec::new(),
            violations: Vec::new(),
            log: Vec::new(),
        }
    }

    /// A power cycle: every register back to its reset value.
    fn reset(&mut self) {
        let keep = (
            core::mem::take(&mut self.log),
            core::mem::take(&mut self.made),
        );
        let k = self.next_k;
        *self = Self::new();
        (self.log, self.made) = keep;
        self.next_k = k;
    }

    /// Sample period from CTRL1, ns; `None` powered down or in a mode the
    /// driver never sets.
    fn period_ns(&self) -> Option<u64> {
        let c = self.regs[usize::from(chip::REG_CTRL1)];
        if (c >> 2) & 0b11 != 0b01 {
            return None;
        }
        match c >> 4 {
            0b1000 => Some(1_250_000),
            0b1001 => Some(625_000),
            0b0110 => Some(5_000_000),
            _ => None,
        }
    }

    fn measuring(&self) -> bool {
        self.period_ns().is_some()
    }

    fn continuous(&self) -> bool {
        self.regs[usize::from(chip::REG_FIFO_CTRL)] >> 5 == 0b110
    }

    fn advance(&mut self) {
        let now = Instant::now().as_micros() * 1000;
        while let Some(t) = self.next_ns.filter(|t| *t <= now) {
            self.made.push((self.next_k, t));
            if self.continuous() {
                self.fifo.push_back(self.next_k);
                if self.fifo.len() > 32 {
                    self.fifo.pop_front();
                    self.lost += 1;
                    self.ovr = true;
                }
            }
            self.next_k += 1;
            self.next_ns = self.period_ns().map(|p| t + p);
        }
    }

    fn write(&mut self, reg: u8, v: u8) {
        if self.deaf {
            return;
        }
        let was = self.measuring();
        self.regs[usize::from(reg)] = v;
        if reg == chip::REG_FIFO_CTRL && v >> 5 == 0 {
            // Bypass resets the FIFO (section 5.3.1 p. 24).
            self.fifo.clear();
            self.ovr = false;
        }
        let now = Instant::now().as_micros() * 1000;
        match (was, self.period_ns()) {
            (false, Some(p)) => {
                self.next_ns = Some(now + p);
                self.on_k = self.next_k;
            }
            (true, None) => self.next_ns = None,
            _ => {}
        }
    }

    fn read(&mut self, reg: u8) -> u8 {
        match reg {
            chip::REG_WHO_AM_I => self.who,
            chip::REG_FIFO_SAMPLES => {
                let n = self.fifo.len() as u8;
                if n < 32 {
                    self.ovr = false;
                }
                n | if self.ovr { 0x40 } else { 0 }
            }
            0x28..=0x2D => {
                let k = self.fifo.front().copied().unwrap_or(0xFFFF);
                sample_bytes(k)[usize::from(reg - 0x28)]
            }
            r => self.regs[usize::from(r)],
        }
    }

    /// Not one of the first samples after the last power-up.
    fn settled(&self, k: u32) -> bool {
        !(self.on_k..self.on_k + UNSETTLED).contains(&k)
    }
}

/// The bytes the mock chip gives for sample `k`: the number left justified
/// in X (bits 1:0 zero, 14-bit), its complement in Y, 1 g at ±16 g in Z.
fn sample_bytes(k: u32) -> [u8; 6] {
    let x = ((k & 0x3FFF) as u16) << 2;
    let [a, b] = x.to_le_bytes();
    let [y0, y1] = (!x & !3).to_le_bytes();
    let [z0, z1] = (512u16 << 2).to_le_bytes();
    [a, b, y0, y1, z0, z1]
}

fn sample_of(raw: [u8; 6]) -> u32 {
    u32::from(u16::from_le_bytes([raw[0], raw[1]]) >> 2)
}

type Shared = Rc<RefCell<Chip>>;

struct MockSpi(Shared);

impl ErrorType for MockSpi {
    type Error = ErrorKind;
}

impl SpiDevice for MockSpi {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let at = Instant::now();
        let fail = {
            let mut c = self.0.borrow_mut();
            c.dead || c.faults.pop_front().unwrap_or(false)
        };
        let [Operation::TransferInPlace(buf)] = ops else {
            self.0
                .borrow_mut()
                .violations
                .push("not one TransferInPlace".into());
            return Err(ErrorKind::Other);
        };
        // The wire time: 2 µs a byte at 4 MHz.
        embassy_time::Timer::after_micros(2 * buf.len() as u64).await;
        let mut c = self.0.borrow_mut();
        let mosi = buf.to_vec();
        if fail {
            c.log.push(Xfer {
                at,
                end: Instant::now(),
                mosi,
            });
            return Err(ErrorKind::Other);
        }
        c.advance();
        let (read, addr) = (buf[0] & 0x80 != 0, buf[0] & 0x7F);
        let inc = c.regs[usize::from(chip::REG_CTRL2)] & 0x04 != 0;
        if read {
            let data = (0x28..=0x2D).contains(&addr);
            if data && (buf.len() != 7 || addr != 0x28 || !inc) {
                c.violations
                    .push("a data read that is not OUT_X_L..OUT_Z_H in one".into());
            }
            for i in 1..buf.len() {
                let r = if inc {
                    // Rolls back to 0x28 after 0x2D (section 5.3 p. 23).
                    let r = addr + (i as u8 - 1);
                    if data && r > 0x2D { r - 6 } else { r }
                } else {
                    addr
                };
                buf[i] = c.read(r);
            }
            if data && c.continuous() {
                c.fifo.pop_front();
            }
            if let Some(m) = c.miso {
                for b in buf.iter_mut().skip(1) {
                    *b = m;
                }
            }
        } else {
            if buf.len() != 2 {
                c.violations.push("a write that is not one byte".into());
            }
            if !matches!(addr, 0x20..=0x25 | 0x2E | 0x30..=0x36 | 0x3C..=0x3F) {
                c.violations
                    .push(std::format!("a write to {addr:#x}, not a R/W register"));
            }
            if addr == chip::REG_CTRL2 && buf[1] & 0x20 != 0 {
                c.violations.push("CTRL2 bit 5 must be 0".into());
            }
            c.write(addr, buf[1]);
        }
        c.log.push(Xfer {
            at,
            end: Instant::now(),
            mosi,
        });
        Ok(())
    }
}

/// fw-core's side (as in the ADXL345 task tests).
#[derive(Default)]
struct Core {
    job: Option<AccelConfig>,
    taken: Option<AccelConfig>,
    cfg: Option<AccelConfig>,
    running: Option<Run>,
    runs: u32,
    pushes: Vec<(u32, u8, [u8; 6])>,
    events: Vec<(Instant, AccelStatus)>,
    results: Vec<AccelConfigResult>,
}

impl Core {
    fn start(&mut self) {
        self.runs += 1;
        self.running = Some(Run {
            cfg: self.cfg.unwrap(),
            run: self.runs,
        });
    }
}

struct Link(Rc<RefCell<Core>>);

impl AccelLink for Link {
    fn take_job(&mut self) -> Option<AccelConfig> {
        let mut c = self.0.borrow_mut();
        let j = c.job.take();
        c.taken = j;
        j
    }
    fn run(&mut self) -> Option<Run> {
        self.0.borrow().running
    }
    fn tick(&mut self) -> u32 {
        Instant::now().as_micros() as u32
    }
    fn push(&mut self, tick: u32, left: u8, raw: [u8; 6]) {
        let mut c = self.0.borrow_mut();
        if c.running.is_some() {
            c.pushes.push((tick, left, raw));
        }
    }
    fn event(&mut self, status: AccelStatus) {
        let mut c = self.0.borrow_mut();
        if c.running.is_none() {
            return;
        }
        c.events.push((Instant::now(), status));
        if matches!(status, AccelStatus::Bus | AccelStatus::NotConfigured) {
            c.running = None;
        }
    }
    async fn finish(&mut self, r: AccelConfigResult) {
        let mut c = self.0.borrow_mut();
        if let Some(j) = c.taken.take() {
            c.cfg = r.ok().map(|_| j);
            c.results.push(r);
        }
    }
}

fn cfg(rate: AccelRate, range: AccelRange) -> AccelConfig {
    AccelConfig {
        accel: 0,
        kind: AccelKind::Lis2dw12,
        rate,
        range,
    }
}

struct Bench {
    chip: Shared,
    core: Rc<RefCell<Core>>,
    task: RefCell<Pin<Box<dyn Future<Output = ()>>>>,
}

impl Bench {
    fn new() -> Self {
        let chip = Rc::new(RefCell::new(Chip::new()));
        let core = Rc::new(RefCell::new(Core::default()));
        let (mut spi, mut link) = (MockSpi(chip.clone()), Link(core.clone()));
        #[allow(unreachable_code)]
        let task: Pin<Box<dyn Future<Output = ()>>> = Box::pin(async move {
            run::<Lis2dw12, _, _>(&mut spi, &mut link).await;
        });
        Self {
            chip,
            core,
            task: RefCell::new(task),
        }
    }

    fn run(&self, us: u64, mut step: impl FnMut(u64, &Bench) -> bool) {
        let mut cx = Context::from_waker(Waker::noop());
        let t0 = Instant::now();
        let end = t0 + Duration::from_micros(us);
        while Instant::now() < end {
            if step((Instant::now() - t0).as_micros(), self) {
                assert!(self.task.borrow_mut().as_mut().poll(&mut cx).is_pending());
            }
            self.chip.borrow_mut().advance();
            MockDriver::get().advance(Duration::from_micros(1));
        }
    }

    fn run_plain(&self, us: u64) {
        self.run(us, |_, _| true);
    }

    fn cmds(&self, from: usize) -> Vec<Vec<u8>> {
        self.chip.borrow().log[from..]
            .iter()
            .map(|x| x.mosi.clone())
            .collect()
    }

    fn log_len(&self) -> usize {
        self.chip.borrow().log.len()
    }

    fn violations(&self) -> Vec<std::string::String> {
        self.chip.borrow().violations.clone()
    }

    fn statuses(&self) -> Vec<AccelStatus> {
        self.core.borrow().events.iter().map(|e| e.1).collect()
    }
}

fn start() -> std::sync::MutexGuard<'static, ()> {
    let g = crate::MOCK_TIME.lock().unwrap_or_else(|e| e.into_inner());
    MockDriver::get().reset();
    g
}

/// The transactions of a configuration job, as the datasheet frames them.
fn config_frames(c: &AccelConfig) -> Vec<Vec<u8>> {
    let mut v = vec![vec![0x8F, 0]];
    for (r, x) in chip::config_writes(c) {
        v.push(vec![r, x]);
    }
    v.push(vec![0x80 | 0x21, 0]);
    v.push(vec![0x80 | 0x25, 0]);
    v
}

/// The transactions of a stream start.
fn start_frames(c: &AccelConfig) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = chip::config_writes(c)
        .into_iter()
        .chain(chip::start_writes(c))
        .map(|(r, x)| vec![r, x])
        .collect();
    for r in [0x21, 0x25, 0x3F, 0x2E, 0x20] {
        v.push(vec![0x80 | r, 0]);
    }
    v
}

fn configured(rate: AccelRate) -> Bench {
    let b = Bench::new();
    b.core.borrow_mut().job = Some(cfg(rate, AccelRange::G16));
    b.run_plain(2_000);
    assert_eq!(
        b.core.borrow().results,
        vec![Ok(AccelChipId { devid: 0x44 })]
    );
    b
}

#[test]
fn boot_powers_the_chip_down_and_idle_costs_no_bus_traffic() {
    let _g = start();
    let b = Bench::new();
    b.chip.borrow_mut().regs[0x20] = 0x94;
    b.run_plain(100_000);
    assert_eq!(b.cmds(0), vec![vec![0x20, 0x00]]);
    assert!(!b.chip.borrow().measuring());
    assert!(b.violations().is_empty());
}

#[test]
fn configures_both_rates_and_every_range_and_stays_powered_down() {
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600] {
        for range in [
            AccelRange::G2,
            AccelRange::G4,
            AccelRange::G8,
            AccelRange::G16,
        ] {
            let b = Bench::new();
            let c = cfg(rate, range);
            b.core.borrow_mut().job = Some(c);
            b.run_plain(20_000);
            assert_eq!(
                b.core.borrow().results,
                vec![Ok(AccelChipId { devid: 0x44 })]
            );
            let mut want = vec![vec![0x20, 0]];
            want.extend(config_frames(&c));
            assert_eq!(b.cmds(0), want, "{rate:?} {range:?}");
            let ch = b.chip.borrow();
            assert_eq!(ch.regs[0x25], chip::ctrl6(range));
            assert_eq!(ch.regs[0x21], 0x0E);
            assert!(!ch.measuring());
            assert!(ch.made.is_empty(), "no sample made powered down");
            assert!(b.violations().is_empty(), "{:?}", b.violations());
        }
    }
}

#[test]
fn a_rate_the_chip_lacks_or_another_kind_is_refused_without_writes() {
    let _g = start();
    for (c, want) in [
        (
            cfg(AccelRate::Hz3200, AccelRange::G16),
            AccelError::NoSuchAccel,
        ),
        (
            AccelConfig {
                kind: AccelKind::Adxl345,
                ..cfg(AccelRate::Hz1600, AccelRange::G16)
            },
            AccelError::WrongChip(0x44),
        ),
    ] {
        let b = Bench::new();
        b.core.borrow_mut().job = Some(c);
        b.run_plain(10_000);
        assert_eq!(b.core.borrow().results, vec![Err(want)]);
        assert_eq!(b.cmds(0), vec![vec![0x20, 0], vec![0x8F, 0]]);
    }
}

#[test]
fn a_wrong_missing_or_deaf_chip_is_reported() {
    let _g = start();
    for (setup, want, writes) in [
        (
            (|c: &mut Chip| c.who = 0x33) as fn(&mut Chip),
            AccelError::WrongChip(0x33),
            false,
        ),
        // An ADXL345 where a LIS2DW12 should be.
        (
            |c: &mut Chip| c.who = 0xE5,
            AccelError::WrongChip(0xE5),
            false,
        ),
        (
            |c: &mut Chip| c.miso = Some(0x00),
            AccelError::NoChip,
            false,
        ),
        (
            |c: &mut Chip| c.miso = Some(0xFF),
            AccelError::NoChip,
            false,
        ),
        (|c: &mut Chip| c.dead = true, AccelError::Bus, false),
        (|c: &mut Chip| c.deaf = true, AccelError::Bus, true),
    ] {
        let b = Bench::new();
        setup(&mut b.chip.borrow_mut());
        b.core.borrow_mut().job = Some(cfg(AccelRate::Hz1600, AccelRange::G16));
        b.run_plain(10_000);
        assert_eq!(b.core.borrow().results, vec![Err(want)]);
        assert_eq!(b.cmds(0).len() > 2, writes, "{want:?}");
    }
}

/// Start a stream and check it for `ms`: every settled sample made after
/// the start pushed once, in order, `left` counting down to 0 in every
/// poll, no unsettled one pushed.
fn stream_ok(rate: AccelRate, ms: u64) {
    let b = configured(rate);
    let from = b.log_len();
    b.core.borrow_mut().start();
    b.run_plain(ms * 1000);
    let core = b.core.borrow();
    let ch = b.chip.borrow();
    assert!(b.violations().is_empty(), "{:?}", b.violations());
    assert!(core.events.is_empty(), "{:?}", core.events);
    let want = start_frames(&cfg(rate, AccelRange::G16));
    assert_eq!(b.cmds(from)[..want.len()], want[..]);
    let got: Vec<u32> = core.pushes.iter().map(|p| sample_of(p.2)).collect();
    let n = got.len();
    // The first sample pushed is the first settled one; none after is
    // missing (only the ones still in the FIFO at the end are not pushed).
    assert_eq!(got[0], ch.on_k + UNSETTLED);
    assert!(got.iter().all(|k| ch.settled(*k)));
    assert_eq!(
        got,
        (got[0]..got[0] + n as u32).collect::<Vec<_>>(),
        "in order, none twice"
    );
    assert!(
        n + UNSETTLED as usize + 9 >= ch.made.len(),
        "{n} of {}",
        ch.made.len()
    );
    assert_eq!(ch.lost, 0);
    let mut i = 0;
    let mut polls = 0;
    while i < n {
        let first = core.pushes[i].1;
        for j in 0..=usize::from(first) {
            assert_eq!(core.pushes[i + j].1, first - j as u8);
        }
        assert!(first < 12, "a poll of {} entries", first + 1);
        i += usize::from(first) + 1;
        polls += 1;
    }
    let want = ms * u64::from(rate.hz()) / 8 / 1000;
    assert!(
        polls as u64 + 2 >= want && polls as u64 <= want + 1,
        "{polls} polls"
    );
    let period_us = 1_000_000 / u64::from(rate.hz());
    for (tick, left, raw) in &core.pushes {
        let made_us = ch.made.iter().find(|m| m.0 == sample_of(*raw)).unwrap().1 / 1000;
        assert!(u64::from(*tick) >= made_us);
        if *left == 0 {
            assert!(u64::from(*tick) - made_us <= period_us + 12 * 30);
        }
    }
}

#[test]
fn a_stream_is_drained_at_both_rates_without_its_first_samples() {
    let _g = start();
    stream_ok(AccelRate::Hz800, 200);
    stream_ok(AccelRate::Hz1600, 200);
}

#[test]
fn a_late_poll_finds_the_fifo_overrun_and_flags_the_overflow() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run(150_000, |t, _| !(30_000..70_000).contains(&t));
    let core = b.core.borrow();
    let ch = b.chip.borrow();
    assert!(b.violations().is_empty(), "{:?}", b.violations());
    assert!(ch.lost > 0);
    assert_eq!(b.statuses(), vec![AccelStatus::Overflow]);
    let i = core.pushes.iter().position(|p| p.1 == 31).unwrap();
    for j in 0..32 {
        assert_eq!(core.pushes[i + j].1, 31 - j as u8);
    }
    let gap = sample_of(core.pushes[i].2) - sample_of(core.pushes[i - 1].2) - 1;
    assert_eq!(gap, ch.lost);
    assert!(core.running.is_some());
    assert!(core.pushes.len() - i > 100);
}

#[test]
fn a_bus_error_while_streaming_ends_the_stream_and_powers_the_chip_down() {
    let _g = start();
    let n_start = start_frames(&cfg(AccelRate::Hz1600, AccelRange::G16)).len();
    assert_eq!(n_start, 15);
    for k in (0..=n_start + 1).chain([n_start + 6]) {
        let b = configured(AccelRate::Hz1600);
        let from = b.log_len();
        {
            let mut ch = b.chip.borrow_mut();
            for _ in 0..k {
                ch.faults.push_back(false);
            }
            ch.faults.push_back(true);
        }
        b.core.borrow_mut().start();
        b.run_plain(100_000);
        assert_eq!(b.statuses(), vec![AccelStatus::Bus], "fault at {k}");
        assert!(b.core.borrow().running.is_none());
        let log = b.cmds(from);
        assert_eq!(log.len(), k + 2, "fault at {k}: {log:?}");
        assert_eq!(log[k + 1], vec![0x20, 0x00]);
        assert!(!b.chip.borrow().measuring());
    }
}

#[test]
fn garbage_on_miso_ends_the_stream_as_a_bus_error() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run(60_000, |t, b| {
        if t == 30_000 {
            b.chip.borrow_mut().miso = Some(0xFF);
        }
        true
    });
    assert_eq!(b.statuses(), vec![AccelStatus::Bus]);
    assert!(b.core.borrow().events[0].0.as_micros() < 30_000 + 6_000 + 3_000);
}

#[test]
fn a_chip_that_resets_mid_stream_is_found() {
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600] {
        let p = u64::from(poll_us(rate));
        let b = configured(rate);
        b.core.borrow_mut().start();
        let at = 10 * p + 77;
        let mut changed = 0;
        b.run(at + 12 * p, |t, b| {
            if t == at {
                b.chip.borrow_mut().reset();
                changed = Instant::now().as_micros();
            }
            true
        });
        assert_eq!(b.statuses(), vec![AccelStatus::NotConfigured], "{rate:?}");
        let took = b.core.borrow().events[0].0.as_micros() - changed;
        assert!(took <= 8 * p, "{rate:?}: {took} us");
    }
    // MISO stuck low: FIFO_SAMPLES reads 0, then WHO_AM_I 0: a bus error.
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run(100_000, |t, b| {
        if t == 30_000 {
            b.chip.borrow_mut().miso = Some(0x00);
        }
        true
    });
    assert_eq!(b.statuses(), vec![AccelStatus::Bus]);
}

#[test]
fn stop_and_restart_empty_the_fifo_and_drop_the_unsettled_samples_again() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run_plain(50_000);
    let before = b.core.borrow().pushes.len();
    b.core.borrow_mut().running = None;
    let from = b.log_len();
    b.run_plain(100_000);
    assert_eq!(b.cmds(from), vec![vec![0x20, 0x00]]);
    assert!(!b.chip.borrow().measuring());
    let made_at_stop = b.chip.borrow().made.len() as u32;
    b.core.borrow_mut().start();
    b.run_plain(50_000);
    let core = b.core.borrow();
    assert_eq!(sample_of(core.pushes[before].2), made_at_stop + UNSETTLED);
    assert!(core.events.is_empty());
    assert!(b.violations().is_empty());
}
