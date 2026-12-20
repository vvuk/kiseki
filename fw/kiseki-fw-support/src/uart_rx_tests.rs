// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The receiver against a model DMA stream that behaves as RM0090 Rev 23
//! (10.3.8, 10.3.14, 10.3.17, 10.3.18) and the GD32F4xx manual Rev 2.8
//! (10.4.4, 10.4.8, 10.5.1) describe: circular NDTR reload, HTIF at half,
//! TCIF at the end and on a software EN clear, a re-enabled stream
//! starting again at its memory address, a transfer error clearing EN.
//! Its interrupt runs at a random later register access, but before the
//! stream sets another flag (the latency bound the receiver relies on).
//! Bytes arrive between any two register accesses.

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use super::*;
use core::cell::RefCell;
extern crate std;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

/// Seeds per randomised test (fewer under Miri, which runs them too).
const SEEDS: u64 = if cfg!(miri) { 3 } else { 40 };

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// A byte on the line and the line error it arrives with.
#[derive(Clone, Copy)]
struct Rx {
    b: u8,
    err: LineFlags,
}

struct Model {
    cap: u32,
    ring: Rc<[AtomicU8]>,
    en: bool,
    ndtr: u32,
    ptr: u32,
    ht: bool,
    tc: bool,
    te: bool,
    /// The interrupt's count (the firmware's `HALVES`).
    halves: u32,
    /// The USART's error flags; whether its status register was read
    /// since they were set.
    sr: LineFlags,
    sr_read: bool,
    /// RM0090 10.3.14: a software EN clear sets TCIF.
    stop_sets_tc: bool,
    /// Bytes the stream wrote in its current run, by count.
    log: Vec<u8>,
    /// Bytes on the line, not yet received.
    line: VecDeque<Rx>,
    /// Bytes lost to a disabled stream.
    dropped: u64,
    rng: Rng,
    /// Most bytes received between two register accesses.
    burst: u64,
    /// The interrupt runs at an access with probability 1 / `irq_odds`.
    irq_odds: u64,
    /// A pending HTIF or TCIF is cleared without being counted (another
    /// handler on the line acknowledging it) at an access with probability
    /// 1 / `lose_odds`; 0: never.
    lose_odds: u64,
    /// Flags so lost.
    lost_flags: u64,
}

impl Model {
    fn new(cap: u32, seed: u64) -> Self {
        Self {
            cap,
            ring: (0..cap).map(|_| AtomicU8::new(0)).collect(),
            en: false,
            ndtr: 0,
            ptr: 0,
            ht: false,
            tc: false,
            te: false,
            halves: 0,
            sr: LineFlags::default(),
            sr_read: false,
            stop_sets_tc: true,
            log: Vec::new(),
            line: VecDeque::new(),
            dropped: 0,
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            burst: 3,
            irq_odds: 3,
            lose_odds: 0,
            lost_flags: 0,
        }
    }

    fn irq(&mut self) {
        if self.ht {
            self.ht = false;
            self.halves = self.halves.wrapping_add(1);
        }
        if self.tc {
            self.tc = false;
            self.halves = self.halves.wrapping_add(1);
        }
        self.te = false;
    }

    /// Set HTIF or TCIF; a pending one is served first (latency bound).
    fn flag(&mut self, tc: bool) {
        if self.ht || self.tc {
            self.irq();
        }
        if tc {
            self.tc = true;
        } else {
            self.ht = true;
        }
    }

    /// One byte from the line through the USART to the stream.
    fn receive(&mut self) {
        let Some(rx) = self.line.pop_front() else {
            return;
        };
        if !self.en {
            self.dropped += 1;
            self.sr.overrun = true;
            self.sr_read = false;
            return;
        }
        // The DMA's data register read clears the flags if the status
        // register was read since they were set.
        if self.sr_read {
            self.sr = LineFlags::default();
        }
        if rx.err.any() {
            self.sr.framing |= rx.err.framing;
            self.sr.noise |= rx.err.noise;
            self.sr.overrun |= rx.err.overrun;
            self.sr_read = false;
        }
        self.ring[self.ptr as usize].store(rx.b, Ordering::Relaxed);
        self.log.push(rx.b);
        self.ptr += 1;
        self.ndtr -= 1;
        if self.ndtr == self.cap / 2 {
            self.flag(false);
        }
        if self.ndtr == 0 {
            self.flag(true);
            self.ndtr = self.cap;
            self.ptr = 0;
        }
    }

    /// A pending flag cleared uncounted.
    fn lose_flag(&mut self) {
        if self.ht || self.tc {
            self.ht = false;
            self.tc = false;
            self.lost_flags += 1;
        }
    }

    /// What happens between two register accesses.
    fn jitter(&mut self) {
        for _ in 0..self.rng.below(self.burst + 1) {
            self.receive();
        }
        if self.lose_odds != 0 && self.rng.below(self.lose_odds) == 0 {
            self.lose_flag();
        }
        if self.rng.below(self.irq_odds) == 0 {
            self.irq();
        }
    }

    /// `n` bytes arrive (at most what is on the line), the interrupt
    /// keeping up.
    fn arrive(&mut self, n: usize) {
        for _ in 0..n {
            self.receive();
        }
        self.irq();
    }

    /// A bus error: EN cleared by the hardware, TEIF set (no TCIF on the
    /// GD32: "stopped immediately without setting the FTFIFx").
    fn transfer_error(&mut self) {
        self.en = false;
        self.te = true;
    }

    fn send(&mut self, bytes: &[u8]) {
        self.line.extend(bytes.iter().map(|&b| Rx {
            b,
            err: LineFlags::default(),
        }));
    }

