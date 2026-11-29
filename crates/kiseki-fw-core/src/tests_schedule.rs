// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Adversarial schedules: the three cores driven one at a time
//! (`schedule.rs`) in orders a preemptive build can produce, compared with
//! the firmware's fixed order (`Device::tick` / `handle`).
extern crate std;
use super::*;
use crate::tests::{Dev, Out, StreamMark, dev, enq, seg};
use kiseki_motion_eval::ONE;
use std::collections::BTreeMap;
use std::vec::Vec;

/// Deterministic xorshift.
struct Rng(u64);
impl Rng {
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

const SEGS: u8 = 16;
const SEG_TICKS: u32 = 200;
const START: Tick = 100;
const Q: u8 = 4;

fn encode_seg(s: u8) -> Vec<u8> {
    encode_seg_of(s, SEGS)
}

/// Segment `s` of a stream of `total`.
fn encode_seg_of(s: u8, total: u8) -> Vec<u8> {
    let mark = match s {
        0 => StreamMark::Start(START),
        x if x == total - 1 => StreamMark::End,
        _ => StreamMark::Mid,
    };
    // The end segment is a dwell (a stream ends at rest).
    let v = if matches!(mark, StreamMark::End) {
        0
    } else {
        ONE
    };
    let sg = seg(s, mark, SEG_TICKS / 10, v);
    let body = EnqueueSegment {
        motor: 0,
        seq: s,
        segment: sg.segment,
    };
    let mut buf = [0u8; 255];
    let n = match mark {
        StreamMark::Start(t) => encode(
            &mut buf,
            StartStream::REQ_ID,
            s,
            &StreamStart {
                motor: 0,
                seq: s,
                start: t,
                end: false,
                segment: sg.segment,
            },
        ),
        StreamMark::End => encode(&mut buf, EnqueueEnd::REQ_ID, s, &body),
        _ => encode(&mut buf, Enqueue::REQ_ID, s, &body),
    }
    .unwrap();
    buf[..n].to_vec()
}

/// An outbox that refuses grants while `full` (a full transmit channel).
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

/// What the host saw.
#[derive(Default, Debug)]
struct Seen {
    /// Highest `completed` reported (acks and Credits).
    completed: u8,
    /// Every Credit in wire order.
    credits: Vec<Credit>,
    /// Topic sequence numbers in wire order.
    topic_seqs: Vec<u8>,
    faults: Vec<Fault>,
    rejected: u32,
}

impl Seen {
    fn take(&mut self, msgs: &mut Vec<Vec<u8>>) {
        for m in msgs.drain(..) {
            let (h, b) = split(&m).unwrap();
            let topic = [
                CreditTopic::TOPIC_ID,
                FaultTopic::TOPIC_ID,
                ThermalTopic::TOPIC_ID,
                SensorTopic::TOPIC_ID,
            ];
            if topic.iter().any(|k| key_matches(&h.key, *k))
                && let VarSeq::Seq1(s) = h.seq_no
            {
                self.topic_seqs.push(s);
            }
            if key_matches(&h.key, CreditTopic::TOPIC_ID) {
                let c: Credit = decode(b).unwrap();
                self.completed = self.completed.max(c.completed);
                self.credits.push(c);
            } else if key_matches(&h.key, FaultTopic::TOPIC_ID) {
                self.faults.push(decode(b).unwrap());
            } else if [Enqueue::RESP_ID, EnqueueEnd::RESP_ID, StartStream::RESP_ID]
                .iter()
                .any(|k| key_matches(&h.key, *k))
            {
                match decode::<EnqueueResult>(b).unwrap() {
                    Ok(a) => self.completed = self.completed.max(a.completed),
                    Err(_) => self.rejected += 1,
                }
            }
        }
    }
}

/// How a schedule treats L's transmit work.
#[derive(Clone, Copy, Debug)]
enum LinkWork {
    /// The firmware wrappers (`Device::tick`, `handle`), immediate send.
    Firmware,
    /// Cores one at a time, random order; L's work delayed at random,
    /// with starved stretches of up to `starve` ticks.
    Random { seed: u64, starve: u32 },
}

struct RunResult {
    steps: i64,
    seen: Seen,
    max_queue: usize,
    /// Longest stretch without L's transmit work.
    max_gap: Tick,
    end_tick: Tick,
}

/// One stream of `SEGS` segments under schedule `w`; the host sends a
/// segment whenever its credit estimate allows (never more than `Q`
/// outstanding), so the device must never reject one.
fn run(w: LinkWork) -> RunResult {
    let mut d: Dev = dev();
    let mut tx = Tx::default();
    let mut seen = Seen::default();
    let mut sent = 0u8;
    let mut inbox: Vec<Vec<u8>> = Vec::new();
    let mut rng = Rng(match w {
        LinkWork::Random { seed, .. } => seed.wrapping_mul(2654435761) | 1,
        LinkWork::Firmware => 1,
    });
    let mut starved_until: Tick = 0;
    let mut chores_owed: Vec<(Chore, Tick)> = Vec::new();
    let mut max_queue = 0;
    let mut last_work: Tick = 0;
    let mut max_gap: Tick = 0;
    let limit: Tick = START + u32::from(SEGS) * SEG_TICKS + 4000;
    while d.hal().now < limit {
        d.hal_mut().now += 1;
        let now = d.hal().now;
        // Host: send while the credit estimate allows.
        let outstanding = sent.wrapping_sub(seen.completed);
        if sent < SEGS && outstanding < Q {
            inbox.push(encode_seg(sent));
            sent += 1;
        }
        match w {
            LinkWork::Firmware => {
                for m in inbox.drain(..) {
                    d.handle(&m, &mut tx);
                }
                d.tick(&mut tx);
            }
            LinkWork::Random { starve, .. } => {
                // A request lands before M, between M and H, or after H.
                let at = rng.next() % 3;
                if at == 0 {
                    for m in inbox.drain(..) {
                        d.run_l_handle(&m, &mut tx);
                    }
                }
                d.run_m(&mut tx);
                if at == 1 {
                    for m in inbox.drain(..) {
                        d.run_l_handle(&m, &mut tx);
                    }
                }
                // H's chore: due now, but H may be late by a few ticks
                // (it runs whole, later, in order).
                chores_owed.push((d.next_chore(), now));
                if !rng.chance(30) {
                    for (c, t) in chores_owed.drain(..) {
                        let _ = t;
                        d.run_h(c, now, &mut tx);
                    }
                }
                if at == 2 {
                    for m in inbox.drain(..) {
                        d.run_l_handle(&m, &mut tx);
                    }
                }
                // L's transmit work: delayed, sometimes starved long.
                // A starved stretch starts only after L ran since the
                // last one (stretches do not chain).
                if starve > 0 && last_work >= starved_until && rng.chance(1) {
                    starved_until = now + (rng.next() % u64::from(starve)) as u32;
                }
                if now >= starved_until && rng.chance(40) {
                    max_gap = max_gap.max(now - last_work);
                    last_work = now;
                    while d.run_l_work(&mut tx, 1) {}
                }
            }
        }
        for i in 0..2 {
            max_queue = max_queue.max(d.shared().seg_len(i));
        }
        seen.take(&mut tx.msgs);
        if sent == SEGS
            && seen.completed == SEGS
            && d.shared().motor_status(0) & shared::ACTIVE == 0
        {
            break;
        }
    }
    let end_tick = d.hal().now;
    // Quiet: every core takes everything in, L sends what is left.
    d.run_settle(&mut tx);
    while d.run_l_work(&mut tx, 1) {}
    seen.take(&mut tx.msgs);
    assert!(d.fault().is_none(), "{w:?}: fault {:?}", d.fault());
    assert_eq!(d.counters().tx_dropped, 0, "{w:?}: a message was dropped");
    RunResult {
        steps: d.hal().steps[0],
        seen,
        max_queue,
        max_gap,
        end_tick,
    }
}

fn last_credit(c: &[Credit]) -> BTreeMap<u8, (u16, u8)> {
    c.iter().map(|c| (c.motor, (c.free, c.completed))).collect()
}

fn consecutive(seqs: &[u8]) -> bool {
    seqs.windows(2).all(|w| w[1] == w[0].wrapping_add(1))
}

#[test]
fn random_schedules_end_where_the_firmware_order_ends() {
    let base = run(LinkWork::Firmware);
    assert_eq!(base.steps, i64::from(SEGS - 1) * i64::from(SEG_TICKS / 10));
    assert_eq!(base.seen.rejected, 0);
    assert!(consecutive(&base.seen.topic_seqs));
    let seeds = if cfg!(miri) { 1 } else { 64 };
    for seed in 0..seeds {
        // Starved stretches stay below the Credit slack: a Credit is due
        // with half the queue (2 x SEG_TICKS) still to run, so a link
        // task late by less than that never starves the stream. Longer
        // starvation is an underrun fault, never a silent loss
        // (`starvation_past_the_slack_is_a_counted_underrun`).
        for starve in [0, 250] {
            let w = LinkWork::Random { seed, starve };
            let r = run(w);
            assert!(r.max_gap < 2 * SEG_TICKS - 50, "{w:?}: gap {}", r.max_gap);
            // Bit-exact end position, nothing rejected, no fault, nothing
            // dropped (asserted in `run`), the queue never above depth.
            assert_eq!(r.steps, base.steps, "{w:?}");
            assert_eq!(r.seen.rejected, 0, "{w:?}");
            assert!(r.seen.faults.is_empty(), "{w:?}: {:?}", r.seen.faults);
            assert!(r.max_queue <= usize::from(Q), "{w:?}");
            // The last Credit reports the end state as in firmware order.
            assert_eq!(
                last_credit(&r.seen.credits),
                last_credit(&base.seen.credits),
                "{w:?}"
            );
            // One device-wide topic counter, gap-free in wire order, as
            // on `main` (every serialisation happens in one context at a
            // time, in outbox order).
            assert!(
                consecutive(&r.seen.topic_seqs),
                "{w:?}: {:?}",
                r.seen.topic_seqs
            );
            // Starved link work delays the end by at most the starvation
            // (Credits wait; the queue holds 4 x 200 ticks).
            assert!(
                r.end_tick <= base.end_tick + starve + 400,
                "{w:?}: ended at {} vs {}",
                r.end_tick,
                base.end_tick
            );
        }
    }
}

/// TX full while L's work pops H's messages: a Credit that could not be
/// sent is owed again and goes out exactly once when TX has room.
#[test]
fn tx_full_during_link_work_owes_the_credit_once() {
    let mut d = dev();
    let mut tx = Tx::default();
    for s in 0..4u8 {
        d.run_l_handle(&encode_seg_of(s, 4), &mut tx);
    }
    tx.msgs.clear();
    let mut seen = Seen::default();
    let mut full_popped = 0;
    while d.hal().now < START + 4 * SEG_TICKS + 200 {
        d.hal_mut().now += 1;
        let now = d.hal().now;
        d.run_m(&mut tx);
        let c = d.next_chore();
        d.run_h(c, now, &mut tx);
        // TX is full for the first half: every pop fails.
        tx.full = now < START + 2 * SEG_TICKS;
        let before = tx.refused;
        while d.run_l_work(&mut tx, 1) {}
        full_popped += tx.refused - before;
        seen.take(&mut tx.msgs);
    }
    tx.full = false;
    d.run_settle(&mut tx);
    while d.run_l_work(&mut tx, 1) {}
    seen.take(&mut tx.msgs);
    assert!(full_popped > 0, "the full TX was never hit");
    // Every Credit that went out differs from the one before (owed ones
    // are sent once, not once per failed try).
    for w in seen.credits.windows(2) {
        assert_ne!((w[0].free, w[0].completed), (w[1].free, w[1].completed));
    }
    let last = seen.credits.last().expect("a Credit after TX recovered");
    assert_eq!((last.free, last.completed), (u16::from(Q), 4));
    assert!(d.fault().is_none());
}

/// A halt lands between L's segment push and M taking it in: the pushed
/// segment is dropped (stale epoch), the motor never moves, the next
/// stream starts clean.
#[test]
fn stop_between_push_and_intake_drops_the_segment() {
    let mut d = dev();
    let mut tx = Tx::default();
    d.run_l_handle(&encode_seg(0), &mut tx);
    let mut b = [0u8; 32];
    let n = encode(&mut b, HaltEp::REQ_ID, 9, &Halt).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    // Another segment after the halt request, before M ran (L has not
    // seen the new epoch yet).
    d.run_l_handle(&encode_seg(1), &mut tx);
    for _ in 0..(START + 4 * SEG_TICKS) {
        d.hal_mut().now += 1;
        let now = d.hal().now;
        d.run_m(&mut tx);
        let c = d.next_chore();
        d.run_h(c, now, &mut tx);
        while d.run_l_work(&mut tx, 1) {}
    }
    assert_eq!(d.hal().steps[0], 0, "a segment from before the halt ran");
    assert_eq!(d.shared().seg_len(0), 0);
    // The next stream works (L resynchronised on the epoch).
    let mut o = Out::default();
    let t = d.hal().now + 50;
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(t), 10, ONE));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 10, 0));
    {
        let a = o.acks();
        assert!(a.iter().all(Result::is_ok), "{a:?}");
    }
    for _ in 0..400 {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    assert_eq!(d.hal().steps[0], 10);
}

