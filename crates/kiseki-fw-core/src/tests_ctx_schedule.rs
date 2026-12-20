// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Adversarial schedules on the split contexts (ksk-pwpe): the firmware's
//! own types, `MotionCtx` (the motion interrupt: M, then H) and `LinkCtx`
//! (thread mode: L), with the interrupt run **inside** L's operations at
//! its preemption points (`preempt.rs`: after each announcement L makes,
//! between the steps of its pump), as SysTick preempts thread mode on the
//! chip.
//!
//! The interrupt side runs on its own thread in strict hand-off with the
//! test (L's) thread: every run of it is requested over a channel and
//! waited for, so at any moment exactly one side runs and the schedule is
//! a deterministic function of the seed. Where M or H is about to take a
//! command off its ring (`Point::MPop`/`HPop`), the interrupt thread hands
//! control back so a test can look at what L would see there.
//!
//! Real threads and blocking channels on purpose: a device-side ordering
//! test, not host code (no virtual time inside an operation).
#![allow(clippy::disallowed_methods)]

extern crate std;
use crate::ctx::{LinkCtx, MotionCtx};
use crate::preempt::{self, Point};
use crate::tests::{StreamMark, seg};
use crate::*;
use core::cell::{Cell, RefCell};
use kiseki_motion_eval::ONE;
use std::boxed::Box;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::vec::Vec;

const MOT: usize = 2;
const DEPTH: usize = 16;
type MC<'a> = MotionCtx<'a, MOT, DEPTH, 4>;
type LC<'a> = LinkCtx<'a, MOT, DEPTH, 4>;
/// A device's split storage: its `Shared` and M's core.
struct Sh {
    s: Shared<MOT, DEPTH>,
    c: core::mem::MaybeUninit<MotionStore<MOT, DEPTH, 4>>,
}

impl Default for Sh {
    fn default() -> Self {
        Self {
            s: Shared::new(),
            c: core::mem::MaybeUninit::uninit(),
        }
    }
}
/// Device ticks per motion tick (1 MHz device clock: 100 kHz motion).
const PERIOD: u32 = 10;
const T0: Tick = 1000;

/// Deterministic xorshift.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

// ------------------------------------------------------------ the board

/// Both contexts' board: two motors, two inputs, one heater on one ADC
/// channel (heating allowed without a watchdog).
#[derive(Default, Debug)]
struct Board {
    now: Tick,
    steps: [i64; MOT],
    inputs: [bool; 2],
    heater: bool,
}
impl Clock for Board {
    fn now(&self) -> Tick {
        self.now
    }
}
impl Pins for Board {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
    fn input_count(&self) -> u8 {
        2
    }
    fn read_input(&mut self, i: u8) -> bool {
        self.inputs.get(usize::from(i)).copied().unwrap_or(false)
    }
    fn configure_input(&mut self, _i: u8, _pull: Option<InputPull>) -> bool {
        true
    }
}
impl StepOutput for Board {
    fn step(&mut self, motor: u8, steps: i32) {
        self.steps[usize::from(motor)] += i64::from(steps);
    }
}
impl Sensors for Board {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}
impl DeviceIdentity for Board {}
impl crate::EddyProbes for Board {}
impl crate::LoadCells for Board {}
impl crate::Leds for Board {}
impl crate::Accelerometers for Board {}
impl Thermal for Board {
    fn adc_count(&self) -> u8 {
        1
    }
    fn adc_read(&mut self, _ch: u8) -> Option<u16> {
        Some(3000)
    }
    fn heater_count(&self) -> u8 {
        1
    }
    fn set_heater(&mut self, _h: u8, on: bool) {
        self.heater = on;
    }
    fn heat_without_watchdog(&self) -> bool {
        true
    }
}

fn cfg() -> Config {
    Config {
        board_hash: 0,
        link: LinkKind::Virtual,
        tick_rate_hz: 1_000_000,
        motion_tick_ticks: PERIOD,
        max_segment_order: 3,
        max_message: 255,
        max_steps_per_tick: 8,
        bootloader: BootloaderKind::Simulated,
        reset_cause: ResetCause::default(),
        watchdog: false,
        bench: false,
    }
}

// ------------------------------------------------- the interrupt thread

/// What the interrupt thread runs (one request, answered by [`Ev::Done`]).
#[derive(Clone, Copy, Debug)]
enum Op {
    /// One motion tick (H's owed chores first, in order).
    Tick,
    /// M alone (its chore owed to a later [`Op::H`]).
    M,
    /// H's owed chores.
    H,
    /// Set input `i` (seen by M on its next run).
    Input(u8, bool),
    /// M raises a fault (board code in the interrupt).
    RaiseM(Fault),
    /// H raises `SupervisorLost` (board code in the interrupt).
    SupervisorLost,
    /// Board code in the interrupt latches a lock-out (the firmware's
    /// refused-tick latch, `TickHold`).
    LockOut(Fault),
    /// Continue after an [`Ev::At`].
    Resume,
    /// Only report the state.
    Read,
    /// End the thread.
    Quit,
}

#[derive(Clone, Copy, Debug, Default)]
struct Snap {
    now: Tick,
    steps: [i64; MOT],
    busy: [bool; MOT],
}

enum Ev {
    /// M or H is about to pop a command (`Point::MPop`/`HPop`): the test
    /// may look, then sends [`Op::Resume`].
    At(Point),
    Done(Snap),
}