    fn send_err(&mut self, b: u8, err: LineFlags) {
        self.line.push_back(Rx { b, err });
    }

    /// RM0090 10.3.14 seen from software that only sets EN again (no
    /// flag clear, no NDTR or address write): the stream starts from its
    /// memory address with the NDTR it had.
    fn reenable_only(&mut self) {
        self.en = true;
        self.ptr = 0;
    }
}

struct Port<'a>(&'a RefCell<Model>);

impl RxPort for Port<'_> {
    fn remaining(&self) -> u32 {
        let mut m = self.0.borrow_mut();
        m.jitter();
        m.ndtr
    }
    fn halves(&self) -> u32 {
        let mut m = self.0.borrow_mut();
        m.jitter();
        m.halves
    }
    fn enabled(&self) -> bool {
        let mut m = self.0.borrow_mut();
        m.jitter();
        m.en
    }
    fn stop(&mut self) -> bool {
        let mut m = self.0.borrow_mut();
        m.jitter();
        if m.en {
            m.en = false;
            if m.stop_sets_tc {
                m.flag(true);
            }
        }
        true
    }
    fn start(&mut self) {
        let mut m = self.0.borrow_mut();
        m.jitter();
        assert!(!m.en, "programmed while enabled");
        // RM0090 10.3.17: every flag cleared before EN is set.
        m.ht = false;
        m.tc = false;
        m.te = false;
        m.halves = 0;
        m.ndtr = m.cap;
        m.ptr = 0;
        m.log.clear();
        m.en = true;
    }
    fn line_flags(&self) -> LineFlags {
        let mut m = self.0.borrow_mut();
        m.jitter();
        m.sr_read = true;
        m.sr
    }
}

/// A reader under test with what it delivered, checked as it goes: every
/// byte is the stream's next one in its run (no gap but at an overrun or
/// a restart, never a byte twice) and is the byte the stream wrote there.
struct Rig {
    m: RefCell<Model>,
    ring: Rc<[AtomicU8]>,
    r: RxRing,
    next: u32,
    bytes: u64,
    overruns: u32,
    restarts: u32,
    out: Vec<u8>,
    /// `out.len()` at each overrun or restart (the caller's decoder drops
    /// its partial frame there).
    marks: Vec<usize>,
}

impl Rig {
    fn new(cap: u32, seed: u64) -> Self {
        let m = Model::new(cap, seed);
        let ring = m.ring.clone();
        let mut rig = Self {
            m: RefCell::new(m),
            ring,
            r: RxRing::new(cap as usize),
            next: 0,
            bytes: 0,
            overruns: 0,
            restarts: 0,
            out: Vec::new(),
            marks: Vec::new(),
        };
        assert!(rig.r.begin(&mut Port(&rig.m)));
        rig
    }

    fn read(&mut self, max: usize) -> Read {
        let mut buf = std::vec![0u8; max];
        let rd = self.r.read(&mut Port(&self.m), &self.ring, &mut buf);
        let m = self.m.borrow();
        match rd.event {
            Event::None => {
                if rd.n > 0 {
                    assert_eq!(rd.start, self.next, "a gap or a byte twice: {rd:?}");
                }
                let s = rd.start as usize;
                assert_eq!(&buf[..rd.n], &m.log[s..s + rd.n], "not the bytes written");
                self.next = rd.start.wrapping_add(rd.n as u32);
                self.bytes += rd.n as u64;
                self.out.extend_from_slice(&buf[..rd.n]);
            }
            Event::Overrun { lost } => {
                assert_eq!(rd.start.wrapping_sub(self.next), lost, "{rd:?}");
                assert!(lost > 0);
                assert!(rd.start < m.log.len() as u32);
                self.next = rd.start;
                self.overruns += 1;
                self.marks.push(self.out.len());
            }
            Event::Restarted | Event::Resynced => {
                self.next = 0;
                self.restarts += 1;
                self.marks.push(self.out.len());
            }
            Event::Stuck => panic!("the model always stops"),
        }
        rd
    }

    /// Read until nothing is left (bounded).
    fn drain(&mut self) {
        for _ in 0..100_000 {
            let left = !self.m.borrow().line.is_empty();
            let rd = self.read(64);
            if rd.n == 0 && rd.event == Event::None && !left {
                return;
            }
        }
        panic!("did not drain");
    }
}

fn pattern(n: usize, salt: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(salt))
        .collect()
}

#[test]
fn write_count_from_ndtr_and_the_half_count() {
    // A port frozen at a given NDTR and count.
    struct Frozen(u32, u32);
    impl RxPort for Frozen {
        fn remaining(&self) -> u32 {
            self.0
        }
        fn halves(&self) -> u32 {
            self.1
        }
        fn enabled(&self) -> bool {
            true
        }
        fn stop(&mut self) -> bool {
            true
        }
        fn start(&mut self) {}
        fn line_flags(&self) -> LineFlags {
            LineFlags::default()
        }
    }
    let wc = |ndtr, h| write_count(&Frozen(ndtr, h), 8);
    assert_eq!(wc(8, 0), Some(0));
    assert_eq!(wc(5, 0), Some(3));
    // At half: counted or not yet, the same.
    assert_eq!(wc(4, 0), Some(4));
    assert_eq!(wc(4, 1), Some(4));
    // Wrapped, the TC not counted yet (count odd, NDTR in the first half).
    assert_eq!(wc(7, 1), Some(9));
    assert_eq!(wc(7, 2), Some(9));
    // NDTR read as 0 just before the reload.
    assert_eq!(wc(0, 1), Some(8));
    assert_eq!(wc(0, 0), Some(8));
    // Wrapping at 2^32 bytes.
    assert_eq!(wc(8, u32::MAX / 4 * 2 + 2), Some(0));
    // NDTR beyond the ring: no count.
    assert_eq!(wc(9, 0), None);
}

