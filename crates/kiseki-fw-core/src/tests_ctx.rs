// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The split contexts (`ctx`, step 3): M and H in one context, L in
//! another, joined only by a `Shared` split once.

extern crate std;
use crate::ctx::{LinkCtx, MotionCtx};
use crate::tests::{Mock, Out, StreamMark, dev, enq, seg};
use crate::*;
use kiseki_motion_eval::ONE;
use std::boxed::Box;
use std::vec::Vec;

type MC<'a> = MotionCtx<'a, 2, 16, 4>;
type LC<'a> = LinkCtx<'a, 2, 16, 4>;
/// A device's split storage: its `Shared` and M's core.
struct Sh {
    s: Shared<2, 16>,
    c: core::mem::MaybeUninit<MotionStore<2, 16, 4>>,
}

impl Default for Sh {
    fn default() -> Self {
        Self {
            s: Shared::new(),
            c: core::mem::MaybeUninit::uninit(),
        }
    }
}

fn cfg() -> Config {
    Config {
        board_hash: 0,
        link: LinkKind::Virtual,
        tick_rate_hz: 1_000_000,
        motion_tick_ticks: 10,
        max_segment_order: 3,
        max_message: 255,
        max_steps_per_tick: 8,
        bootloader: BootloaderKind::Simulated,
        reset_cause: ResetCause::default(),
        watchdog: false,
        bench: false,
    }
}

fn contexts(sh: &mut Sh) -> (MC<'_>, LC<'_>) {
    ctx::split(&mut sh.s, &mut sh.c, &Mock::default(), cfg())
}

fn shared() -> Box<Sh> {
    Box::default()
}

fn encode_req<T: serde::Serialize>(key: WireKey, seq: u8, body: &T) -> Vec<u8> {
    let mut buf = [0u8; 255];
    let n = encode(&mut buf, key, seq, body).unwrap();
    buf[..n].to_vec()
}

/// One thread driving both contexts the way a single core does.
struct Rig<'a> {
    m: MC<'a>,
    l: LC<'a>,
    hm: Mock,
    hl: Mock,
    out: Out,
    seq: u8,
}

impl<'a> Rig<'a> {
    fn new(sh: &'a mut Sh) -> Self {
        let (m, l) = contexts(sh);
        Self {
            m,
            l,
            hm: Mock::default(),
            hl: Mock::default(),
            out: Out::default(),
            seq: 0,
        }
    }
    /// As [`Rig::new`], split the way the STM32 boot does it
    /// (`split_parts`, each context's `into_ctx`, `publish_gates`; K-615).
    fn in_steps(sh: &'a mut Sh) -> Self {
        let hal = Mock::default();
        let (m, l) = ctx::split_parts(&mut sh.s, &hal, cfg());
        let l: LC<'a> = l.into_ctx();
        l.publish_gates(&hal);
        Self {
            m: m.into_ctx(MotionStore::init(&mut sh.c, &cfg())),
            l,
            hm: Mock::default(),
            hl: Mock::default(),
            out: Out::default(),
            seq: 0,
        }
    }
    fn tick(&mut self) {
        self.hm.now = self.hm.now.wrapping_add(10);
        self.m.tick(&mut self.hm);
    }
    /// Board code's receive loop: wait until ready, then handle.
    fn send<T: serde::Serialize>(&mut self, key: WireKey, body: &T) {
        self.settle();
        self.seq = self.seq.wrapping_add(1);
        let msg = encode_req(key, self.seq, body);
        self.hl.now = self.hm.now;
        let now = self.hl.now;
        self.l.handle(&mut self.hl, &msg, now, &mut self.out);
    }
    fn settle(&mut self) {
        self.l.pump(&mut self.out);
        while !self.l.ready() {
            self.tick();
            self.l.pump(&mut self.out);
        }
    }
}

