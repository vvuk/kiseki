// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the ADXL345 task: the code the firmware runs, against a
//! mock `SpiDevice` (a register file and a 32-entry stream FIFO filled in
//! mock time at the configured rate, with scripted faults and wire times)
//! and a mock fw-core hand-off, on embassy-time's mock driver (shared with
//! the LDC1612 tests: every test holds [`crate::MOCK_TIME`]).

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used
)]

extern crate std;

use super::*;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Waker};
use embassy_time::MockDriver;
use embedded_hal_async::spi::{ErrorKind, ErrorType};
use kiseki_proto::{AccelKind, AccelRange};
use std::boxed::Box;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec;
use std::vec::Vec;

/// What can go wrong on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The transfer reports an error.
    Error,
    /// The transfer never completes.
    Hang,
}

/// One transaction as the chip saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Xfer {
    at: Instant,
    end: Instant,
    mosi: Vec<u8>,
}

/// The simulated chip.
struct Chip {
    regs: [u8; 64],
    devid: u8,
    /// Every byte read back is this (a floating or stuck MISO line).
    miso: Option<u8>,
    /// The chip ignores writes.
    deaf: bool,
    /// Faults of the next transactions, in order (`None`: works).
    faults: VecDeque<Option<Fault>>,
    /// Every transaction fails from now on.
    dead: bool,
    /// The FIFO (sample numbers), newest last.
    fifo: VecDeque<u32>,
    /// Next sample's number and instant (ns of mock time), while measuring.
    next_k: u32,
    next_ns: Option<u64>,
    /// Samples overwritten in a full FIFO.
    lost: u32,
    /// Instant of each sample generated.
    made: Vec<(u32, u64)>,
    /// A FIFO or FIFO_STATUS read that started less than 5 µs after an
    /// entry read ended; a single-byte data read; a frame of a wrong shape.
    violations: Vec<std::string::String>,
    last_pop_end: Option<Instant>,
    log: Vec<Xfer>,
    /// Shared DMA (K-553, [`SharedPort`]): the eddy probe holds the
    /// channels; this task holds them; open/release times.
    other_holds: bool,
    held: bool,
    opens: Vec<Instant>,
    releases: Vec<Instant>,
}

impl Chip {
    fn new() -> Self {
        let mut regs = [0u8; 64];
        regs[usize::from(dev::REG_BW_RATE)] = 0x0A; // reset value, Rev. 0 Table 16
        regs[usize::from(dev::REG_INT_SOURCE)] = 0x02;
        Self {
            regs,
            devid: dev::DEVID,
            miso: None,
            deaf: false,
            faults: VecDeque::new(),
            dead: false,
            fifo: VecDeque::new(),
            next_k: 0,
            next_ns: None,
            lost: 0,
            made: Vec::new(),
            violations: Vec::new(),
            last_pop_end: None,
            log: Vec::new(),
            other_holds: false,
            held: false,
            opens: Vec::new(),
            releases: Vec::new(),
        }
    }

    /// A power cycle: every register back to its reset value.
    fn reset(&mut self) {
        let keep = (self.devid, core::mem::take(&mut self.log));
        let dma = (
            self.other_holds,
            self.held,
            core::mem::take(&mut self.opens),
            core::mem::take(&mut self.releases),
        );
        *self = Self::new();
        (self.devid, self.log) = keep;
        (self.other_holds, self.held, self.opens, self.releases) = dma;
    }

    fn period_ns(&self) -> u64 {
        match self.regs[usize::from(dev::REG_BW_RATE)] & 0x0F {
            0x0D => 1_250_000,
            0x0E => 625_000,
            0x0F => 312_500,
            _ => 10_000_000,
        }
    }

    fn measuring(&self) -> bool {
        self.regs[usize::from(dev::REG_POWER_CTL)] & chip::POWER_CTL_MEASURE != 0
    }

    fn stream(&self) -> bool {
        self.regs[usize::from(dev::REG_FIFO_CTL)] & 0xC0 == 0x80
    }