/// A halt races a refill: the stream runs, L takes a refill while M has
/// not yet taken the halt in; the refill never runs and the position is
/// the one at the halt.
#[test]
fn stop_epoch_racing_a_refill() {
    let mut d = dev();
    let mut tx = Tx::default();
    for s in 0..3u8 {
        d.run_l_handle(&encode_seg(s), &mut tx);
    }
    let tick = |d: &mut Dev, tx: &mut Tx| {
        d.hal_mut().now += 1;
        let now = d.hal().now;
        d.run_m(tx);
        let c = d.next_chore();
        d.run_h(c, now, tx);
    };
    while d.hal().now < START + SEG_TICKS + 55 {
        tick(&mut d, &mut tx);
    }
    let at_halt = d.hal().steps[0];
    let mut b = [0u8; 32];
    let n = encode(&mut b, HaltEp::REQ_ID, 9, &Halt).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    d.run_l_handle(&encode_seg(3), &mut tx);
    for _ in 0..2000 {
        tick(&mut d, &mut tx);
    }
    while d.run_l_work(&mut tx, 1) {}
    // M runs no further sample after taking the halt in on its next tick.
    assert!(
        d.hal().steps[0] <= at_halt + 1,
        "{} vs {}",
        d.hal().steps[0],
        at_halt
    );
    assert_eq!(d.shared().seg_len(0), 0);
    assert_eq!(d.shared().motor_status(0) & shared::ACTIVE, 0);
}