#[test]
fn ctx_forwarded_request_is_answered_by_m_through_the_ring_in_order() {
    let mut sh = shared();
    let mut r = Rig::new(&mut sh);
    r.send(
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    );
    // Forwarded: no reply yet, and the next request waits.
    assert!(r.out.0.is_empty());
    assert!(!r.l.ready());
    r.tick();
    // M answered into the ring; L has not sent it yet.
    assert!(r.out.0.is_empty());
    assert!(!r.l.ready() && r.l.pending());
    r.l.pump(&mut r.out);
    assert!(r.l.ready());
    r.send(Identify::REQ_ID, &());
    let keys: Vec<WireKey> = r.out.0.iter().map(|m| split(m).unwrap().0.key).collect();
    assert_eq!(keys, [MotorEnableEp::RESP_ID, Identify::RESP_ID]);
    assert!(r.l.motor_enabled(0));
}

/// The split in steps (the STM32 boot's path, K-615) gives contexts that
/// answer exactly as [`ctx::split`]'s: a forwarded request, then L's own.
#[test]
fn ctx_split_in_steps_answers_as_split() {
    let run = |in_steps: bool| {
        let mut sh = shared();
        let mut r = if in_steps {
            Rig::in_steps(&mut sh)
        } else {
            Rig::new(&mut sh)
        };
        r.send(
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor: 0,
                enable: true,
            },
        );
        r.send(Identify::REQ_ID, &());
        r.send(Describe::REQ_ID, &());
        r.settle();
        (r.out.0.clone(), r.l.motor_enabled(0))
    };
    let (split_out, enabled) = run(false);
    assert_eq!(split_out.len(), 3);
    assert!(enabled);
    assert_eq!(run(true), (split_out, enabled));
}

#[test]
fn ctx_topics_are_numbered_by_l_without_gaps() {
    let mut sh = shared();
    let mut r = Rig::new(&mut sh);
    r.send(
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    );
    // A stream: Credits (H hands them, L sends them).
    let start = r.hm.now + 100;
    let p1 = ONE;
    for (k, mark) in [StreamMark::Start(start), StreamMark::Mid, StreamMark::End]
        .into_iter()
        .enumerate()
    {
        let v = if matches!(mark, StreamMark::End) {
            0
        } else {
            p1 / 50
        };
        let s = seg(k as u8, mark, 100, v);
        let body = EnqueueSegment {
            motor: 0,
            seq: k as u8,
            segment: s.segment,
        };
        match mark {
            StreamMark::Start(t) => r.send(
                StartStream::REQ_ID,
                &StreamStart {
                    motor: 0,
                    seq: 0,
                    start: t,
                    end: false,
                    segment: s.segment,
                },
            ),
            StreamMark::End => r.send(EnqueueEnd::REQ_ID, &body),
            _ => r.send(Enqueue::REQ_ID, &body),
        }
    }
    for _ in 0..500 {
        r.tick();
        r.l.pump(&mut r.out);
    }
    // M raises a fault: its record goes out as a Fault topic through L.
    let tick = r.hm.now;
    r.m.raise_fault(
        &mut r.hm,
        Fault {
            source: FaultSource::System,
            code: FaultCode::Late,
            severity: Severity::StopMotion,
            tick,
            detail: 0,
        },
    );
    assert!(r.m.link_due());
    r.l.pump(&mut r.out);
    let acks = r.out.acks();
    assert!(acks.iter().all(Result::is_ok), "{acks:?}");
    let topics = [
        CreditTopic::TOPIC_ID,
        FaultTopic::TOPIC_ID,
        ThermalTopic::TOPIC_ID,
    ];
    let seqs: Vec<u8> = r
        .out
        .0
        .iter()
        .filter_map(|m| {
            let (h, _) = split(m).unwrap();
            topics.contains(&h.key).then(|| match h.seq_no {
                VarSeq::Seq1(s) => s,
                _ => panic!("topic with a wide seq"),
            })
        })
        .collect();
    let keys: Vec<WireKey> = r.out.0.iter().map(|m| split(m).unwrap().0.key).collect();
    assert!(seqs.len() >= 2, "{seqs:?} {keys:?} {:?}", r.l.motion_idle());
    for (i, s) in seqs.iter().enumerate() {
        assert_eq!(usize::from(*s), i, "topic numbers {seqs:?}");
    }
    let faults: Vec<Fault> = r.out.take(FaultTopic::TOPIC_ID);
    assert_eq!(faults.len(), 1);
}