fn irq(mut m: MC<'_>, ops: Receiver<Op>, ev: Sender<Ev>) {
    let mut h = Board {
        now: T0,
        ..Board::default()
    };
    let ops = Rc::new(ops);
    let _hook = {
        let (ops, ev) = (ops.clone(), ev.clone());
        preempt::set(Box::new(move |p| {
            if !matches!(p, Point::MPop | Point::HPop) {
                return;
            }
            if ev.send(Ev::At(p)).is_err() {
                return;
            }
            match ops.recv() {
                Ok(Op::Resume) => {}
                o => panic!("interrupt thread: expected Resume at {p:?}, got {o:?}"),
            }
        }))
    };
    let mut owed: Vec<(Chore, Tick)> = Vec::new();
    loop {
        let Ok(op) = ops.recv() else { return };
        let run_h = |m: &mut MC<'_>, h: &mut Board, owed: &mut Vec<(Chore, Tick)>| {
            for (c, t) in owed.drain(..) {
                m.chore(h, c, t);
            }
        };
        match op {
            Op::Quit => return,
            Op::Tick => {
                run_h(&mut m, &mut h, &mut owed);
                h.now = h.now.wrapping_add(PERIOD);
                m.tick(&mut h);
            }
            Op::M => {
                h.now = h.now.wrapping_add(PERIOD);
                let now = m.fast_path(&mut h);
                owed.push((m.next_chore(), now));
            }
            Op::H => run_h(&mut m, &mut h, &mut owed),
            Op::Input(i, v) => h.inputs[usize::from(i)] = v,
            Op::RaiseM(f) => m.raise_fault(&mut h, f),
            Op::SupervisorLost => m.supervisor_lost(&mut h),
            Op::LockOut(f) => m.lock_out(&mut h, f),
            Op::Resume => panic!("interrupt thread: Resume outside a point"),
            Op::Read => {}
        }
        let snap = Snap {
            now: h.now,
            steps: h.steps,
            busy: [m.motor_busy(0), m.motor_busy(1)],
        };
        if ev.send(Ev::Done(snap)).is_err() {
            return;
        }
    }
}

/// The test thread's end of the hand-off.
struct Chan {
    op: Sender<Op>,
    ev: Receiver<Ev>,
    snap: Cell<Snap>,
}

impl Chan {
    /// Run `op` on the interrupt thread and wait for it; `on` sees every
    /// point where M or H is about to pop a command.
    fn run_with(&self, op: Op, on: &mut dyn FnMut(Point)) -> Snap {
        self.op.send(op).expect("interrupt thread gone");
        loop {
            match self.ev.recv().expect("interrupt thread gone (it panicked)") {
                Ev::At(p) => {
                    on(p);
                    self.op.send(Op::Resume).expect("interrupt thread gone");
                }
                Ev::Done(s) => {
                    self.snap.set(s);
                    return s;
                }
            }
        }
    }
    fn run(&self, op: Op) -> Snap {
        self.run_with(op, &mut |_| {})
    }
}

/// Where the interrupt preempts L (L's thread-local hook).
struct Sched {
    rng: Rng,
    /// Chance in percent to preempt at each of L's points.
    pct: u64,
    /// Points where it did.
    hits: BTreeSet<Point>,
    /// Run at the next preemption (then cleared): a fault "in the middle
    /// of" L's operation.
    inject: Option<Op>,
    /// Run these at the next preemption point `p` (then cleared), with
    /// or without `pct`: a preemption forced at one exact point.
    forced: Option<(Point, Vec<Op>)>,
}

fn preempt_l(chan: &Chan, sched: &RefCell<Sched>, p: Point) {
    let forced = {
        let mut s = sched.borrow_mut();
        match s.forced.take() {
            Some((at, ops)) if at == p => {
                s.hits.insert(p);
                Some(ops)
            }
            f => {
                s.forced = f;
                None
            }
        }
    };
    if let Some(ops) = forced {
        for op in ops {
            chan.run(op);
        }
        return;
    }
    let ops = {
        let mut s = sched.borrow_mut();
        let pct = s.pct;
        if pct == 0 || !s.rng.chance(pct) {
            return;
        }
        s.hits.insert(p);
        let mut ops = Vec::new();
        if let Some(i) = s.inject.take() {
            ops.push(i);
        }
        // SysTick mid-operation: a whole tick, M alone (H late, step 4),
        // or H's late chores.
        let n = 1 + s.rng.next() % 2;
        for _ in 0..n {
            ops.push(match s.rng.next() % 3 {
                0 => Op::Tick,
                1 => Op::M,
                _ => Op::H,
            });
        }
        ops
    };
    for op in ops {
        chan.run(op);
    }
}

// ----------------------------------------------------------- the host

/// The board outbox: refuses grants while `full`.
#[derive(Default)]
struct Tx {
    msgs: Vec<Vec<u8>>,
    buf: Vec<u8>,
    full: bool,
    refused: u32,
}
impl Outbox for Tx {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.full {
            self.refused += 1;
            return Err(OutboxFull);
        }
        self.buf.resize(255, 0);
        Ok(&mut self.buf)
    }
    fn commit(&mut self, len: usize) {
        self.msgs.push(self.buf[..len].to_vec());
    }
}

const TOPICS: [WireKey; 8] = [
    TriggerAliveTopic::TOPIC_ID,
    CreditTopic::TOPIC_ID,
    FaultTopic::TOPIC_ID,
    ThermalTopic::TOPIC_ID,
    SensorTopic::TOPIC_ID,
    TriggeredTopic::TOPIC_ID,
    GroupStoppedTopic::TOPIC_ID,
    EddyProbeTopic::TOPIC_ID,
];

/// What the host saw, in wire order.
#[derive(Default, Debug)]
struct Seen {
    /// Every datagram's key.
    wire: Vec<WireKey>,
    /// Topic sequence numbers.
    topic_seqs: Vec<u8>,
    /// Replies: key and the request's sequence number.
    replies: Vec<(WireKey, u8)>,
    credits: Vec<Credit>,
    faults: Vec<Fault>,
    triggered: Vec<Triggered>,
    stopped: Vec<GroupStopped>,
    acks: Vec<EnqueueResult>,
}

