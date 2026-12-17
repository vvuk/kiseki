// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stage 6 fix round: the decoder's control strings and discards (an ESC
//! always starts afresh, every discard bounded), from the review's
//! experiments RV6-1, RV6-2 and RV6-5.

#![allow(clippy::unwrap_used, clippy::panic)]

use crate::input::{InEvent, InputCore, ToMain, classify};
use crate::stop::{StopLine, StopNote};
use crate::tty::{Decoder, REST_MAX, SEQ_MAX, STR_MAX, STR_WAIT};
use kiseki_cli::client::Fail;
use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers, MouseEventKind};
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn t0() -> Instant {
    kiseki_time::World::new(1).now()
}

fn is_stop(e: &Event) -> bool {
    classify(e) == Some(InEvent::StopKey)
}

fn stops(evs: &[Event]) -> usize {
    evs.iter().filter(|e| is_stop(e)).count()
}

fn key(c: KeyCode) -> Event {
    let m = match c {
        KeyCode::Char(ch) if ch.is_uppercase() => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    Event::Key(ratatui::crossterm::event::KeyEvent::new(c, m))
}

/// A typed character (no Ctrl, no Alt) and which.
fn typed_char(e: &Event) -> Option<char> {
    match e {
        Event::Key(k)
            if !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            match k.code {
                KeyCode::Char(c) => Some(c),
                _ => None,
            }
        }
        _ => None,
    }
}

fn down_line(now: Instant) -> StopLine {
    StopLine::new(Box::new(|| Err(Fail::no_daemon("refused (test)"))), now)
}

/// Reads `(ms, bytes)` through the decoder (ticked every 10 ms between
/// reads, as the input thread waits) and the stop's rule: the stops
/// fired, and every event with its time.
fn run(reads: &[(u64, Vec<u8>)]) -> (usize, Vec<(u64, Event)>) {
    let t = t0();
    let mut d = Decoder::new();
    let mut c = InputCore::new(down_line(t));
    let mut fired = 0;
    let mut log = Vec::new();
    let mut step = |e: Event, at: u64, log: &mut Vec<(u64, Event)>, fired: &mut usize| {
        for m in c.step(classify(&e), t + ms(at)) {
            if matches!(m, ToMain::Stop(StopNote::NotSent { .. })) {
                *fired += 1;
            }
        }
        log.push((at, e));
    };
    let mut last = 0;
    for (at, b) in reads {
        let mut s = last;
        while s + 10 < *at {
            s += 10;
            for e in d.tick(t + ms(s)) {
                step(e, s, &mut log, &mut fired);
            }
        }
        last = *at;
        for e in d.feed(b, false, t + ms(*at)) {
            step(e, *at, &mut log, &mut fired);
        }
    }
    for e in d.tick(t + ms(last + 5000)) {
        step(e, last + 5000, &mut log, &mut fired);
    }
    (fired, log)
}

const MOTION: &[u8] = b"\x1b[<35;40;12M";

fn motion() -> Event {
    Event::Mouse(ratatui::crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: 39,
        row: 11,
        modifiers: KeyModifiers::NONE,
    })
}