#[test]
fn ctx_stream_start_right_after_the_first_alive_is_accepted() {
    // ksk-gati: L waits for M to take the alive in before the next request.
    let mut sh = shared();
    let mut r = Rig::new(&mut sh);
    r.send(
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    );
    r.send(
        GroupJoinEp::REQ_ID,
        &GroupJoin {
            group: GroupRef { group: 1, seq: 7 },
            motors: 1,
            keepalive_ticks: 50_000,
        },
    );
    r.send(GroupAliveTopic::TOPIC_ID, &GroupRef { group: 1, seq: 7 });
    let start = r.hm.now + 100;
    let s = seg(0, StreamMark::Start(start), 100, 0);
    r.send(
        StartStream::REQ_ID,
        &StreamStart {
            motor: 0,
            seq: 0,
            start,
            end: true,
            segment: s.segment,
        },
    );
    r.settle();
    let joins: Vec<JoinResult> = r.out.take(GroupJoinEp::RESP_ID);
    assert_eq!(joins, [Ok(())]);
    let acks = r.out.acks();
    assert_eq!(acks.len(), 1);
    assert!(acks[0].is_ok(), "{acks:?}");
}

/// The board outbox at its topic limit: replies pass, topics are refused.
struct NoTopics(Out);
impl Outbox for NoTopics {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.0.grant()
    }
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        Err(OutboxFull)
    }
    fn commit(&mut self, len: usize) {
        self.0.commit(len);
    }
}

#[test]
fn ctx_group_stop_is_not_held_behind_a_queued_topic() {
    // Second review of ctx3, major 1: a topic of M's waiting in the ring
    // (the link at its topic limit) must not hold a relayed group stop
    // back; only replies order the next request.
    let mut sh = shared();
    let mut r = Rig::new(&mut sh);
    let g1 = GroupRef { group: 1, seq: 7 };
    let g2 = GroupRef { group: 2, seq: 7 };
    for (m, g) in [(0u8, g1), (1, g2)] {
        r.send(
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor: m,
                enable: true,
            },
        );
        r.send(
            GroupJoinEp::REQ_ID,
            &GroupJoin {
                group: g,
                motors: 1 << m,
                keepalive_ticks: 50_000,
            },
        );
        r.send(GroupAliveTopic::TOPIC_ID, &g);
    }
    let start = r.hm.now + 100;
    for m in 0..2u8 {
        let s = seg(0, StreamMark::Start(start), 100_000, 0);
        r.send(
            StartStream::REQ_ID,
            &StreamStart {
                motor: m,
                seq: 0,
                start,
                end: true,
                segment: s.segment,
            },
        );
    }
    r.settle();
    for _ in 0..100 {
        r.tick();
        r.l.pump(&mut r.out);
    }
    let acks = r.out.acks();
    assert!(acks.iter().all(Result::is_ok), "{acks:?}");
    assert!(r.m.motor_busy(0) && r.m.motor_busy(1));
    let mut full = NoTopics(Out::default());
    let msg = encode_req(GroupStopTopic::TOPIC_ID, 0, &g1);
    r.l.handle(&mut r.hl, &msg, r.hm.now, &mut full);
    r.tick();
    assert!(!r.m.motor_busy(0) && r.m.motor_busy(1));
    // GroupStopped for g1 is in the ring and the link refuses topics.
    r.l.pump(&mut full);
    assert!(r.l.pending());
    assert!(r.l.ready(), "a queued topic held the next request back");
    let msg = encode_req(GroupStopTopic::TOPIC_ID, 0, &g2);
    r.l.handle(&mut r.hl, &msg, r.hm.now, &mut full);
    r.tick();
    assert!(!r.m.motor_busy(1), "the second stop waited");
    // Both reports go out, in order, once the link takes topics again.
    r.l.pump(&mut r.out);
    let s: Vec<GroupStopped> = r.out.take(GroupStoppedTopic::TOPIC_ID);
    let groups: Vec<GroupRef> = s.iter().map(|g| g.group).collect();
    assert_eq!(groups, [g1, g2]);
}