    /// Generate every sample due by now.
    fn advance(&mut self) {
        let now = Instant::now().as_micros() * 1000;
        while let Some(t) = self.next_ns.filter(|t| *t <= now) {
            self.made.push((self.next_k, t));
            if self.stream() {
                self.fifo.push_back(self.next_k);
                if self.fifo.len() > 32 {
                    self.fifo.pop_front();
                    self.lost += 1;
                }
            }
            self.next_k += 1;
            self.next_ns = Some(t + self.period_ns());
        }
    }

    fn write(&mut self, reg: u8, v: u8) {
        if self.deaf {
            return;
        }
        let was = self.measuring();
        self.regs[usize::from(reg)] = v;
        if reg == dev::REG_FIFO_CTL && v & 0xC0 == 0 {
            // Bypass clears the FIFO (Rev. 0 p. 13).
            self.fifo.clear();
        }
        if !was && self.measuring() {
            let now = Instant::now().as_micros() * 1000;
            self.next_ns = Some(now + self.period_ns());
        }
        if was && !self.measuring() {
            self.next_ns = None;
        }
    }

    fn read(&mut self, reg: u8) -> u8 {
        match reg {
            0x00 => self.devid,
            0x39 => self.fifo.len() as u8,
            0x32..=0x37 => {
                let k = self.fifo.front().copied().unwrap_or(0xFFFF);
                let raw = sample_bytes(k);
                raw[usize::from(reg - 0x32)]
            }
            r => self.regs[usize::from(r & 0x3F)],
        }
    }
}

/// The bytes the mock chip gives for sample `k` (the sample number in X,
/// its complement in Y, a constant in Z).
fn sample_bytes(k: u32) -> [u8; 6] {
    let x = (k & 0xFFFF) as u16;
    let [a, b] = x.to_le_bytes();
    [a, b, !a, !b, 0x10, 0x01]
}

fn sample_of(raw: [u8; 6]) -> u32 {
    u32::from(u16::from_le_bytes([raw[0], raw[1]]))
}

type Shared = Rc<RefCell<Chip>>;

struct MockSpi(Shared);

impl ErrorType for MockSpi {
    type Error = ErrorKind;
}

impl SpiDevice for MockSpi {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let at = Instant::now();
        let fault = {
            let mut c = self.0.borrow_mut();
            if c.dead {
                Some(Fault::Error)
            } else {
                c.faults.pop_front().flatten()
            }
        };
        if fault == Some(Fault::Hang) {
            core::future::pending::<()>().await;
        }
        let [Operation::TransferInPlace(buf)] = ops else {
            self.0
                .borrow_mut()
                .violations
                .push("not one TransferInPlace".into());
            return Err(ErrorKind::Other);
        };
        // The wire time: 2 µs a byte at 4 MHz.
        Timer::after_micros(2 * buf.len() as u64).await;
        let mut c = self.0.borrow_mut();
        if c.other_holds {
            c.violations
                .push("a transfer while the eddy probe holds the DMA".into());
        }
        let mosi = buf.to_vec();
        if fault == Some(Fault::Error) {
            c.log.push(Xfer {
                at,
                end: Instant::now(),
                mosi,
            });
            return Err(ErrorKind::Other);
        }
        c.advance();
        let cmd = buf[0];
        let (read, multi, addr) = (cmd & 0x80 != 0, cmd & 0x40 != 0, cmd & 0x3F);
        let data = (0x32..=0x37).contains(&addr);
        if read && (data || addr == dev::REG_FIFO_STATUS) {
            if let Some(e) = c.last_pop_end {
                if at < e + Duration::from_micros(5) {
                    c.violations.push(std::format!(
                        "FIFO read at {} µs, {} µs after an entry read",
                        at.as_micros(),
                        (at - e).as_micros()
                    ));
                }
            }
        }
        if read {
            if data && !multi {
                c.violations.push("single-byte data read".into());
            }
            for i in 1..buf.len() {
                let r = if multi { addr + (i as u8 - 1) } else { addr };
                buf[i] = c.read(r);
            }
            if data {
                if buf.len() != chip::ENTRY_FRAME || addr != 0x32 {
                    c.violations
                        .push("an entry read that is not 0x32..0x37".into());
                }
                c.fifo.pop_front();
                c.last_pop_end = Some(Instant::now());
            }
            if let Some(m) = c.miso {
                for b in buf.iter_mut().skip(1) {
                    *b = m;
                }
            }
        } else {
            if multi || buf.len() != 2 {
                c.violations.push("a write that is not one byte".into());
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

/// fw-core's side, as `kiseki_fw_core::accel` behaves: a pending job; the
/// stream runs until a stop or a terminal event (`Bus`, `NotConfigured`).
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
        kind: AccelKind::Adxl345,
        rate,
        range,
    }
}

/// The task with its mocks, run in steps of 1 µs of mock time. One task
/// for the bench's life (it boots once).
struct Bench {
    chip: Shared,
    core: Rc<RefCell<Core>>,
    task: RefCell<Pin<Box<dyn Future<Output = ()>>>>,
}

/// The accelerometer's bus with DMA channels shared with the eddy probe
/// (K-553): opens only while the eddy probe does not hold them.
struct SharedPort(Shared);

impl crate::accel_task::SpiPort for SharedPort {
    type Dev<'a> = MockSpi;
    fn open(&mut self) -> Option<MockSpi> {
        let mut c = self.0.borrow_mut();
        if c.other_holds {
            return None;
        }
        if !c.held {
            c.held = true;
            c.opens.push(Instant::now());
        }
        Some(MockSpi(self.0.clone()))
    }
    fn release(&mut self) {
        let mut c = self.0.borrow_mut();
        if c.held {
            c.held = false;
            c.releases.push(Instant::now());
        }
    }
}

impl Bench {
    /// The task on a [`SharedPort`].
    fn shared() -> Self {
        let chip = Rc::new(RefCell::new(Chip::new()));
        let core = Rc::new(RefCell::new(Core::default()));
        let (mut port, mut link) = (SharedPort(chip.clone()), Link(core.clone()));
        #[allow(unreachable_code)]
        let task: Pin<Box<dyn Future<Output = ()>>> = Box::pin(async move {
            crate::accel_task::run_port::<crate::adxl345::Adxl345, _, _>(&mut port, &mut link)
                .await;
        });
        Self {
            chip,
            core,
            task: RefCell::new(task),
        }
    }

