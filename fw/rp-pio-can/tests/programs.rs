// SPDX-License-Identifier: MIT OR Apache-2.0

//! The words in `programs.rs` are what the `pio` assembler makes of
//! `can.pio`.

use rp_pio_can::Sm;
use rp_pio_can::programs::{PROGRAM, setup};

#[test]
fn the_words_are_the_assembled_source() {
    let file = pio_parser::Parser::<32>::parse_file(include_str!("../src/can.pio")).unwrap();
    let mut at = 0;
    for (name, sm) in [
        ("receive", Sm::Receive),
        ("transmit", Sm::Transmit),
        ("acknowledge", Sm::Acknowledge),
    ] {
        let p = &file[name].program;
        assert_eq!(p.origin, Some(at as u8), "{name}");
        // A jump's address is relative to the program until it is loaded.
        let words: Vec<u16> = p
            .code
            .iter()
            .map(|w| if w >> 13 == 0 { w + at as u16 } else { *w })
            .collect();
        assert_eq!(PROGRAM[at..at + words.len()], words, "{name}");
        let s = setup(sm);
        // The transmitter wraps from the end of the acknowledge program to
        // its `park`.
        let (from, to) = match sm {
            Sm::Transmit => (31, 19),
            _ => (at as u8 + p.wrap.source, at as u8 + p.wrap.target),
        };
        assert_eq!((s.wrap_top, s.wrap_bottom), (from, to), "{name}");
        at += words.len();
    }
    assert_eq!(at, PROGRAM.len());
}