/// L on one thread, M and H on another, a stream of segments under the
/// credit scheme: never a refusal, no fault, and the steps equal the
/// single-context device's (bit-exact).
#[test]
// Real threads on purpose (a device-side memory-ordering test, not host
// code): virtual time cannot interleave inside an operation.
#[allow(clippy::disallowed_methods)]
fn ctx_two_threads_stream_without_refusal_bit_exactly() {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    let n: u8 = if cfg!(miri) { 12 } else { 200 };
    // Samples (motion ticks) per segment.
    let dur = 40u32;
    let p1 = ONE;
    // The last segment ends at rest.
    let d1 = |k: u8| {
        if k + 1 == n {
            0
        } else {
            p1 / 40 * (i64::from(k % 7) - 3)
        }
    };
    let mut sh = shared();
    let (mut m, mut l) = contexts(&mut sh);
    let clock = AtomicU32::new(0);
    // M's clock may not pass this device time: the end of what L has
    // queued so far, less a margin. Without the gate M free-runs, and an
    // L thread descheduled for a few ms on a loaded machine causes a
    // genuine `QueueUnderrun` (reproduced with a 20 ms sleep in L): an
    // OS-scheduling artefact, not the ordering this test checks.
    let limit = AtomicU32::new(1000);
    let done = AtomicBool::new(false);
    // Every wait below is capped: a stuck condition fails the test with
    // its name instead of spinning (Miri's scheduler included).
    let cap: u32 = if cfg!(miri) { 20_000 } else { 20_000_000 };
    let steps = std::thread::scope(|s| {
        let (clock, limit, done) = (&clock, &limit, &done);
        let mt = s.spawn(move || {
            let mut hm = Mock::default();
            let mut ticks = 0u32;
            while !done.load(Ordering::Acquire) {
                ticks += 1;
                assert!(ticks < cap, "M thread: `done` never set");
                let next = clock.load(Ordering::Relaxed).wrapping_add(10);
                if next <= limit.load(Ordering::Acquire) {
                    hm.now = next;
                    clock.store(hm.now, Ordering::Relaxed);
                    m.tick(&mut hm);
                }
                std::thread::yield_now();
            }
            (hm.steps, m.motor_busy(0))
        });
        let mut hl = Mock::default();
        let mut out = Out::default();
        let mut seq = 0u8;
        let mut send = |l: &mut LC<'_>, out: &mut Out, key: WireKey, body: &dyn erased::Body| {
            l.pump(out);
            let mut i = 0u32;
            while !l.ready() {
                i += 1;
                assert!(i < cap, "stuck waiting for `LinkCtx::ready` (key {key:?})");
                std::thread::yield_now();
                l.pump(out);
            }
            seq = seq.wrapping_add(1);
            let msg = body.encode(key, seq);
            // A Credit already in `out` was published before the ack this
            // request is about to get, and the ack carries the newer free
            // count: drop it. Left in `out` it is read much later, when
            // `free` has reached 0, and its old `free` then admits a
            // segment into a full queue (`QueueFull`; seen under load,
            // when M is descheduled and the queue fills). The device is
            // right in both messages: each `free` is true when sent.
            let _ = out.take::<Credit>(CreditTopic::TOPIC_ID);
            hl.now = clock.load(Ordering::Relaxed);
            let now = hl.now;
            l.handle(&mut hl, &msg, now, out);
        };
        send(
            &mut l,
            &mut out,
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor: 0,
                enable: true,
            },
        );
        let mut free = 16u16;
        let start = clock.load(Ordering::Relaxed).wrapping_add(2000);
        for k in 0..n {
            let mut i = 0u32;
            while free == 0 {
                i += 1;
                assert!(
                    i < cap,
                    "stuck waiting for a Credit with room (segment {k})"
                );
                std::thread::yield_now();
                l.pump(&mut out);
                for c in out.take::<Credit>(CreditTopic::TOPIC_ID) {
                    free = c.free;
                }
            }
            let segment = seg(k, StreamMark::Mid, dur, d1(k)).segment;
            let body = EnqueueSegment {
                motor: 0,
                seq: k,
                segment,
            };
            if k == 0 {
                let ss = StreamStart {
                    motor: 0,
                    seq: 0,
                    start,
                    end: false,
                    segment,
                };
                send(&mut l, &mut out, StartStream::REQ_ID, &ss);
            } else if k + 1 == n {
                send(&mut l, &mut out, EnqueueEnd::REQ_ID, &body);
            } else {
                send(&mut l, &mut out, Enqueue::REQ_ID, &body);
            }
            let acks = out.acks();
            assert_eq!(acks.len(), 1, "segment {k}");
            match acks[0] {
                Ok(a) => {
                    free = a.free;
                    // Segment k ends at start + (k + 1) * dur motion ticks
                    // of 10 device ticks; stop M two ticks short of it.
                    let end = start.wrapping_add((u32::from(k) + 1) * dur * 10);
                    let to = if k + 1 == n { u32::MAX } else { end - 20 };
                    limit.store(to, Ordering::Release);
                }
                Err(e) => panic!("segment {k} refused: {e:?}, latched fault {:?}", l.fault()),
            }
        }
        // Wait for the stream to finish.
        let mut i = 0u32;
        while !l.motion_idle() {
            i += 1;
            assert!(i < cap, "stuck waiting for `motion_idle` after the stream");
            std::thread::yield_now();
            l.pump(&mut out);
        }
        l.pump(&mut out);
        assert_eq!(l.fault(), None);
        done.store(true, Ordering::Release);
        let (steps, busy) = mt.join().unwrap();
        assert!(!busy);
        steps
    });
    // The same stream through the single-context device.
    let mut d = dev();
    let mut o = Out::default();
    let start = d.hal().now + 20;
    for k in 0..n {
        let mark = match k {
            0 => StreamMark::Start(start),
            k if k + 1 == n => StreamMark::End,
            _ => StreamMark::Mid,
        };
        enq(&mut d, &mut o, &seg(k, mark, dur, d1(k)));
        for _ in 0..dur {
            d.hal_mut().now += 10;
            d.tick(&mut o);
        }
    }
    for _ in 0..1000 {
        d.hal_mut().now += 10;
        d.tick(&mut o);
    }
    let acks = o.acks();
    assert!(acks.iter().all(Result::is_ok), "{acks:?}");
    assert_eq!(steps[0], d.hal().steps[0]);
    assert_ne!(steps[0], 0);
}

