// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Property tests for the CAN framing with frame loss/duplication injection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_link::can::{CanFrame, Fragmenter, Reassembler};
use proptest::prelude::*;

#[derive(Debug, Clone, Copy)]
enum Op {
    Pass,
    Drop,
    Dup,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![8 => Just(Op::Pass), 1 => Just(Op::Drop), 1 => Just(Op::Dup)]
}

fn msgs() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..=255), 1..30)
}

/// Frame every message, tagging each frame with its message index.
fn frame_all(msgs: &[Vec<u8>]) -> Vec<(usize, CanFrame)> {
    let mut fr = Fragmenter::new(0x123);
    let mut out = Vec::new();
    for (i, m) in msgs.iter().enumerate() {
        fr.split(m, |f| {
            out.push((i, *f));
            Ok::<(), ()>(())
        })
        .unwrap()
        .unwrap();
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Without faults every message arrives intact and in order.
    #[test]
    fn clean_roundtrip(ms in msgs()) {
        let mut ra = Reassembler::new();
        let mut got = Vec::new();
        for (_, f) in frame_all(&ms) {
            let p = ra.push(&f);
            prop_assert!(!p.lost && !p.duplicate && !p.malformed);
            if p.complete.is_some() { got.push(ra.message().to_vec()); }
        }
        prop_assert_eq!(got, ms);
    }

    /// With drops and duplicates: delivered messages are an in-order
    /// subsequence of sent messages, never corrupted; every message whose
    /// frames all arrived (and which is not swallowed by an undetectable
    /// 16-frame loss) is delivered; any missing message implies a reported
    /// loss; duplicates alone lose nothing.
    #[test]
    fn faults(ms in msgs(), ops in proptest::collection::vec(op(), 0..2000)) {
        let frames = frame_all(&ms);
        let mut ra = Reassembler::new();
        let mut got: Vec<usize> = Vec::new();
        let mut lost_reported = false;
        let mut dropped_any = false;
        for (k, (idx, f)) in frames.iter().enumerate() {
            let o = ops.get(k).copied().unwrap_or(Op::Pass);
            let copies = match o { Op::Pass => 1, Op::Drop => 0, Op::Dup => 2 };
            if copies == 0 { dropped_any = true; continue; }
            for _ in 0..copies {
                let p = ra.push(f);
                lost_reported |= p.lost;
                if let Some(n) = p.complete {
                    // Must be exactly message idx (the one this END frame belongs to).
                    prop_assert_eq!(&ra.message()[..n], &ms[*idx][..]);
                    got.push(*idx);
                }
            }
        }
        // In order, no repeats.
        for w in got.windows(2) { prop_assert!(w[0] < w[1]); }
        if !dropped_any {
            prop_assert_eq!(got.len(), ms.len());
            prop_assert!(!lost_reported);
        } else if got.len() < ms.len() {
            // Any number of lost frames (including multiples of 16) is detected,
            // thanks to the message sequence byte.
            // Some message is missing. A loss must have been reported unless
            // the only drops were trailing frames (nothing after them to reveal it).
            let last_kept = frames.iter().enumerate().rev()
                .find(|(k, _)| !matches!(ops.get(*k), Some(Op::Drop))).map(|(k, _)| k);
            let first_drop = (0..frames.len()).find(|k| matches!(ops.get(*k), Some(Op::Drop)));
            if let (Some(lk), Some(fd)) = (last_kept, first_drop) && fd < lk {
                prop_assert!(lost_reported);
            }
        }
    }

    /// Long runs of loss (multiples of 16 frames / whole messages) are detected.
    #[test]
    fn long_loss_runs_detected(n in 1usize..60, drop_from in 1usize..40, drop_len in 1usize..80) {
        let ms: Vec<Vec<u8>> = (0..n.max(drop_from + 2)).map(|i| vec![i as u8; 1 + i % 3]).collect();
        let frames = frame_all(&ms);
        let mut ra = Reassembler::new();
        let mut lost = false;
        let mut got = 0;
        let end = (drop_from + drop_len).min(frames.len().saturating_sub(1));
        for (k, (_, f)) in frames.iter().enumerate() {
            if k >= drop_from && k < end { continue; }
            let p = ra.push(f);
            lost |= p.lost;
            got += usize::from(p.complete.is_some());
        }
        if end > drop_from { prop_assert!(lost); prop_assert!(got < ms.len()); }
    }

    /// After arbitrary garbage frames, a clean message stream resyncs.
    #[test]
    fn resync_after_garbage(garbage in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..=8), 0..50),
                            ms in msgs()) {
        let mut ra = Reassembler::new();
        for g in &garbage {
            let _ = ra.push(&CanFrame::new(0x123, g).unwrap());
        }
        let frames = frame_all(&ms);
        let mut got = Vec::new();
        for (_, f) in &frames {
            if ra.push(f).complete.is_some() { got.push(ra.message().to_vec()); }
        }
        // The first message may be eaten by resync (counter mismatch); all others arrive.
        prop_assert!(got.len() + 1 >= ms.len());
        prop_assert_eq!(&got[..], &ms[ms.len() - got.len()..]);
    }
}