#[test]
fn every_byte_once_in_order_across_many_wraps() {
    for seed in 1..SEEDS {
        let mut rig = Rig::new(64, seed);
        rig.m.borrow_mut().burst = 2;
        let data = pattern(5_000, seed as u8);
        let mut sent = 0;
        while sent < data.len() {
            let k = (rig.m.borrow_mut().rng.below(40) + 1) as usize;
            let k = k.min(data.len() - sent);
            rig.m.borrow_mut().send(&data[sent..sent + k]);
            sent += k;
            let max = (rig.m.borrow_mut().rng.below(48) + 16) as usize;
            rig.read(max);
        }
        rig.drain();
        assert_eq!(rig.overruns, 0, "seed {seed}");
        assert_eq!(rig.out, data, "seed {seed}");
        assert_eq!(rig.m.borrow().dropped, 0);
    }
}

#[test]
fn an_overrun_skips_and_never_repeats() {
    for seed in 1..SEEDS {
        let mut rig = Rig::new(64, seed);
        let data = pattern(4_000, 7);
        let mut sent = 0;
        while sent < data.len() {
            // Bursts longer than the ring now and then, read rarely.
            let k = (rig.m.borrow_mut().rng.below(150) + 1) as usize;
            let k = k.min(data.len() - sent);
            rig.m.borrow_mut().send(&data[sent..sent + k]);
            sent += k;
            let k2 = rig.m.borrow().line.len();
            rig.m.borrow_mut().arrive(k2);
            rig.read(32);
        }
        rig.drain();
        assert!(rig.overruns > 0, "seed {seed}: the test never overran");
        // Whatever came out is the stream's bytes in order, with gaps
        // only at overruns (checked per read); and less than went in.
        assert!(rig.bytes < data.len() as u64);
        assert_eq!(rig.restarts, 0);
    }
}

#[test]
fn a_copy_overwritten_while_it_is_made_is_dropped() {
    // The DMA races the copy: bursts at every register access.
    for seed in 1..SEEDS {
        let mut rig = Rig::new(16, seed);
        rig.m.borrow_mut().burst = 12;
        rig.m.borrow_mut().send(&pattern(3_000, 3));
        for _ in 0..2_000 {
            rig.read(16);
        }
        rig.drain();
        assert!(rig.overruns > 0, "seed {seed}");
    }
}

#[test]
fn line_errors_stop_nothing_and_repeat_nothing() {
    let mut rig = Rig::new(256, 5);
    let a = pattern(100, 1);
    rig.m.borrow_mut().send(&a);
    let n = rig.m.borrow().line.len();
    rig.m.borrow_mut().arrive(n);
    rig.drain();
    // A framing error, a noise error, a break (0x00 with FE): the bytes
    // are taken as any other.
    let mut w = LineWatch::new();
    for err in [
        LineFlags {
            framing: true,
            ..LineFlags::default()
        },
        LineFlags {
            noise: true,
            ..LineFlags::default()
        },
    ] {
        rig.m.borrow_mut().send_err(0x55, err);
        rig.m.borrow_mut().arrive(1);
        let f = Port(&rig.m).line_flags();
        let new = w.observe(f, write_count(&Port(&rig.m), 256).unwrap());
        assert!(new.any());
        // Looked at again with no byte since: the same error.
        let f = Port(&rig.m).line_flags();
        assert!(!w.observe(f, write_count(&Port(&rig.m), 256).unwrap()).any());
    }
    rig.m.borrow_mut().send_err(
        0,
        LineFlags {
            framing: true,
            ..LineFlags::default()
        },
    );
    rig.m.borrow_mut().arrive(1);
    rig.drain();
    assert_eq!(rig.out.len(), 103);
    let b = pattern(70, 9);
    rig.m.borrow_mut().send(&b);
    rig.drain();
    assert_eq!(&rig.out[103..], &b[..]);
    assert_eq!((rig.overruns, rig.restarts), (0, 0));
    assert!(rig.m.borrow().en);
}

#[test]
fn a_transfer_error_mid_wrap_restarts_with_nothing_old() {
    for seed in 1..SEEDS {
        for stop_sets_tc in [true, false] {
            let mut rig = Rig::new(32, seed);
            rig.m.borrow_mut().burst = 1;
            rig.m.borrow_mut().stop_sets_tc = stop_sets_tc;
            let a = pattern(150, 2);
            rig.m.borrow_mut().send(&a);
            rig.drain();
            // 150 = 4 wraps + 22: the stream dies past its half, with
            // flags pending.
            rig.m.borrow_mut().send(&pattern(9, 4));
            rig.m.borrow_mut().arrive(9);
            rig.m.borrow_mut().transfer_error();
            rig.drain();
            assert_eq!(rig.restarts, 1, "seed {seed}");
            let before = rig.out.len();
            // Nothing new on the line: nothing delivered.
            for _ in 0..10 {
                assert_eq!(rig.read(64).n, 0);
            }
            let b = pattern(200, 77);
            rig.m.borrow_mut().send(&b);
            rig.drain();
            assert_eq!(
                &rig.out[before..],
                &b[..],
                "seed {seed} overruns {} restarts {}",
                rig.overruns,
                rig.restarts
            );
        }
    }
}