    fn new() -> Self {
        let chip = Rc::new(RefCell::new(Chip::new()));
        let core = Rc::new(RefCell::new(Core::default()));
        let (mut spi, mut link) = (MockSpi(chip.clone()), Link(core.clone()));
        #[allow(unreachable_code)]
        let task: Pin<Box<dyn Future<Output = ()>>> = Box::pin(async move {
            run(&mut spi, &mut link).await;
        });
        Self {
            chip,
            core,
            task: RefCell::new(task),
        }
    }

    /// Run the task for `us` µs; `step(t_us, bench)` before every step
    /// says whether the task is polled in it (`false`: the executor is busy
    /// elsewhere, the task runs late).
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

    fn log(&self) -> Vec<Xfer> {
        self.chip.borrow().log.clone()
    }

    fn violations(&self) -> Vec<std::string::String> {
        self.chip.borrow().violations.clone()
    }

    /// The first bytes of every transaction since `from`.
    fn cmds(&self, from: usize) -> Vec<Vec<u8>> {
        self.log()[from..].iter().map(|x| x.mosi.clone()).collect()
    }
}

fn start() -> std::sync::MutexGuard<'static, ()> {
    let g = crate::MOCK_TIME.lock().unwrap_or_else(|e| e.into_inner());
    MockDriver::get().reset();
    g
}

/// The transactions of a configuration of `c`, as the datasheet frames them.
fn config_frames(c: &AccelConfig) -> Vec<Vec<u8>> {
    let mut v = vec![vec![0x80, 0]];
    for (r, x) in chip::config_writes(c) {
        v.push(vec![r, x]);
    }
    v.push(vec![0x80 | 0x2C, 0]);
    v.push(vec![0x80 | 0x31, 0]);
    v
}

/// The transactions of a stream start of `c` (±16 g benches).
fn start_frames(c: &AccelConfig) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = chip::config_writes(c)
        .into_iter()
        .chain(chip::START_WRITES)
        .map(|(r, x)| vec![r, x])
        .collect();
    for r in [0x2E, 0x2C, 0x31, 0x38, 0x2D] {
        v.push(vec![0x80 | r, 0]);
    }
    v
}