/// RV6-2 (review finding 1): an unfinished control string (an Alt-] or
/// Alt-Shift-P press, or a cut answer), then a whole unit at gaps from 0
/// to 400 ms, in the same read or the next: the unit is decoded as what
/// it is (I4). A paste after it is a paste (no forged stop presses, none
/// of it typed), each stop form one press, a mouse report a mouse event,
/// `ESC \` the string's end.
#[test]
fn an_esc_inside_a_string_starts_afresh() {
    let heads: [&[u8]; 7] = [
        b"\x1bP",
        b"\x1b]",
        b"\x1b_",
        b"\x1bX",
        b"\x1b^",
        b"\x1b_Gi=31;O",
        b"\x1bP>|xterm(3",
    ];
    type Check = fn(&[Event]) -> bool;
    let tails: [(&str, &[u8], Check); 9] = [
        ("motion", MOTION, |e| e == [motion()]),
        ("up", b"\x1b[A", |e| e == [key(KeyCode::Up)]),
        ("csiu-stop", b"\x1b[92;5u", |e| {
            e.len() == 1 && classify(&e[0]) == Some(InEvent::StopKey)
        }),
        ("mok-stop", b"\x1b[27;5;92~", |e| {
            e.len() == 1 && classify(&e[0]) == Some(InEvent::StopKey)
        }),
        ("paste", b"\x1b[200~G28\r\x1c\x1cx\x1b[201~", |e| {
            e == [Event::Paste("G28\r\x1c\x1cx".into())]
        }),
        ("alt-stop", b"\x1b\x1c", |e| {
            e.len() == 1 && classify(&e[0]) == Some(InEvent::StopKey)
        }),
        ("stop", b"\x1c", |e| {
            e.len() == 1 && classify(&e[0]) == Some(InEvent::StopKey)
        }),
        ("esc-esc", b"\x1b\x1b", |e| {
            e.len() == 2 && e.iter().all(|x| *x == key(KeyCode::Esc))
        }),
        ("st-then-q", b"\x1b\\q", |e| e == [key(KeyCode::Char('q'))]),
    ];
    let mut bad = Vec::new();
    for h in heads {
        for (name, tail, ok) in tails {
            for gap in [0u64, 1, 50, 99, 100, 150, 199, 200, 250, 400] {
                let reads = if gap == 0 {
                    vec![(0u64, [h, tail].concat())]
                } else {
                    vec![(0, h.to_vec()), (gap, tail.to_vec())]
                };
                let (_, log) = run(&reads);
                let e: Vec<Event> = log.into_iter().map(|x| x.1).collect();
                if !ok(&e) {
                    bad.push(format!(
                        "{:?} | {gap} ms | {name}: {e:?}",
                        String::from_utf8_lossy(h)
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} cases:\n{}", bad.len(), bad.join("\n"));
}

/// RV6-1 (review finding 2): an unfinished string, then a key every
/// 50 ms for 3 s (typing, key repeat), Ctrl-\ twice at 1.01 and 2.01 s.
/// The string ends [`STR_WAIT`] after its first byte, its rest's discard
/// [`REST_MAX`] after that: every key from 400 ms on is typed; both pairs
/// fire.
#[test]
fn a_string_and_its_rest_end_within_their_bounds() {
    assert_eq!(STR_WAIT + REST_MAX, ms(400));
    for intro in *b"P]_X^" {
        let mut reads = vec![(0u64, vec![0x1b, intro])];
        let mut at = 0;
        while at < 3000 {
            at += 50;
            reads.push((at, b"h".to_vec()));
        }
        // Each pair between two keys (a key in between disarms).
        for s in [1010u64, 1030, 2010, 2030] {
            reads.push((s, vec![0x1c]));
        }
        reads.sort_by_key(|r| r.0);
        let (fired, log) = run(&reads);
        let typed: Vec<u64> = log
            .iter()
            .filter(|(_, e)| typed_char(e) == Some('h'))
            .map(|x| x.0)
            .collect();
        let sent: Vec<u64> = (8..=60).map(|k| k * 50).collect();
        assert_eq!(typed, sent, "ESC {}", intro as char);
        assert_eq!(fired, 2, "ESC {}", intro as char);
    }
}

/// RV6-5 (review finding 2): the rest of an ignored paste while the
/// mouse moves (a report every 20 ms, all-motion tracking): a whole
/// mouse report is no byte of the paste, so the discard ends 100 ms
/// after the paste's last byte. Every `q` sent after that is typed;
/// every pair of Ctrl-\ in any form fires (CSI-u too).
#[test]
fn mouse_motion_does_not_hold_an_ignored_paste_open() {
    let mut reads = vec![(0u64, b"\x1b[200~x".to_vec())];
    let mut at = 0;
    let mut qs = Vec::new();
    while at < 10_000 {
        at += 20;
        reads.push((at, MOTION.to_vec()));
        if at % 500 == 0 {
            reads.push((at + 7, b"q".to_vec()));
            qs.push(at + 7);
        }
    }
    for (s, b) in [
        (3010u64, &b"\x1c"[..]),
        (3210, b"\x1c"),
        (5010, b"\x1b\x1c"),
        (5210, b"\x1b\x1c"),
        (7010, b"\x1b[92;5u"),
        (7210, b"\x1b[92;5u"),
        (8010, b"\x1b[27;5;92~"),
        (8210, b"\x1b[27;5;92~"),
        (9010, b"\x1c"),
        (9210, b"\x1c"),
    ] {
        reads.push((s, b.to_vec()));
    }
    reads.sort_by_key(|r| r.0);
    let (fired, log) = run(&reads);
    let q: Vec<u64> = log
        .iter()
        .filter(|(_, e)| typed_char(e) == Some('q'))
        .map(|x| x.0)
        .collect();
    // The paste is ignored at 1 s; `q` at 1007 ms is a byte of its rest;
    // every later one is typed.
    let want: Vec<u64> = qs.into_iter().filter(|&a| a > 1100).collect();
    assert_eq!(q, want);
    assert_eq!(fired, 5);
    // Motion after the discard is mouse events again.
    assert!(log.iter().any(|(a, e)| *a > 1200 && *e == motion()));
}

/// Every state ends within its bound while the mouse moves every 20 ms:
/// an open string and a dropped sequence's rest end at the first report
/// (its ESC starts afresh), an ignored paste's rest 100 ms after its last
/// byte. A key 300 ms after the state began is typed in each.
#[test]
fn every_state_ends_under_motion() {
    for head in [&b"\x1bP"[..], b"\x1b]0;tit", b"\x1b[1;", b"\x1b[200~G28\r"] {
        let paste = head.starts_with(b"\x1b[200~");
        let mut reads = vec![(0u64, head.to_vec())];
        // A paste is ignored at 1 s: count from there.
        let base = if paste { 1000 } else { 0 };
        let mut at = 0;
        while at < base + 600 {
            at += 20;
            reads.push((at, MOTION.to_vec()));
        }
        reads.push((base + 307, b"q".to_vec()));
        reads.sort_by_key(|r| r.0);
        let (_, log) = run(&reads);
        let q: Vec<u64> = log
            .iter()
            .filter(|(_, e)| typed_char(e) == Some('q'))
            .map(|x| x.0)
            .collect();
        assert_eq!(q, vec![base + 307], "{head:?}");
        if !paste {
            // The first report already is a mouse event.
            assert_eq!(log.first().map(|x| x.1.clone()), Some(motion()), "{head:?}");
        }
    }
}

/// Review mutation m3: a control string is dropped at [`STR_MAX`] bytes
/// even when they come in one read, well within [`STR_WAIT`]; its rest
/// is then discarded only while it keeps coming.
#[test]
fn a_string_is_dropped_at_its_size_bound() {
    let t = t0();
    let mut d = Decoder::new();
    let mut s = b"\x1b_G".to_vec();
    s.extend(std::iter::repeat_n(b'A', STR_MAX + 100));
    assert_eq!(d.feed(&s, false, t), vec![]);
    assert_eq!(d.dropped, 1);
    // 150 ms later (inside STR_WAIT of its start): the string is over,
    // and so is its rest's discard (100 ms without a byte).
    assert_eq!(
        d.feed(b"q", false, t + ms(150)),
        vec![key(KeyCode::Char('q'))]
    );
    // One byte short of the bound: still open, `q` is its content.
    let mut d = Decoder::new();
    let mut s = b"\x1b_".to_vec();
    s.extend(std::iter::repeat_n(b'A', STR_MAX - 3));
    assert_eq!(d.feed(&s, false, t), vec![]);
    assert_eq!(d.dropped, 0);
    assert_eq!(d.feed(b"q", false, t + ms(150)), vec![]);
}

/// `ESC 0x1C` inside a string's end (`ESC 0x1C \`): one stop press, the
/// `\` its rest (not typed); a lone `ESC \` is no key.
#[test]
fn a_stop_inside_a_string_terminator() {
    let t = t0();
    let mut d = Decoder::new();
    let e = d.feed(b"\x1b_Gi=31;OK\x1b\x1c\\q", false, t);
    assert_eq!(stops(&e), 1, "{e:?}");
    assert_eq!(e.last(), Some(&key(KeyCode::Char('q'))), "{e:?}");
    assert_eq!(e.len(), 2, "{e:?}");
    assert_eq!(Decoder::new().feed(b"\x1b\\", false, t), vec![]);
}

/// A string's last byte an ESC when the string runs out: that ESC starts
/// afresh (I4): with `[A` after it, the Up key.
#[test]
fn a_strings_last_esc_starts_afresh() {
    let t = t0();
    let mut d = Decoder::new();
    assert_eq!(d.feed(b"\x1bPabc", false, t), vec![]);
    assert_eq!(d.feed(b"\x1b", true, t + ms(190)), vec![]);
    assert_eq!(d.tick(t + STR_WAIT), vec![]);
    assert_eq!(d.feed(b"[A", false, t + ms(230)), vec![key(KeyCode::Up)]);
    // At its size bound too.
    let mut d = Decoder::new();
    let mut s = b"\x1b_".to_vec();
    s.extend(std::iter::repeat_n(b'A', STR_MAX - 3));
    s.push(0x1b);
    assert_eq!(d.feed(&s, true, t), vec![]);
    assert_eq!(d.feed(b"[A", false, t + ms(5)), vec![key(KeyCode::Up)]);
}

/// A small xorshift.
struct Rng(u64);

impl Rng {
    fn n(&mut self, k: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % k
    }
}

/// What a token decodes to: nothing, a stop press, a paste, a mouse
/// event, an arrow, or a typed character (which an open string or a
/// discard may swallow).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Is {
    Nothing,
    Stop,
    Paste,
    Mouse,
    Up,
    Typed,
}

/// I4 as a property: string openers (and cut answers), whole answers,
/// lone string terminators, pastes holding 0x1C and Enter, mouse
/// reports, every stop form, arrows and typed characters, in random
/// order, each cut at random points into reads a few ms apart, with
/// pauses of 0 to 400 ms between them. Every unit that begins with an
/// ESC is decoded as itself whatever came before: the events, typed
/// characters aside, are exactly the units' own, in order (no stop press
/// lost or forged, no paste text typed); typed characters are only ever
/// the typed ones.
#[test]
fn i4_an_esc_always_starts_afresh() {
    let toks: [(&[u8], Is); 20] = [
        (b"\x1bP", Is::Nothing),
        (b"\x1b]", Is::Nothing),
        (b"\x1b_", Is::Nothing),
        (b"\x1bX", Is::Nothing),
        (b"\x1b^", Is::Nothing),
        (b"\x1b_Gi=31;O", Is::Nothing),
        (b"\x1bP>|xt", Is::Nothing),
        (b"\x1b_Gi=31;OK\x1b\\", Is::Nothing),
        (b"\x1b]11;rgb:0/0/0\x07", Is::Nothing),
        (b"\x1b[?62;4c", Is::Nothing),
        (b"\x1b\\", Is::Nothing),
        (b"\x1b[200~ab\x1c\r\x1b[201~", Is::Paste),
        (MOTION, Is::Mouse),
        (b"\x1c", Is::Stop),
        (b"\x1b\x1c", Is::Stop),
        (b"\x1b[92;5u", Is::Stop),
        (b"\x1b[27;5;92~", Is::Stop),
        (b"\x1b[A", Is::Up),
        (b"x", Is::Typed),
        (b"y", Is::Typed),
    ];
    let (mut n_stops, mut n_pastes) = (0, 0);
    for seed in 1..3000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let t = t0();
        let mut d = Decoder::new();
        let mut evs = Vec::new();
        let mut want = Vec::new();
        let mut typed = 0;
        let mut at = 0u64;
        for _ in 0..r.n(14) + 2 {
            let (tok, is) = toks[r.n(toks.len() as u64) as usize];
            match is {
                Is::Nothing => {}
                Is::Typed => typed += 1,
                x => want.push(x),
            }
            // Cut at up to two points; the reads of one unit come 0 to
            // 5 ms apart, each but the last saying more is coming.
            let mut cuts: Vec<usize> = (0..r.n(3))
                .map(|_| r.n(tok.len() as u64) as usize)
                .collect();
            cuts.push(tok.len());
            cuts.sort_unstable();
            let mut from = 0;
            for &c in &cuts {
                if c <= from {
                    continue;
                }
                let more = c < tok.len();
                evs.extend(d.tick(t + ms(at)));
                evs.extend(d.feed(&tok[from..c], more, t + ms(at)));
                from = c;
                at += r.n(6);
            }
            let pause = [0u64, 1, 50, 99, 150, 250, 400][r.n(7) as usize];
            let mut s = 0;
            while s + 10 < pause {
                s += 10;
                evs.extend(d.tick(t + ms(at + s)));
            }
            at += pause;
        }
        evs.extend(d.tick(t + ms(at + 5000)));
        let mut got = Vec::new();
        let mut got_typed = 0;
        for e in &evs {
            if matches!(typed_char(e), Some('x' | 'y')) {
                got_typed += 1;
                continue;
            }
            got.push(match e {
                e if is_stop(e) => Is::Stop,
                Event::Paste(p) if p == "ab\x1c\r" => Is::Paste,
                e if *e == motion() => Is::Mouse,
                e if *e == key(KeyCode::Up) => Is::Up,
                other => panic!("seed {seed}: {other:?} in {evs:?}"),
            });
        }
        assert_eq!(got, want, "seed {seed}: {evs:?}");
        assert!(got_typed <= typed, "seed {seed}: {evs:?}");
        n_stops += want.iter().filter(|x| **x == Is::Stop).count();
        n_pastes += want.iter().filter(|x| **x == Is::Paste).count();
    }
    assert!(n_stops > 3000 && n_pastes > 1000, "{n_stops} {n_pastes}");
}

/// Reads one byte each `gap` ms from 0.
fn trickled(bytes: &[u8], gap: u64) -> Vec<(u64, Vec<u8>)> {
    bytes
        .iter()
        .enumerate()
        .map(|(i, b)| (gap * i as u64, vec![*b]))
        .collect()
}

/// RVD-1 (delta review finding 1): a paste start marker whose bytes
/// trickle in 40 to 99 ms apart (up to 500 ms from its ESC to its `~`):
/// a CSI's rest is bounded by its bytes, not by [`REST_MAX`], so the
/// marker still starts a paste. Its Enter, `y` and stop pair are its text,
/// never keys and never stop presses. (A read that ends in a lone ESC is
/// the Esc key, as crossterm takes it; what follows is that key's rest.)
#[test]
fn a_trickled_paste_marker_is_a_paste() {
    for gap in [40u64, 50, 60, 70, 90, 99] {
        let mut reads = trickled(b"\x1b[200~", gap);
        let end = gap * 5;
        reads.push((end + 10, b"G28\ry\x1c\x1cx".to_vec()));
        reads.push((end + 20, b"\x1b[201~".to_vec()));
        let (fired, log) = run(&reads);
        let evs: Vec<Event> = log.into_iter().map(|x| x.1).collect();
        assert_eq!(
            evs,
            vec![key(KeyCode::Esc), Event::Paste("G28\ry\x1c\x1cx".into())],
            "gap {gap}"
        );
        assert_eq!(fired, 0, "gap {gap}");
    }
    // I1 in that state: a 0x1C among the marker's trickled bytes (here
    // with the byte after it: a control byte alone does not keep the rest
    // going) is a stop press; the marker still starts the paste.
    let mut reads = trickled(b"\x1b[200~", 60);
    reads[3].1.insert(0, 0x1c);
    reads.push((400, b"ab".to_vec()));
    reads.push((410, b"\x1b[201~".to_vec()));
    let (_, log) = run(&reads);
    let evs: Vec<Event> = log.into_iter().map(|x| x.1).collect();
    assert_eq!(stops(&evs), 1, "{evs:?}");
    assert_eq!(evs.last(), Some(&Event::Paste("ab".into())), "{evs:?}");
    assert_eq!(evs.len(), 3, "{evs:?}");
}

/// RVD-2 (delta review finding 1): an SGR mouse report whose bytes
/// trickle in 15 to 90 ms apart: its tail is never typed (its lone ESC
/// is the Esc key, the rest discarded as that key's rest).
#[test]
fn a_trickled_mouse_report_types_nothing() {
    for gap in [15u64, 20, 25, 30, 40, 60, 90] {
        let (_, log) = run(&trickled(MOTION, gap));
        let evs: Vec<Event> = log.into_iter().map(|x| x.1).collect();
        assert_eq!(evs, vec![key(KeyCode::Esc)], "gap {gap}");
    }
}

/// A CSI's rest is bounded by its bytes: after the head `ESC [ 1` is
/// dropped (100 ms without an end), [`SEQ_MAX`] more bytes are discarded
/// with it, however long they keep trickling; the rest is typed. A 0x1C
/// among them is a stop press (I1), long after [`REST_MAX`].
#[test]
fn a_csi_rest_is_bounded_by_its_bytes() {
    let mut digits = vec![b'1'; 100];
    digits.push(b'q');
    let mut reads = vec![(0u64, b"\x1b[".to_vec())];
    reads.extend(
        trickled(&digits, 50)
            .into_iter()
            .map(|(at, b)| (at + 50, b)),
    );
    // With the digit after it (a control byte alone does not keep the
    // rest going).
    reads[40].1.insert(0, 0x1c);
    let (_, log) = run(&reads);
    let evs: Vec<Event> = log.into_iter().map(|x| x.1).collect();
    assert_eq!(stops(&evs), 1, "{evs:?}");
    let typed: String = evs.iter().filter_map(typed_char).collect();
    // One digit in the head, SEQ_MAX in the rest (the 0x1C is no part of
    // it).
    let mut want = "1".repeat(100 - 1 - SEQ_MAX);
    want.push('q');
    assert_eq!(typed, want, "{evs:?}");
}

/// Delta review m1 (RVD-6): a unit restarted at a control string's ESC is
/// timed from that ESC (I3: its first byte; I4: decoding starts again at
/// it). `ESC ] abc ESC` at 0, `[` at 150, `A` at 260: the fresh CSI ran
/// out at 100 ms, its rest's discard 100 ms after that, so `A` is typed.
/// Timed from the `[`, the CSI would run out at 250 and swallow the `A`.
#[test]
fn a_restarted_unit_is_timed_from_its_esc() {
    let (_, log) = run(&[
        (0, b"\x1b]abc\x1b".to_vec()),
        (150, b"[".to_vec()),
        (260, b"A".to_vec()),
    ]);
    let evs: Vec<Event> = log.into_iter().map(|x| x.1).collect();
    assert_eq!(evs, vec![key(KeyCode::Char('A'))]);
}

/// Delta review m2: an SGR mouse report under way when an ignored paste's
/// rest ends is decoded afresh from its first byte: it runs out and its
/// tail, coming after the rest ended, is discarded with it, not typed.
#[test]
fn a_report_under_way_at_the_end_of_a_paste_rest_is_not_typed() {
    let mut reads = vec![(0u64, b"\x1b[200~ab".to_vec())];
    let mut at = 0;
    while at < 1050 {
        at += 50;
        reads.push((at, b"x".to_vec()));
    }
    // The rest ends 100 ms after this report's first bytes.
    reads.push((1100, b"\x1b[<0;1".to_vec()));
    reads.push((1250, b";5M".to_vec()));
    reads.push((1400, b"q".to_vec()));
    let (_, log) = run(&reads);
    let typed: String = log.iter().filter_map(|(_, e)| typed_char(e)).collect();
    assert_eq!(typed, "q", "{log:?}");
}

/// Delta review m3: a string dropped at [`STR_WAIT`] whose last byte is an
/// ESC: that ESC is timed from its arrival, not from the drop. `ESC ] abc`
/// at 0, `ESC` at 50: at the drop (200 ms) the ESC has run out, so it is
/// the Esc key, and `[A` at 240 (within [`SEQ_WAIT`] of its run-out) is
/// its rest, discarded; never the Up key.
#[test]
fn a_dropped_strings_last_esc_is_timed_from_its_arrival() {
    let (_, log) = run(&[
        (0, b"\x1b]abc".to_vec()),
        (50, b"\x1b".to_vec()),
        (240, b"[A".to_vec()),
    ]);
    assert_eq!(log, vec![(200, key(KeyCode::Esc))]);
}

// Graphics (review findings 3 to 7, notes 9 and 10).

use crate::dump;
use crate::gfx::{
    self, CELL_GUESS, CELL_PX, Caps, Facts, Gfx, PicOut, Picture, Plan, Proto, Seen, Series, Slot,
    State, Ticks,
};
use crate::settings::Graphics;
use crate::shell;
use crate::tests_dash::app;
use crate::tests_s6::{Cap, mesh_screen, sixel_on};
use crate::theme::Theme;
use crate::tty::Reply;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

/// The raster attributes of a Sixel image: its width and height.
fn sixel_size(b: &[u8]) -> (usize, usize) {
    let s = String::from_utf8_lossy(b);
    let a = s.split_once("\"1;1;").unwrap().1;
    let mut f = a.split(|c: char| !c.is_ascii_digit());
    (
        f.next().unwrap().parse().unwrap(),
        f.next().unwrap().parse().unwrap(),
    )
}

fn heat_pic() -> Picture {
    Picture::Heat {
        nx: 20,
        ny: 20,
        t: (0..400).map(|k| Some(k as f32 / 400.0)).collect(),
        cur: Some((3, 4)),
        ramp: (0..64)
            .map(|k| (k as u8 * 4, 0, 255 - k as u8 * 4))
            .collect(),
        fault: (255, 0, 0),
        mark: ((255, 255, 255), (0, 0, 0)),
    }
}

/// Review finding 4 (RV6-7): absurd cell sizes from the terminal's answer
/// (0, 1, 65535) and from the kernel are clamped to 4 to 64 px a side; a
/// zero answer is no answer. The kernel's window size wins over the
/// answer, and a new one (a font size change) is taken while images are
/// on: every image encoded again, the screen drawn whole.
#[test]
fn cell_sizes_are_clamped_and_the_kernel_wins() {
    let ok = |c: (u16, u16)| {
        (CELL_PX.0..=CELL_PX.1).contains(&c.0) && (CELL_PX.0..=CELL_PX.1).contains(&c.1)
    };
    for cell in [
        (1u16, 1u16),
        (2, 4),
        (30, 60),
        (200, 400),
        (65535, 65535),
        (65535, 1),
        (1, 65535),
    ] {
        let mut s = Seen::default();
        s.take(&Reply::CellPx(cell.0, cell.1));
        s.take(&Reply::Da1(vec![62, 4]));
        let c = s.decide(None, false, Some((100, 30)), None).unwrap();
        assert!(ok(c.cell), "{cell:?}: {:?}", c.cell);
        // A kernel window of absurd size too.
        for k in [(1u16, 1u16), (65535, 65535), (100, 65535)] {
            if let Ok(c) = s.decide(None, false, Some((100, 30)), Some(k)) {
                assert!(ok(c.cell), "{k:?}: {:?}", c.cell);
            }
        }
    }
    // Zero: not a size; auto then has none (cells), a forced one guesses.
    let mut s = Seen::default();
    s.take(&Reply::CellPx(0, 0));
    s.take(&Reply::Da1(vec![62, 4]));
    assert!(s.decide(None, false, Some((100, 30)), None).is_err());
    assert_eq!(
        s.decide(Some(Proto::Sixel), false, Some((100, 30)), None)
            .unwrap()
            .cell,
        CELL_GUESS
    );
    // The kernel's window size over the cells wins over the answer.
    let mut s = Seen::default();
    s.take(&Reply::CellPx(30, 60));
    s.take(&Reply::Da1(vec![62, 4]));
    let c = s
        .decide(None, false, Some((100, 30)), Some((800, 390)))
        .unwrap();
    assert_eq!(c.cell, (8, 13));
    // Re-read on every frame: a font size change is taken.
    let mut g = sixel_on((8, 13));
    assert!(!g.window_px(Some((800, 390)), Some((100, 30))));
    assert!(g.window_px(Some((1000, 600)), Some((100, 30))));
    assert_eq!(g.caps().unwrap().cell, (10, 20));
    assert!(!g.window_px(None, Some((100, 30))));
    assert_eq!(g.caps().unwrap().cell, (10, 20));
    // In the app: the next frame clears and writes the image again.
    let (mut a, _) = app(crate::dump::DashFixture::Idle, (140, 42));
    let cap = Cap::default();
    a.raw = Box::new(cap.clone());
    a.gfx = sixel_on((10, 20));
    a.screen = mesh_screen();
    let px = std::rc::Rc::new(std::cell::Cell::new((1400u16, 840u16)));
    let p2 = px.clone();
    a.window_px = Box::new(move || Some(p2.get()));
    a.draw();
    assert!(cap.take().contains("\x1bP9;1q"));
    a.draw();
    assert!(cap.take().is_empty());
    px.set((700, 420));
    a.draw();
    let out = cap.take();
    assert!(out.contains("\x1bP9;1q"), "{}", out.len());
    assert_eq!(a.gfx.caps().unwrap().cell, (5, 10));
}

/// Review finding 4: a Sixel image covers at most its area's rows but
/// the last, in whole six-pixel bands, for any cell size; kitty and
/// iTerm2 images are scaled to their cells by the terminal.
#[test]
fn a_sixel_image_stays_inside_its_area() {
    for cell in [(4u16, 4u16), (7, 13), (10, 20), (64, 64), (5, 64)] {
        for area in [
            Rect::new(2, 5, 60, 20),
            Rect::new(2, 5, 1, 40),
            Rect::new(0, 0, 13, 2),
        ] {
            let c = Caps {
                proto: Proto::Sixel,
                cell,
                regs: 256,
                tmux: false,
            };
            let Some(out) = gfx::encode(&heat_pic(), area, &c, 1) else {
                continue;
            };
            let (w, h) = sixel_size(&out);
            assert_eq!(w, usize::from(area.width * cell.0), "{cell:?} {area:?}");
            assert!(
                h <= usize::from((area.height - 1) * cell.1),
                "{cell:?} {area:?}: {h}"
            );
            assert_eq!(h % 6, 0);
            assert_eq!(gfx::covered(area, Proto::Sixel).height, area.height - 1);
        }
    }
    // One row: nothing to draw in.
    let c = Caps {
        proto: Proto::Sixel,
        cell: (10, 20),
        regs: 256,
        tmux: false,
    };
    assert!(gfx::encode(&heat_pic(), Rect::new(0, 0, 40, 1), &c, 1).is_none());
}

/// Review finding 6: a chart's Sixel palette has never more registers
/// than the terminal has (16 when it did not say), colours past them
/// drawn in the nearest one kept.
#[test]
fn a_sixel_palette_fits_the_registers() {
    let series: Vec<Series> = (0..20)
        .map(|k| Series {
            rgb: (k as u8 * 12, 255 - k as u8 * 12, 40),
            pts: vec![(0.0, k as f64), (1.0, k as f64 + 0.5)],
            dots: k % 2 == 0,
        })
        .collect();
    let lines = Picture::Lines {
        bg: (0, 0, 0),
        x: (0.0, 1.0),
        y: (0.0, 20.0),
        series,
        ticks: Ticks::default(),
    };
    // Unknown registers: 16.
    let mut s = Seen::default();
    s.take(&Reply::CellPx(10, 20));
    s.take(&Reply::Da1(vec![62, 4]));
    assert_eq!(s.decide(None, false, None, None).unwrap().regs, 16);
    for regs in [2u16, 16, 64, 256] {
        for pic in [&lines, &heat_pic()] {
            let c = Caps {
                proto: Proto::Sixel,
                cell: (10, 20),
                regs,
                tmux: false,
            };
            let out = gfx::encode(pic, Rect::new(0, 0, 40, 20), &c, 1).unwrap();
            let defs = String::from_utf8_lossy(&out).matches(";2;").count();
            assert!(defs <= usize::from(regs.max(5)), "{regs}: {defs}");
            if pic == &lines {
                assert!(defs <= usize::from(regs), "{regs}: {defs}");
            }
        }
    }
    // The nearest colour: a near-black series on a black background with
    // two registers is drawn in black, a near-white one in the other.
    let mut r = gfx::Raster {
        w: 3,
        h: 1,
        pal: vec![(0, 0, 0), (250, 250, 250), (10, 10, 10), (240, 240, 240)],
        px: vec![1, 2, 3],
    };
    gfx::fit(&mut r, 2);
    assert_eq!(r.pal, vec![(0, 0, 0), (250, 250, 250)]);
    assert_eq!(r.px, vec![1, 0, 1]);
}

/// Review finding 5: with kitty inside tmux, the delete of old pictures
/// goes through tmux's passthrough like the pictures (on a clear and on
/// leaving).
#[test]
fn kittys_delete_goes_through_tmux() {
    let c = Caps {
        proto: Proto::Kitty,
        cell: (10, 20),
        regs: 256,
        tmux: true,
    };
    let out = gfx::encode(&heat_pic(), Rect::new(0, 0, 20, 10), &c, 7101).unwrap();
    assert!(out.starts_with(b"\x1bPtmux;\x1b\x1b_G"));
    let del = gfx::kitty_delete();
    assert_eq!(del, b"\x1bPtmux;\x1b\x1b_Ga=d,d=A,q=2\x1b\x1b\\\x1b\\");
    assert!(gfx::leave_bytes().starts_with(&del));
    assert_eq!(Gfx::off("").clear_bytes(), del);
}

/// Review note 7: every way out writes a string terminator before the
/// terminal is put back.
#[test]
fn a_string_terminator_comes_before_the_restore() {
    let mut out = Vec::new();
    crate::app::restore_to(&mut out, || {});
    assert!(out.starts_with(gfx::ST), "{out:?}");
    let b = crate::app::restore_bytes();
    assert!(b.starts_with(gfx::ST));
    let s = String::from_utf8_lossy(&b);
    for want in [
        "\x1b[?2004l",
        "\x1b[2J",
        "\x1b[?1049l",
        "\x1b[?25h",
        "\x1b[?1000l",
    ] {
        assert!(s.contains(want), "{want:?} in {s:?}");
    }
}

/// Review note 9: on `auto`, a terminal `TERM` names as one without
/// graphics (the Linux console, `dumb`, the VT100 and VT220 families, no
/// `TERM`) is asked nothing; `on` asks it.
#[test]
fn plain_terminals_are_not_asked() {
    for t in [
        None,
        Some("linux"),
        Some("dumb"),
        Some("vt100"),
        Some("vt102"),
        Some("vt220"),
        Some("vt52"),
    ] {
        let f = Facts::of(false, t, None, false, true);
        assert!(
            matches!(gfx::plan(Graphics::Auto, &f), Plan::Cells(_)),
            "{t:?}"
        );
        assert_eq!(gfx::plan(Graphics::On, &f), Plan::Ask, "{t:?}");
    }
    for t in ["xterm-256color", "foot", "xterm-kitty", "wezterm", "vt340"] {
        let f = Facts::of(false, Some(t), None, false, true);
        assert_eq!(gfx::plan(Graphics::Auto, &f), Plan::Ask, "{t}");
    }
}

/// Coordinator item 7a: the heat map is shaded between measured points
/// (bilinear, the legend's ramp), each point marked; an invalid point
/// keeps its fault colour and nothing is interpolated across it.
#[test]
fn the_heat_map_is_smooth_and_never_across_an_invalid_point() {
    let ramp: Vec<(u8, u8, u8)> = (0..64).map(|k| (k as u8 * 4, 0, 0)).collect();
    let pic = |t: Vec<Option<f32>>, nx| Picture::Heat {
        nx,
        ny: 1,
        t,
        cur: None,
        ramp: ramp.clone(),
        fault: (0, 255, 0),
        mark: ((255, 255, 255), (0, 0, 255)),
    };
    // Two points, 0 and 1: across the row between their middles the
    // colour rises step by step through the ramp.
    let r = gfx::raster(&pic(vec![Some(0.0), Some(1.0)], 2), 200, 20, 256);
    let row: Vec<(u8, u8, u8)> = (0..200)
        .map(|x| r.pal[r.px[2 * 200 + x] as usize])
        .collect();
    let reds: Vec<u8> = row
        .iter()
        .filter(|c| c.1 == 0 && c.2 == 0)
        .map(|c| c.0)
        .collect();
    assert!(reds.windows(2).all(|w| w[0] <= w[1]), "{reds:?}");
    let distinct: std::collections::BTreeSet<u8> = reds.iter().copied().collect();
    assert!(distinct.len() > 30, "{}", distinct.len());
    // Each point marked at its middle.
    assert_eq!(r.pal[r.px[10 * 200 + 50] as usize], (0, 0, 255));
    assert_eq!(r.pal[r.px[10 * 200 + 150] as usize], (0, 0, 255));
    // 0, invalid, 1: only the two ends' colours, the fault and the marks.
    let r = gfx::raster(&pic(vec![Some(0.0), None, Some(1.0)], 3), 300, 20, 256);
    let used: std::collections::BTreeSet<(u8, u8, u8)> =
        r.px.iter().map(|&i| r.pal[i as usize]).collect();
    let allowed = [(0, 0, 0), (252, 0, 0), (0, 255, 0), (0, 0, 255)];
    assert!(used.iter().all(|c| allowed.contains(c)), "{used:?}");
    assert_eq!(r.pal[r.px[10 * 300 + 150 + 20] as usize], (0, 255, 0));
}

/// Coordinator item 7b: the zoomed temperature chart's picture carries
/// ticks at the rows of the cell form's Y labels and at the X axis's
/// ends, drawn on its left and bottom edges.
#[test]
fn the_chart_picture_has_ticks_at_the_labels() {
    let t = kiseki_time::World::new(1).now();
    let fx = dump::fixture_dir();
    let (_, mut s) = dump::dash_variants(fx, Theme::dark(), t)
        .unwrap()
        .into_iter()
        .find(|(n, _)| n == "zoom-temps")
        .unwrap();
    s.gfx_on = true;
    let mut b = Buffer::empty(Rect::new(0, 0, 140, 42));
    shell::draw(&mut b, &s, t);
    let w = s
        .pics
        .take()
        .into_iter()
        .find(|w| w.slot == Slot::Temps)
        .unwrap();
    let Picture::Lines { ticks, .. } = &w.pic else {
        panic!()
    };
    assert_eq!(ticks.x, vec![0.0, 1.0]);
    assert_eq!(ticks.y.len(), 3, "{:?}", ticks.y);
    for f in &ticks.y {
        let row = w.area.y + (f * f64::from(w.area.height) - 0.5).round() as u16;
        let label: String = (0..w.area.x - 1)
            .map(|x| b[(x, row)].symbol().to_string())
            .collect();
        assert!(
            label.trim().chars().any(|c| c.is_ascii_digit()),
            "row {row}: {label:?}"
        );
    }
    // Drawn: the tick colour on the left edge at the label rows.
    let r = gfx::raster(
        &w.pic,
        usize::from(w.area.width) * 10,
        usize::from(w.area.height) * 20,
        256,
    );
    let tick = r.pal.iter().position(|c| *c == ticks.rgb).unwrap() as u8;
    for f in &ticks.y {
        let y = ((f * r.h as f64) as usize).min(r.h - 1);
        assert_eq!(r.px[y * r.w + 1], tick, "{f}");
    }
    assert_eq!(r.px[(r.h - 2) * r.w], tick);
    assert_eq!(r.px[(r.h - 2) * r.w + r.w - 1], tick);
}

/// A terminal that takes `room` bytes, then nothing (a stalled terminal).
struct Stalled {
    room: usize,
    got: std::rc::Rc<std::cell::RefCell<Vec<u8>>>,
}

impl PicOut for Stalled {
    fn try_write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.room == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let n = b.len().min(self.room);
        self.room -= n;
        self.got.borrow_mut().extend(&b[..n]);
        Ok(n)
    }
}

/// Review finding 3: pictures are written without blocking. A terminal
/// that stops taking bytes in the middle of a picture: the frame returns
/// within the 500 ms, graphics are off for the run with a line in the
/// log, and the cut picture is ended (string terminator) before anything
/// else is written; no picture after that.
#[test]
fn a_stalled_terminal_turns_graphics_off_without_blocking() {
    let (mut a, clock) = app(crate::dump::DashFixture::Idle, (140, 42));
    let cap = Cap::default();
    a.raw = Box::new(cap.clone());
    let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    a.pic_out = Some(Box::new(Stalled {
        room: 3000,
        got: got.clone(),
    }));
    a.gfx = sixel_on((10, 20));
    a.screen = mesh_screen();
    let t0 = clock.now();
    a.draw();
    let took = clock.elapsed(t0);
    assert!(took >= gfx::SLOW && took < gfx::SLOW + ms(100), "{took:?}");
    assert_eq!(got.borrow().len(), 3000);
    assert!(matches!(a.gfx.state, State::Cells(_)), "{:?}", a.gfx.state);
    assert!(
        a.screen
            .model
            .log
            .iter()
            .any(|l| l.text.contains("graphics off")),
    );
    cap.take();
    a.draw();
    let out = cap.take();
    assert!(out.starts_with("\x1b\\"), "{:?}", &out[..out.len().min(20)]);
    assert!(!out.contains("\x1bP9;1q"));
    a.draw();
    assert!(!cap.take().starts_with("\x1b\\"));
    assert_eq!(got.borrow().len(), 3000);
    // A terminal that takes everything at once: nothing cut, still on.
    let (mut a, _) = app(crate::dump::DashFixture::Idle, (140, 42));
    a.pic_out = Some(Box::new(Stalled {
        room: usize::MAX,
        got: got.clone(),
    }));
    a.gfx = sixel_on((10, 20));
    a.screen = mesh_screen();
    a.draw();
    assert!(a.gfx.caps().is_some());
}

/// A backend that fails the test if anything asks the terminal where its
/// cursor is (crossterm answers that by reading stdin on the asking
/// thread, beside the input thread).
struct Asked(ratatui::backend::TestBackend);

impl ratatui::backend::Backend for Asked {
    type Error = <ratatui::backend::TestBackend as ratatui::backend::Backend>::Error;
    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.0.draw(content)
    }
    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.0.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.0.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<ratatui::layout::Position, Self::Error> {
        panic!("the terminal was asked for its cursor position")
    }
    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        p: P,
    ) -> Result<(), Self::Error> {
        self.0.set_cursor_position(p)
    }
    fn clear(&mut self) -> Result<(), Self::Error> {
        self.0.clear()
    }
    fn clear_region(&mut self, t: ratatui::backend::ClearType) -> Result<(), Self::Error> {
        self.0.clear_region(t)
    }
    fn size(&self) -> Result<ratatui::layout::Size, Self::Error> {
        self.0.size()
    }
    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        self.0.window_size()
    }
    fn flush(&mut self) -> Result<(), Self::Error> {
        self.0.flush()
    }
}

/// Found in the fix round's live run: ratatui's `Terminal::clear` (run
/// when the set of pictures changes, and on Ctrl-L) asked the terminal
/// for the cursor position, and crossterm read the answer from stdin on
/// the main thread for up to 2 s, taking a Ctrl-\ from the input thread.
/// The process's backend answers from what it set, never from the
/// terminal.
#[test]
fn the_terminal_is_never_asked_for_the_cursor() {
    use crate::app::NoAsk;
    let mut t = ratatui::Terminal::new(NoAsk::new(Asked(ratatui::backend::TestBackend::new(
        40, 10,
    ))))
    .unwrap();
    t.clear().unwrap();
    t.draw(|f| f.set_cursor_position((7, 3))).unwrap();
    t.clear().unwrap();
    assert_eq!(t.get_cursor_position().unwrap(), (7, 3).into());
    // The real app's terminal is on this backend.
    let real: fn(
        &crate::app::RealApp,
    )
        -> &ratatui::Terminal<NoAsk<ratatui::backend::CrosstermBackend<std::io::Stdout>>> =
        |a| a.terminal();
    let _ = real;
}
