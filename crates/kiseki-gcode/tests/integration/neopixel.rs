// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chains (`neopixel`, `SET_LED` with colours) end to end
//! on the simulator, in virtual time: the colours the simulated chain
//! decodes from the waveform the firmware's encoder makes (chunking,
//! atomic latch, latest wins, colour orders, brightness cap), print-time
//! ordering and the errors.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example with `extra` appended.
fn load(test: &str, extra: &str) -> PrinterConfig {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    // The example's own chain, if any, is replaced by the test's.
    if let Some(i) = text.find("\nneopixel ") {
        let end = text[i + 1..]
            .find("\n}")
            .map_or(text.len(), |j| i + 1 + j + 2);
        text.replace_range(i..end, "");
    }
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gneo-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
        },
    )
    .unwrap()
}

fn spawn(cfg: &PrinterConfig) -> Result<(Machine, SimPrinter), MachineError> {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(2)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default())?;
    Ok((m, sim))
}

/// What the chain shows (wire order), after letting frames settle.
fn shown(m: &Machine, sim: &SimPrinter) -> Vec<u8> {
    m.clock().sleep(Duration::from_millis(50));
    let o = sim.device(0).outputs();
    assert_eq!(o.leds.errors, 0, "waveform or timing errors");
    o.leds.shown
}

fn frames(sim: &SimPrinter) -> usize {
    sim.device(0).outputs().leds.frames.len()
}

/// 20 RGB LEDs (60 bytes: two chunks), GRB order, brightness cap 0.5.
#[test]
fn colours_ranges_order_and_cap() {
    let cfg = load(
        "basic",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 20; max-brightness 0.5; default 0 0 1; }\n",
    );
    let (m, sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    // Default: blue at the cap on every LED, GRB on the wire.
    assert_eq!(shown(&m, &sim), [0u8, 0, 128].repeat(20));
    it.run_line(&m, "SET_LED LED=bar RED=1 GREEN=0.2", 1)
        .unwrap();
    assert_eq!(shown(&m, &sim), [26u8, 128, 0].repeat(20));
    it.run_line(&m, "set_led led=bar index=3 blue=1", 2)
        .unwrap();
    let mut want = [26u8, 128, 0].repeat(20);
    want[6..9].copy_from_slice(&[0, 0, 128]);
    assert_eq!(shown(&m, &sim), want);
    it.run_line(&m, "SET_LED LED=bar RANGE=19-20 GREEN=1", 3)
        .unwrap();
    want[54..60].copy_from_slice(&[128, 0, 0, 128, 0, 0]);
    assert_eq!(shown(&m, &sim), want);
    assert_eq!(
        m.neopixels()[0].colors[2],
        [0.0, 0.0, 1.0, 0.0],
        "status before the cap"
    );
    // The only light: LED= may be left out.
    it.run_line(&m, "SET_LED RED=0", 4).unwrap();
    assert_eq!(shown(&m, &sim), vec![0u8; 60]);

    // Errors change nothing and send nothing.
    let before = frames(&sim);
    for (i, bad) in [
        "SET_LED LED=bar INDEX=21 RED=1",
        "SET_LED LED=bar INDEX=0 RED=1",
        "SET_LED LED=bar RANGE=5-3 RED=1",
        "SET_LED LED=bar RED=1.5",
        "SET_LED LED=bar WHITE=1",
        "SET_LED LED=bar BRIGHTNESS=1",
        "SET_LED LED=bar BRIGHTNESS=1 RED=1",
        "SET_LED LED=nope RED=1",
        "SET_LED LED=bar",
    ]
    .iter()
    .enumerate()
    {
        assert!(it.run_line(&m, bad, 10 + i).is_err(), "`{bad}` accepted");
    }
    assert_eq!(shown(&m, &sim), vec![0u8; 60]);
    assert_eq!(frames(&sim), before);

    // Latest wins: many sets at once; the chain ends on the last, and
    // every frame it took was a whole one.
    for k in 0..30u32 {
        m.set_neopixel("bar", PixelRange::All, [f64::from(k) / 29.0, 0.0, 0.0, 0.0])
            .unwrap();
    }
    assert_eq!(shown(&m, &sim), [0u8, 128, 0].repeat(20));
    let o = sim.device(0).outputs();
    assert!(o.leds.frames.len() - before < 31);
    for (_, _, f) in &o.leds.frames[before..] {
        assert_eq!(f.len(), 60);
        assert!(f.chunks(3).all(|c| c == &f[..3]), "torn frame {f:?}");
    }
    // The reset gap between frames (500 µs at the sim's tick rate).
    for w in o.leds.frames.windows(2) {
        assert!(w[1].0.wrapping_sub(w[0].1) as i32 > 0);
    }
    m.shutdown().unwrap();
}