/// A bench configured at `rate`, ±16 g (boot standby and the job done).
fn configured(rate: AccelRate) -> Bench {
    let b = Bench::new();
    b.core.borrow_mut().job = Some(cfg(rate, AccelRange::G16));
    b.run_plain(2_000);
    assert_eq!(
        b.core.borrow().results,
        vec![Ok(AccelChipId { devid: 0xE5 })]
    );
    b
}

#[test]
fn boot_puts_the_chip_into_standby_and_idle_costs_no_bus_traffic() {
    let _g = start();
    let b = Bench::new();
    b.chip.borrow_mut().regs[usize::from(dev::REG_POWER_CTL)] = 0x08;
    b.run_plain(100_000);
    assert_eq!(b.cmds(0), vec![vec![0x2D, 0x00]]);
    assert!(!b.chip.borrow().measuring());
    assert!(b.violations().is_empty());
}

#[test]
fn configures_every_rate_and_range_and_stays_in_standby() {
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200] {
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
                vec![Ok(AccelChipId { devid: 0xE5 })]
            );
            let mut want = vec![vec![0x2D, 0]];
            want.extend(config_frames(&c));
            assert_eq!(b.cmds(0), want, "{rate:?} {range:?}");
            let chip = b.chip.borrow();
            assert_eq!(chip.regs[0x2C], chip::bw_rate(rate));
            assert_eq!(chip.regs[0x31], chip::data_format(range));
            assert_eq!(chip.regs[0x31] & 0x40, 0, "4-wire SPI");
            assert!(!chip.measuring());
            assert!(chip.made.is_empty(), "no sample made in standby");
        }
    }
}

#[test]
fn a_wrong_or_missing_chip_is_reported_without_writes() {
    let _g = start();
    for (setup, want) in [
        (
            (|c: &mut Chip| c.devid = 0x12) as fn(&mut Chip),
            AccelError::WrongChip(0x12),
        ),
        (|c: &mut Chip| c.miso = Some(0x00), AccelError::NoChip),
        (|c: &mut Chip| c.miso = Some(0xFF), AccelError::NoChip),
        (|c: &mut Chip| c.dead = true, AccelError::Bus),
    ] {
        let b = Bench::new();
        setup(&mut b.chip.borrow_mut());
        b.core.borrow_mut().job = Some(cfg(AccelRate::Hz1600, AccelRange::G16));
        b.run_plain(10_000);
        assert_eq!(b.core.borrow().results, vec![Err(want)]);
        // The boot standby and the DEVID read only.
        assert_eq!(b.cmds(0), vec![vec![0x2D, 0], vec![0x80, 0]], "{want:?}");
    }
}

#[test]
fn a_chip_that_ignores_writes_fails_the_read_back() {
    let _g = start();
    let b = Bench::new();
    b.chip.borrow_mut().deaf = true;
    b.core.borrow_mut().job = Some(cfg(AccelRate::Hz1600, AccelRange::G16));
    b.run_plain(10_000);
    assert_eq!(b.core.borrow().results, vec![Err(AccelError::Bus)]);
}

#[test]
fn a_bus_error_at_any_step_of_the_configuration_is_reported() {
    let _g = start();
    let c = cfg(AccelRate::Hz1600, AccelRange::G16);
    let steps = config_frames(&c).len();
    for k in 0..steps {
        for fault in [Fault::Error, Fault::Hang] {
            let b = Bench::new();
            {
                let mut ch = b.chip.borrow_mut();
                // The boot standby works; transaction k of the job fails.
                ch.faults.push_back(None);
                for _ in 0..k {
                    ch.faults.push_back(None);
                }
                ch.faults.push_back(Some(fault));
            }
            b.core.borrow_mut().job = Some(c);
            b.run_plain(20_000);
            assert_eq!(
                b.core.borrow().results,
                vec![Err(AccelError::Bus)],
                "step {k} {fault:?}"
            );
            // Nothing after the failed transaction.
            assert_eq!(b.log().len(), 1 + k + usize::from(fault == Fault::Error));
        }
    }
}

