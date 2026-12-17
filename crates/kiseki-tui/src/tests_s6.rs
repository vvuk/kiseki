// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stage 6: terminal graphics on screens and in the app (placement in
//! every frame, detection over a fake terminal, images written and
//! cleared).

#![allow(clippy::unwrap_used, clippy::panic)]

use crate::dump::{self, DashFixture};
use crate::gfx::{ASK, Caps, Facts, Gfx, Proto, Slot, State};
use crate::settings::Graphics;
use crate::shell;
use crate::tests_dash::app;
use crate::tests_s5::{THRESHOLDS, screens};
use crate::theme::Theme;
use crate::tty::{Decoder, Side};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::rc::Rc;

/// Bytes written to the terminal, kept.
#[derive(Clone, Default)]
pub(crate) struct Cap(Rc<RefCell<Vec<u8>>>);

impl std::io::Write for Cap {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Cap {
    pub(crate) fn take(&self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut *self.0.borrow_mut())).into_owned()
    }
}

pub(crate) fn sixel_on(cell: (u16, u16)) -> Gfx {
    let mut g = Gfx::off("");
    g.state = State::On(Caps {
        proto: Proto::Sixel,
        cell,
        regs: 256,
        tmux: false,
    });
    g
}

/// Every screen at the thresholds and larger sizes with graphics on:
/// each image placed lies inside the frame's content area, below the top
/// bar, the tab strip and any banner, above the footer, clear of every
/// overlay; every slot is placed somewhere.
#[test]
fn images_never_cover_the_chrome() {
    let t = kiseki_time::World::new(1).now();
    let mut seen = std::collections::BTreeSet::new();
    let sizes: Vec<(u16, u16)> = THRESHOLDS
        .iter()
        .copied()
        .chain([(100, 30), (140, 42), (200, 60)])
        .collect();
    let mut all = screens(Theme::dark(), t);
    // Each Calibrate panel zoomed too (the resonance plot's image is the
    // zoomed form's).
    for (name, mut s) in dump::stage3_variants(dump::fixture_dir(), Theme::dark(), t).unwrap() {
        let n = s.board().map_or(0, |b| b.panels.len());
        for i in 0..n {
            if let Some(b) = s.board_mut() {
                b.focus = i;
                b.zoom = true;
            }
            all.push((format!("{name} zoom {i}"), s));
            s = dump::stage3_variants(dump::fixture_dir(), Theme::dark(), t)
                .unwrap()
                .into_iter()
                .find(|(n2, _)| *n2 == name)
                .unwrap()
                .1;
        }
    }
    for (name, mut s) in all {
        s.gfx_on = true;
        for &(w, h) in &sizes {
            let mut g = sixel_on((1, 2));
            let mut b = Buffer::empty(Rect::new(0, 0, w, h));
            let d = shell::draw(&mut b, &s, t);
            let wants = s.pics.take();
            let placed = g.place(wants, &d.covers, d.room, t);
            for p in &placed {
                let a = p.area;
                let ctx = format!("{name} {w}x{h}: {a:?} room {:?}", d.room);
                assert!(a.right() <= w && a.bottom() < h, "{ctx}");
                assert!(a.y >= 2 && a.y >= d.room.y, "{ctx}");
                assert!(a.intersection(d.room) == a, "{ctx}");
                assert!(!d.covers.iter().any(|c| c.intersects(a)), "{ctx}");
                // Never the STOP chip.
                assert!(!d.hits.stop().is_some_and(|c| c.intersects(a)), "{ctx}");
                seen.insert(format!("{:?}", p.slot));
            }
        }
    }
    for slot in [Slot::Mesh, Slot::Psd, Slot::Temps] {
        assert!(
            seen.contains(&format!("{slot:?}")),
            "{slot:?} never placed: {seen:?}"
        );
    }
}

/// The screens with an image, and the one with its zoom.
pub(crate) fn mesh_screen() -> shell::Screen {
    let t = kiseki_time::World::new(1).now();
    let fx = dump::fixture_dir();
    let mut found = None;
    for (_, mut s) in dump::stage3_variants(fx, Theme::dark(), t).unwrap() {
        s.gfx_on = true;
        let mut b = Buffer::empty(Rect::new(0, 0, 140, 42));
        shell::draw(&mut b, &s, t);
        if s.pics.take().iter().any(|w| w.slot == Slot::Mesh) {
            found = Some(s);
            break;
        }
    }
    found.unwrap()
}