/// A restart of a running stream mid-wrap: the EN clear sets TCIF (RM0090
/// 10.3.14) with HTIF perhaps still pending, the interrupt may count it
/// before or after the restart; none of it counts in the new run.
#[test]
fn a_restart_of_a_running_stream_counts_nothing_old() {
    for seed in 1..SEEDS {
        let mut rig = Rig::new(32, seed);
        rig.m.borrow_mut().burst = 1;
        rig.m.borrow_mut().send(&pattern(100, 5));
        rig.drain();
        // Past the half of the fourth lap, its HTIF not served yet.
        rig.m.borrow_mut().send(&pattern(13, 6));
        for _ in 0..13 {
            rig.m.borrow_mut().receive();
        }
        assert!(rig.r.begin(&mut Port(&rig.m)));
        rig.next = 0;
        let before = rig.out.len();
        for _ in 0..10 {
            assert_eq!(rig.read(64).n, 0, "seed {seed}: old bytes");
        }
        let b = pattern(90, 8);
        rig.m.borrow_mut().send(&b);
        rig.drain();
        assert_eq!(
            &rig.out[before..],
            &b[..],
            "seed {seed} overruns {} restarts {}",
            rig.overruns,
            rig.restarts
        );
    }
}

/// A count that does not read consistently (the interrupt ran between
/// every pair of reads): the stream is restarted, never misread.
#[test]
fn an_inconsistent_count_restarts() {
    struct Racing {
        h: core::cell::Cell<u32>,
        started: u32,
    }
    impl RxPort for Racing {
        fn remaining(&self) -> u32 {
            8
        }
        fn halves(&self) -> u32 {
            self.h.set(self.h.get() + 1);
            self.h.get()
        }
        fn enabled(&self) -> bool {
            true
        }
        fn stop(&mut self) -> bool {
            true
        }
        fn start(&mut self) {
            self.started += 1;
        }
        fn line_flags(&self) -> LineFlags {
            LineFlags::default()
        }
    }
    let mut p = Racing {
        h: core::cell::Cell::new(0),
        started: 0,
    };
    let mut r = RxRing::new(8);
    let ring: Vec<AtomicU8> = (0..8).map(|_| AtomicU8::new(0)).collect();
    let rd = r.read(&mut p, &ring, &mut [0; 8]);
    assert_eq!(rd.event, Event::Restarted);
    assert_eq!(p.started, 1);
}

/// A stream whose EN does not read 0: nothing is programmed, tried again.
#[test]
fn a_stuck_stream_is_left_alone() {
    struct Stuck;
    impl RxPort for Stuck {
        fn remaining(&self) -> u32 {
            8
        }
        fn halves(&self) -> u32 {
            0
        }
        fn enabled(&self) -> bool {
            false
        }
        fn stop(&mut self) -> bool {
            false
        }
        fn start(&mut self) {
            panic!("programmed while enabled");
        }
        fn line_flags(&self) -> LineFlags {
            LineFlags::default()
        }
    }
    let mut r = RxRing::new(8);
    let ring: Vec<AtomicU8> = (0..8).map(|_| AtomicU8::new(0)).collect();
    assert!(!r.begin(&mut Stuck));
    assert_eq!(r.read(&mut Stuck, &ring, &mut [0; 8]).event, Event::Stuck);
}

/// The ring's length is a power of two within NDTR's range.
#[test]
fn ring_lengths() {
    assert_eq!(RxRing::new(8192).capacity(), 8192);
    assert_eq!(RxRing::new(3000).capacity(), 2048);
    assert_eq!(RxRing::new(1).capacity(), 4);
    assert_eq!(RxRing::new(1 << 20).capacity(), 1 << 16);
}

// ---------------------------------------------------------------- frames

/// Frames carrying a 32-bit id each, COBS-framed as the host sends them.
fn frames(ids: core::ops::Range<u32>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut f = [0u8; 64];
    for id in ids {
        let mut msg = [0u8; 12];
        msg[..4].copy_from_slice(&id.to_le_bytes());
        msg[4..].copy_from_slice(&[0, 1, 2, 0, 0xFF, 7, 0, 9]);
        let n = kiseki_link::cobs::encode(&msg, &mut f).unwrap();
        out.extend_from_slice(&f[..n]);
    }
    out
}

/// What reaches the device: the ids of the frames decoded, in order.
struct FrameRig {
    rig: Rig,
    dec: kiseki_link::cobs::Decoder<64>,
    ids: Vec<u32>,
}

impl FrameRig {
    fn new(cap: u32, seed: u64) -> Self {
        Self {
            rig: Rig::new(cap, seed),
            dec: kiseki_link::cobs::Decoder::new(32),
            ids: Vec::new(),
        }
    }
    /// Read everything and decode it as the firmware does: at an overrun
    /// or a restart the partial frame is dropped and the bytes up to the
    /// next delimiter skipped.
    fn pump(&mut self) {
        let start = self.rig.out.len();
        let marks = self.rig.marks.len();
        self.rig.drain();
        let new: Vec<u8> = self.rig.out[start..].to_vec();
        let cuts: Vec<usize> = self.rig.marks[marks..].to_vec();
        for (i, b) in new.into_iter().enumerate() {
            if cuts.contains(&(start + i)) {
                self.dec.skip_to_delimiter();
            }
            if let Some(Ok(m)) = self.dec.push(b) {
                self.ids
                    .push(u32::from_le_bytes(m[..4].try_into().unwrap()));
            }
        }
        // A cut after the last byte.
        if cuts.contains(&self.rig.out.len()) {
            self.dec.skip_to_delimiter();
        }
    }
}

