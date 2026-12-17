// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stage 5, last fix round: the delta review's experiments, adopted
//! (the decoder in front of the stop's keys, through the input core),
//! and the armed chip at every size.

#![allow(clippy::unwrap_used, clippy::panic)]

use crate::dump::{self, DashFixture};
use crate::input::{InEvent, InputCore, ToMain, classify};
use crate::shell::{self, Tab};
use crate::stop::{StopLine, StopNote};
use crate::theme::Theme;
use crate::tty::{Decoder, SEQ_WAIT};
use kiseki_cli::client::Fail;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use std::time::{Duration, Instant};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn t0() -> Instant {
    kiseki_time::World::new(1).now()
}

fn stops(evs: &[Event]) -> usize {
    evs.iter()
        .filter(|e| classify(e) == Some(InEvent::StopKey))
        .count()
}

/// Reads at times (ms, bytes, the read filled its buffer) through the
/// decoder and the input core, the input thread's 25 ms ticks between
/// them: how many stops were fired (NOT sent: the line is down), and
/// the events.
fn fires(reads: &[(u64, &[u8], bool)]) -> (usize, Vec<String>) {
    let t = t0();
    let mut d = Decoder::new();
    let mut c = InputCore::new(StopLine::new(
        Box::new(|| Err(Fail::no_daemon("refused (test)"))),
        t,
    ));
    let mut n = 0;
    let mut log = Vec::new();
    let mut last = 0;
    let mut take = |at: u64, evs: Vec<Event>, log: &mut Vec<String>, n: &mut usize| {
        for e in evs {
            log.push(format!("{at}: {e:?}"));
            for m in c.step(classify(&e), t + ms(at)) {
                if matches!(m, ToMain::Stop(StopNote::NotSent { .. })) {
                    *n += 1;
                }
            }
        }
    };
    for (at, b, more) in reads {
        let mut s = last;
        while s + 25 < *at {
            s += 25;
            take(s, d.tick(t + ms(s)), &mut log, &mut n);
        }
        last = *at;
        take(*at, d.feed(b, *more, t + ms(*at)), &mut log, &mut n);
    }
    // A last second of ticks.
    for s in (last..last + 1000).step_by(25) {
        take(s, d.tick(t + ms(s)), &mut log, &mut n);
    }
    (n, log)
}

/// Review finding 1 (RV-1): a paste start whose end never comes, then
/// mouse motion every 100 ms (all-motion tracking) and Ctrl-\ pressed
/// twice every 0.8 s for 20 s: the paste is ignored 1 s after its start
/// marker came, whatever keeps coming, and the stop fires from then on.
#[test]
fn an_open_paste_with_a_trickle_does_not_swallow_the_stop() {
    let mut reads: Vec<(u64, Vec<u8>, bool)> = vec![(0, b"\x1b[200~".to_vec(), false)];
    let mut at = 0;
    while at < 20_000 {
        at += 100;
        reads.push((at, b"\x1b[<35;40;12M".to_vec(), false));
        if at % 800 == 0 {
            reads.push((at + 1, b"\x1c".to_vec(), false));
            reads.push((at + 200, b"\x1c".to_vec(), false));
        }
    }
    reads.sort_by_key(|r| r.0);
    let r: Vec<(u64, &[u8], bool)> = reads.iter().map(|(a, b, m)| (*a, &b[..], *m)).collect();
    let (n, log) = fires(&r);
    // The stop works from the bound on (every press after 1 s is a stop
    // key; each within 1.5 s of the one before fires).
    assert!(n >= 24, "{n} fired; events: {log:?}");
    assert!(!log.iter().any(|l| l.starts_with("801: Key")), "{log:?}");
    // The first pair (at 801 and 1000 ms) was paste text, dropped with
    // the paste: nothing of it is delivered.
    assert!(!log.iter().any(|l| l.contains("Paste(")), "{log:?}");
}