impl Seen {
    fn take(&mut self, msgs: &mut Vec<Vec<u8>>) {
        for m in msgs.drain(..) {
            let (h, b) = split(&m).unwrap();
            self.wire.push(h.key);
            let seq = match h.seq_no {
                VarSeq::Seq1(s) => s,
                _ => panic!("a datagram with a wide seq"),
            };
            if TOPICS.contains(&h.key) {
                self.topic_seqs.push(seq);
            } else {
                self.replies.push((h.key, seq));
            }
            if h.key == CreditTopic::TOPIC_ID {
                self.credits.push(decode(b).unwrap());
            } else if h.key == FaultTopic::TOPIC_ID {
                self.faults.push(decode(b).unwrap());
            } else if h.key == TriggeredTopic::TOPIC_ID {
                self.triggered.push(decode(b).unwrap());
            } else if h.key == GroupStoppedTopic::TOPIC_ID {
                self.stopped.push(decode(b).unwrap());
            } else if [Enqueue::RESP_ID, EnqueueEnd::RESP_ID, StartStream::RESP_ID].contains(&h.key)
            {
                self.acks.push(decode(b).unwrap());
            }
        }
    }
    fn first(&self, key: WireKey) -> Option<usize> {
        self.wire.iter().position(|k| *k == key)
    }
    fn last(&self, key: WireKey) -> Option<usize> {
        self.wire.iter().rposition(|k| *k == key)
    }
}

fn consecutive(seqs: &[u8]) -> bool {
    seqs.windows(2).all(|w| w[1] == w[0].wrapping_add(1))
}

/// L, as board code's receive loop and transmit path drive it.
struct Host<'a> {
    l: LC<'a>,
    hl: Board,
    out: Tx,
    chan: Rc<Chan>,
    sched: Rc<RefCell<Sched>>,
    seq: u8,
    /// Requests handled (each owes exactly one reply).
    requests: Vec<u8>,
    seen: Seen,
}

/// Iteration cap of every wait below (fails naming the condition).
const CAP: u32 = 20_000;

impl Host<'_> {
    fn tick(&mut self) -> Snap {
        self.chan.run(Op::Tick)
    }
    fn now(&self) -> Tick {
        self.chan.snap.get().now
    }
    fn pump(&mut self) {
        self.l.pump(&mut self.out);
        self.seen.take(&mut self.out.msgs);
    }
    /// The receive loop's wait: until `LinkCtx::ready`.
    fn settle(&mut self) {
        self.pump();
        let mut i = 0;
        while !self.l.ready() {
            i += 1;
            assert!(i < CAP, "stuck waiting for `LinkCtx::ready`");
            self.tick();
            self.pump();
        }
    }
    fn raw(&mut self, key: WireKey, body: &impl serde::Serialize, reply: bool) {
        self.settle();
        self.seq = self.seq.wrapping_add(1);
        let mut buf = [0u8; 255];
        let n = encode(&mut buf, key, self.seq, body).unwrap();
        self.hl.now = self.now();
        let now = self.hl.now;
        if reply {
            self.requests.push(self.seq);
        }
        self.l.handle(&mut self.hl, &buf[..n], now, &mut self.out);
        self.seen.take(&mut self.out.msgs);
    }
    /// A request (one reply owed).
    fn req(&mut self, key: WireKey, body: &impl serde::Serialize) {
        self.raw(key, body, true);
    }
    /// A topic from the host (no reply).
    fn topic(&mut self, key: WireKey, body: &impl serde::Serialize) {
        self.raw(key, body, false);
    }
    fn enable(&mut self, motor: u8) {
        self.req(
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor,
                enable: true,
            },
        );
    }
    /// Segment `k` of a stream of `n` on `motor` (1 step per sample but
    /// the last, a dwell), starting at `start`.
    fn segment(&mut self, motor: u8, k: u8, n: u8, dur: u32, start: Tick) {
        let d1 = if k + 1 == n { 0 } else { ONE };
        let segment = seg(k, StreamMark::Mid, dur, d1).segment;
        let body = EnqueueSegment {
            motor,
            seq: k,
            segment,
        };
        if k == 0 {
            let ss = StreamStart {
                motor,
                seq: 0,
                start,
                end: n == 1,
                segment,
            };
            self.req(StartStream::REQ_ID, &ss);
        } else if k + 1 == n {
            self.req(EnqueueEnd::REQ_ID, &body);
        } else {
            self.req(Enqueue::REQ_ID, &body);
        }
    }
    /// Run until both motors are idle and L has nothing left to send.
    fn drain(&mut self) {
        let mut i = 0;
        loop {
            self.settle();
            let s = self.tick();
            self.pump();
            if !s.busy[0] && !s.busy[1] && !self.l.pending() && self.l.ready() {
                break;
            }
            i += 1;
            assert!(i < CAP, "stuck waiting for the motors to go idle");
        }
        // A few more (H's Credit slot comes round every few ticks).
        for _ in 0..(2 * CHORE_ROTATION.len()) {
            self.tick();
            self.pump();
        }
    }
    /// Every request answered exactly once, in request order.
    fn assert_replies_in_order(&self) {
        let seqs: Vec<u8> = self.seen.replies.iter().map(|r| r.1).collect();
        assert_eq!(seqs, self.requests, "replies (by request seq) in order");
    }
    fn set_pct(&self, pct: u64) {
        self.sched.borrow_mut().pct = pct;
    }
}