/// The review's case (k904-uart-review.md, finding 1): 1300 bytes of
/// frames received and handled, then a line error with nothing new on the
/// line. The ring-buffered receiver this replaces stopped the stream on
/// the error (TCIF set by the EN clear, counted as a wrap), re-enabled it
/// without clearing or reprogramming, and delivered the whole ring again:
/// every frame a second time. Here the error stops nothing and nothing is
/// delivered twice; [`old_reader_replays_the_ring`] shows the same model
/// catching the old behaviour.
#[test]
fn the_reviewers_replay_case_delivers_nothing_twice() {
    let mut fr = FrameRig::new(2048, 11);
    let first = frames(0..1300 / 20);
    fr.rig.m.borrow_mut().send(&first);
    fr.pump();
    let handled = fr.ids.len();
    assert_eq!(handled, 65);
    fr.rig.m.borrow_mut().send_err(
        0x31,
        LineFlags {
            framing: true,
            ..LineFlags::default()
        },
    );
    fr.pump();
    assert_eq!(fr.ids.len(), handled, "a frame delivered again");
    fr.rig.m.borrow_mut().send(&frames(1000..1100));
    fr.pump();
    let want: Vec<u32> = (0..handled as u32).chain(1000..1100).collect();
    assert_eq!(fr.ids, want);
}

/// The old receiver's index logic (a completed-transfer count bumped by
/// every TCIF, the position from NDTR; on a line error the stream
/// stopped and only EN set again) against the same model: it replays the
/// ring. Kept so that the model is shown to catch what the new receiver
/// must not do.
#[test]
fn old_reader_replays_the_ring() {
    let m = RefCell::new(Model::new(2048, 3));
    Port(&m).start();
    let frames_in = frames(0..65);
    m.borrow_mut().send(&frames_in);
    let n = m.borrow().line.len();
    m.borrow_mut().arrive(n);
    // The old index: (completions, position) of the read and write sides.
    let cap = 2048usize;
    let mut completions = 0usize;
    let pos = |m: &Model| cap - m.ndtr as usize;
    let read_at = completions * cap + pos(&m.borrow());
    // The line error: EN cleared (TCIF, counted by the old handler as a
    // completed lap), then EN set again only.
    {
        let mut mm = m.borrow_mut();
        mm.en = false;
        completions += 1;
        mm.reenable_only();
    }
    let write_at = completions * cap + pos(&m.borrow());
    let replayed = write_at - read_at;
    assert_eq!(
        replayed, cap,
        "the old logic hands out the whole ring again"
    );
}

#[test]
fn frames_survive_overruns_and_restarts_without_repeats() {
    for seed in 1..SEEDS {
        let mut fr = FrameRig::new(256, seed);
        let mut id = 0u32;
        for round in 0..40 {
            let k = 1 + (fr.rig.m.borrow_mut().rng.below(30) as u32);
            fr.rig.m.borrow_mut().send(&frames(id..id + k));
            id += k;
            match round % 7 {
                // Everything arrives before the reader looks: overruns.
                3 => {
                    let n = fr.rig.m.borrow().line.len();
                    fr.rig.m.borrow_mut().arrive(n);
                }
                // The stream dies part-way.
                5 => {
                    let n = fr.rig.m.borrow().line.len() / 2;
                    fr.rig.m.borrow_mut().arrive(n);
                    fr.rig.m.borrow_mut().transfer_error();
                }
                _ => {}
            }
            fr.pump();
        }
        // Strictly increasing: no frame twice, none out of order.
        assert!(fr.ids.windows(2).all(|w| w[0] < w[1]), "seed {seed}");
        assert!(!fr.ids.is_empty());
    }
}

/// The delta review's case (k904-uart-review.md, D1): a TCIF cleared by
/// another handler without being counted leaves the half count one short;
/// a read inside the next flag-to-interrupt window then sees a write count
/// a whole ring behind the reader's. The receiver of `c4aeb8bc` took that
/// for an overrun and moved its read index back half a ring, delivering
/// bytes a second time; now the stream is restarted and nothing repeats.
#[test]
fn an_uncounted_flag_never_repeats_a_byte() {
    let mut rig = Rig::new(16, 1);
    {
        let mut m = rig.m.borrow_mut();
        m.burst = 0;
        m.irq_odds = u64::MAX;
    }
    // 8 bytes, HTIF counted; read them.
    rig.m.borrow_mut().send(&pattern(8, 1));
    rig.m.borrow_mut().arrive(8);
    assert_eq!(rig.read(64).n, 8);
    // 8 more: TCIF, cleared uncounted; then 7 more; read them.
    rig.m.borrow_mut().send(&pattern(15, 2));
    for _ in 0..8 {
        rig.m.borrow_mut().receive();
    }
    rig.m.borrow_mut().lose_flag();
    for _ in 0..7 {
        rig.m.borrow_mut().receive();
    }
    assert_eq!(rig.read(64).n, 15);
    // The next byte completes the half: HTIF set, the interrupt not yet run.
    rig.m.borrow_mut().send(&pattern(1, 3));
    rig.m.borrow_mut().receive();
    let rd = rig.read(64);
    assert_eq!(rd.event, Event::Resynced, "{rd:?}");
    assert_eq!(rig.r.resyncs, 1);
    rig.m.borrow_mut().irq();
    for _ in 0..4 {
        assert_eq!(rig.read(64).n, 0, "an old byte again");
    }
    // The restarted stream delivers what comes next, once.
    let before = rig.out.len();
    let b = pattern(40, 9);
    rig.m.borrow_mut().burst = 2;
    rig.m.borrow_mut().irq_odds = 3;
    rig.m.borrow_mut().send(&b);
    rig.drain();
    assert_eq!(&rig.out[before..], &b[..]);
}