/// RV-2: 2 MiB of a paste with no end, in 4 KiB reads 1 ms apart, then
/// Ctrl-\ twice: the paste was ignored past 1 MiB (nothing of it is
/// delivered), and both presses are the stop key.
#[test]
fn the_paste_bound_at_one_mib_is_an_end() {
    let t = t0();
    let mut d = Decoder::new();
    let mut evs = d.feed(b"\x1b[200~", false, t);
    let chunk = vec![b'x'; 4096];
    for i in 0..512u64 {
        evs.extend(d.feed(&chunk, true, t + ms(i)));
    }
    evs.extend(d.feed(b"\x1c", false, t + ms(600)));
    evs.extend(d.feed(b"\x1c", false, t + ms(800)));
    assert_eq!(stops(&evs), 2, "{} events", evs.len());
    let pastes: Vec<usize> = evs
        .iter()
        .filter_map(|e| match e {
            Event::Paste(p) => Some(p.len()),
            _ => None,
        })
        .collect();
    assert_eq!(pastes, Vec::<usize>::new());
    assert_eq!(evs.len(), 2);
    assert_eq!(d.side, vec![crate::tty::Side::PasteIgnored]);
}

/// Review finding 2 (RV-3): Esc and then a bracketed paste in one read:
/// the Esc key, then the paste (its 0x1C and CRs text); Esc and a mouse
/// report in one read: Esc, then the mouse event (no tab switch).
#[test]
fn esc_then_a_paste_or_a_report_in_one_read() {
    let mut d = Decoder::new();
    let evs = d.feed(b"\x1b\x1b[200~G28\r\x1c\x1cM112\r\x1b[201~", false, t0());
    let enters = evs
        .iter()
        .filter(|e| matches!(e, Event::Key(k) if k.code == KeyCode::Enter))
        .count();
    let pastes = evs.iter().filter(|e| matches!(e, Event::Paste(_))).count();
    assert!(
        pastes == 1 && stops(&evs) == 0 && enters == 0,
        "pastes {pastes}, stops {}, enters {enters}: {evs:?}",
        stops(&evs)
    );
    // Through the input core: no stop fired, nothing armed.
    let (n, log) = fires(&[(0, b"\x1b\x1b[200~ab\x1c\x1ccd\x1b[201~", false)]);
    assert_eq!(n, 0, "{log:?}");
    let evs = Decoder::new().feed(b"\x1b\x1b[<35;10;5M", false, t0());
    assert_eq!(evs.len(), 2, "{evs:?}");
    assert!(matches!(&evs[0], Event::Key(k) if k.code == KeyCode::Esc));
    assert!(matches!(&evs[1], Event::Mouse(m) if m.kind == MouseEventKind::Moved));
    // A press after Esc too.
    let evs = Decoder::new().feed(b"\x1b\x1b[<0;10;5M\x1b[<0;10;5m", false, t0());
    assert_eq!(evs.len(), 3, "{evs:?}");
    assert!(evs.iter().skip(1).all(|e| matches!(e, Event::Mouse(_))));
}

/// Review finding 3 (RV-4): a sequence split by a pause over 100 ms (up
/// to 100 ms after its drop): its tail is dropped, never typed; a paste
/// start so split is a paste.
#[test]
fn a_split_sequence_tail_is_never_typed() {
    let t = t0();
    for (a, b) in [
        (&b"\x1b[<0;10;5"[..], &b"M"[..]),
        (b"\x1b[<0;3", b";6M"),
        (b"\x1b[2", b"00~hp\rx\x1b[201~"),
        (b"\x1b[1;5", b"A"),
        (b"\x1b[92;", b"5u"),
        (b"\x1b", b"[A"),
        (b"\x1bO", b"5A"),
    ] {
        for gap in [100u64, 150, 199] {
            let mut d = Decoder::new();
            let mut evs = d.feed(a, false, t);
            evs.extend(d.tick(t + SEQ_WAIT));
            evs.extend(d.feed(b, false, t + ms(gap)));
            evs.extend(d.tick(t + ms(5000)));
            let keys: Vec<String> = evs
                .iter()
                .filter_map(|e| match e {
                    Event::Key(k) if k.code != KeyCode::Esc => Some(format!("{:?}", k.code)),
                    _ => None,
                })
                .collect();
            assert!(keys.is_empty(), "{a:?} | {gap} ms | {b:?}: typed {keys:?}");
            if a == b"\x1b[2" {
                assert_eq!(evs, vec![Event::Paste("hp\rx".into())]);
            }
        }
    }
}