/// A fake terminal: the queries go out once; its answers, fed through
/// the decoder byte by byte, decide Sixel; silence decides cells after
/// the wait and a late answer changes nothing; inside tmux nothing is
/// asked.
#[test]
fn detection_over_a_fake_terminal() {
    let plain = Facts::of(false, Some("xterm"), None, false, true);
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    let cap = Cap::default();
    a.raw = Box::new(cap.clone());
    a.start_graphics(Graphics::Auto, &plain);
    assert_eq!(cap.take().as_bytes(), ASK);
    let answer = b"\x1b[?1;0;256S\x1b[6;20;10t\x1bP>|XTerm(390)\x1b\\\x1b[?63;1;2;4;6;9;15;22c";
    let mut d = Decoder::new();
    // Answers are expected: an ESC alone at the end of a read waits for
    // its rest, as at the end of a full read.
    d.patient_until = Some(clock.now() + crate::gfx::WAIT);
    for (i, b) in answer.iter().enumerate() {
        let e = d.feed(&[*b], false, clock.now());
        assert!(e.is_empty(), "byte {i}: {e:?}");
        for x in std::mem::take(&mut d.side) {
            a.tty_side(x);
        }
    }
    assert!(
        matches!(&a.gfx.state, State::On(c) if c.proto == Proto::Sixel && c.cell == (10, 20)),
        "{:?}",
        a.gfx.state
    );
    // Silence.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    a.raw = Box::new(cap.clone());
    a.start_graphics(Graphics::Auto, &plain);
    cap.take();
    a.draw();
    assert!(matches!(a.gfx.state, State::Asking { .. }));
    clock.sleep(crate::gfx::WAIT);
    a.draw();
    assert!(matches!(a.gfx.state, State::Cells(_)), "{:?}", a.gfx.state);
    for x in [
        crate::tty::Reply::Kitty(true),
        crate::tty::Reply::Da1(vec![4]),
    ] {
        a.tty_side(Side::Reply(x));
    }
    assert!(matches!(a.gfx.state, State::Cells(_)));
    assert!(cap.take().is_empty());
    // tmux, off, no colour: nothing asked.
    for (mode, f) in [
        (
            Graphics::Auto,
            Facts::of(true, Some("screen"), None, false, true),
        ),
        (Graphics::Off, plain),
        (
            Graphics::On,
            Facts::of(false, Some("xterm"), None, false, false),
        ),
    ] {
        let (mut a, _) = app(DashFixture::Idle, (140, 42));
        a.raw = Box::new(cap.clone());
        a.start_graphics(mode, &f);
        a.draw();
        assert!(cap.take().is_empty(), "{mode:?} {f:?}");
        assert!(matches!(a.gfx.state, State::Cells(_)));
    }
}

/// The image is written after its frame at its cells; drawn again
/// nothing is written; the key reference over it clears the screen and
/// writes no image; closed, the image comes back; leaving erases it.
#[test]
fn images_are_written_and_cleared() {
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    let cap = Cap::default();
    a.raw = Box::new(cap.clone());
    a.gfx = sixel_on((2, 4));
    a.screen = mesh_screen();
    a.draw();
    let out = cap.take();
    assert!(out.contains("\x1b7\x1b["), "{}", out.len());
    assert!(out.contains("\x1bP9;1q"), "{}", out.len());
    assert!(out.ends_with("\x1b\\\x1b8"));
    a.draw();
    assert!(cap.take().is_empty());
    a.screen.help = true;
    a.draw();
    assert!(!cap.take().contains("\x1bP9;1q"));
    a.draw();
    assert!(cap.take().is_empty());
    a.screen.help = false;
    a.draw();
    assert!(cap.take().contains("\x1bP9;1q"));
    // Graphics off for the run: cleared, never written again.
    a.gfx.turn_off("test".into());
    a.draw();
    a.draw();
    assert!(!cap.take().contains("\x1bP9;1q"));
    let mut out = Vec::new();
    crate::app::restore_to(&mut out, || {});
    assert!(String::from_utf8_lossy(&out).contains("\x1b[2J"));
}