/// Uncounted flags at random, with every other kind of event: frames are
/// never delivered twice or out of order, bytes only in their run's order.
#[test]
fn uncounted_flags_at_random_never_repeat() {
    let mut lost = 0;
    for seed in 1..SEEDS {
        let mut fr = FrameRig::new(64, seed);
        fr.rig.m.borrow_mut().lose_odds = 5;
        fr.rig.m.borrow_mut().irq_odds = 6;
        fr.rig.m.borrow_mut().burst = 2;
        let mut id = 0u32;
        for _ in 0..40 {
            let k = 1 + (fr.rig.m.borrow_mut().rng.below(6) as u32);
            fr.rig.m.borrow_mut().send(&frames(id..id + k));
            id += k;
            fr.pump();
        }
        assert!(fr.ids.windows(2).all(|w| w[0] < w[1]), "seed {seed}");
        assert!(!fr.ids.is_empty(), "seed {seed}");
        lost += fr.rig.m.borrow().lost_flags;
    }
    assert!(lost > 0, "no flag was ever lost");
}

/// A bad byte as the last before an idle line (its flag stays set: no
/// later byte's DMA read clears it) is counted once, though the reader
/// takes it between the two looks (review D6).
#[test]
fn the_last_bad_byte_before_idle_counts_once() {
    let mut rig = Rig::new(64, 3);
    rig.m.borrow_mut().burst = 0;
    rig.m.borrow_mut().send(&pattern(10, 1));
    rig.m.borrow_mut().arrive(10);
    rig.drain();
    rig.m.borrow_mut().send_err(
        0x42,
        LineFlags {
            framing: true,
            ..LineFlags::default()
        },
    );
    rig.m.borrow_mut().arrive(1);
    let mut w = LineWatch::new();
    for _ in 0..3 {
        // As the firmware polls: status register, then the read.
        let f = Port(&rig.m).line_flags();
        rig.read(64);
        w.observe(f, rig.r.written());
    }
    assert_eq!(w.framing, 1);
    assert_eq!(rig.out.len(), 11);
}

/// An earlier handler: on the first byte with IDLE clear it turned IDLEIE
/// on itself and did not wake. Kept to show the model finds the lost wake
/// it allowed.
const fn old_on_line_irq(enabled: WakeEnables, line: LineState) -> IrqStep {
    let mut e = enabled;
    let mut wake = false;
    if e.byte {
        e.byte = false;
        if line.idle {
            wake = true;
        } else {
            e.idle = true;
        }
    } else if e.idle && line.idle {
        e.idle = false;
        wake = true;
    }
    IrqStep { enables: e, wake }
}

/// The USART's receive-side wake as RM0090 and the GD32F4xx manual
/// describe it, the receive loop of `uart_link.rs` and the two handlers on
/// the USART's line, each a sequence of steps that line events (a byte,
/// an idle line) and the other side can come between.
///
/// * Line: IDLE set after an idle line that follows a byte, cleared when
///   a status read that saw it is followed by a data register read (the
///   DMA's, for the next byte; `dma_clears` false models a part where it
///   does not). RXNE raises the interrupt for the one byte even though the
///   DMA takes it at once (a pulse); IDLEIE with IDLE is a level.
/// * Interrupt (`isr`): [`LineIrq`]'s step (status read, `handler`), then
///   embassy's USART handler (status read; IDLEIE with IDLE: IDLEIE off,
///   only embassy's own wakers woken). With `split` a line event can come
///   between the two (a motion tick preempting the HAL-level line).
/// * Task (`pc`): status read; ring read; on an empty ring arm once (a
///   masked step) and read again; sleep until the event.
struct Fine {
    idle: bool,
    seen: bool,
    since_idle: bool,
    dma_clears: bool,
    en: WakeEnables,
    pend: bool,
    ring: u32,
    event: bool,
    pc: u8,
    line: LineState,
    armed: bool,
    isr: u8,
    split: bool,
    handler: fn(WakeEnables, LineState) -> IrqStep,
    irqs: u32,
    arms: u32,
}