/// RGBW chain: white channel, RGBW order.
#[test]
fn rgbw_order() {
    let cfg = load(
        "rgbw",
        "\nneopixel \"ring\" output=\"main:Neopixel1\" { count 4; color-order \"RGBW\"; default 0 0 0 1; }\n",
    );
    let (m, sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    assert_eq!(shown(&m, &sim), [0u8, 0, 0, 255].repeat(4));
    it.run_line(
        &m,
        "SET_LED LED=ring INDEX=1 RED=1 GREEN=0.5 BLUE=0 WHITE=0",
        1,
    )
    .unwrap();
    let mut want = [0u8, 0, 0, 255].repeat(4);
    want[..4].copy_from_slice(&[255, 128, 0, 0]);
    assert_eq!(shown(&m, &sim), want);
    m.shutdown().unwrap();
}

/// A queued colour change takes effect at its print time, after the move
/// before it; while Faulted the chain still follows `SET_LED`.
#[test]
fn queued_at_print_time_and_works_while_faulted() {
    let cfg = load(
        "queued",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 3; }\n",
    );
    let (m, sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    let clk = m.clock().clone();
    assert_eq!(shown(&m, &sim), vec![0u8; 9]);
    it.run_line(&m, "M17", 1).unwrap();
    it.run_line(&m, "G28 X Y", 2).unwrap();
    it.run_line(&m, "G1 X120 Y30 F600", 3).unwrap();
    it.run_line(&m, "SET_LED LED=bar RED=1", 4).unwrap();
    clk.sleep(Duration::from_millis(500));
    assert_eq!(shown(&m, &sim), vec![0u8; 9], "before the move is done");
    m.wait_idle().unwrap();
    assert_eq!(shown(&m, &sim), [0u8, 255, 0].repeat(3), "after the move");

    m.halt("test fault");
    assert!(matches!(m.state(), State::Faulted(_)));
    clk.sleep(Duration::from_millis(100));
    it.run_line(&m, "SET_LED LED=bar BLUE=1", 5).unwrap();
    assert_eq!(shown(&m, &sim), [0u8, 0, 255].repeat(3), "while faulted");
    m.shutdown().unwrap();
}

/// A chain longer than the device's frame buffer is refused at bring-up.
#[test]
fn chain_beyond_the_device_buffer_is_refused() {
    let cfg = load(
        "long",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 100; }\n",
    );
    let Err(e) = spawn(&cfg) else {
        panic!("100 RGB LEDs accepted");
    };
    let e = e.to_string();
    assert!(e.contains("300 bytes") && e.contains("85 LEDs"), "{e}");
}

/// The Ender 3 example without its heaters, fans and toolhead (and so
/// without its extruder stepper), so the device that carries the chain
/// has nothing else (review finding 1: the chain used to be dropped
/// silently when the thermal bring-up skipped the device).
fn load_chain_only(test: &str, extra: &str) -> PrinterConfig {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let a = text.find("\nheater \"hotend\"").unwrap();
    let b = text.find("// An addressable LED strip").unwrap();
    text.replace_range(a..b, "\n");
    for start in ["\nstepper \"extruder\"", "\ntoolhead \"t0\""] {
        let i = text.find(start).unwrap();
        let end = text[i + 1..].find("\n}\n").unwrap() + i + 1 + 3;
        text.replace_range(i..end, "\n");
    }
    let marker = "\nneopixel ";
    if let Some(i) = text.find(marker) {
        let end = text[i + 1..]
            .find("\n}")
            .map_or(text.len(), |j| i + 1 + j + 2);
        text.replace_range(i..end, "");
    }
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gneo-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn a_chain_on_a_device_with_nothing_else_is_set_up() {
    let cfg = load_chain_only(
        "alone",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 4; default 0 0 1; }\n",
    );
    assert!(cfg.heaters.is_empty() && cfg.fans.is_empty() && cfg.leds.is_empty());
    let (m, sim) = spawn(&cfg).unwrap();
    assert_eq!(m.neopixels().len(), 1);
    assert_eq!(shown(&m, &sim), [0u8, 0, 255].repeat(4));
    let mut it = Interpreter::default();
    it.run_line(&m, "SET_LED LED=bar RED=1", 1).unwrap();
    assert_eq!(shown(&m, &sim), [0u8, 255, 0].repeat(4));
}