/// Ring edges through enqueue: exactly `Q` segments fit with M not
/// running, the next is refused with `QueueFull` (back-pressure, never a
/// silent drop); M then drains the ring to empty at the stream end without
/// a fault.
#[test]
fn ring_full_and_empty_edges() {
    let mut d = dev();
    let mut o = Out::default();
    for s in 0..4u8 {
        enq(
            &mut d,
            &mut o,
            &seg(s, StreamMark::Start(START).then_mid(s), 5, ONE),
        );
    }
    {
        let a = o.acks();
        assert!(a.iter().all(Result::is_ok), "{a:?}");
    }
    enq(&mut d, &mut o, &seg(4, StreamMark::End, 5, 0));
    let a = o.acks();
    assert!(matches!(a[..], [Err(EnqueueError::QueueFull)]), "{a:?}");
    for _ in 0..(START + 50 * 3 + 20) {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    enq(&mut d, &mut o, &seg(4, StreamMark::End, 5, 0));
    {
        let a = o.acks();
        assert!(a.iter().all(Result::is_ok), "{a:?}");
    }
    for _ in 0..400 {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    assert_eq!(d.hal().steps[0], 20);
    assert_eq!(d.shared().seg_len(0), 0);
    assert!(d.fault().is_none());
}

impl StreamMark {
    fn then_mid(self, s: u8) -> StreamMark {
        if s == 0 { self } else { StreamMark::Mid }
    }
}

/// An entry point that does not settle itself (`halt`) is still taken in
/// by every core on the next tick (`Shared::unsettled`): the halted
/// motor's stop Credit goes out.
#[test]
fn an_unsettled_entry_point_is_taken_in_next_tick() {
    let mut d = dev();
    let mut o = Out::default();
    for s in 0..3u8 {
        enq(
            &mut d,
            &mut o,
            &seg(s, StreamMark::Start(START).then_mid(s), 20, ONE),
        );
    }
    let _ = o.acks();
    while d.hal().now < START + 250 {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    let _ = o.take::<Credit>(CreditTopic::TOPIC_ID);
    d.halt();
    for _ in 0..16 {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    let c = o.take::<Credit>(CreditTopic::TOPIC_ID);
    assert_eq!(c.last().map(|c| c.free), Some(u16::from(Q)), "{c:?}");
}

// ------------------------------------------------------------ safety rows
//
// `docs/firmware-contexts-proposal.md` section 4, one test per row that
// fw-core can show (the others are board code: guards, beats, panic).

fn tick_cores(d: &mut Dev, tx: &mut Tx, h: bool) -> Tick {
    d.hal_mut().now += 1;
    let now = d.run_m(tx);
    let c = d.next_chore();
    if h {
        d.run_h(c, now, tx);
    }
    while d.run_l_work(tx, 1) {}
    now
}

/// Row "thermal fault (H) stops motors": H raises a StopMotion fault while
/// M is mid-stream; M emits no further sample from its next run on.
#[test]
fn row_h_fault_mid_stream_stops_m_on_its_next_tick() {
    let mut d = dev();
    let mut tx = Tx::default();
    for s in 0..4 {
        d.run_l_handle(&encode_seg_of(s, 4), &mut tx);
    }
    while d.hal().now < START + SEG_TICKS + 37 {
        tick_cores(&mut d, &mut tx, true);
    }
    let before = d.hal().steps[0];
    assert!(before > 0);
    {
        let mut hp = d.sh.house();
        d.h.raise(
            &mut d.hal,
            &mut hp,
            Fault {
                source: FaultSource::Heater(0),
                code: FaultCode::OverTemp,
                severity: Severity::StopMotion,
                tick: 0,
                detail: 0,
            },
        );
    }
    // M's next run, H not run again: nothing more is emitted.
    for _ in 0..(4 * SEG_TICKS) {
        tick_cores(&mut d, &mut tx, false);
    }
    assert_eq!(d.hal().steps[0], before);
    assert_eq!(d.shared().seg_len(0), 0);
    assert_eq!(d.shared().motor_status(0) & shared::ACTIVE, 0);
}

/// Row "host loss": motors halt within timeout + 400 us + (H lateness +
/// 1) motion periods, with H late by up to 3 periods at random.
#[test]
#[cfg_attr(miri, ignore = "5 s of ticks: too slow under Miri")]
fn row_host_loss_halts_within_the_bound() {
    const P: Tick = 10; // `tests::dev`: 1 MHz, 10-tick motion period
    let mut d = dev();
    let mut tx = Tx::default();
    let mut b = [0u8; 32];
    let n = encode(&mut b, Position::REQ_ID, 1, &GetPosition { motor: 0 }).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    let t0 = d.hal().now;
    let timeout = HOST_TIMEOUT_DEFAULT_MS * 1000;
    let mut rng = Rng(7);
    let mut late = 0u32;
    let mut owed = Vec::new();
    let halted = loop {
        d.hal_mut().now += P;
        let now = d.run_m(&mut tx);
        owed.push(d.next_chore());
        if late == 0 {
            for c in owed.drain(..) {
                d.run_h(c, now, &mut tx);
            }
            late = (rng.next() % 4) as u32;
        } else {
            late -= 1;
        }
        while d.run_l_work(&mut tx, 1) {}
        if !d.motor_enabled(0) {
            break now;
        }
        assert!(now - t0 < timeout + 10_000, "never halted");
    };
    let after = halted - t0 - timeout;
    assert!(
        after <= 400 + 4 * P + P,
        "halted {after} us after the timeout"
    );
}

/// Row "guard trip": after a tick overrun L refuses what was refused
/// (a stream start), M emits nothing, H keeps everything off.
#[test]
fn row_guard_trip_refuses_and_stays_safe() {
    let mut d = dev();
    let mut tx = Tx::default();
    d.tick_overrun(123);
    assert!(d.locked_out());
    let mut seen = Seen::default();
    d.run_l_handle(&encode_seg_of(0, 2), &mut tx);
    d.run_l_handle(&encode_seg_of(1, 2), &mut tx);
    seen.take(&mut tx.msgs);
    assert_eq!(seen.rejected, 2);
    for _ in 0..500 {
        tick_cores(&mut d, &mut tx, true);
    }
    assert_eq!(d.hal().steps[0], 0);
    assert!(d.clear_fault().is_none(), "a tick overrun is not clearable");
}

/// Bounded drain: M applies at most `CMDS_PER_TICK` of L's commands per
/// tick (the rest stay its news, nothing lost); past the command ring L
/// answers with an error (back-pressure), never a silent drop.
#[test]
fn bounded_drain_and_command_ring_back_pressure() {
    let mut d = dev();
    let mut tx = Tx::default();
    let total = shared::MOTION_CMDS + 4;
    for i in 0..total {
        let mut b = [0u8; 32];
        let n = encode(&mut b, Position::REQ_ID, i as u8, &GetPosition { motor: 0 }).unwrap();
        d.run_l_handle(&b[..n], &mut tx);
    }
    assert_eq!(tx.msgs.len(), 4, "the overflow is answered at once");
    let mut ticks = 0;
    while tx.msgs.len() < total {
        tick_cores(&mut d, &mut tx, false);
        ticks += 1;
        assert!(tx.msgs.len() <= 4 + ticks * crate::motion::CMDS_PER_TICK);
        assert!(ticks < 100);
    }
    assert_eq!(ticks, shared::MOTION_CMDS / crate::motion::CMDS_PER_TICK);
    for _ in 0..10 {
        tick_cores(&mut d, &mut tx, true);
    }
    assert_eq!(tx.msgs.len(), total, "each answered once");
}

/// What one `ClearFault` request put on the wire, in order: `true` for
/// a fault record (checked to be `f`), `false` for the ack (checked to
/// clear nothing).
fn clear_fault_wire(msgs: &mut Vec<Vec<u8>>, f: &Fault) -> Vec<bool> {
    let mut order = Vec::new();
    for m in msgs.drain(..) {
        let (h, b) = split(&m).unwrap();
        if key_matches(&h.key, FaultTopic::TOPIC_ID) {
            let g: Fault = decode(b).unwrap();
            assert_eq!((g.code, g.detail), (f.code, f.detail));
            order.push(true);
        } else if key_matches(&h.key, ClearFaultEp::RESP_ID) {
            let a: ClearFaultAck = decode(b).unwrap();
            assert_eq!(a.cleared, None, "a lock-out is never cleared");
            order.push(false);
        } else if !key_matches(&h.key, ThermalTopic::TOPIC_ID)
            && !key_matches(&h.key, CreditTopic::TOPIC_ID)
        {
            panic!("unexpected message {:?}", h.key);
        }
    }
    order
}

/// Boot lock-out re-send (ksk-naox) under interleaving: M latches the
/// lock-out in its own run (no settle), `ClearFault` requests arrive
/// between M and H runs and between L's transmit work, in random orders.
/// Each request puts the fault on the wire exactly once, ahead of its
/// ack (the very first one also carries M's original record, which L
/// had not collected yet); L's transmit work in between sends no fault;
/// the device stays locked out and motion stays refused.
#[test]
fn lock_out_resend_on_clear_fault_under_interleaving() {
    let seeds: u64 = if cfg!(miri) { 1 } else { 16 };
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut d = dev();
        let mut tx = Tx::default();
        let f = Fault {
            source: FaultSource::System,
            code: FaultCode::BootCheck,
            severity: Severity::Shutdown,
            tick: 0,
            detail: kiseki_proto::boot_check::detail(kiseki_proto::boot_check::HSE_START, 7),
        };
        tick_cores(&mut d, &mut tx, true);
        tx.msgs.clear();
        {
            let mut mp = d.sh.motion();
            d.m.lock_out(&mut d.hal, &mut mp, f);
        }
        let mut b = [0u8; 16];
        let mut req = |s: u8| {
            let n = encode(&mut b, ClearFaultEp::REQ_ID, s, &()).unwrap();
            b[..n].to_vec()
        };
        // First request before L took M's record in: the original and
        // the re-send, then the ack.
        d.run_l_handle(&req(0), &mut tx);
        assert_eq!(clear_fault_wire(&mut tx.msgs, &f), [true, true, false]);
        for s in 1..=32u8 {
            d.hal_mut().now += 1;
            let now = d.run_m(&mut tx);
            assert!(
                clear_fault_wire(&mut tx.msgs, &f).is_empty(),
                "M sends no fault"
            );
            let early = rng.chance(50);
            if early {
                d.run_l_handle(&req(s), &mut tx);
                assert_eq!(clear_fault_wire(&mut tx.msgs, &f), [true, false]);
            }
            let c = d.next_chore();
            if rng.chance(70) {
                d.run_h(c, now, &mut tx);
            }
            if !early {
                d.run_l_handle(&req(s), &mut tx);
                assert_eq!(clear_fault_wire(&mut tx.msgs, &f), [true, false]);
            }
            if rng.chance(50) {
                while d.run_l_work(&mut tx, 1) {}
                assert!(
                    clear_fault_wire(&mut tx.msgs, &f).is_empty(),
                    "no extra copy"
                );
            }
            assert!(d.locked_out());
        }
        d.run_l_handle(&encode_seg_of(0, 2), &mut tx);
        d.run_l_handle(&encode_seg_of(1, 2), &mut tx);
        let mut seen = Seen::default();
        seen.take(&mut tx.msgs);
        assert_eq!(seen.rejected, 2, "seed {seed}: motion stays refused");
        assert_eq!(d.fault().map(|g| g.code), Some(FaultCode::BootCheck));
        assert_eq!(d.counters().tx_dropped, 0);
    }
}

/// L latches the newest lock-out record whatever M queued around it
/// before L ran: an ordinary M fault ahead of it, an earlier lock-out,
/// a fault after it. The `ClearFault` re-send names that one.
#[test]
fn lock_out_record_is_found_among_queued_m_faults() {
    let mk = |code, severity, detail| Fault {
        source: FaultSource::System,
        code,
        severity,
        tick: 0,
        detail,
    };
    let before = mk(FaultCode::MotionStalled, Severity::StopMotion, 1);
    let first = mk(FaultCode::InterruptPriority, Severity::Shutdown, 2);
    let last = mk(FaultCode::BootCheck, Severity::Shutdown, 3);
    let after = mk(FaultCode::MotionStalled, Severity::StopMotion, 4);
    let mut d = dev();
    let mut tx = Tx::default();
    {
        let mut mp = d.sh.motion();
        d.m.raise(&mut d.hal, &mut mp, before);
        d.m.lock_out(&mut d.hal, &mut mp, first);
        d.m.lock_out(&mut d.hal, &mut mp, last);
        d.m.raise(&mut d.hal, &mut mp, after);
    }
    while d.run_l_work(&mut tx, 1) {}
    tx.msgs.clear();
    assert_eq!(d.fault(), Some(last));
    let mut b = [0u8; 16];
    let n = encode(&mut b, ClearFaultEp::REQ_ID, 1, &()).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    assert_eq!(clear_fault_wire(&mut tx.msgs, &last), [true, false]);
    assert_eq!(d.counters().tx_dropped, 0);
}

fn acks_of(tx: &mut Tx) -> Vec<EnqueueResult> {
    let mut o = Out::default();
    o.0 = core::mem::take(&mut tx.msgs);
    o.acks()
}

/// Review finding 1: M mid-stop (odd epoch) for longer than L's sync
/// tries. The enqueue is refused as retryable (`QueueFull`), nothing is
/// pushed or acknowledged; once the stop settles the retry is accepted.
#[test]
fn sync_epoch_mid_stop_refuses_retryably_and_pushes_nothing() {
    let mut d = dev();
    let mut tx = Tx::default();
    // A real stop first (M's epoch 2).
    let mut b = [0u8; 32];
    let n = encode(&mut b, HaltEp::REQ_ID, 9, &Halt).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    d.run_m(&mut tx);
    let e = d.shared().epoch_for_test(0);
    assert_eq!(e, 2);
    // The next stop, not finished writing (L sees an odd epoch throughout).
    d.shared().test_set_epoch(0, e + 1);
    let _ = acks_of(&mut tx);
    d.run_l_handle(&encode_seg_of(0, 2), &mut tx);
    let a = acks_of(&mut tx);
    assert!(matches!(a[..], [Err(EnqueueError::QueueFull)]), "{a:?}");
    assert_eq!(d.shared().seg_len(0), 0, "a segment was pushed");
    // The stop settles (here: back to M's epoch): the retry is accepted.
    d.shared().test_set_epoch(0, e);
    d.run_l_handle(&encode_seg_of(0, 2), &mut tx);
    let a = acks_of(&mut tx);
    assert!(matches!(a[..], [Ok(_)]), "{a:?}");
    assert_eq!(d.shared().seg_len(0), 1);
}

/// Review finding 2: an entry L pushed across a stop (old epoch, after
/// M's discard) while the motor is idle. M drops it on its next intake,
/// so the ring length, the Credits and the next stream start are right.
#[test]
fn stale_entry_pushed_across_a_stop_is_dropped_on_intake_while_idle() {
    let mut d = dev();
    let mut tx = Tx::default();
    let mut seen = Seen::default();
    // Running stream, then a halt taken in by M.
    for s in 0..3u8 {
        d.run_l_handle(&encode_seg(s), &mut tx);
    }
    let step = |d: &mut Dev, tx: &mut Tx| {
        d.hal_mut().now += 1;
        let now = d.hal().now;
        d.run_m(tx);
        let c = d.next_chore();
        d.run_h(c, now, tx);
        while d.run_l_work(tx, 1) {}
    };
    while d.hal().now < START + 50 {
        step(&mut d, &mut tx);
    }
    let mut b = [0u8; 32];
    let n = encode(&mut b, HaltEp::REQ_ID, 9, &Halt).unwrap();
    d.run_l_handle(&b[..n], &mut tx);
    step(&mut d, &mut tx);
    assert_eq!(d.shared().motor_status(0) & shared::ACTIVE, 0);
    assert_eq!(d.shared().seg_len(0), 0);
    // L's push that lost the race: stamped with the epoch before the stop.
    let old = d.shared().epoch_for_test(0).wrapping_sub(2);
    assert!(d.sh.link().push_seg(
        0,
        Queued {
            epoch: old,
            seq: 3,
            ..Queued::default()
        }
    ));
    assert_eq!(d.shared().seg_len(0), 1);
    for _ in 0..20 {
        step(&mut d, &mut tx);
    }
    seen.take(&mut tx.msgs);
    assert_eq!(d.shared().seg_len(0), 0, "stale entry left in the ring");
    let last = seen.credits.last().expect("the stop Credit");
    assert_eq!(last.free, u16::from(Q));
    // The next stream start is accepted and runs.
    let mut o = Out::default();
    let t = d.hal().now + 50;
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(t), 10, ONE));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 10, 0));
    let a = o.acks();
    assert!(a.iter().all(Result::is_ok), "{a:?}");
    let before = d.hal().steps[0];
    for _ in 0..400 {
        d.hal_mut().now += 1;
        d.tick(&mut o);
    }
    assert_eq!(d.hal().steps[0] - before, 10);
}