/// Split a fresh `Shared`, start the interrupt thread and run `body` as
/// L with preemption at `pct` percent of L's points (seeded).
fn with_ctx<R>(seed: u64, pct: u64, body: impl FnOnce(&mut Host<'_>) -> R) -> R {
    let mut sh: Box<Sh> = Box::default();
    let sh = &mut *sh;
    let (m, l) = ctx::split(&mut sh.s, &mut sh.c, &Board::default(), cfg());
    std::thread::scope(|s| {
        let (otx, orx) = channel();
        let (etx, erx) = channel();
        let t = s.spawn(move || irq(m, orx, etx));
        let chan = Rc::new(Chan {
            op: otx,
            ev: erx,
            snap: Cell::new(Snap {
                now: T0,
                ..Snap::default()
            }),
        });
        let sched = Rc::new(RefCell::new(Sched {
            rng: Rng::new(seed),
            pct,
            hits: BTreeSet::new(),
            inject: None,
            forced: None,
        }));
        let hook = {
            let (c, sc) = (chan.clone(), sched.clone());
            preempt::set(Box::new(move |p| {
                if !matches!(p, Point::MPop | Point::HPop) {
                    preempt_l(&c, &sc, p);
                }
            }))
        };
        let mut host = Host {
            l,
            hl: Board {
                now: T0,
                ..Board::default()
            },
            out: Tx::default(),
            chan: chan.clone(),
            sched,
            seq: 0,
            requests: Vec::new(),
            seen: Seen::default(),
        };
        let r = body(&mut host);
        drop(hook);
        let _ = chan.op.send(Op::Quit);
        t.join().expect("interrupt thread panicked");
        r
    })
}

fn seeds() -> u64 {
    if cfg!(miri) { 2 } else { 48 }
}

// ------------------------------------------------------------- streams

const SEGS: u8 = if cfg!(miri) { 6 } else { 20 };
const SEG_DUR: u32 = 20;

#[derive(Debug)]
struct StreamRun {
    steps: i64,
    last_credit: Option<Credit>,
    hits: BTreeSet<Point>,
}

/// One stream of [`SEGS`] segments on motor 0, sent whenever the host's
/// credit estimate allows (so the device must never refuse one), a
/// position and a thermal request in between (commands for M and H),
/// with L's transmit work late at random and the interrupt preempting L.
/// `mid(host, k)` runs before segment `k`.
fn stream(seed: u64, pct: u64, mut mid: impl FnMut(&mut Host<'_>, u8)) -> (StreamRun, Seen) {
    with_ctx(seed, pct, |h| {
        let mut rng = Rng::new(seed ^ 0x5555);
        h.enable(0);
        let start = h.now() + 400;
        let mut free = DEPTH as u16;
        let mut credits_seen = 0;
        let mut k = 0u8;
        let mut i = 0;
        while k < SEGS {
            i += 1;
            assert!(i < CAP, "stuck sending segment {k} (free {free})");
            if free > 0 {
                mid(h, k);
                h.segment(0, k, SEGS, SEG_DUR, start);
                match h.seen.acks.last() {
                    Some(Ok(a)) => free = a.free,
                    Some(Err(e)) => panic!("seed {seed}: segment {k} refused: {e:?}"),
                    None => panic!("seed {seed}: segment {k} not answered"),
                }
                if k == 2 {
                    h.req(Position::REQ_ID, &GetPosition { motor: 0 });
                }
                if k == 4 {
                    h.req(ThermalInfoEp::REQ_ID, &());
                }
                k += 1;
            }
            // The interrupt between requests: a tick, or M with H late.
            if rng.chance(30) {
                h.chan.run(Op::M);
            } else {
                h.tick();
            }
            // L's transmit work, late at random.
            if rng.chance(50) {
                h.pump();
            }
            for c in &h.seen.credits[credits_seen..] {
                if c.motor == 0 {
                    free = c.free;
                }
            }
            credits_seen = h.seen.credits.len();
        }
        h.drain();
        let snap = h.chan.run(Op::Read);
        assert_eq!(h.l.counters().tx_dropped, 0, "seed {seed}: a datagram lost");
        h.assert_replies_in_order();
        let run = StreamRun {
            steps: snap.steps[0],
            last_credit: h.seen.credits.iter().rev().find(|c| c.motor == 0).copied(),
            hits: h.sched.borrow().hits.clone(),
        };
        (run, core::mem::take(&mut h.seen))
    })
}

#[test]
fn ctx_sched_streams_end_bit_exactly_with_credits_conserved() {
    let (base, bseen) = stream(0, 0, |_, _| {});
    assert_eq!(base.steps, i64::from(SEGS - 1) * i64::from(SEG_DUR));
    assert!(bseen.faults.is_empty(), "{:?}", bseen.faults);
    assert!(consecutive(&bseen.topic_seqs));
    let mut hits = BTreeSet::new();
    for seed in 1..=seeds() {
        let (r, seen) = stream(seed, 25, |_, _| {});
        // Bit-exact end position, nothing refused (`stream`), no fault.
        assert_eq!(r.steps, base.steps, "seed {seed}");
        assert!(seen.faults.is_empty(), "seed {seed}: {:?}", seen.faults);
        // Credits conserved: the last one gives the whole queue back
        // with every segment completed, as in the unpreempted run.
        assert_eq!(r.last_credit, base.last_credit, "seed {seed}");
        let c = r.last_credit.expect("a Credit");
        assert_eq!((c.free, c.completed), (DEPTH as u16, SEGS), "seed {seed}");
        // One topic counter, gap-free in wire order.
        assert!(
            consecutive(&seen.topic_seqs),
            "seed {seed}: {:?}",
            seen.topic_seqs
        );
        hits.extend(r.hits);
    }
    // The interrupt ran at every kind of L point (over the full seed
    // set; Miri runs two seeds).
    for p in [
        Point::LWrite,
        Point::PushSeg,
        Point::SendM,
        Point::SendH,
        Point::PumpCommit,
    ] {
        assert!(
            cfg!(miri) || hits.contains(&p),
            "never preempted at {p:?}: {hits:?}"
        );
    }
}

/// A fault raised by the interrupt in the middle of one of L's
/// operations, mid-stream (M's own fault, or H's): the host learns of
/// it before the Credit of the stopped stream, the motor stops, the topic
/// numbers stay gap-free and every request is still answered in order.
#[test]
fn ctx_sched_fault_mid_operation_reaches_the_host_before_the_stop_credit() {
    for seed in 1..=seeds() {
        for h_fault in [false, true] {
            let op = if h_fault {
                Op::SupervisorLost
            } else {
                Op::RaiseM(Fault {
                    source: FaultSource::System,
                    code: FaultCode::Late,
                    severity: Severity::StopMotion,
                    tick: 0,
                    detail: 0,
                })
            };
            let seen = with_ctx(seed, 25, |h| {
                h.enable(0);
                let start = h.now() + 100;
                // A long stream: it is still running when the fault comes.
                for k in 0..4u8 {
                    h.segment(0, k, 4, 400, start);
                }
                let mut i = 0;
                while h.chan.snap.get().steps[0] < 20 {
                    i += 1;
                    assert!(i < CAP, "the stream never started");
                    h.tick();
                    h.pump();
                }
                // Fired at the next preemption: inside the next requests.
                h.set_pct(100);
                h.sched.borrow_mut().inject = Some(op);
                h.req(Position::REQ_ID, &GetPosition { motor: 0 });
                h.set_pct(25);
                h.req(Position::REQ_ID, &GetPosition { motor: 0 });
                assert!(h.sched.borrow().inject.is_none(), "not injected");
                h.drain();
                let snap = h.chan.run(Op::Read);
                assert!(snap.steps[0] < 3 * 400, "seed {seed}: the stream ran on");
                h.assert_replies_in_order();
                core::mem::take(&mut h.seen)
            });
            let f = seen
                .first(FaultTopic::TOPIC_ID)
                .expect("the fault reported");
            let c = seen.last(CreditTopic::TOPIC_ID).expect("a stop Credit");
            assert!(
                f < c,
                "seed {seed} h {h_fault}: fault after the stop Credit"
            );
            assert_eq!(seen.faults.len(), 1, "{:?}", seen.faults);
            assert!(
                consecutive(&seen.topic_seqs),
                "seed {seed}: {:?}",
                seen.topic_seqs
            );
        }
    }
}

/// A halt mid-stream, with a refill right behind it and the interrupt
/// preempting both: M emits at most one more sample after taking the halt
/// in, the refill never runs, and a new stream after it runs whole.
#[test]
fn ctx_sched_halt_during_a_stream_then_a_new_stream() {
    for seed in 1..=seeds() {
        with_ctx(seed, 25, |h| {
            h.enable(0);
            let start = h.now() + 100;
            for k in 0..3u8 {
                h.segment(0, k, 4, 100, start);
            }
            let mut i = 0;
            while h.chan.snap.get().steps[0] < 30 {
                i += 1;
                assert!(i < CAP, "the stream never started");
                h.tick();
                h.pump();
            }
            let at = h.chan.snap.get().steps[0];
            h.req(HaltEp::REQ_ID, &Halt);
            h.segment(0, 3, 4, 100, start);
            h.drain();
            let after = h.chan.run(Op::Read).steps[0];
            // The halt is taken in on M's next run at the latest; that run
            // may still be inside the request (preempted), so up to two
            // samples (the one before and the one in that run).
            assert!(after <= at + 2, "seed {seed}: {after} vs {at}");
            h.enable(0);
            let start = h.now() + 100;
            let n0 = h.seen.acks.len();
            for k in 0..3u8 {
                h.segment(0, k, 3, 10, start);
            }
            assert!(
                h.seen.acks[n0..].iter().all(Result::is_ok),
                "seed {seed}: {:?}",
                &h.seen.acks[n0..]
            );
            h.drain();
            assert_eq!(h.chan.run(Op::Read).steps[0], after + 20, "seed {seed}");
            h.assert_replies_in_order();
            assert!(h.seen.faults.is_empty(), "{:?}", h.seen.faults);
        });
    }
}

/// The host session ends while a stream runs and a forwarded request is
/// in flight, the interrupt preempting L's `host_link_lost`: board code
/// waits as `end_session` does (M and H ran twice, L ready), dropping
/// what they answer; the new session sees nothing of the old one, and
/// its requests are answered in order and its stream runs.
#[test]
fn ctx_sched_session_end_mid_operation() {
    for seed in 1..=seeds() {
        with_ctx(seed, 25, |h| {
            h.enable(0);
            let start = h.now() + 100;
            for k in 0..4u8 {
                h.segment(0, k, 4, 400, start);
            }
            for _ in 0..30 {
                h.tick();
                h.pump();
            }
            // A forwarded request, not yet answered, then the session ends.
            h.req(Position::REQ_ID, &GetPosition { motor: 0 });
            h.l.host_link_lost(&mut h.hl);
            // `end_session`: pump into the old session's queue (dropped)
            // until M and H ran twice more and L is ready.
            let mut ran = 0;
            let mut i = 0;
            loop {
                h.l.pump(&mut h.out);
                if h.l.ready() && ran >= 2 {
                    break;
                }
                h.tick();
                ran += 1;
                i += 1;
                assert!(i < CAP, "stuck in the session end wait");
            }
            h.out.msgs.clear();
            h.seen = Seen::default();
            h.requests.clear();
            let s = h.tick();
            assert!(
                !s.busy[0],
                "seed {seed}: motion ran on after the session end"
            );
            let before = s.steps[0];
            // The new session.
            h.req(Identify::REQ_ID, &());
            // The disconnect latched `HostLost` (motion was running).
            h.req(ClearFaultEp::REQ_ID, &ClearFault);
            h.enable(0);
            let start = h.now() + 100;
            for k in 0..2u8 {
                h.segment(0, k, 2, 10, start);
            }
            assert!(h.seen.acks.iter().all(Result::is_ok), "{:?}", h.seen.acks);
            h.drain();
            assert_eq!(h.chan.run(Op::Read).steps[0], before + 10, "seed {seed}");
            // Only the new session's replies, each once, in order.
            h.assert_replies_in_order();
            assert!(consecutive(&h.seen.topic_seqs), "{:?}", h.seen.topic_seqs);
        });
    }
}

const G: GroupRef = GroupRef { group: 1, seq: 7 };

/// The interrupt preempts L's enqueue of segment 1 between the two loads
/// of its idle decision, right after the stream start was pushed: M takes
/// the start in (motor active, published) and pops the start segment
/// (staged ahead, or at the start tick) before L reads the second word.
/// From both loads together L must still see a stream in progress, never
/// an idle motor (which refused this plain Enqueue as `BadStart`: Miri,
/// seed 2, two threads; ksk-3kkc).
#[test]
fn ctx_sched_enqueue_idle_check_preempted_by_the_stream_start() {
    // Start in the next tick (popped at the start tick) or three ticks
    // out (popped ahead by the staging); one to four ticks in the window.
    for (lead, ticks) in [1u32, 3]
        .into_iter()
        .flat_map(|l| (1..=4u32).map(move |t| (l, t)))
    {
        with_ctx(1, 0, |h| {
            h.enable(0);
            h.settle();
            let start = h.now() + lead * PERIOD;
            h.segment(0, 0, 3, 50, start);
            h.sched.borrow_mut().forced =
                Some((Point::IdleCheck, std::vec![Op::Tick; ticks as usize]));
            h.segment(0, 1, 3, 50, start);
            assert!(
                h.sched.borrow().hits.contains(&Point::IdleCheck),
                "not preempted"
            );
            h.segment(0, 2, 3, 50, start);
            h.settle();
            assert!(
                h.seen.acks.iter().all(Result::is_ok),
                "lead {lead}, ticks {ticks}: {:?}",
                h.seen.acks
            );
            h.drain();
            h.assert_replies_in_order();
            assert!(h.seen.faults.is_empty(), "{:?}", h.seen.faults);
        });
    }
}

/// ksk-gati under preemption: a stream start sent right after the first
/// `GroupAlive` sees the group armed.
#[test]
fn ctx_sched_stream_start_right_after_the_first_alive() {
    for seed in 1..=seeds() {
        with_ctx(seed, 40, |h| {
            h.enable(0);
            h.req(
                GroupJoinEp::REQ_ID,
                &GroupJoin {
                    group: G,
                    motors: 1,
                    keepalive_ticks: 50_000,
                },
            );
            h.topic(GroupAliveTopic::TOPIC_ID, &G);
            let start = h.now() + 100;
            h.segment(0, 0, 1, 50, start);
            h.settle();
            assert_eq!(h.seen.acks.len(), 1);
            assert!(h.seen.acks[0].is_ok(), "seed {seed}: {:?}", h.seen.acks);
            h.drain();
            h.assert_replies_in_order();
        });
    }
}

// ------------------------------------------------ transmit back-pressure

/// Motor 0 in group `G` with a trigger on input 0 (alive reports every
/// `alive` ticks, a topic of M's) and a long stream; motor 1 streaming
/// short segments (Credits due) or, with `g2`, in a second group on the
/// same input with a long stream too.
fn trigger_setup(h: &mut Host<'_>, alive: u32, g2: bool) {
    h.enable(0);
    h.enable(1);
    h.req(
        InputConfigEp::REQ_ID,
        &InputConfig {
            input: 0,
            pull: Some(InputPull::Up),
        },
    );
    let groups: &[(GroupRef, u8)] = if g2 {
        &[(G, 0b01), (G2, 0b10)]
    } else {
        &[(G, 0b01)]
    };
    for &(g, motors) in groups {
        h.req(
            GroupJoinEp::REQ_ID,
            &GroupJoin {
                group: g,
                motors,
                keepalive_ticks: 0,
            },
        );
        h.req(
            TriggerArmEp::REQ_ID,
            &TriggerArm {
                group: g,
                condition: TriggerCondition::Digital {
                    input: 0,
                    level: true,
                    min_ticks: 0,
                },
                alive_ticks: alive,
            },
        );
    }
    let start = h.now() + 100;
    h.segment(0, 0, 1, 5000, start);
    if g2 {
        h.segment(1, 0, 1, 5000, start);
    } else {
        for k in 0..8u8 {
            h.segment(1, k, 8, 20, start);
        }
    }
    h.settle();
    assert!(h.seen.acks.iter().all(Result::is_ok), "{:?}", h.seen.acks);
}

const G2: GroupRef = GroupRef { group: 2, seq: 7 };
/// The shortest alive interval (1 ms).
const ALIVE: u32 = 1000;

/// Review ctx3b minor 3: the board outbox refuses everything for many
/// ticks while a trigger fires and Credits come due. Nothing is lost:
/// the Triggered and GroupStopped reports and the Credits arrive once it
/// takes datagrams again, with gap-free topic numbers, and every request
/// is answered once, in order.
#[test]
fn ctx_refused_outbox_delays_reports_and_credits_but_loses_none() {
    let mut hits = BTreeSet::new();
    for seed in 0..=seeds() {
        let pct = if seed == 0 { 0 } else { 25 };
        let h_hits = with_ctx(seed, pct, |h| {
            trigger_setup(h, ALIVE, false);
            for _ in 0..20 {
                h.tick();
                h.pump();
            }
            h.out.full = true;
            let n0 = h.seen.wire.len();
            for t in 0..200u32 {
                if t == 30 {
                    h.chan.run(Op::Input(0, true));
                }
                h.tick();
                h.pump();
            }
            assert_eq!(h.seen.wire.len(), n0, "a datagram passed the full outbox");
            assert!(h.out.refused > 0, "the full outbox was never hit");
            let s = h.chan.run(Op::Read);
            assert!(!s.busy[0], "the trigger did not stop motor 0");
            h.out.full = false;
            h.drain();
            // Triggered once, then repeated every alive interval after the
            // fire (by design, `docs/triggered-stops.md`): all the same.
            assert!(!h.seen.triggered.is_empty(), "seed {seed}: no Triggered");
            assert!(
                h.seen.triggered.iter().all(|t| *t == h.seen.triggered[0]),
                "seed {seed}: {:?}",
                h.seen.triggered
            );
            assert_eq!(h.seen.stopped.len(), 1, "{:?}", h.seen.stopped);
            assert_eq!(h.seen.stopped[0].cause, StopCause::LocalTrigger);
            let c1 = h.seen.credits.iter().rev().find(|c| c.motor == 1);
            assert_eq!(
                c1.map(|c| (c.free, c.completed)),
                Some((DEPTH as u16, 8)),
                "{:?}",
                h.seen.credits
            );
            assert!(h.seen.faults.is_empty(), "{:?}", h.seen.faults);
            assert!(consecutive(&h.seen.topic_seqs), "{:?}", h.seen.topic_seqs);
            // A request after it: answered (nothing owed was lost).
            h.req(Position::REQ_ID, &GetPosition { motor: 1 });
            h.settle();
            h.assert_replies_in_order();
            h.sched.borrow().hits.clone()
        });
        hits.extend(h_hits);
    }
    // M's topics (alive, Triggered, GroupStopped) through the pump with
    // the interrupt between the copy and the topic number's advance.
    if !cfg!(miri) {
        assert!(hits.contains(&Point::PumpAdvance), "{hits:?}");
    }
}

/// The 8-slot transmit ring filled (L's transmit work starved): topics
/// stop at `TX_RING - REPLY_RESERVE`, a forwarded request's reply still
/// fits, and everything goes out afterwards, the reply once, topics
/// gap-free.
#[test]
fn ctx_full_transmit_ring_keeps_room_for_the_reply() {
    with_ctx(0, 0, |h| {
        trigger_setup(h, ALIVE, true);
        // L's transmit work starved: both groups' alive reports come due,
        // then both triggers fire (Triggered, GroupStopped each): six
        // topics of M's, the limit.
        let mut max = 0;
        for t in 0..300 {
            if t == 250 {
                h.chan.run(Op::Input(0, true));
            }
            h.tick();
            max = max.max(h.l.ring_len());
        }
        assert_eq!(max, crate::shared::TX_RING - REPLY_RESERVE, "topic limit");
        // `ready` holds (only topics in the ring): the next request.
        assert!(h.l.ready());
        h.seq = h.seq.wrapping_add(1);
        let mut buf = [0u8; 32];
        let n = encode(&mut buf, Position::REQ_ID, h.seq, &GetPosition { motor: 1 }).unwrap();
        h.requests.push(h.seq);
        h.hl.now = h.now();
        let now = h.hl.now;
        let mut none = Tx {
            full: true,
            ..Tx::default()
        };
        h.l.handle(&mut h.hl, &buf[..n], now, &mut none);
        h.tick();
        assert_eq!(h.l.ring_len(), crate::shared::TX_RING - REPLY_RESERVE + 1);
        h.drain();
        h.assert_replies_in_order();
        // Both groups' Triggered (repeated every alive interval after the
        // fire, by design) and GroupStopped.
        let mut groups: Vec<u8> = h.seen.triggered.iter().map(|t| t.group.group).collect();
        groups.dedup();
        groups.sort_unstable();
        groups.dedup();
        assert_eq!(groups, [1, 2], "{:?}", h.seen.triggered);
        assert_eq!(h.seen.stopped.len(), 2);
        assert!(consecutive(&h.seen.topic_seqs), "{:?}", h.seen.topic_seqs);
    });
}

// ------------------------------------------- publish before the pop

/// Review ctx3c minor 1: M and H publish the effect of a command (their
/// state words) before they take it off their ring, so L, which reads
/// those words once the ring is empty (`LinkCtx::ready`), never sees the
/// pop before the word (a second core). Checked at the pop itself.
#[test]
fn ctx_m_and_h_publish_their_words_before_the_pop() {
    with_ctx(0, 0, |h| {
        // M: a motor enable; at the pop the enable is published.
        h.settle();
        h.seq = h.seq.wrapping_add(1);
        let mut buf = [0u8; 64];
        let n = encode(
            &mut buf,
            MotorEnableEp::REQ_ID,
            h.seq,
            &MotorEnable {
                motor: 0,
                enable: true,
            },
        )
        .unwrap();
        h.requests.push(h.seq);
        let now = h.now();
        h.l.handle(&mut h.hl, &buf[..n], now, &mut h.out);
        let mut at_pop = Vec::new();
        {
            let l = &h.l;
            h.chan.run_with(Op::Tick, &mut |p| {
                if p == Point::MPop {
                    at_pop.push(l.motor_enabled(0));
                }
            });
        }
        assert_eq!(at_pop, [true], "M popped before publishing the enable");
        // H: a heater configured, then driven: at the pop of the set,
        // `heaters_active` is published.
        h.req(
            HeaterConfigEp::REQ_ID,
            &HeaterConfig {
                heater: 0,
                channel: 0,
                rising: false,
                raw_min: 1_000,
                raw_max: 64_000,
                raw_hot: 8_000,
                max_duty: u16::MAX,
                pwm_period_ms: 100,
                max_jump: 4_000,
                stuck_reports: thermal::MAX_STUCK_REPORTS,
                runaway: RunawayRule {
                    min_duty: 60_000,
                    window_ms: 10_000,
                    min_rise: 300,
                },
            },
        );
        h.settle();
        let cfg: Vec<&(WireKey, u8)> = h
            .seen
            .replies
            .iter()
            .filter(|r| r.0 == HeaterConfigEp::RESP_ID)
            .collect();
        assert_eq!(cfg.len(), 1);
        let until = h.now().wrapping_add(100_000);
        h.seq = h.seq.wrapping_add(1);
        let n = encode(
            &mut buf,
            HeaterSetTopic::TOPIC_ID,
            h.seq,
            &HeaterSet {
                heater: 0,
                duty: u16::MAX / 2,
                until,
            },
        )
        .unwrap();
        let now = h.now();
        h.l.handle(&mut h.hl, &buf[..n], now, &mut h.out);
        let mut at_pop = Vec::new();
        {
            let l = &h.l;
            h.chan.run_with(Op::Tick, &mut |p| {
                if p == Point::HPop {
                    at_pop.push(l.heaters_active());
                }
            });
        }
        assert_eq!(at_pop, [true], "H popped before publishing heaters_active");
        assert!(h.l.ready());
    });
}

// ------------------------------------------------- refused-tick latch

/// ksk-q35o: the firmware latches `InternalError` on the first motion tick
/// after a refused one (`kiseki_fw_support::irq_cell::TickHold`, through
/// `MotionCtx::lock_out`). Mid-stream, with the interrupt preempting L:
/// motion stops at once and stays refused (stream starts, enables) until
/// reset, `ClearFault` clears nothing and re-sends the fault ahead of its
/// ack, and the link keeps answering.
#[test]
fn ctx_refused_tick_lock_out_stops_motion_until_reset() {
    let f = Fault {
        source: FaultSource::System,
        code: FaultCode::InternalError,
        severity: Severity::Shutdown,
        tick: 0,
        detail: kiseki_proto::INTERNAL_TICK_REFUSED | 1,
    };
    for seed in 0..=seeds() {
        let pct = if seed == 0 { 0 } else { 25 };
        with_ctx(seed, pct, |h| {
            h.enable(0);
            let start = h.now() + 100;
            for k in 0..4u8 {
                h.segment(0, k, 4, 400, start);
            }
            let mut i = 0;
            while h.chan.snap.get().steps[0] < 20 {
                i += 1;
                assert!(i < CAP, "the stream never started");
                h.tick();
                h.pump();
            }
            let at = h.chan.run(Op::LockOut(f)).steps[0];
            for _ in 0..50 {
                h.tick();
                h.pump();
            }
            let s = h.chan.run(Op::Read);
            // Latched inside the tick: nothing after it (the body that
            // runs on the latch's entry is locked out).
            assert_eq!(s.steps[0], at, "seed {seed}: steps after the lock-out");
            assert!(!s.busy[0]);
            assert!(h.l.locked_out());
            assert_eq!(h.seen.faults, [f], "seed {seed}");
            // Refused until reset; the link still answers.
            let n0 = h.seen.acks.len();
            h.segment(0, 0, 1, 10, h.now() + 100);
            assert!(
                matches!(h.seen.acks[n0..], [Err(EnqueueError::Faulted)]),
                "{:?}",
                &h.seen.acks[n0..]
            );
            h.enable(0);
            h.settle();
            let e: Vec<&(WireKey, u8)> = h
                .seen
                .replies
                .iter()
                .filter(|r| r.0 == MotorEnableEp::RESP_ID)
                .collect();
            assert_eq!(e.len(), 2);
            assert!(
                !h.l.motor_enabled(0),
                "seed {seed}: enabled while locked out"
            );
            let nf = h.seen.faults.len();
            h.req(ClearFaultEp::REQ_ID, &ClearFault);
            h.settle();
            assert_eq!(h.seen.faults.len(), nf + 1, "re-sent ahead of the ack");
            assert!(h.l.locked_out(), "cleared by ClearFault");
            h.req(Identify::REQ_ID, &());
            h.settle();
            h.assert_replies_in_order();
            for _ in 0..100 {
                h.tick();
            }
            assert_eq!(h.chan.run(Op::Read).steps[0], at);
        });
    }
}

// ------------------------------------------------ host-loss timer and enable

/// Review finding 3 of ksk-qung: a motor enable that is the first counted
/// message after a silence just under the host-loss limit (identify does
/// not count) restarts the timer before M can apply it. The interrupt is
/// forced in right after L queued the enable for M (`Point::SendM`) and
/// runs ticks past the limit: M energises the driver, H's host watch runs,
/// and the driver must stay enabled with no `HostLost`. With the restart
/// after the dispatch (as before the fix) this releases at once.
#[test]
#[cfg_attr(miri, ignore = "100 000 ticks over the interrupt hand-off")]
fn enable_right_at_the_limit_restarts_the_timer_first() {
    with_ctx(0, 0, |h| {
        h.req(
            HostTimeoutEp::REQ_ID,
            &Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)),
        );
        let r = CHORE_ROTATION.len() as u32;
        let limit_ticks = HOST_TIMEOUT_MIN_MS * 1_000 / PERIOD;
        for _ in 0..(limit_ticks - 4 * r) {
            h.tick();
        }
        h.pump();
        assert!(h.seen.faults.is_empty(), "{:?}", h.seen.faults);
        h.req(Identify::REQ_ID, &());
        h.sched.borrow_mut().forced = Some((Point::SendM, std::vec![Op::Tick; 8 * r as usize]));
        h.enable(0);
        assert!(
            h.sched.borrow().forced.is_none(),
            "the forced preemption ran"
        );
        h.settle();
        for _ in 0..(4 * r) {
            h.tick();
            h.pump();
        }
        assert!(
            !h.seen.faults.iter().any(|f| f.code == FaultCode::HostLost),
            "{:?}",
            h.seen.faults
        );
        assert!(
            h.l.motor_enabled(0),
            "released by a timer the enable restarted"
        );
    });
}