/// Object-safe request bodies for the two-thread test's sender.
mod erased {
    use super::*;
    pub(super) trait Body {
        fn encode(&self, key: WireKey, seq: u8) -> Vec<u8>;
    }
    impl<T: serde::Serialize> Body for T {
        fn encode(&self, key: WireKey, seq: u8) -> Vec<u8> {
            encode_req(key, seq, self)
        }
    }
}

#[test]
fn ctx_lock_out_before_start_reaches_the_host_through_l() {
    let mut sh = shared();
    let mut r = Rig::new(&mut sh);
    let f = Fault {
        source: FaultSource::System,
        code: FaultCode::BootCheck,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 7,
    };
    r.m.lock_out(&mut r.hm, f);
    r.send(Identify::REQ_ID, &());
    r.l.pump(&mut r.out);
    let faults: Vec<Fault> = r.out.take(FaultTopic::TOPIC_ID);
    assert_eq!(faults, [f]);
    assert!(r.l.locked_out());
}

/// The STM32 boot (K-615) latches its lock-outs on the motion context
/// after the split in steps and before the motion interrupt's first tick:
/// the fault reaches the host and a motor enable is refused.
#[test]
fn ctx_lock_out_after_split_in_steps_refuses_motion() {
    let mut sh = shared();
    let mut r = Rig::in_steps(&mut sh);
    let f = Fault {
        source: FaultSource::System,
        code: FaultCode::BootCheck,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 3,
    };
    r.m.lock_out(&mut r.hm, f);
    r.send(
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    );
    r.settle();
    let faults: Vec<Fault> = r.out.take(FaultTopic::TOPIC_ID);
    assert_eq!(faults, [f]);
    assert!(r.l.locked_out());
    assert!(!r.l.motor_enabled(0));
}
