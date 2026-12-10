// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the shared LDC1612 task: the code the firmware runs,
//! against a mock `I2c` (a register file with scripted faults and
//! transfer times), a mock bus port and a mock fw-core hand-off, on
//! embassy-time's mock driver (time moves only when the test advances
//! it, or when a mock transfer "takes" time). The mock driver is global:
//! every test holds [`SERIAL`].

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used
)]

extern crate std;

use super::*;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embassy_time::MockDriver;
use embedded_hal_async::i2c::{ErrorType, NoAcknowledgeSource, Operation};
use kiseki_proto::{EddyProbeBus, EddyProbeBusMode, EddyProbeClock};
use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

/// Shared with the other mock-time tests of the crate.
use crate::MOCK_TIME as SERIAL;

const ADDR: u8 = 0x2A;

/// Board bus 0 (the pins are built in; clock and pull-ups are not).
const BUILT: BuiltBus = BuiltBus {
    board_index: Some(0),
    scl: 0x16,
    sda: 0x17,
};

/// 100 kHz with internal pull-ups (the first run's): what [`cfg`] asks for.
const SLOW: EddyProbeBusMode = EddyProbeBusMode {
    khz: 100,
    internal_pull_ups: true,
};
/// The power-on default: 400 kHz, external pull-ups.
const FAST: EddyProbeBusMode = EddyProbeBusMode::DEFAULT;