impl Fine {
    fn new(split: bool, dma_clears: bool, handler: fn(WakeEnables, LineState) -> IrqStep) -> Self {
        Self {
            idle: false,
            seen: false,
            since_idle: false,
            dma_clears,
            en: WakeEnables::default(),
            pend: false,
            ring: 0,
            event: false,
            pc: 0,
            line: LineState::default(),
            armed: false,
            isr: 0,
            split,
            handler,
            irqs: 0,
            arms: 0,
        }
    }
    fn sr(&mut self) -> LineState {
        if self.idle {
            self.seen = true;
        }
        LineState {
            idle: self.idle,
            overrun: false,
        }
    }
    fn level(&mut self) {
        if self.en.idle && self.idle {
            self.pend = true;
        }
    }
    fn byte(&mut self) {
        if self.en.byte {
            self.pend = true;
        }
        if self.seen && self.dma_clears {
            self.idle = false;
            self.seen = false;
        }
        self.ring += 1;
        self.since_idle = true;
    }
    fn line_idle(&mut self) {
        if self.since_idle {
            self.idle = true;
            self.since_idle = false;
        }
        self.level();
    }
    /// One interrupt step; false if none is due.
    fn isr_step(&mut self) -> bool {
        if self.isr == 0 {
            if !self.pend {
                return false;
            }
            self.pend = false;
            if self.en.byte || self.en.idle {
                self.irqs += 1;
                let l = self.sr();
                let s = (self.handler)(self.en, l);
                self.en = s.enables;
                if s.wake {
                    self.event = true;
                }
            }
            if self.split {
                self.isr = 1;
                return true;
            }
        }
        // Embassy's handler: steals an IDLEIE with IDLE set.
        let l = self.sr();
        if self.en.idle && l.idle {
            self.en.idle = false;
        }
        self.isr = 0;
        self.level();
        true
    }
    /// One task step (thread mode: none while the interrupt runs).
    fn task_step(&mut self) -> bool {
        if self.isr != 0 {
            return false;
        }
        match self.pc {
            0 => {
                self.line = self.sr();
                self.pc = 1;
            }
            1 => {
                let n = core::mem::take(&mut self.ring);
                self.pc = if n > 0 {
                    self.armed = false;
                    0
                } else if !self.armed {
                    2
                } else {
                    3
                };
            }
            2 => {
                self.en = arm(self.line);
                self.arms += 1;
                self.level();
                self.armed = true;
                self.pc = 0;
            }
            _ => {
                if !self.event {
                    return false;
                }
                self.event = false;
                self.armed = false;
                self.pc = 0;
            }
        }
        true
    }
    fn settle(&mut self) {
        for _ in 0..1000 {
            if !self.isr_step() && !self.task_step() {
                return;
            }
        }
        panic!("the model does not settle");
    }
    /// A sleeping reader with unread bytes and no wake pending.
    fn lost(&self) -> bool {
        self.pc == 3 && self.ring > 0 && !self.event
    }
}

/// Random frames with every line event, interrupt step and task step
/// interleaved; after each frame and its idle line, everything settles.
/// The first (seed, frame) where a sleeping reader was left with bytes and
/// no wake pending, if any. Also checks one interrupt per arming.
fn fine_run(
    split: bool,
    dma_clears: bool,
    handler: fn(WakeEnables, LineState) -> IrqStep,
    irqs_per_arm: u32,
    seeds: u64,
    frames: usize,
) -> Option<(u64, usize)> {
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut m = Fine::new(split, dma_clears, handler);
        m.settle();
        for frame in 0..frames {
            let mut evs = 2 + rng.below(12);
            while evs > 0 {
                match rng.below(3) {
                    0 => {
                        if evs > 1 {
                            m.byte();
                        } else {
                            m.line_idle();
                        }
                        evs -= 1;
                    }
                    1 => {
                        m.isr_step();
                    }
                    _ => {
                        m.task_step();
                    }
                }
            }
            m.settle();
            if m.lost() {
                return Some((seed, frame));
            }
            assert!(
                m.pc != 3 || m.ring == 0,
                "seed {seed} frame {frame}: settled with bytes unread"
            );
            assert!(
                m.irqs <= irqs_per_arm * m.arms,
                "seed {seed}: {} interrupts for {} armings",
                m.irqs,
                m.arms
            );
        }
    }
    None
}

const FINE_SEEDS: u64 = if cfg!(miri) { 3 } else { 400 };

/// Once a frame's idle line was seen, a sleeping reader always has its
/// wake pending or nothing left to read: with the two handlers on the line
/// as separate steps (a line event between them), with a byte between the
/// reader's status read and its enable, and with a DMA read that does not
/// clear IDLE (a wake per byte then). One interrupt per arming.
#[test]
fn a_frame_end_always_wakes_a_sleeping_reader() {
    for split in [false, true] {
        for dma_clears in [true, false] {
            assert_eq!(
                fine_run(split, dma_clears, on_line_irq, 1, FINE_SEEDS, 200),
                None,
                "split {split} dma_clears {dma_clears}"
            );
        }
    }
}

/// The model finds the lost wake of the old handler (IDLEIE set from the
/// interrupt) once embassy's handler can run after a line event.
#[test]
fn the_model_finds_the_old_handlers_lost_wake() {
    assert_eq!(
        fine_run(false, true, old_on_line_irq, 2, FINE_SEEDS, 200),
        None
    );
    assert!(fine_run(true, true, old_on_line_irq, 2, FINE_SEEDS, 200).is_some());
}

/// A quiet line, the reader asleep with RXNEIE: the first byte of a frame,
/// then the frame's idle line before embassy's handler runs.
fn first_byte_then_idle_between_handlers(handler: fn(WakeEnables, LineState) -> IrqStep) -> Fine {
    let mut m = Fine::new(true, true, handler);
    m.byte();
    m.line_idle();
    m.settle();
    assert!(m.pc == 3 && m.ring == 0);
    assert_eq!(
        m.en,
        WakeEnables {
            byte: true,
            idle: false
        }
    );
    m.byte();
    assert!(m.isr_step() && m.isr == 1, "our handler ran");
    // A motion tick preempts the line; the frame ends meanwhile.
    m.line_idle();
    assert!(m.isr_step() && m.isr == 0, "embassy's handler ran");
    m.settle();
    m
}

#[test]
fn an_idle_line_between_the_two_handlers_loses_no_wake() {
    let m = first_byte_then_idle_between_handlers(on_line_irq);
    assert!(m.pc == 3 && m.ring == 0 && !m.lost());
    let old = first_byte_then_idle_between_handlers(old_on_line_irq);
    assert!(old.lost(), "the old handler's wake was taken by embassy's");
}

