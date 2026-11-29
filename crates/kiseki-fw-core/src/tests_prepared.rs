// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Segment work done before the device lock (`Device::handle_prepared`,
//! `SegmentWork`): every reply, refusal and output equals `Device::handle`.

extern crate std;

use crate::tests::{Dev, Out, dev};
use crate::{EnqueuePrep, SegmentWork};
use kiseki_motion_eval::{POSITION_LIMIT, Segment};
use kiseki_proto::*;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// How the prepared device gets its work.
#[derive(Clone, Copy)]
enum Mode {
    /// `EnqueuePrep::work`, as board code does.
    Normal,
    /// Work computed at a wrong tail: must be ignored.
    WrongTail,
    /// Work for the other motor's tail and segment: must be ignored.
    WrongMotor,
}

fn random_msg(r: &mut Lcg, now: Tick, seq: &mut [u8; 2], buf: &mut [u8; 256]) -> usize {
    let motor = r.below(2) as u8;
    let pick = r.below(20);
    if pick == 0 {
        return encode(buf, HaltEp::REQ_ID, 1, &Halt).unwrap();
    }
    if pick == 1 {
        return encode(buf, ClearFaultEp::REQ_ID, 1, &()).unwrap();
    }
    let duration = 1 + r.below(40) as u32;
    let big = r.below(8) == 0;
    let val = |r: &mut Lcg| {
        let v = r.below(1 << 20) as i64 - (1 << 19);
        if big { v << 40 } else { v }
    };
    let segment = WireSegment {
        duration,
        d1: val(r),
        d2: if r.below(2) == 0 { 0 } else { val(r) },
        d3: if r.below(3) == 0 { val(r) } else { 0 },
    };
    let s = &mut seq[usize::from(motor)];
    // Mostly in sequence, sometimes a gap.
    let q = if r.below(16) == 0 {
        s.wrapping_add(3)
    } else {
        *s
    };
    *s = q.wrapping_add(1);
    match r.below(6) {
        0 => {
            *s = 1;
            let start = StreamStart {
                motor,
                seq: 0,
                start: now.wrapping_add(r.below(30) as u32).wrapping_sub(5),
                end: r.below(4) == 0,
                segment,
            };
            encode(buf, StartStream::REQ_ID, 1, &start).unwrap()
        }
        1 => encode(
            buf,
            EnqueueEnd::REQ_ID,
            1,
            &EnqueueSegment {
                motor,
                seq: q,
                segment,
            },
        )
        .unwrap(),
        _ => encode(
            buf,
            Enqueue::REQ_ID,
            1,
            &EnqueueSegment {
                motor,
                seq: q,
                segment,
            },
        )
        .unwrap(),
    }
}

fn run(seed: u64, mode: Mode) -> (u32, usize) {
    let mut r = Lcg(seed);
    let (mut a, mut b): (Dev, Dev) = (dev(), dev());
    let (mut oa, mut ob) = (Out::default(), Out::default());
    let mut prep = EnqueuePrep::<2>::new();
    let mut seq = [0u8; 2];
    let mut buf = [0u8; 256];
    let mut sent = 0;
    for _ in 0..400 {
        let n = random_msg(&mut r, a.hal().now, &mut seq, &mut buf);
        let msg = &buf[..n];
        a.handle(msg, &mut oa);
        let w = prep.work(msg);
        let w = match (mode, w) {
            (Mode::Normal, w) => w,
            (Mode::WrongTail, Some(_)) => {
                let x = crate::link::segment_request(msg).unwrap();
                Some(SegmentWork::compute(x.0, 12345, x.1))
            }
            (Mode::WrongMotor, Some(_)) => {
                let x = crate::link::segment_request(msg).unwrap();
                let other = prep.work_at(x.0 ^ 1, x.1);
                other.or(Some(SegmentWork::compute(x.0 ^ 1, 0, x.1)))
            }
            (_, None) => None,
        };
        b.handle_prepared(msg, w, &mut prep, &mut ob);
        sent += 1;
        for _ in 0..r.below(25) {
            let t = a.hal().now.wrapping_add(1);
            a.hal_mut().now = t;
            b.hal_mut().now = t;
            a.tick(&mut oa);
            b.tick(&mut ob);
        }
        a.poll(&mut oa);
        b.poll(&mut ob);
        assert_eq!(oa.0, ob.0, "seed {seed}: outputs differ");
        assert_eq!(a.hal().steps, b.hal().steps, "seed {seed}");
        oa.0.clear();
        ob.0.clear();
    }
    (b.l.work_hits, sent)
}

#[test]
fn prepared_handling_equals_handle() {
    let mut hits = 0;
    for seed in 0..40 {
        hits += run(seed, Mode::Normal).0;
    }
    // The work is actually used (not only the inline fallback).
    assert!(hits > 1000, "work used {hits} times");
}

#[test]
fn mismatched_work_is_ignored() {
    for seed in 100..120 {
        assert_eq!(run(seed, Mode::WrongTail).0, 0);
        run(seed, Mode::WrongMotor);
    }
}

#[test]
fn work_is_pure() {
    let seg = Segment {
        duration: 10,
        d1: 7,
        d2: -3,
        d3: 1,
    };
    let w = SegmentWork::compute(0, 5, seg);
    let again = SegmentWork::compute(0, 5, seg);
    assert_eq!(std::format!("{w:?}"), std::format!("{again:?}"));
    // Out of range at the tail: the refusal is carried, not panicked.
    let w = SegmentWork::compute(0, POSITION_LIMIT, seg);
    assert!(std::format!("{w:?}").contains("Err"));
}