/// Review note 9 (RV-5, as the rulings change it): a lone Esc at the end
/// of a read is the Esc key at once; with the read buffer full, after
/// 100 ms. An arrow's bytes split right after its ESC: Esc, and the
/// rest is discarded, not typed.
#[test]
fn a_lone_esc_and_an_arrow_split_after_its_esc() {
    let t = t0();
    let esc = Event::Key(ratatui::crossterm::event::KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ));
    let mut d = Decoder::new();
    assert_eq!(d.feed(b"\x1b", false, t), vec![esc.clone()]);
    let mut d = Decoder::new();
    assert!(d.feed(b"\x1b", true, t).is_empty());
    assert!(d.tick(t + ms(99)).is_empty());
    assert_eq!(d.tick(t + ms(100)), vec![esc.clone()]);
    let mut d = Decoder::new();
    let mut e = d.feed(b"\x1b", false, t);
    e.extend(d.feed(b"[A", false, t + ms(1)));
    assert_eq!(e, vec![esc.clone()]);
    // A `[` typed well after Esc is a key.
    let mut d = Decoder::new();
    let mut e = d.feed(b"\x1b", false, t);
    e.extend(d.feed(b"[", false, t + ms(300)));
    assert_eq!(
        e,
        vec![
            esc,
            Event::Key(ratatui::crossterm::event::KeyEvent::new(
                KeyCode::Char('['),
                KeyModifiers::NONE
            ))
        ]
    );
}

