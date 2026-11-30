// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer peripherals through the whole stack on the simulator, in
//! virtual time: fans that follow the motors' enable state.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example with `extra` appended.
fn config(test: &str, extra: &str) -> PrinterConfig {
    let mut text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("periph-{test}"));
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

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(4)),
        start: Some([100.0, 100.0, 60.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    (m, sim)
}

fn fan(m: &Machine, name: &str) -> f64 {
    m.fans().into_iter().find(|f| f.name == name).unwrap().duty
}

/// Board fan index of FAN2 on the SKR.
const FAN2: usize = 2;

fn fan_pin(sim: &SimPrinter) -> bool {
    sim.device(0).thermal().lock().unwrap().fan_on[FAN2]
}

/// A `with-motors` fan runs while the steppers are enabled (outside any
/// print), keeps running for `off-delay` after the release, then idles;
/// it cannot be set by hand.
#[test]
fn motor_fan_follows_enable_with_off_delay() {
    let cfg = config(
        "motor-fan",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { off-delay 5; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    clk.sleep(Duration::from_secs(1));
    assert_eq!(fan(&m, "bay"), 0.0);
    assert!(!fan_pin(&sim));
    assert!(m.set_fan("bay", 0.5).is_err(), "a bound fan is not manual");

    m.enable().unwrap();
    clk.sleep(Duration::from_millis(600));
    assert_eq!(fan(&m, "bay"), 1.0, "on within two reports of the enable");
    assert!(fan_pin(&sim));

    m.disable().unwrap();
    clk.sleep(Duration::from_secs(4));
    assert_eq!(fan(&m, "bay"), 1.0, "still inside off-delay");
    assert!(fan_pin(&sim));
    clk.sleep(Duration::from_millis(1600));
    assert_eq!(fan(&m, "bay"), 0.0, "off-delay over");
    assert!(!fan_pin(&sim));
    m.shutdown().unwrap();
}

/// A machine fault keeps the drivers enabled (Z holds), so the fan keeps
/// running; shutdown releases the motors and idles the fan at once.
#[test]
fn motor_fan_runs_while_faulted_and_idles_at_shutdown() {
    let cfg = config(
        "motor-fan-fault",
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors { steppers \"x\" \"y\"; duty 1; idle-duty 0; off-delay 600; } }\n",
    );
    let (m, sim) = up(&cfg);
    let clk = m.clock().clone();
    m.enable().unwrap();
    clk.sleep(Duration::from_millis(600));
    assert!(fan_pin(&sim));
    m.halt("test fault");
    assert!(matches!(m.state(), State::Faulted(_)));
    clk.sleep(Duration::from_secs(20));
    assert_eq!(fan(&m, "bay"), 1.0, "drivers still enabled while Faulted");
    assert!(fan_pin(&sim));
    m.shutdown().unwrap();
    // The idle duty was sent at shutdown, without the 600 s delay.
    clk.sleep(Duration::from_millis(100));
    assert!(!fan_pin(&sim));
}

#[test]
fn motor_fan_config_errors() {
    let load = |extra: &str| {
        let mut text =
            std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
        text.push_str(extra);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("periph-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("p{}.kdl", extra.len()));
        std::fs::write(&p, text).unwrap();
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![root().join("boards")],
            },
        )
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
    };
    let e = load("\nfan \"bay\" output=\"main:FAN2\" { with-motors { steppers \"zz\"; } }\n")
        .unwrap_err();
    assert!(e.contains("names stepper `zz`"), "{e}");
    let e = load(
        "\nfan \"bay\" output=\"main:FAN2\" { with-motors; heater \"hotend\"; on-above 50; }\n",
    )
    .unwrap_err();
    assert!(e.contains("cannot both set one fan"), "{e}");
    let e = load("\nfan \"bay\" output=\"main:FAN2\" { with-motors { duty 2; } }\n").unwrap_err();
    assert!(e.contains("outside 0..=1"), "{e}");
}