#[test]
fn a_chain_the_device_cannot_hold_is_refused_on_a_device_with_nothing_else() {
    let cfg = load_chain_only(
        "alone-long",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 100; }\n",
    );
    let Err(e) = spawn(&cfg) else {
        panic!("100 RGB LEDs accepted");
    };
    let e = e.to_string();
    assert!(e.contains("300 bytes") && e.contains("85 LEDs"), "{e}");
}

/// `SET_LED` without `LED=` resolves per kind (PROPOSED rule): the
/// BRIGHTNESS form means the only `led`, the colour form the only
/// `neopixel`, so adding one kind to a printer does not break the lines
/// written for the other. Ambiguity inside a kind stays an error.
#[test]
fn led_name_is_resolved_per_kind() {
    let cfg = load(
        "kinds",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 4; }\nled \"lamp\" output=\"main:FAN2\"\n",
    );
    let (m, sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    it.run_line(&m, "SET_LED BRIGHTNESS=1", 1).unwrap();
    it.run_line(&m, "SET_LED RED=1", 2).unwrap();
    assert_eq!(shown(&m, &sim), [0u8, 255, 0].repeat(4));
    let lamp = m.leds();
    assert!((lamp[0].brightness - 1.0).abs() < 1e-9, "{lamp:?}");
    // Each form refuses the other kind's name.
    let e = it.run_line(&m, "SET_LED LED=lamp RED=1", 3).unwrap_err();
    assert!(e.to_string().contains("single-colour"), "{e}");
    let e = it
        .run_line(&m, "SET_LED LED=bar BRIGHTNESS=1", 4)
        .unwrap_err();
    assert!(e.to_string().contains("neopixel"), "{e}");
    m.shutdown().unwrap();

    // Two of a kind: named, for that kind only.
    let cfg = load_chain_only(
        "kinds2",
        "\nneopixel \"a\" output=\"main:Neopixel1\" { count 2; }\nled \"l1\" output=\"main:FAN0\"\nled \"l2\" output=\"main:FAN1\"\n",
    );
    let (m, _sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    let e = it.run_line(&m, "SET_LED BRIGHTNESS=1", 1).unwrap_err();
    let e = e.to_string();
    assert!(
        e.contains("l1") && e.contains("l2") && !e.contains("`a`"),
        "{e}"
    );
    it.run_line(&m, "SET_LED GREEN=1", 2).unwrap();
    m.shutdown().unwrap();

    // None of the kind: say so.
    let cfg = load(
        "kinds0",
        "\nneopixel \"a\" output=\"main:Neopixel1\" { count 2; }\n",
    );
    let (m, _sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    let e = it.run_line(&m, "SET_LED BRIGHTNESS=1", 1).unwrap_err();
    assert!(e.to_string().contains("no led is configured"), "{e}");
    m.shutdown().unwrap();
}

/// An INDEX or RANGE that is not a number, or beyond what any chain
/// holds, says which (review finding 7); an index beyond this chain is
/// the machine's error naming the chain.
#[test]
fn index_errors_say_what_is_wrong() {
    let cfg = load(
        "index",
        "\nneopixel \"bar\" output=\"main:Neopixel1\" { count 4; }\n",
    );
    let (m, _sim) = spawn(&cfg).unwrap();
    let mut it = Interpreter::default();
    let err = |it: &mut Interpreter, l: &str| it.run_line(&m, l, 1).unwrap_err().to_string();
    let e = err(&mut it, "SET_LED LED=bar INDEX=99999999 RED=1");
    assert!(e.contains("beyond") && !e.contains("from 1"), "{e}");
    let e = err(&mut it, "SET_LED LED=bar RANGE=1- RED=1");
    assert!(e.contains("whole number") && e.contains("`1-`"), "{e}");
    let e = err(&mut it, "SET_LED LED=bar INDEX=1.5 RED=1");
    assert!(e.contains("whole number"), "{e}");
    let e = err(&mut it, "SET_LED LED=bar INDEX=-1 RED=1");
    assert!(e.contains("whole number"), "{e}");
    let e = err(&mut it, "SET_LED LED=bar INDEX=0 RED=1");
    assert!(e.contains("from 1"), "{e}");
    let e = err(&mut it, "SET_LED LED=bar INDEX=5 RED=1");
    assert!(e.contains("bar") || e.contains('4'), "{e}");
    m.shutdown().unwrap();
}

/// Print-time ordering with input shaping on: the devices run the shaper's
/// common delay `D` behind the plan and a queued colour change fires `D`
/// later (docs/host-architecture.md "Input shaping"). That is the centre
/// of the shaped motion: the last steps (the shaper's tail, at most its
/// span) can still follow it, as for M104/M106. Checked against the same
/// move without shaping: there the frame starts after the last step; with
/// shaping it starts later relative to the move's start (D later), and
/// still before the end of the tail.
#[test]
fn queued_colour_follows_a_shaped_move() {
    let base =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    // Device ticks: the simulator's default tick rate.
    let tick_hz = 10_000_000.0;
    // (first step, last step, red frame start) of one move and a colour
    // change queued behind it.
    let run = |name: &str, shaped: bool| -> (u32, u32, u32) {
        let mut text = base.clone();
        if shaped {
            for (axis, f) in [("40", "15"), ("35", "12")] {
                text = text.replacen(
                    &format!("// input-shaper \"mzv\" frequency={axis} damping=0.1"),
                    &format!("input-shaper \"zvd\" frequency={f} damping=0.1"),
                    1,
                );
            }
            assert!(text.contains("input-shaper \"zvd\" frequency=15"));
        }
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gneo-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.kdl");
        std::fs::write(&p, text).unwrap();
        let cfg = PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
            },
        )
        .unwrap();
        let (sim, links) = SimPrinter::spawn(
            &cfg,
            &SimOptions {
                clock: Some(kiseki_time::World::new(2)),
                start: Some([30.0, 30.0, 4.0]),
                record_steps: true,
                ..SimOptions::default()
            },
        )
        .unwrap();
        let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
        let mut it = Interpreter::default();
        it.run_line(&m, "M17", 1).unwrap();
        it.run_line(&m, "G28 X Y", 2).unwrap();
        m.wait_idle().unwrap();
        let after_homing = sim.device(0).outputs().step_log.len();
        it.run_line(&m, "G1 X120 Y60 F3000", 3).unwrap();
        it.run_line(&m, "SET_LED RED=1", 4).unwrap();
        m.wait_idle().unwrap();
        let o = sim.device(0).outputs();
        assert_eq!(o.leds.errors, 0);
        let steps = &o.step_log[after_homing..];
        let first = steps.iter().map(|s| s.0).min().unwrap();
        let last = steps.iter().map(|s| s.0).max().unwrap();
        let (start, _, bytes) = o.leds.frames.last().unwrap().clone();
        // The example caps every channel at 0.5.
        assert_eq!(bytes[..3], [0, 128, 0], "the red frame is the last one");
        m.shutdown().unwrap();
        (first, last, start)
    };
    let (f0, l0, s0) = run("plain", false);
    assert!(s0 >= l0, "unshaped: frame at {s0}, last step at {l0}");
    let (f1, l1, s1) = run("shaped", true);
    let ms = |t: u32| f64::from(t) / tick_hz * 1e3;
    let (late0, late1) = (ms(s0 - f0), ms(s1.wrapping_sub(f1)));
    // Shaped: later than unshaped (the common delay is tens of ms) ...
    assert!(
        late1 > late0 + 15.0,
        "unshaped {late0} ms, shaped {late1} ms"
    );
    // ... and not later than the end of the shaped tail (span < 100 ms).
    assert!(
        ms(s1) + 100.0 >= ms(l1),
        "frame at {} ms, last step {} ms",
        ms(s1),
        ms(l1)
    );
}