/// A byte between the reader's status read (a quiet line) and its enable
/// raised no interrupt; the read after arming finds it.
#[test]
fn a_byte_between_status_read_and_enable_is_read() {
    let mut m = Fine::new(false, true, on_line_irq);
    m.byte();
    m.line_idle();
    m.settle();
    assert!(m.pc == 3 && m.ring == 0);
    // A one-byte frame wakes the reader (its enable turned off), and the
    // line is quiet again before the reader looks: it takes the byte,
    // reads IDLE set, finds the ring empty and is about to arm.
    m.byte();
    assert!(m.isr_step() && m.event);
    m.line_idle();
    for _ in 0..5 {
        assert!(m.task_step());
    }
    assert!(m.pc == 2 && m.line.idle && m.ring == 0, "about to arm");
    assert_eq!(m.en, WakeEnables::default());
    m.byte();
    m.line_idle();
    assert!(!m.pend, "no enable: the byte raised nothing");
    assert!(m.task_step());
    assert_eq!(m.pc, 0);
    m.settle();
    assert!(
        m.pc == 3 && m.ring == 0,
        "the read after arming took the byte"
    );
}

/// An isolated frame to a sleeping reader costs two interrupts (its first
/// byte, its idle line) and two wakes: the first byte's wake arms IDLEIE.
#[test]
fn an_isolated_frame_costs_two_interrupts() {
    let mut m = Fine::new(false, true, on_line_irq);
    for _ in 0..5 {
        m.byte();
    }
    m.line_idle();
    m.settle();
    assert!(m.pc == 3);
    assert_eq!(
        m.en,
        WakeEnables {
            byte: true,
            idle: false
        }
    );
    let irqs = m.irqs;
    m.byte();
    assert!(m.isr_step());
    assert!(m.event, "the first byte wakes");
    m.settle();
    assert_eq!(
        m.en,
        WakeEnables {
            byte: false,
            idle: true
        },
        "the reader armed the frame's end"
    );
    for _ in 0..11 {
        m.byte();
        m.settle();
        assert!(!m.event);
    }
    m.line_idle();
    assert!(m.isr_step());
    assert!(m.event);
    assert_eq!(m.irqs - irqs, 2);
    m.settle();
    assert!(m.pc == 3 && m.ring == 0);
}

#[test]
fn arming_follows_the_status_register() {
    let l = |idle, overrun| LineState { idle, overrun };
    assert_eq!(
        arm(l(false, false)),
        WakeEnables {
            byte: false,
            idle: true
        }
    );
    assert_eq!(
        arm(l(false, true)),
        WakeEnables {
            byte: false,
            idle: true
        }
    );
    assert_eq!(
        arm(l(true, false)),
        WakeEnables {
            byte: true,
            idle: false
        }
    );
    // RXNEIE would fire on ORE at once: the backstop timer instead.
    assert_eq!(arm(l(true, true)), WakeEnables::default());
}

#[test]
fn the_handler_turns_off_what_fired() {
    let e = |byte, idle| WakeEnables { byte, idle };
    let l = |idle| LineState {
        idle,
        overrun: false,
    };
    // First byte of a frame: woken, nothing turned on (the reader arms
    // the frame's end itself).
    assert_eq!(
        on_line_irq(e(true, false), l(false)),
        IrqStep {
            enables: e(false, false),
            wake: true
        }
    );
    // First byte with IDLE still set: the same.
    assert_eq!(
        on_line_irq(e(true, false), l(true)),
        IrqStep {
            enables: e(false, false),
            wake: true
        }
    );
    // The frame's end.
    assert_eq!(
        on_line_irq(e(false, true), l(true)),
        IrqStep {
            enables: e(false, false),
            wake: true
        }
    );
    // Someone else's interrupt on the line (the transmitter): nothing.
    assert_eq!(
        on_line_irq(e(false, true), l(false)),
        IrqStep {
            enables: e(false, true),
            wake: false
        }
    );
    assert_eq!(
        on_line_irq(e(false, false), l(true)),
        IrqStep {
            enables: e(false, false),
            wake: false
        }
    );
}

#[test]
fn observe_at_without_a_count_is_fresh() {
    let f = LineFlags {
        noise: true,
        ..LineFlags::default()
    };
    let mut w = LineWatch::new();
    assert!(w.observe_at(f, Some(5)).noise);
    assert!(!w.observe_at(f, Some(5)).noise);
    assert!(w.observe_at(f, None).noise);
    assert_eq!(w.noise, 2);
}

#[test]
fn the_counts_are_the_reported_order_and_follow_every_look() {
    // `sites::LINE_ERRORS` order: overrun, framing, noise, parity. The
    // firmware stores `counts()` in the look that counted, so two
    // contexts looking in turn leave the stored totals equal to the
    // shared count whichever of them saw the error.
    let mut w = LineWatch::new();
    let mut stored = [0u32; 4];
    let flags = [
        LineFlags {
            overrun: true,
            ..LineFlags::default()
        },
        LineFlags {
            framing: true,
            ..LineFlags::default()
        },
        LineFlags {
            noise: true,
            ..LineFlags::default()
        },
        LineFlags {
            parity: true,
            ..LineFlags::default()
        },
    ];
    for (k, f) in flags.iter().enumerate() {
        // The interrupt's look counts it; the reader's look, after,
        // finds nothing new and stores nothing.
        let irq = w.observe(*f, 10 + k as u32);
        if irq.any() {
            stored = w.counts();
        }
        let rd = w.observe(LineFlags::default(), 10 + k as u32);
        if rd.any() {
            stored = w.counts();
        }
        assert_eq!(stored, w.counts());
        let mut want = [0u32; 4];
        for slot in want.iter_mut().take(k + 1) {
            *slot = 1;
        }
        assert_eq!(stored, want);
    }
    assert_eq!(w.total(), 4);
}