/// Review finding 3: four segments queued up front, L's transmit work
/// starved for the whole stream (every completion and Credit slot) while
/// M and H run. H hands no second Credit while one is unsent and drops
/// one owed only for kicks the sent Credit covered: no more Credits than
/// in firmware order (L working every tick), none repeated.
#[test]
fn starved_link_work_sends_no_more_credits_than_firmware_order() {
    let credits = |starved: bool| {
        let mut d = dev();
        let mut tx = Tx::default();
        let mut seen = Seen::default();
        for s in 0..4u8 {
            d.run_l_handle(&encode_seg_of(s, 4), &mut tx);
        }
        tx.msgs.clear();
        let end = START + 4 * SEG_TICKS + 100;
        while d.hal().now < end {
            d.hal_mut().now += 1;
            let now = d.hal().now;
            d.run_m(&mut tx);
            let c = d.next_chore();
            d.run_h(c, now, &mut tx);
            if !starved {
                while d.run_l_work(&mut tx, 1) {}
            }
        }
        while d.run_l_work(&mut tx, 1) {}
        // Quiet: H takes in what L did, hands what is still owed.
        for _ in 0..64 {
            d.hal_mut().now += 1;
            let now = d.hal().now;
            d.run_m(&mut tx);
            let c = d.next_chore();
            d.run_h(c, now, &mut tx);
            while d.run_l_work(&mut tx, 1) {}
        }
        seen.take(&mut tx.msgs);
        assert!(d.fault().is_none());
        seen.credits
    };
    let base = credits(false);
    let starved = credits(true);
    assert!(!base.is_empty());
    assert!(
        starved.len() <= base.len(),
        "starved {starved:?} vs firmware order {base:?}"
    );
    for c in starved.windows(2) {
        assert_ne!((c[0].free, c[0].completed), (c[1].free, c[1].completed));
    }
    let last = starved.last().expect("the final Credit");
    assert_eq!((last.free, last.completed), (u16::from(Q), 4));
}