/// Start a stream and check it for `ms`: every sample made after the start
/// pushed once, in order, `left` counting down to 0 in every poll, the pop
/// gap kept.
fn stream_ok(rate: AccelRate, ms: u64) {
    let b = configured(rate);
    let from = b.log().len();
    b.core.borrow_mut().start();
    b.run_plain(ms * 1000);
    let core = b.core.borrow();
    let chip = b.chip.borrow();
    assert!(b.violations().is_empty(), "{:?}", b.violations());
    assert!(core.events.is_empty(), "{:?}", core.events);
    // The start: configured (FIFO emptied), stream mode, measure, read back.
    let want = start_frames(&cfg(rate, AccelRange::G16));
    assert_eq!(b.cmds(from)[..want.len()], want[..]);
    let got: Vec<u32> = core.pushes.iter().map(|p| sample_of(p.2)).collect();
    let n = got.len();
    // Every sample made, except the ones still in the FIFO at the end.
    assert!(
        n + 9 >= chip.made.len() && n <= chip.made.len(),
        "{n} of {}",
        chip.made.len()
    );
    assert_eq!(
        got,
        (0..n as u32).collect::<Vec<_>>(),
        "in order, none twice"
    );
    assert_eq!(chip.lost, 0);
    // Polls: the entries of one poll carry left n-1 .. 0.
    let mut polls = 0;
    let mut i = 0;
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
    // Each sample was read after it was made, and an entry read with
    // left == 0 within one sample period plus the poll's reads after it
    // was made.
    let period_us = 1_000_000 / u64::from(rate.hz());
    for (tick, left, raw) in &core.pushes {
        let made_us = chip.made[sample_of(*raw) as usize].1 / 1000;
        assert!(u64::from(*tick) >= made_us);
        if *left == 0 {
            assert!(
                u64::from(*tick) - made_us <= period_us + 12 * 30,
                "{tick} {made_us}"
            );
        }
    }
    // The ticks never go back.
    assert!(core.pushes.windows(2).all(|w| w[1].0 >= w[0].0));
}

#[test]
fn a_stream_is_drained_at_every_rate() {
    let _g = start();
    stream_ok(AccelRate::Hz800, 200);
    stream_ok(AccelRate::Hz1600, 200);
    stream_ok(AccelRate::Hz3200, 200);
}

#[test]
fn a_late_poll_finds_the_fifo_full_and_flags_the_overflow() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    // The executor is busy from 30 ms to 70 ms: 64 samples, the FIFO keeps
    // the newest 32.
    b.run(150_000, |t, _| !(30_000..70_000).contains(&t));
    let core = b.core.borrow();
    let chip = b.chip.borrow();
    assert!(b.violations().is_empty(), "{:?}", b.violations());
    assert!(chip.lost > 0);
    let ov: Vec<_> = core.events.iter().map(|e| e.1).collect();
    assert_eq!(ov, vec![AccelStatus::Overflow]);
    // The late poll read the full FIFO: 32 entries, left 31 .. 0.
    let i = core.pushes.iter().position(|p| p.1 == 31).unwrap();
    for j in 0..32 {
        assert_eq!(core.pushes[i + j].1, 31 - j as u8);
    }
    // Exactly the overwritten samples are missing, nothing else.
    let got: Vec<u32> = core.pushes.iter().map(|p| sample_of(p.2)).collect();
    let gap = sample_of(core.pushes[i].2) - sample_of(core.pushes[i - 1].2) - 1;
    assert_eq!(gap, chip.lost);
    assert!(got.windows(2).all(|w| w[1] > w[0]));
    // The stream goes on after it.
    assert!(core.running.is_some());
    assert!(core.pushes.len() - i > 100);
}

#[test]
fn a_bus_error_while_streaming_ends_the_stream_and_the_chip_goes_to_standby() {
    let _g = start();
    // Every transfer of the start (12), then a poll's status read, its first
    // and a later entry read.
    assert_eq!(
        start_frames(&cfg(AccelRate::Hz1600, AccelRange::G16)).len(),
        12
    );
    for k in (0usize..=13).chain([18]) {
        let b = configured(AccelRate::Hz1600);
        let from = b.log().len();
        {
            let mut ch = b.chip.borrow_mut();
            for _ in 0..k {
                ch.faults.push_back(None);
            }
            ch.faults.push_back(Some(Fault::Error));
        }
        b.core.borrow_mut().start();
        b.run_plain(100_000);
        let core = b.core.borrow();
        assert_eq!(
            core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
            vec![AccelStatus::Bus],
            "fault at {k}"
        );
        assert!(core.running.is_none());
        // After the failure: one standby write, then silence.
        let log = b.cmds(from);
        assert_eq!(log.len(), k + 2, "fault at {k}: {log:?}");
        assert_eq!(log[k + 1], vec![0x2D, 0x00]);
        assert!(!b.chip.borrow().measuring());
    }
}

