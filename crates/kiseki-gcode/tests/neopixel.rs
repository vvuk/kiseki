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
    let mut text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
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
            board_dirs: vec![root().join("boards")],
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