/// RV-6: every Ctrl-\ form, twice, split at every byte across two reads
/// (the first not full), the second 0 to 150 ms later. The pair fires,
/// except where the rulings say it is lost: a read ending right after an
/// ESC is the Esc key (which disarms, as in crossterm), and a sequence
/// form cut inside by a pause of 100 ms or more is dropped (the plain
/// 0x1C form is never lost).
#[test]
fn ctrl_backslash_twice_split_everywhere() {
    let forms: [&[u8]; 7] = [
        b"\x1c",
        b"\x1b\x1c",
        b"\x1b[92;5u",
        b"\x1b[52;5u",
        b"\x1b[92;5:1u",
        b"\x1b[27;5;92~",
        b"\x1b[27;5;52~",
    ];
    let mut bad = Vec::new();
    let mut lost = 0;
    for f in forms {
        let two = [f, f].concat();
        for cut in 0..=two.len() {
            for gap in [0u64, 50, 99, 100, 150] {
                let reads: Vec<(u64, &[u8], bool)> = if cut == 0 || cut == two.len() {
                    vec![(0, &two[..], false)]
                } else {
                    vec![(0, &two[..cut], false), (gap, &two[cut..], false)]
                };
                let (n, log) = fires(&reads);
                let after_esc = cut > 0 && two[cut - 1] == 0x1b;
                let inside = cut % f.len() != 0;
                let may_lose = after_esc || (f.len() > 2 && inside && gap >= 100);
                if may_lose {
                    lost += usize::from(n == 0);
                }
                if n != 1 && !(may_lose && n == 0) {
                    bad.push(format!(
                        "{} cut {cut}/{} gap {gap}: fired {n}: {log:?}",
                        String::from_utf8_lossy(f).escape_debug(),
                        two.len()
                    ));
                }
                if f == b"\x1c" {
                    assert_eq!(n, 1, "0x1C cut {cut} gap {gap}");
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} cases:\n{}", bad.len(), bad.join("\n"));
    assert!(lost > 0);
}

/// RV-7b: random streams of whole tokens (each a read, a quarter
/// coalesced with the read before, as a busy reader or an ssh packet
/// does), 0 to 30 ms apart: exactly as many stop keys as 0x1C tokens
/// (Esc sharing a read with a paste forges none).
#[test]
fn whole_token_streams_match_the_model() {
    struct R(u64);
    impl R {
        fn n(&mut self, k: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % k
        }
    }
    let mut diff: std::collections::BTreeMap<String, usize> = Default::default();
    let mut ex = Vec::new();
    for seed in 1..3000u64 {
        let mut r = R(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut toks: Vec<Vec<u8>> = Vec::new();
        let mut want = 0;
        for _ in 0..r.n(12) + 2 {
            match r.n(6) {
                0 | 1 => {
                    toks.push(vec![0x1c]);
                    want += 1;
                }
                2 => toks.push(format!("\x1b[<35;{};{}M", r.n(200) + 1, r.n(60) + 1).into_bytes()),
                3 => toks.push(b"\x1b[200~a\x1c\x1c\rb\x1b[201~".to_vec()),
                4 => toks.push(b"\x1b[A".to_vec()),
                _ => toks.push(vec![0x1b]),
            }
        }
        let mut reads: Vec<Vec<u8>> = Vec::new();
        for b in toks {
            if !reads.is_empty() && r.n(4) == 0 {
                reads.last_mut().unwrap().extend(&b);
            } else {
                reads.push(b);
            }
        }
        let mut d = Decoder::new();
        let t = t0();
        let mut at = 0;
        let mut got = 0;
        for b in &reads {
            got += stops(&d.tick(t + ms(at)));
            got += stops(&d.feed(b, false, t + ms(at)));
            at += r.n(30);
        }
        got += stops(&d.tick(t + ms(at + 5000)));
        if got != want {
            *diff
                .entry(format!("{:+}", got as i64 - want as i64))
                .or_default() += 1;
            if ex.len() < 5 {
                ex.push(format!("seed {seed}: want {want} got {got}"));
            }
        }
    }
    assert!(diff.is_empty(), "{diff:?}\n{}", ex.join("\n"));
}

/// Review finding 4 (RV-8, as ruled): the armed state shows on the STOP
/// chip itself, in its own cells, at every size that draws the chip,
/// every fixture, the Dashboard and the Console, armed by Ctrl-\ or by a
/// click, in colour and without.
#[test]
fn the_armed_chip_differs_at_every_size() {
    let t = t0();
    let mut bad = Vec::new();
    let mut checked = 0;
    for theme in [Theme::dark(), Theme::plain()] {
        for f in [
            DashFixture::Idle,
            DashFixture::Printing,
            DashFixture::Halted,
            DashFixture::Disconnected,
        ] {
            let mut s = dump::dash(f, dump::fixture_dir(), theme, t).unwrap();
            for tab in [Tab::Dashboard, Tab::Console] {
                s.tab = tab;
                for h in [1u16, 3, 6, 12, 23, 24, 42] {
                    for w in 20u16..=160 {
                        let mut draw = |keys: Option<bool>| {
                            s.stop.armed_until = (keys == Some(true)).then_some(t + ms(1000));
                            s.stop.chip_armed_until = (keys == Some(false)).then_some(t + ms(1000));
                            let mut b = Buffer::empty(Rect::new(0, 0, w, h));
                            let d = shell::draw(&mut b, &s, t);
                            d.hits.stop().map(|r| {
                                let txt: String = (r.x..r.right())
                                    .map(|x| b[(x, r.y)].symbol().to_string())
                                    .collect();
                                (r, txt)
                            })
                        };
                        let Some((r0, idle)) = draw(None) else {
                            continue;
                        };
                        for keys in [true, false] {
                            checked += 1;
                            match draw(Some(keys)) {
                                Some((r, txt))
                                    if r == r0 && txt != idle && txt.contains("AGAIN?") => {}
                                other => bad.push(format!(
                                    "{} {f:?} {tab:?} {w}x{h} {}: idle {idle:?}, armed {other:?}",
                                    if theme.colour { "colour" } else { "plain" },
                                    if keys { "keys" } else { "chip" }
                                )),
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 10_000, "{checked}");
    assert!(
        bad.is_empty(),
        "{} of {checked}:\n{}",
        bad.len(),
        bad[..bad.len().min(20)].join("\n")
    );
}