/// The step-3 shape, two real threads (run under Miri): the segment
/// rings split once (`Shared::split_ends`), L enqueues with epoch sync,
/// push, fence, recheck; M stops (publish, fence, discard) and pops,
/// dropping stale entries. No segment L acknowledged is ever dropped as
/// stale; every entry is popped, discarded or stale exactly once.
#[test]
// Real threads on purpose (a device-side memory-ordering test, not host
// code): virtual time cannot interleave inside an operation.
#[allow(clippy::disallowed_methods)]
fn ctx_two_threads_never_acknowledge_a_dropped_segment() {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    let mut sh: Shared<1, 4> = Shared::new();
    let (mut m, mut l) = sh.split_ends();
    let n: u32 = if cfg!(miri) { 200 } else { 20_000 };
    let done = AtomicBool::new(false);
    let acked_n = AtomicU32::new(0);
    std::thread::scope(|s| {
        let done = &done;
        let acked_n = &acked_n;
        let lt = s.spawn(move || {
            let mut acked = Vec::new();
            let mut id = 0u32;
            // Capped: a stuck ring fails with its name instead of spinning.
            let mut full = 0u64;
            while id < n {
                let q = Queued {
                    start_at: id,
                    is_start: true,
                    ..Queued::default()
                };
                match l.enqueue(0, q) {
                    Some(true) => {
                        acked.push(id);
                        id += 1;
                    }
                    // Refused (raced a stop) or full: a new id, retried.
                    Some(false) => {
                        id += 1;
                        std::thread::yield_now();
                    }
                    None => {
                        full += 1;
                        assert!(full < 1000 * u64::from(n), "L stuck: ring never drained");
                        std::thread::yield_now();
                    }
                }
            }
            acked_n.store(acked.len() as u32, Ordering::Relaxed);
            done.store(true, Ordering::Release);
            acked
        });
        let mut stale = Vec::new();
        let mut epoch = 0u32;
        let mut polls = 0u64;
        loop {
            let finished = done.load(Ordering::Acquire);
            polls += 1;
            assert!(polls < 1000 * u64::from(n), "M stuck: L never finished");
            if polls.is_multiple_of(13) {
                epoch = m.stop(0);
            }
            match m.pop(0) {
                Some(q) if q.epoch != epoch => stale.push(q.start().unwrap_or(0)),
                Some(_) => {}
                None if finished => break,
                None => std::thread::yield_now(),
            }
        }
        let acked = lt.join().unwrap();
        for id in &stale {
            assert!(
                acked.binary_search(id).is_err(),
                "acknowledged segment {id} dropped as stale"
            );
        }
        assert!(acked_n.load(Ordering::Relaxed) > 0);
    });
}