#[test]
fn a_hanging_transfer_is_bounded() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    {
        let mut ch = b.chip.borrow_mut();
        // The first entry read.
        for _ in 0..13 {
            ch.faults.push_back(None);
        }
        ch.faults.push_back(Some(Fault::Hang));
    }
    b.core.borrow_mut().start();
    b.run_plain(50_000);
    let core = b.core.borrow();
    let (t, st) = core.events[0];
    assert_eq!(st, AccelStatus::Bus);
    let hung = b.log()[b.log().len() - 2].end; // the transfer before it
    assert!((t - hung).as_micros() <= TRANSFER_TIMEOUT_US + 100);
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
    let core = b.core.borrow();
    assert_eq!(
        core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![AccelStatus::Bus]
    );
    assert!(core.events[0].0.as_micros() < 30_000 + 6_000 + 3_000);
}

#[test]
fn a_chip_that_stops_answering_is_found() {
    let _g = start();
    // MISO goes low (a broken wire): FIFO_STATUS reads 0, then DEVID 0.
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run(100_000, |t, b| {
        if t == 30_000 {
            b.chip.borrow_mut().miso = Some(0x00);
        }
        true
    });
    let core = b.core.borrow();
    assert_eq!(
        core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![AccelStatus::Bus]
    );
    let t = core.events[0].0.as_micros();
    assert!((30_000 + 10_000..30_000 + 30_000).contains(&t), "{t}");
    drop(core);
    // A chip that lost power and came back in its reset state: answers,
    // but is not measuring.
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run(100_000, |t, b| {
        if t == 30_000 {
            b.chip.borrow_mut().reset();
        }
        true
    });
    let core = b.core.borrow();
    assert_eq!(
        core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![AccelStatus::NotConfigured]
    );
}

#[test]
fn stop_and_restart_empty_the_fifo_and_standby_costs_nothing() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run_plain(50_000);
    let before = b.core.borrow().pushes.len();
    let last = sample_of(b.core.borrow().pushes[before - 1].2);
    // Stop: one standby write, then nothing for 100 ms.
    b.core.borrow_mut().running = None;
    let from = b.log().len();
    b.run_plain(100_000);
    assert_eq!(b.cmds(from), vec![vec![0x2D, 0x00]]);
    assert!(!b.chip.borrow().measuring());
    let made_at_stop = b.chip.borrow().made.len() as u32;
    // A new run: the FIFO is emptied before measuring again; the first
    // sample pushed is the first one made after the restart.
    b.core.borrow_mut().start();
    let from = b.log().len();
    b.run_plain(50_000);
    let want = start_frames(&cfg(AccelRate::Hz1600, AccelRange::G16));
    assert_eq!(b.cmds(from)[..want.len()], want[..]);
    let core = b.core.borrow();
    let first = sample_of(core.pushes[before].2);
    assert!(first > last);
    assert_eq!(first, made_at_stop);
    assert!(core.events.is_empty());
    assert!(b.violations().is_empty());
}

#[test]
fn a_new_configuration_after_a_stream_is_taken() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run_plain(20_000);
    b.core.borrow_mut().running = None;
    b.run_plain(5_000);
    b.core.borrow_mut().job = Some(cfg(AccelRate::Hz3200, AccelRange::G2));
    b.run_plain(5_000);
    assert_eq!(b.core.borrow().results.len(), 2);
    let chip = b.chip.borrow();
    assert_eq!(chip.regs[0x2C], 0x0F);
    assert_eq!(chip.regs[0x31], 0x08);
    assert!(!chip.measuring());
}