fn cfg() -> EddyProbeConfig {
    EddyProbeConfig {
        eddy_probe: 0,
        bus: EddyProbeBus::Board(0),
        bus_mode: SLOW.code(),
        address: ADDR,
        channel: 0,
        rcount: 2999,
        settlecount: 750,
        clock_dividers: 0x2001,
        idrive: 15,
        clock: EddyProbeClock::External,
        deglitch: 5,
        sample_offset_ticks: 0,
        stale_ticks: 80_000,
        far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ev {
    Read(u8),
    Write(u8, u16),
    /// A transfer future dropped before it completed (timeout).
    Cancelled,
    /// The driver dropped.
    Close,
    /// The pins taken as GPIO lines (released; internal pull-ups on?).
    Lines(bool),
    /// The lines given back after the bus clear (its result).
    Clear(Recovery),
    /// A driver built at this mode.
    Open(EddyProbeBusMode),
    /// The shared DMA channels taken / given back (only with `shared`).
    Claim,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Nack,
    Arbitration,
    /// The transfer never completes.
    Hang,
}

/// The simulated chip and bus.
struct Chip {
    regs: [u16; 256],
    /// STATUS words served in order (then `status_idle`).
    status: Vec<u16>,
    status_idle: u16,
    /// Faults of the next transfers, in order.
    faults: Vec<Option<Fault>>,
    /// The chip is gone (every transfer is NACKed).
    absent: bool,
    /// The bus is held low (transfers fail with a bus error, the clear
    /// reports SDA stuck) for this many more clears.
    stuck_clears: u32,
    /// Wire time of each transfer.
    transfer: Duration,
    log: Vec<(Instant, Ev)>,
    /// The bus's DMA channels are shared with the accelerometer (K-553).
    shared: bool,
    /// fw-core lets the eddy probe hold them (with `shared`).
    holds: bool,
    /// The accelerometer task has them (with `shared`).
    other_holds: bool,
    /// This task has them.
    dma_held: bool,
    /// Drivers alive.
    open: u32,
}

impl Chip {
    fn new() -> Self {
        let mut regs = [0u16; 256];
        regs[usize::from(ldc::reg::MANUFACTURER_ID)] = ldc::MANUFACTURER_TI;
        regs[usize::from(ldc::reg::DEVICE_ID)] = 0x3055;
        Self {
            regs,
            status: Vec::new(),
            status_idle: 0,
            faults: Vec::new(),
            absent: false,
            stuck_clears: 0,
            transfer: Duration::from_micros(470),
            log: Vec::new(),
            shared: false,
            holds: false,
            other_holds: false,
            dma_held: false,
            open: 0,
        }
    }
    fn ev(&mut self, e: Ev) {
        self.log.push((Instant::now(), e));
    }
}

type Shared = Rc<RefCell<Chip>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MockErr(ErrorKind);

impl embedded_hal_async::i2c::Error for MockErr {
    fn kind(&self) -> ErrorKind {
        self.0
    }
}

struct MockBus(Shared);

impl Drop for MockBus {
    fn drop(&mut self) {
        let mut c = self.0.borrow_mut();
        c.open -= 1;
        c.ev(Ev::Close);
    }
}

impl ErrorType for MockBus {
    type Error = MockErr;
}

/// Logs `Cancelled` if dropped before `done`.
struct Pending(Shared, bool);
impl Drop for Pending {
    fn drop(&mut self) {
        if !self.1 {
            self.0.borrow_mut().ev(Ev::Cancelled);
        }
    }
}

impl I2c for MockBus {
    async fn transaction(&mut self, address: u8, ops: &mut [Operation<'_>]) -> Result<(), MockErr> {
        let mut guard = Pending(self.0.clone(), false);
        let fault = {
            let mut c = self.0.borrow_mut();
            if c.faults.is_empty() {
                None
            } else {
                c.faults.remove(0)
            }
        };
        let (absent, stuck, t) = {
            let c = self.0.borrow();
            (c.absent, c.stuck_clears > 0, c.transfer)
        };
        if fault == Some(Fault::Hang) {
            core::future::pending::<()>().await;
        }
        // The wire time.
        Timer::after(t).await;
        guard.1 = true;
        let mut c = self.0.borrow_mut();
        if stuck {
            return Err(MockErr(ErrorKind::Bus));
        }
        if absent || address != ADDR || fault == Some(Fault::Nack) {
            return Err(MockErr(ErrorKind::NoAcknowledge(
                NoAcknowledgeSource::Address,
            )));
        }
        if fault == Some(Fault::Arbitration) {
            return Err(MockErr(ErrorKind::ArbitrationLoss));
        }
        match ops {
            [Operation::Write(w), Operation::Read(r)] if w.len() == 1 && r.len() == 2 => {
                let reg = w[0];
                let v = if reg == ldc::reg::STATUS {
                    if c.status.is_empty() {
                        c.status_idle
                    } else {
                        c.status.remove(0)
                    }
                } else {
                    c.regs[usize::from(reg)]
                };
                r.copy_from_slice(&v.to_be_bytes());
                c.ev(Ev::Read(reg));
            }
            [Operation::Write(w)] if w.len() == 3 => {
                let v = u16::from_be_bytes([w[1], w[2]]);
                c.regs[usize::from(w[0])] = v;
                c.ev(Ev::Write(w[0], v));
            }
            _ => panic!("unexpected transfer shape"),
        }
        Ok(())
    }
}

struct Port(Shared);

/// The pins as GPIO lines: SDA reads low while the bus is stuck; a µs
/// clock that advances with each reading (the clear busy-waits on it).
struct MockLines {
    chip: Shared,
    us: u64,
    scl_rel: bool,
    sda_rel: bool,
}

impl bus::OpenDrainPair for MockLines {
    fn scl(&mut self, release: bool) {
        self.scl_rel = release;
    }
    fn sda(&mut self, release: bool) {
        self.sda_rel = release;
    }
    fn scl_high(&mut self) -> bool {
        self.scl_rel
    }
    fn sda_high(&mut self) -> bool {
        self.sda_rel && self.chip.borrow().stuck_clears == 0
    }
    fn now_us(&mut self) -> u64 {
        self.us += 1;
        self.us
    }
}

impl Drop for MockLines {
    fn drop(&mut self) {
        let mut c = self.chip.borrow_mut();
        let r = if c.stuck_clears > 0 {
            c.stuck_clears -= 1;
            Recovery::SdaStuck
        } else {
            Recovery::Free
        };
        c.ev(Ev::Clear(r));
    }
}

impl BusPort for Port {
    type Bus<'a> = MockBus;
    type Lines<'a> = MockLines;
    fn lines(&mut self, internal_pull_ups: bool) -> MockLines {
        self.0.borrow_mut().ev(Ev::Lines(internal_pull_ups));
        MockLines {
            chip: self.0.clone(),
            us: 0,
            scl_rel: true,
            sda_rel: true,
        }
    }
    fn open(&mut self, mode: EddyProbeBusMode) -> Option<MockBus> {
        let mut c = self.0.borrow_mut();
        if c.shared && !c.dma_held {
            return None;
        }
        c.open += 1;
        c.ev(Ev::Open(mode));
        Some(MockBus(self.0.clone()))
    }
    fn claim(&mut self) -> bool {
        let mut c = self.0.borrow_mut();
        if !c.shared || c.dma_held {
            return true;
        }
        if c.other_holds {
            return false;
        }
        c.dma_held = true;
        c.ev(Ev::Claim);
        true
    }
    fn release(&mut self) {
        let mut c = self.0.borrow_mut();
        assert_eq!(c.open, 0, "released with a driver alive");
        if c.shared && c.dma_held {
            c.dma_held = false;
            c.ev(Ev::Release);
        }
    }
}

/// fw-core's side: one pending job, the configuration in force, pushes.
#[derive(Default)]
struct Core {
    job: Option<EddyProbeConfig>,
    taken: Option<EddyProbeConfig>,
    cfg: Option<EddyProbeConfig>,
    pushes: Vec<(Instant, EddyProbeReading, Option<PollTime>)>,
    results: Vec<EddyProbeConfigResult>,
}

struct Link(Rc<RefCell<Core>>, Shared);

impl EddyProbeLink for Link {
    fn take_job(&mut self) -> Option<EddyProbeConfig> {
        let mut c = self.0.borrow_mut();
        let j = c.job.take();
        c.taken = j;
        j
    }
    fn config(&mut self) -> Option<EddyProbeConfig> {
        self.0.borrow().cfg
    }
    fn push(&mut self, reading: EddyProbeReading, poll: Option<PollTime>) {
        self.0
            .borrow_mut()
            .pushes
            .push((Instant::now(), reading, poll));
    }
    async fn finish(&mut self, r: EddyProbeConfigResult) {
        let mut c = self.0.borrow_mut();
        if let Some(j) = c.taken.take() {
            if r.is_ok() || !KEEP.with(|k| k.get()) {
                c.cfg = r.ok().map(|_| j);
            }
            c.results.push(r);
        }
    }
    fn holds_dma(&mut self) -> bool {
        let c = self.1.borrow();
        let core = self.0.borrow();
        !c.shared || c.holds || core.job.is_some() || core.taken.is_some()
    }
}

/// Test bench: the task future plus handles on the mocks.
struct Bench {
    chip: Shared,
    core: Rc<RefCell<Core>>,
}

impl Bench {
    fn new() -> Self {
        Self {
            chip: Rc::new(RefCell::new(Chip::new())),
            core: Rc::new(RefCell::new(Core::default())),
        }
    }

    /// Run the task from a fresh start for `us` µs of mock time (polled
    /// every 10 µs; a transfer moves time by its wire time).
    fn run(&self, us: u64) {
        let mut port = Port(self.chip.clone());
        let mut link = Link(self.core.clone(), self.chip.clone());
        let mut fut = pin!(run(&mut port, &mut link, &BUILT));
        let mut cx = Context::from_waker(Waker::noop());
        let end = Instant::now() + Duration::from_micros(us);
        let mut guard = 0u32;
        while Instant::now() < end {
            guard += 1;
            assert!(guard < 10_000_000, "task did not let time pass");
            let Poll::Pending = fut.as_mut().poll(&mut cx);
            MockDriver::get().advance(Duration::from_micros(10));
        }
    }

    /// [`Bench::run`] calling `hook` on the chip after every step.
    fn run_with_hook(&self, us: u64, hook: impl Fn(&mut Chip)) {
        let mut port = Port(self.chip.clone());
        let mut link = Link(self.core.clone(), self.chip.clone());
        let mut fut = pin!(run(&mut port, &mut link, &BUILT));
        let mut cx = Context::from_waker(Waker::noop());
        let end = Instant::now() + Duration::from_micros(us);
        let mut guard = 0u32;
        while Instant::now() < end {
            guard += 1;
            assert!(guard < 10_000_000, "task did not let time pass");
            let Poll::Pending = fut.as_mut().poll(&mut cx);
            hook(&mut self.chip.borrow_mut());
            MockDriver::get().advance(Duration::from_micros(10));
        }
    }

    /// A second run of the task with the configuration fw-core holds (a
    /// task restart: its first session writes nothing until a fault).
    fn run_continue(&self, us: u64) {
        self.run_with_hook(us, |_| {});
    }

    fn log(&self) -> Vec<(Instant, Ev)> {
        self.chip.borrow().log.clone()
    }

    fn reads(&self, reg: u8) -> Vec<Instant> {
        self.log()
            .iter()
            .filter(|(_, e)| *e == Ev::Read(reg))
            .map(|(t, _)| *t)
            .collect()
    }
}

fn start() -> std::sync::MutexGuard<'static, ()> {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    MockDriver::get().reset();
    g
}

const STATUS_NEW: u16 = ldc::status::unreadconv(0);

fn configured_bench() -> Bench {
    let b = Bench::new();
    b.core.borrow_mut().job = Some(cfg());
    b
}

fn expected_config_writes() -> Vec<Ev> {
    let mut v = vec![
        Ev::Read(ldc::reg::MANUFACTURER_ID),
        Ev::Read(ldc::reg::DEVICE_ID),
        Ev::Write(ldc::reg::RESET_DEV, ldc::RESET_VALUE),
    ];
    v.extend(
        ldc::init_writes(&cfg())
            .iter()
            .map(|(r, x)| Ev::Write(*r, *x)),
    );
    v
}

fn transfers(log: &[(Instant, Ev)]) -> Vec<Ev> {
    log.iter()
        .map(|(_, e)| *e)
        .filter(|e| matches!(e, Ev::Read(_) | Ev::Write(..)))
        .collect()
}

#[test]
fn configuration_sequence_then_polling_at_the_period() {
    let _g = start();
    let b = configured_bench();
    b.run(30_000);
    let log = b.log();
    // Power-on default first; the job asks for 100 kHz with internal
    // pull-ups: the driver is rebuilt at once (no pause, no traffic at
    // the old mode), the lines pulled up for the clear.
    let head: Vec<Ev> = log[..7].iter().map(|e| e.1).collect();
    assert_eq!(
        head,
        [
            Ev::Lines(false),
            Ev::Clear(Recovery::Free),
            Ev::Open(FAST),
            Ev::Close,
            Ev::Lines(true),
            Ev::Clear(Recovery::Free),
            Ev::Open(SLOW),
        ]
    );
    assert_eq!(log[6].0, log[0].0, "the switch takes no time");
    let t = transfers(&log);
    let want = expected_config_writes();
    assert_eq!(&t[..want.len()], &want[..]);
    // Reset delay between RESET_DEV and the first register write.
    let w: Vec<_> = log
        .iter()
        .filter(|(_, e)| matches!(e, Ev::Write(..)))
        .map(|(t, _)| *t)
        .collect();
    assert!(w[1] - w[0] >= Duration::from_micros(u64::from(ldc::RESET_DELAY_US)));
    assert_eq!(
        b.core.borrow().results,
        vec![Ok(EddyProbeChipId {
            manufacturer: ldc::MANUFACTURER_TI,
            device: 0x3055
        })]
    );
    // Then STATUS every 2 ms (100 kHz), only STATUS (no conversion).
    let s = b.reads(ldc::reg::STATUS);
    assert!(s.len() >= 12, "{} polls", s.len());
    for p in s.windows(2) {
        let d = (p[1] - p[0]).as_micros();
        assert!((2_000..2_020).contains(&d), "interval {d} µs");
    }
    assert!(b.core.borrow().pushes.is_empty());
    assert_eq!(log.iter().filter(|(_, e)| *e == Ev::Open(SLOW)).count(), 1);
}

#[test]
fn a_new_conversion_is_read_once_and_reports_its_timing() {
    let _g = start();
    let b = configured_bench();
    {
        let mut c = b.chip.borrow_mut();
        c.regs[usize::from(ldc::reg::data_msb(0))] = 0x0123;
        c.regs[usize::from(ldc::reg::data_lsb(0))] = 0x4567;
        // Idle, new, idle, idle, new (two conversions).
        c.status = vec![0, STATUS_NEW, 0, 0, STATUS_NEW];
    }
    b.run(30_000);
    let core = b.core.borrow();
    let data: Vec<_> = core.pushes.iter().map(|p| (p.1, p.2)).collect();
    assert_eq!(data.len(), 2, "{data:?}");
    for (r, t) in &data {
        assert_eq!(*r, EddyProbeReading::Data(0x0123_4567));
        let t = t.unwrap();
        // STATUS + MSB + LSB at 470 µs each, polled every 10 µs.
        assert!((1_410..1_450).contains(&t.dur_us), "{t:?}");
    }
    // The first report has the intervals since configuration (2 ms), the
    // second the longest since the first report.
    assert!((2_000..2_020).contains(&data[0].1.unwrap().interval_us));
    assert!((2_000..2_020).contains(&data[1].1.unwrap().interval_us));
    assert_eq!(b.reads(ldc::reg::data_msb(0)).len(), 2);
}

#[test]
fn chip_id_mismatch_is_refused_without_a_recovery() {
    let _g = start();
    let b = configured_bench();
    b.chip.borrow_mut().regs[usize::from(ldc::reg::DEVICE_ID)] = 0x3054;
    b.run(10_000);
    let core = b.core.borrow();
    assert_eq!(
        core.results,
        vec![Err(EddyProbeError::WrongChip(0x5449_3054))]
    );
    assert_eq!(core.cfg, None);
    let log = b.log();
    // Two id reads, no write, no poll, the driver kept.
    assert_eq!(
        transfers(&log),
        vec![
            Ev::Read(ldc::reg::MANUFACTURER_ID),
            Ev::Read(ldc::reg::DEVICE_ID)
        ]
    );
    assert_eq!(log.iter().filter(|(_, e)| *e == Ev::Open(SLOW)).count(), 1);
}

#[test]
fn no_chip_answers_the_configuration() {
    let _g = start();
    let b = configured_bench();
    b.chip.borrow_mut().absent = true;
    b.run(10_000);
    assert_eq!(b.core.borrow().results, vec![Err(EddyProbeError::NoChip)]);
    // A NACK is not a bus fault: no recovery.
    assert_eq!(
        b.log().iter().filter(|(_, e)| *e == Ev::Open(SLOW)).count(),
        1
    );
}

#[test]
fn a_config_for_another_bus_is_refused_with_no_traffic() {
    let _g = start();
    let b = Bench::new();
    let mut c = cfg();
    c.bus = EddyProbeBus::Board(1);
    b.core.borrow_mut().job = Some(c);
    b.run(5_000);
    assert_eq!(b.core.borrow().results, vec![Err(EddyProbeError::Bus)]);
    assert!(transfers(&b.log()).is_empty());
}

#[test]
fn a_bus_error_during_configuration_ends_the_session() {
    let _g = start();
    let b = configured_bench();
    b.chip.borrow_mut().faults = vec![Some(Fault::Arbitration)];
    b.run(15_000);
    assert_eq!(b.core.borrow().results, vec![Err(EddyProbeError::Bus)]);
    let ev: Vec<Ev> = b
        .log()
        .iter()
        .map(|e| e.1)
        .filter(|e| !matches!(e, Ev::Read(_) | Ev::Write(..)))
        .collect();
    assert_eq!(
        &ev[4..10],
        &[
            Ev::Lines(true),
            Ev::Clear(Recovery::Free),
            Ev::Open(SLOW),
            Ev::Close,
            Ev::Lines(true),
            Ev::Clear(Recovery::Free)
        ]
    );
}

#[test]
fn each_status_fault_flag_and_data_flag() {
    let _g = start();
    // Every fatal STATUS error bit (13:8) except the tolerated AHE.
    for bit in 8..14u16 {
        let b = configured_bench();
        let s = 1u16 << bit;
        b.chip.borrow_mut().status = vec![s | STATUS_NEW, STATUS_NEW];
        b.run(12_000);
        let core = b.core.borrow();
        let got: Vec<_> = core.pushes.iter().map(|p| p.1).collect();
        if s == kiseki_proto::EDDY_PROBE_STATUS_AHE {
            // Tolerated: the conversion is read and pushed as Far.
            assert_eq!(got[0], EddyProbeReading::Far(s), "bit {bit}");
            assert!(core.pushes[0].2.is_some());
        } else {
            // Fatal: Status, no DATA read in that poll; the pending
            // conversion is read on the next.
            assert_eq!(
                got[0],
                EddyProbeReading::Status(s | STATUS_NEW),
                "bit {bit}"
            );
            assert!(core.pushes[0].2.is_none());
            assert_eq!(got[1], EddyProbeReading::Data(0), "bit {bit}");
        }
    }
    // DATA flag bits (31:28) are passed on as read.
    let b = configured_bench();
    {
        let mut c = b.chip.borrow_mut();
        c.regs[usize::from(ldc::reg::data_msb(0))] = 0x8001;
        c.status = vec![STATUS_NEW];
    }
    b.run(12_000);
    assert_eq!(
        b.core.borrow().pushes[0].1,
        EddyProbeReading::Data(0x8001_0000)
    );
}

#[test]
fn a_stale_chip_pushes_nothing() {
    // No conversion ever: STATUS only, no push (fw-core's stale rule stops
    // an armed trigger, not this task).
    let _g = start();
    let b = configured_bench();
    b.run(40_000);
    assert!(b.core.borrow().pushes.is_empty());
    assert!(b.reads(ldc::reg::STATUS).len() >= 15);
    assert!(b.reads(ldc::reg::data_msb(0)).is_empty());
}

/// After a fault in polling: Bus pushed, driver dropped, the pins taken
/// at once as pulled-up GPIO lines and held through the pause of RETRY_US
/// (they never float, `ldc` review finding 5), the bus clear, the lines
/// given back, a new driver, the configuration written again and polling
/// resumed.
fn assert_recovered(b: &Bench) {
    let log = b.log();
    let core = b.core.borrow();
    assert_eq!(
        core.pushes.first().map(|p| p.1),
        Some(EddyProbeReading::Bus)
    );
    // The first close after the switch to the configured mode.
    let opened = log.iter().position(|e| e.1 == Ev::Open(SLOW)).unwrap();
    let close = opened + log[opened..].iter().position(|e| e.1 == Ev::Close).unwrap();
    assert_eq!(log[close + 1].1, Ev::Lines(true));
    assert_eq!(log[close + 1].0, log[close].0, "lines taken at the close");
    assert_eq!(log[close + 2].1, Ev::Clear(Recovery::Free));
    assert_eq!(log[close + 3].1, Ev::Open(SLOW));
    assert_eq!(
        log[close + 3].0,
        log[close + 2].0,
        "driver built at the clear"
    );
    assert!(log[close + 2].0 - log[close + 1].0 >= Duration::from_micros(u64::from(bus::RETRY_US)));
    let open = close + 3;
    let after: Vec<Ev> = transfers(&log[open..]);
    let want = expected_config_writes();
    assert_eq!(&after[..want.len()], &want[..]);
    assert!(after[want.len()..].contains(&Ev::Read(ldc::reg::STATUS)));
    // Only the one configuration reply (the restore is not a job).
    assert_eq!(core.results.len(), 1);
}

/// `fault` on transfer number `at` (0-based), none before.
fn fault_at(b: &Bench, at: usize, fault: Fault) {
    let mut v = vec![None; at];
    v.push(Some(fault));
    b.chip.borrow_mut().faults = v;
}

#[test]
fn a_nack_while_polling_recovers_and_restores() {
    let _g = start();
    let b = configured_bench();
    // The first STATUS read after the configuration's transfers.
    fault_at(&b, expected_config_writes().len(), Fault::Nack);
    b.run(40_000);
    assert_recovered(&b);
}

#[test]
fn a_transfer_that_never_ends_times_out_and_recovers() {
    let _g = start();
    let b = configured_bench();
    fault_at(&b, expected_config_writes().len() + 2, Fault::Hang);
    b.run(40_000);
    assert_recovered(&b);
    let log = b.log();
    // The hung transfer is dropped mid-flight before the driver is, one
    // transaction timeout (4 ms at 100 kHz) after its poll started (one
    // period after the previous poll's start, whose STATUS read ended
    // 470 µs into it).
    let cancel = log.iter().position(|e| e.1 == Ev::Cancelled).unwrap();
    assert_eq!(log[cancel + 1].1, Ev::Close);
    let started = log[..cancel]
        .iter()
        .rev()
        .find(|e| e.1 == Ev::Read(ldc::reg::STATUS))
        .unwrap()
        .0;
    let waited = (log[cancel].0 - started).as_micros();
    let bound = 2_000 - 470 + u64::from(bus::transaction_timeout_us(100));
    assert!((bound..bound + 50).contains(&waited), "{waited} µs");
}

#[test]
fn a_bus_held_low_is_cleared_until_free_then_restored() {
    let _g = start();
    // Configured first, then the bus sticks for three clears.
    let b = configured_bench();
    let n = expected_config_writes().len();
    fault_at(&b, n, Fault::Arbitration);
    b.chip.borrow_mut().stuck_clears = 0;
    // Stick it after the first failure: the clears report SDA stuck and
    // every transfer in between fails, three times, then the bus frees.
    STICK.with(|s| s.set(3));
    b.run_with_hook(60_000, |c| {
        // The second close: the first is the switch to the job's mode.
        if c.log.iter().filter(|e| e.1 == Ev::Close).count() >= 2 && STICK.with(|s| s.get()) > 0 {
            c.stuck_clears = STICK.with(|s| s.replace(0));
        }
    });
    let log = b.log();
    let clears: Vec<_> = log
        .iter()
        .filter_map(|e| {
            if let Ev::Clear(r) = e.1 {
                Some(r)
            } else {
                None
            }
        })
        .collect();
    // The third stuck clear frees it (the slave let go during the
    // clocks): the session after it works.
    assert_eq!(
        clears,
        [
            Recovery::Free,
            Recovery::Free,
            Recovery::SdaStuck,
            Recovery::SdaStuck,
            Recovery::SdaStuck
        ]
    );
    // Each failed attempt pushed Bus; then the configuration came back
    // and polling resumed.
    let core = b.core.borrow();
    assert_eq!(
        core.pushes
            .iter()
            .filter(|p| p.1 == EddyProbeReading::Bus)
            .count(),
        3
    );
    let open = log.iter().rposition(|e| e.1 == Ev::Open(SLOW)).unwrap();
    let after = transfers(&log[open..]);
    let want = expected_config_writes();
    assert_eq!(&after[..want.len()], &want[..]);
    assert!(after[want.len()..].contains(&Ev::Read(ldc::reg::STATUS)));
}

std::thread_local! {
    static STICK: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

#[test]
fn a_dead_bus_is_retried_at_the_retry_pace_without_end() {
    let _g = start();
    let b = configured_bench();
    b.run(15_000);
    // The chip vanishes and the bus sticks for good.
    {
        let mut c = b.chip.borrow_mut();
        c.absent = true;
        c.stuck_clears = u32::MAX;
    }
    let before = b.log().len();
    b.run_continue(1_000_000);
    let log = b.log();
    // A restart with the configuration held starts at its mode: every
    // attempt is at 100 kHz with the pull-ups held through the pause.
    assert_eq!(log[before].1, Ev::Lines(true));
    let opens = log[before..]
        .iter()
        .filter(|e| e.1 == Ev::Open(SLOW))
        .count();
    assert!(
        !log[before..]
            .iter()
            .any(|e| e.1 == Ev::Open(FAST) || e.1 == Ev::Lines(false))
    );
    // One attempt per retry pause plus one transfer: about 1 s / 10.5 ms.
    assert!((80..=100).contains(&opens), "{opens} attempts");
    // Every attempt fails at once (bus error) and pushes Bus; nothing is
    // configured again, no reply is sent.
    let core = b.core.borrow();
    assert!(
        core.pushes
            .iter()
            .filter(|p| p.1 == EddyProbeReading::Bus)
            .count()
            >= opens
    );
    assert_eq!(core.results.len(), 1);
}

#[test]
fn a_slow_bus_stretches_the_period_by_the_idle_gap() {
    let _g = start();
    let b = configured_bench();
    {
        // About 60 kHz effective (slow rise): 800 µs a transfer, a poll
        // with DATA 2.4 ms, longer than the 2 ms period.
        let mut c = b.chip.borrow_mut();
        c.transfer = Duration::from_micros(800);
        c.status_idle = STATUS_NEW;
    }
    b.run(60_000);
    let s = b.reads(ldc::reg::STATUS);
    assert!(s.len() >= 10);
    let gap = u64::from(ldc::poll_gap_us(100));
    // STATUS read completes 800 µs after its poll started.
    for p in s.windows(2).skip(1) {
        let d = (p[1] - p[0]).as_micros();
        assert!(
            (2_400 + gap..2_400 + gap + 20).contains(&d),
            "interval {d} µs"
        );
    }
    let core = b.core.borrow();
    let t = core.pushes.last().unwrap().2.unwrap();
    assert!((2_400..2_420).contains(&t.dur_us), "{t:?}");
    assert!((2_900..2_920).contains(&t.interval_us), "{t:?}");
}

#[test]
fn next_poll_rule() {
    let _g = start();
    let at = |us| Instant::from_micros(us);
    let p = Duration::from_micros(2_000);
    let g = Duration::from_micros(500);
    // Fast poll: on the grid.
    assert_eq!(next_poll(at(10_000), at(11_410), p, g), at(12_000));
    // Late wake, fast poll: still on the grid (no drift).
    assert_eq!(next_poll(at(10_000), at(11_500), p, g), at(12_000));
    // Slow poll: end + gap.
    assert_eq!(next_poll(at(10_000), at(12_400), p, g), at(12_900));
    // Saturates instead of overflowing.
    assert_eq!(next_poll(Instant::MAX, at(0), p, g), Instant::MAX);
}

/// The STATUS reads' intervals in `log[from..]`, µs.
fn status_intervals(log: &[(Instant, Ev)]) -> Vec<u64> {
    let s: Vec<Instant> = log
        .iter()
        .filter(|e| e.1 == Ev::Read(ldc::reg::STATUS))
        .map(|e| e.0)
        .collect();
    s.windows(2).map(|p| (p[1] - p[0]).as_micros()).collect()
}

#[test]
fn power_on_default_is_400_khz_without_internal_pull_ups() {
    let _g = start();
    let b = Bench::new();
    b.run(10_000);
    let mut log: Vec<Ev> = b.log().iter().map(|e| e.1).collect();
    // The bench drops the task (and its driver) at the end of the run.
    assert_eq!(log.pop(), Some(Ev::Close));
    assert_eq!(
        log,
        [Ev::Lines(false), Ev::Clear(Recovery::Free), Ev::Open(FAST)]
    );
}

#[test]
fn a_job_at_the_power_on_mode_needs_no_switch_and_polls_every_ms() {
    let _g = start();
    let b = Bench::new();
    let mut c = cfg();
    c.bus_mode = FAST.code();
    b.core.borrow_mut().job = Some(c);
    b.run(20_000);
    let log = b.log();
    assert_eq!(log.iter().filter(|e| matches!(e.1, Ev::Open(_))).count(), 1);
    assert_eq!(b.core.borrow().results.len(), 1);
    assert!(b.core.borrow().results[0].is_ok());
    let iv = status_intervals(&log);
    assert!(iv.len() >= 10, "{iv:?}");
    // 1 ms at 400 kHz (the 470 µs mock transfer fits in it).
    assert!(iv.iter().all(|d| (1_000..1_020).contains(d)), "{iv:?}");
}

#[test]
fn switching_100_400_100_rebuilds_the_driver_and_follows_the_period() {
    let _g = start();
    let b = configured_bench();
    b.run(20_000);
    let slow_end = b.log().len();
    // To 400 kHz, external pull-ups: one switch, the job's configuration
    // written at the new mode, polling at 1 ms.
    let mut fast = cfg();
    fast.bus_mode = FAST.code();
    b.core.borrow_mut().job = Some(fast);
    b.run_continue(20_000);
    let log = b.log();
    let mut mid: Vec<Ev> = log[slow_end..]
        .iter()
        .map(|e| e.1)
        .filter(|e| !matches!(e, Ev::Read(_) | Ev::Write(..)))
        .collect();
    // run_continue restarts the task at the held mode (100 kHz), then the
    // job switches it; the last close is the bench's end.
    assert_eq!(mid.pop(), Some(Ev::Close));
    assert_eq!(
        mid,
        [
            Ev::Lines(true),
            Ev::Clear(Recovery::Free),
            Ev::Open(SLOW),
            Ev::Close,
            Ev::Lines(false),
            Ev::Clear(Recovery::Free),
            Ev::Open(FAST),
        ]
    );
    let opened = slow_end
        + log[slow_end..]
            .iter()
            .position(|e| e.1 == Ev::Open(FAST))
            .unwrap();
    let t = transfers(&log[opened..]);
    let want = expected_config_writes();
    assert_eq!(&t[..want.len()], &want[..]);
    let iv = status_intervals(&log[opened..]);
    assert!(
        iv.len() >= 10 && iv.iter().all(|d| (1_000..1_020).contains(d)),
        "{iv:?}"
    );
    // No traffic at all between the job and the new driver.
    let closed = slow_end
        + log[slow_end..]
            .iter()
            .position(|e| e.1 == Ev::Close)
            .unwrap();
    assert!(transfers(&log[closed..opened]).is_empty());
    // And back to 100 kHz, internal pull-ups.
    let fast_end = log.len();
    b.core.borrow_mut().job = Some(cfg());
    b.run_continue(30_000);
    let log = b.log();
    let opened = fast_end
        + log[fast_end..]
            .iter()
            .rposition(|e| e.1 == Ev::Open(SLOW))
            .unwrap();
    assert_eq!(log[opened - 2].1, Ev::Lines(true));
    let iv = status_intervals(&log[opened..]);
    assert!(
        iv.len() >= 10 && iv.iter().all(|d| (2_000..2_020).contains(d)),
        "{iv:?}"
    );
    let core = b.core.borrow();
    assert_eq!(core.results.len(), 3);
    assert!(core.results.iter().all(Result::is_ok));
    assert_eq!(core.cfg.unwrap().bus_mode, SLOW.code());
}

#[test]
fn a_failure_at_400_khz_external_holds_no_internal_pull_ups() {
    let _g = start();
    let b = Bench::new();
    let mut c = cfg();
    c.bus_mode = FAST.code();
    b.core.borrow_mut().job = Some(c);
    fault_at(&b, expected_config_writes().len(), Fault::Nack);
    b.run(40_000);
    let log = b.log();
    let close = log.iter().position(|e| e.1 == Ev::Close).unwrap();
    assert_eq!(log[close + 1].1, Ev::Lines(false));
    assert_eq!(log[close + 3].1, Ev::Open(FAST));
    assert!(!log.iter().any(|e| e.1 == Ev::Lines(true)));
    // The transfer timeout and the period follow 400 kHz.
    let iv = status_intervals(&log[close..]);
    assert!(
        iv.iter().skip(1).all(|d| (1_000..1_020).contains(d)),
        "{iv:?}"
    );
}

#[test]
fn an_undefined_bus_mode_byte_is_refused_with_no_traffic_and_no_switch() {
    let _g = start();
    let b = Bench::new();
    let mut c = cfg();
    c.bus_mode = 0x04;
    b.core.borrow_mut().job = Some(c);
    b.run(5_000);
    assert_eq!(b.core.borrow().results, vec![Err(EddyProbeError::Bus)]);
    let mut log: Vec<Ev> = b.log().iter().map(|e| e.1).collect();
    // The bench drops the task (and its driver) at the end of the run.
    assert_eq!(log.pop(), Some(Ev::Close));
    assert_eq!(
        log,
        [Ev::Lines(false), Ev::Clear(Recovery::Free), Ev::Open(FAST)]
    );
}

#[test]
fn a_held_configuration_at_another_mode_is_polled_at_its_own_mode() {
    // Defensive: fw-core as built clears its held configuration when it
    // accepts a job and sets it only on success (`link.rs`), so a held
    // configuration at another mode than a failed job cannot arise from it
    // today. The check serves a task restart (the configuration is held,
    // the task starts at its mode) and a future fw-core that keeps the
    // older one; this mock keeps it, to pin the task's side.
    let _g = start();
    let b = configured_bench();
    b.run(10_000);
    let mut fast = cfg();
    fast.bus_mode = FAST.code();
    {
        let mut core = b.core.borrow_mut();
        core.job = Some(fast);
    }
    b.chip.borrow_mut().absent = true;
    KEEP.with(|k| k.set(true));
    b.run_continue(20_000);
    KEEP.with(|k| k.set(false));
    let log = b.log();
    let last_open = log.iter().rev().find_map(|e| match e.1 {
        Ev::Open(m) => Some(m),
        _ => None,
    });
    assert_eq!(last_open, Some(SLOW));
    assert_eq!(
        b.core.borrow().results.last(),
        Some(&Err(EddyProbeError::NoChip))
    );
}

std::thread_local! {
    static KEEP: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Review of ksk-i5di (X1): the clear before the new-mode driver reports
/// SDA stuck; the job is still run and answered, at the new mode.
#[test]
fn a_mode_switch_during_a_stuck_bus_clear_still_answers_the_job() {
    let _g = start();
    let b = configured_bench();
    b.run(10_000);
    let mut fast = cfg();
    fast.bus_mode = FAST.code();
    b.core.borrow_mut().job = Some(fast);
    // The next two clears (restart and switch) report stuck.
    b.chip.borrow_mut().stuck_clears = 2;
    b.run_continue(20_000);
    let core = b.core.borrow();
    assert_eq!(
        core.results.len(),
        2,
        "the job was answered: {:?}",
        core.results
    );
    let last_open = b.log().iter().rev().find_map(|e| match e.1 {
        Ev::Open(m) => Some(m),
        _ => None,
    });
    assert_eq!(last_open, Some(FAST), "the job ran at the new mode");
}

/// Review of ksk-i5di (X3): a job at another mode arriving while the bus
/// is dead (retry loop, held configuration cleared as fw-core does on
/// accept) is answered, not left behind the retries.
#[test]
fn a_job_during_the_dead_bus_retry_loop_is_answered() {
    let _g = start();
    let b = configured_bench();
    b.run(15_000);
    {
        let mut c = b.chip.borrow_mut();
        c.absent = true;
        c.stuck_clears = u32::MAX;
    }
    b.run_continue(100_000);
    let mut fast = cfg();
    fast.bus_mode = FAST.code();
    {
        let mut core = b.core.borrow_mut();
        core.cfg = None; // as fw-core does on accept
        core.job = Some(fast);
    }
    let before = b.log().len();
    b.run_continue(100_000);
    let core = b.core.borrow();
    assert_eq!(
        core.results.len(),
        2,
        "the job was answered: {:?}",
        core.results
    );
    assert!(core.results[1].is_err(), "failed on the dead bus, not hung");
    assert!(
        b.log()[before..].iter().any(|e| e.1 == Ev::Open(FAST)),
        "the job's mode was opened"
    );
}

/// Review of ksk-i5di (X7): a task restart with a configuration held at
/// 100 kHz/internal takes the lines with the pull-ups on from the first
/// event and opens the driver at that mode (never a session of floating
/// lines first).
#[test]
fn a_restart_with_a_held_configuration_keeps_its_pull_ups_from_the_start() {
    let _g = start();
    let b = configured_bench();
    b.run(10_000);
    let before = b.log().len();
    b.run_continue(10_000);
    let log = b.log();
    assert_eq!(log[before].1, Ev::Lines(true));
    assert_eq!(log[before + 2].1, Ev::Open(SLOW));
}

// ------------------------------------------- DMA shared with the accelerometer

fn shared_bench() -> Bench {
    let b = configured_bench();
    b.chip.borrow_mut().shared = true;
    b
}

fn evs(b: &Bench) -> Vec<Ev> {
    b.log().iter().map(|e| e.1).collect()
}

#[test]
fn shared_dma_the_job_takes_the_channels_and_the_idle_probe_gives_them_back() {
    let _g = start();
    let b = shared_bench();
    // fw-core lets it hold them only for the job here (no stream, nothing
    // armed): configured, it releases them and reads nothing more.
    b.run_with_hook(20_000, |_| {});
    let log = evs(&b);
    assert_eq!(b.core.borrow().results.len(), 1);
    assert!(b.core.borrow().results[0].is_ok());
    assert_eq!(log.first(), Some(&Ev::Claim), "{log:?}");
    let rel = log
        .iter()
        .position(|e| *e == Ev::Release)
        .expect("released");
    assert_eq!(
        log[rel - 1],
        Ev::Close,
        "the driver is dropped before the channels go back: {log:?}"
    );
    assert!(
        log[rel + 1..].is_empty(),
        "nothing after the release: {log:?}"
    );
    assert!(!b.chip.borrow().dma_held);
    assert_eq!(b.chip.borrow().open, 0);
    // No STATUS read once idle (the configuration writes only).
    assert!(b.reads(ldc::reg::STATUS).is_empty());
}

#[test]
fn shared_dma_sampling_follows_the_hold_and_waits_for_the_other_sensor() {
    let _g = start();
    let b = shared_bench();
    let t0 = Instant::now();
    // 0-10 ms: the job (holds); 10-30 ms: idle; 30-50 ms: held again
    // (a stream), but the accelerometer has the channels until 40 ms;
    // 50-70 ms: idle.
    b.run_with_hook(70_000, |c| {
        let t = Instant::now().duration_since(t0).as_micros();
        c.holds = (30_000..50_000).contains(&t);
        c.other_holds = (30_000..40_000).contains(&t);
    });
    let log = b.log();
    let at = |e: Ev| -> Vec<u64> {
        log.iter()
            .filter(|x| x.1 == e)
            .map(|x| x.0.duration_since(t0).as_micros())
            .collect()
    };
    let claims = at(Ev::Claim);
    let releases = at(Ev::Release);
    assert_eq!(claims.len(), 2, "{log:?}");
    assert_eq!(releases.len(), 2, "{log:?}");
    assert!(claims[0] < 1_000);
    // Not before the other sensor gave them back, within a poll after.
    assert!((40_000..41_100).contains(&claims[1]), "{claims:?}");
    assert!((50_000..51_100).contains(&releases[1]), "{releases:?}");
    let status = b.reads(ldc::reg::STATUS);
    assert!(!status.is_empty());
    for t in status {
        let t = t.duration_since(t0).as_micros();
        assert!(
            (40_000..51_100).contains(&t),
            "a STATUS read at {t} µs outside the hold"
        );
    }
    assert!(!b.chip.borrow().dma_held);
}

#[test]
fn unshared_the_configured_probe_keeps_sampling() {
    let _g = start();
    let b = configured_bench();
    b.run(40_000);
    let log = evs(&b);
    assert!(!log.contains(&Ev::Claim) && !log.contains(&Ev::Release));
    // 2 ms polls at 100 kHz, after the configuration.
    assert!(b.reads(ldc::reg::STATUS).len() >= 10);
}