/// Audit finding 6: lowering the host-loss timeout must not trip it at
/// once. A silence just over the new, lower limit but under the old
/// default is accumulated, then the host sets a lower timeout; the
/// interrupt is forced in right after L queued the set for H
/// (`Point::SendH`), before the end-of-dispatch timer restart reaches H,
/// and H's host watch runs: with the silence carried over this raises
/// `HostLost` at Shutdown severity. The set must zero the silence first.
#[test]
#[cfg_attr(miri, ignore = "100 000 ticks over the interrupt hand-off")]
fn lowering_the_timeout_does_not_trip_an_already_long_silence() {
    with_ctx(0, 0, |h| {
        // Energise a motor so the trip would be a `HostLost` fault.
        h.enable(0);
        h.settle();
        assert!(h.l.motor_enabled(0));
        // 1.2 s of silence: above the 1 s minimum, below the 5 s default.
        let r = CHORE_ROTATION.len() as u32;
        let silent = 1_200_000 / PERIOD; // 1 MHz device clock
        for _ in 0..silent {
            h.tick();
        }
        h.pump();
        assert!(h.seen.faults.is_empty(), "{:?}", h.seen.faults);
        assert!(h.l.motor_enabled(0));
        h.sched.borrow_mut().forced = Some((Point::SendH, std::vec![Op::Tick; 8 * r as usize]));
        h.req(
            HostTimeoutEp::REQ_ID,
            &Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)),
        );
        assert!(
            h.sched.borrow().forced.is_none(),
            "the forced preemption ran"
        );
        h.settle();
        assert!(
            !h.seen.faults.iter().any(|f| f.code == FaultCode::HostLost),
            "{:?}",
            h.seen.faults
        );
        assert!(
            h.l.motor_enabled(0),
            "released by a timer the set should have restarted"
        );
    });
}