#[test]
fn next_poll_keeps_the_period_and_a_gap() {
    let _g = start();
    let t = Instant::from_micros(1_000_000);
    let us = 5_000;
    let p = Duration::from_micros(us);
    assert_eq!(
        next_poll::<EmbassyTime>(t, t + Duration::from_micros(300), us),
        t + p
    );
    // A slow poll stretches the period by at least a quarter of it.
    let end = t + Duration::from_micros(4_900);
    assert_eq!(
        next_poll::<EmbassyTime>(t, end, us),
        end + Duration::from_micros(1_250)
    );
    // A late one starts a period from its end's quarter, no burst.
    let end = t + Duration::from_micros(40_000);
    assert_eq!(
        next_poll::<EmbassyTime>(t, end, us),
        end + Duration::from_micros(1_250)
    );
}

#[test]
fn a_chip_reset_while_idle_is_configured_again_at_the_next_start() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.core.borrow_mut().start();
    b.run_plain(30_000);
    b.core.borrow_mut().running = None;
    b.run_plain(10_000);
    b.chip.borrow_mut().reset(); // 100 Hz, 10-bit, +-2 g, standby
    let before = b.core.borrow().pushes.len();
    b.core.borrow_mut().start(); // the same configuration, no job
    b.run_plain(200_000);
    let core = b.core.borrow();
    let chip = b.chip.borrow();
    assert!(core.events.is_empty(), "{:?}", core.events);
    let n = core.pushes.len() - before;
    assert!((300..=320).contains(&n), "{n} samples in 200 ms at 1600 Hz");
    assert_eq!(chip.regs[0x2C], 0x0E);
    assert_eq!(chip.regs[0x31], 0x0B);
}

#[test]
fn a_chip_that_does_not_hold_its_configuration_refuses_the_start() {
    let _g = start();
    let b = configured(AccelRate::Hz1600);
    b.chip.borrow_mut().reset();
    b.chip.borrow_mut().deaf = true;
    b.core.borrow_mut().start();
    b.run_plain(50_000);
    let core = b.core.borrow();
    assert_eq!(
        core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![AccelStatus::NotConfigured]
    );
    assert!(core.pushes.is_empty());
    // Refused by the start's read-back, before any poll.
    assert!(b.log().iter().all(|x| x.mosi[0] != 0xB9));
}

#[test]
fn a_chip_measuring_at_the_reset_rate_mid_stream_is_found() {
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200] {
        let p = u64::from(chip::poll_us(rate));
        // The change at several points of the poll cycle.
        for i in 0..8 {
            let at = 10 * p + i * p / 2 + 77;
            let b = configured(rate);
            b.core.borrow_mut().start();
            let mut changed = 0;
            b.run(at + 12 * p, |t, b| {
                if t == at {
                    // Still measuring and streaming, but at the reset
                    // rate and format: no poll need ever be empty.
                    let mut c = b.chip.borrow_mut();
                    c.regs[0x2C] = 0x0A;
                    c.regs[0x31] = 0;
                    changed = Instant::now().as_micros();
                }
                true
            });
            let core = b.core.borrow();
            assert_eq!(
                core.events.iter().map(|e| e.1).collect::<Vec<_>>(),
                vec![AccelStatus::NotConfigured],
                "{rate:?} {i}"
            );
            let took = core.events[0].0.as_micros() - changed;
            assert!(took <= 8 * p, "{rate:?} {i}: {took} us, poll {p}");
            assert!(core.running.is_none());
        }
    }
}

#[test]
fn late_and_bunched_polls_do_not_look_like_a_reset() {
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200] {
        let p = u64::from(chip::poll_us(rate));
        // The executor is busy for 0 to 6 poll periods again and again:
        // each late poll is followed by a short one.
        for busy in 1..=6 {
            let b = configured(rate);
            b.core.borrow_mut().start();
            b.run(80 * p, |t, _| t % (busy * p + p + 321) >= busy * p);
            let core = b.core.borrow();
            assert!(
                core.events.iter().all(|e| e.1 == AccelStatus::Overflow),
                "{rate:?} {busy}: {:?}",
                core.events
            );
        }
    }
}

// ------------------------------------------- DMA shared with the eddy probe

#[test]
fn shared_dma_the_bus_is_held_only_while_there_is_work() {
    let _g = start();
    let b = Bench::shared();
    // The eddy probe holds the channels at boot: the standby write waits.
    b.chip.borrow_mut().other_holds = true;
    b.run_plain(5_000);
    assert!(b.log().is_empty());
    b.chip.borrow_mut().other_holds = false;
    b.run_plain(5_000);
    assert_eq!(b.cmds(0), vec![vec![0x2D, 0x00]], "the standby write");
    assert_eq!(b.chip.borrow().opens.len(), 1);
    assert_eq!(b.chip.borrow().releases.len(), 1, "released when idle");
    assert!(!b.chip.borrow().held);
    // A job: opened, configured, released.
    b.core.borrow_mut().job = Some(cfg(AccelRate::Hz1600, AccelRange::G16));
    b.run_plain(5_000);
    assert_eq!(b.core.borrow().results.len(), 1);
    assert_eq!(b.chip.borrow().releases.len(), 2);
    // A stream: held while it runs, released after the standby write.
    b.core.borrow_mut().start();
    b.run_plain(20_000);
    assert!(b.chip.borrow().held);
    assert!(!b.core.borrow().pushes.is_empty());
    b.core.borrow_mut().running = None;
    b.run_plain(5_000);
    assert!(!b.chip.borrow().held);
    assert_eq!(b.chip.borrow().releases.len(), 3);
    let last = b.log().last().unwrap().clone();
    assert_eq!(last.mosi, vec![0x2D, 0x00], "standby before the release");
    assert!(last.end <= *b.chip.borrow().releases.last().unwrap());
    // Idle: no transfer, nothing held.
    let n = b.log().len();
    b.run_plain(20_000);
    assert_eq!(b.log().len(), n);
    assert!(b.violations().is_empty(), "{:?}", b.violations());
}

/// K-553 review 3: the host waits [`kiseki_proto::accel_timing::RELEASE_LAG_US`]
/// for the channels after an accelerometer stop; the task gives them back
/// within it at every rate and at every point of the poll cycle.
#[test]
fn shared_dma_the_bus_is_released_within_the_bound_after_a_stop() {
    use kiseki_proto::accel_timing::RELEASE_LAG_US;
    let _g = start();
    for rate in [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200] {
        let p = u64::from(chip::poll_us(rate));
        assert!(p <= u64::from(chip::poll_us(AccelRate::Hz800)), "{rate:?}");
        let mut worst = 0;
        for i in 0..8 {
            let b = Bench::shared();
            b.core.borrow_mut().job = Some(cfg(rate, AccelRange::G16));
            b.run_plain(5_000);
            assert_eq!(b.core.borrow().results.len(), 1);
            b.core.borrow_mut().start();
            // Points just before and, the worst case, just after a poll.
            let at = 10 * p + [78u64, 79, 80, 90, 100, 150, 300, 600][i as usize];
            let mut stopped = None;
            b.run(at + 3 * p, |t, b| {
                if t == at {
                    b.core.borrow_mut().running = None;
                    stopped = Some(Instant::now());
                }
                true
            });
            let stopped = stopped.unwrap();
            assert!(!b.chip.borrow().held, "{rate:?} {i}");
            let released = *b.chip.borrow().releases.last().unwrap();
            let lag = (released - stopped).as_micros();
            assert!(
                lag <= u64::from(RELEASE_LAG_US),
                "{rate:?} {i}: released {lag} us after the stop"
            );
            worst = worst.max(lag);
            assert!(b.violations().is_empty(), "{:?}", b.violations());
        }
        // The worst case was reached: a stop just after a poll waits a period.
        assert!(worst >= p - p / 8, "{rate:?}: largest lag only {worst} us");
    }
}

#[test]
fn shared_dma_a_job_waits_for_the_channels() {
    let _g = start();
    let b = Bench::shared();
    b.run_plain(2_000);
    b.chip.borrow_mut().other_holds = true;
    b.core.borrow_mut().job = Some(cfg(AccelRate::Hz1600, AccelRange::G16));
    b.run_plain(5_000);
    assert!(b.core.borrow().results.is_empty(), "waits, no transfer");
    b.chip.borrow_mut().other_holds = false;
    b.run_plain(5_000);
    assert_eq!(
        b.core.borrow().results,
        vec![Ok(AccelChipId { devid: 0xE5 })]
    );
    assert!(!b.chip.borrow().held);
    assert!(b.violations().is_empty(), "{:?}", b.violations());
}
