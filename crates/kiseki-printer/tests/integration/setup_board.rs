// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The board editor's chip facts through the daemon API on the simulator
//! in virtual time: `setup.chips`, `setup.chip_pins` for every chip a
//! firmware is built for, and the board summary of `setup.validate` (the
//! board hash the loader computes, the pin users, a pin conflict as a
//! diagnostic).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::setup::{SetupCall, ValidateParams, ValidateResult};
use kiseki_api::setup_board::{ChipPins, ChipPinsParams, ChipsResult};
use kiseki_api::{Call, ErrorCode};
use kiseki_board::Board;
use kiseki_board::build_target::BUILD_TARGETS;
use kiseki_machine::sim::SimOptions;
use kiseki_printer::setup::{Setup, SetupOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    /// A daemon with no printer defined, the repository's boards searched.
    fn new(seed: u64) -> Rig {
        Rig::with(seed, vec![root().join("configs/boards")], None)
    }

    /// A daemon with no printer defined, with these `--board-dir`s and
    /// release package.
    fn with(seed: u64, board_dirs: Vec<PathBuf>, package: Option<PathBuf>) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-setup-board-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new(
            "setup-board",
            Err(vec![
                "printer.kdl: error: no printer is configured yet".into(),
            ]),
            source,
            &dir,
        );
        opts.retry = None;
        opts.setup = Some(Arc::new(Setup::new(
            SetupOptions {
                deploy: None,
                config: dir.join("printer.kdl"),
                board_dirs,
                include_dirs: vec![root().join("configs")],
                package,
                data: dir.join("data"),
                fw_tool: false,
                named: true,
            },
            Box::new(kiseki_machine::sim::with_model_calibration),
        )));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
        };
        r.clock.sleep(Duration::from_millis(100));
        r
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn chip_pins(c: &LocalClient, chip: &str) -> Result<ChipPins, kiseki_api::ApiError> {
    c.call(Call::Setup(SetupCall::ChipPins(ChipPinsParams {
        chip: chip.into(),
    })))
    .map(|v| serde_json::from_value(v).unwrap())
}

fn validate(c: &LocalClient, id: &str, draft: Option<&str>) -> ValidateResult {
    let drafts = draft
        .map(|t| [(format!("board:{id}"), t.to_string())].into())
        .unwrap_or_default();
    serde_json::from_value(
        c.call(Call::Setup(SetupCall::Validate(ValidateParams {
            target: format!("board:{id}"),
            drafts,
        })))
        .unwrap(),
    )
    .unwrap()
}

/// The chip list is the build table; every chip of it answers with its
/// build facts, and what the tables hold for it.
#[test]
fn every_built_chip_has_its_pins_answered() {
    let r = Rig::new(41);
    let c = r.client();
    let chips: ChipsResult =
        serde_json::from_value(c.call(Call::Setup(SetupCall::Chips)).unwrap()).unwrap();
    let names: Vec<&str> = chips.chips.iter().map(|x| x.chip.as_str()).collect();
    let table: Vec<&str> = BUILD_TARGETS.iter().map(|t| t.chip).collect();
    assert_eq!(names, table);
    for t in BUILD_TARGETS {
        let p = chip_pins(&c, &t.chip.to_ascii_lowercase()).unwrap();
        assert!(p.known, "{}", t.chip);
        let info = p.info.as_ref().unwrap();
        assert_eq!(info.rust_target, t.target());
        assert_eq!(info.build_feature, t.build_feature());
        // Each timer channel the board's own check accepts on a pin is
        // the one listed for it.
        for pin in &p.pins {
            for f in pin.functions.iter().filter(|f| f.kind == "timer") {
                let (tim, ch) = kiseki_board::timers::parse_channel(&f.name).unwrap();
                assert_eq!(
                    kiseki_board::timers::resolve(t.chip, &pin.name, tim, ch).ok(),
                    f.af,
                    "{} {} {}",
                    t.chip,
                    pin.name,
                    f.name
                );
            }
        }
        // What is not known is said: only the RP2040's list is whole.
        assert_eq!(p.pins_exact, t.chip == "RP2040", "{}", t.chip);
        assert!(p.unknown.iter().any(|u| u.contains("ADC")), "{}", t.chip);
    }
    let g0 = chip_pins(&c, "STM32G0B1CB").unwrap();
    assert!(g0.pins.iter().any(|p| p.name == "PB8"));
    let f4 = chip_pins(&c, "STM32F446ZE").unwrap();
    assert!(f4.pins.is_empty());
    assert!(f4.info.unwrap().can_bridge.is_some());
    let h7 = chip_pins(&c, "STM32H723ZE").unwrap();
    assert!(h7.info.unwrap().can_bridge.is_none());
    let none = chip_pins(&c, "NRF52840").unwrap();
    assert!(!none.known && none.pins.is_empty() && !none.unknown.is_empty());
    let e = chip_pins(&c, &"A".repeat(65)).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
}

/// For every shipped board, `setup.validate`'s summary carries the hash
/// the loader (and so the firmware build) computes, the build target of
/// its chip and its pins with their users.
#[test]
fn board_summary_matches_the_loader_for_every_shipped_board() {
    let r = Rig::new(42);
    let c = r.client();
    let dir = root().join("configs/boards");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let path = e.unwrap().path();
        let Some(id) = path
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_suffix(kiseki_board::FILE_SUFFIX))
        else {
            continue;
        };
        let Ok(b) = Board::load(&path) else {
            // An abstract base (no `mcu`) does not load alone.
            assert!(!validate(&c, id, None).loads, "{id}");
            continue;
        };
        let v = validate(&c, id, None);
        assert!(v.loads, "{id}: {:?}", v.diagnostics);
        let s = v.summary.unwrap().board.unwrap();
        assert_eq!(s.hash, format!("{:016x}", b.hash()), "{id}");
        assert_eq!(s.chip, b.mcu.chip);
        // Every shipped board has firmware but the Linux host itself.
        assert_eq!(s.target.is_none(), b.mcu.is_linux(), "{id}");
        assert!(!s.links.is_empty());
        // No board pin is used twice unless the board allows it; every
        // stepper's step pin is listed with its user.
        for st in b.steppers() {
            let p = s
                .pins
                .iter()
                .find(|p| p.pin == st.1.step.pin.as_str())
                .unwrap();
            assert!(p.users.contains(&format!("{}.step", st.0.name)), "{id}");
        }
        n += 1;
    }
    assert!(n >= 10, "{n}");
}

/// A pin used twice is a diagnostic naming both users; moving one away
/// makes the board load, with the new pin's user in the summary.
#[test]
fn a_pin_conflict_is_a_diagnostic_and_its_fix_loads() {
    let r = Rig::new(43);
    let c = r.client();
    let text =
        std::fs::read_to_string(root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"))
            .unwrap();
    let ok = validate(&c, "my-skr", Some(&text));
    assert!(ok.loads, "{:?}", ok.diagnostics);
    let s = ok.summary.unwrap().board.unwrap();
    // A use the board declares shared (the X-DIAG jumper) is listed too.
    let pc0 = s.pins.iter().find(|p| p.pin == "PC0").unwrap();
    assert_eq!(pc0.users, ["X.diag", "X-STOP"]);
    let pc2 = s.pins.iter().find(|p| p.pin == "PC2").unwrap();
    assert_eq!(pc2.users, ["Z.diag", "Z-STOP"]);
    let pc14 = s.pins.iter().find(|p| p.pin == "PC14").unwrap();
    assert_eq!(pc14.aliases, ["Z-PROBE.2"]);
    assert!(pc14.users.is_empty());

    // Z-STOP onto PWR-DET's pin.
    let clash = text.replacen(
        "input \"Z-STOP\" pin=\"PC2\"",
        "input \"Z-STOP\" pin=\"PC12\"",
        1,
    );
    assert_ne!(clash, text);
    let bad = validate(&c, "my-skr", Some(&clash));
    assert!(!bad.loads);
    let d = bad
        .diagnostics
        .iter()
        .find(|d| d.message.contains("MCU pin PC12 is used by"))
        .unwrap();
    assert!(d.message.contains("PWR-DET") && d.message.contains("Z-STOP"));
    assert_eq!(d.file.as_deref(), Some("board:my-skr"));
    assert!(d.line.is_some());
    assert!(bad.summary.is_none());

    // PC14 is free of on-board users (a header pin only).
    let fixed = text.replacen(
        "input \"Z-STOP\" pin=\"PC2\"",
        "input \"Z-STOP\" pin=\"PC14\"",
        1,
    );
    let good = validate(&c, "my-skr", Some(&fixed));
    assert!(good.loads, "{:?}", good.diagnostics);
    let s = good.summary.unwrap().board.unwrap();
    let pc14 = s.pins.iter().find(|p| p.pin == "PC14").unwrap();
    assert_eq!(pc14.users, ["Z-STOP"]);
    let pc2 = s.pins.iter().find(|p| p.pin == "PC2").unwrap();
    assert_eq!(pc2.users, ["Z.diag"]);
}

/// A timer channel the chip has but the firmware keeps for itself (TIM2 on
/// the G0B1, the device tick): the draft loads with a warning at the
/// output's line, so "valid" never hides a channel `cargo fw build`
/// refuses.
#[test]
fn a_firmware_timer_is_a_warning_at_validation() {
    let r = Rig::new(44);
    let c = r.client();
    let text =
        std::fs::read_to_string(root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"))
            .unwrap();
    let clean = validate(&c, "my-skr", Some(&text));
    assert!(
        clean.loads && clean.diagnostics.is_empty(),
        "{:?}",
        clean.diagnostics
    );
    let tim2 = text.replacen(
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\"",
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false pwm=\"TIM2_CH3\"",
        1,
    );
    assert_ne!(tim2, text);
    let v = validate(&c, "my-skr", Some(&tim2));
    assert!(v.loads, "{:?}", v.diagnostics);
    let d = v
        .diagnostics
        .iter()
        .find(|d| {
            d.message
                .contains("TIM2_CH3: TIM2 is the firmware's device tick")
        })
        .unwrap_or_else(|| panic!("{:?}", v.diagnostics));
    assert_eq!(d.severity, kiseki_api::setup::Severity::Warning);
    assert_eq!(d.line, Some(151));
}

fn validate_with(c: &LocalClient, target: &str, drafts: &[(&str, &str)]) -> ValidateResult {
    serde_json::from_value(
        c.call(Call::Setup(SetupCall::Validate(ValidateParams {
            target: target.into(),
            drafts: drafts
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        })))
        .unwrap(),
    )
    .unwrap()
}

const SKR: &str = "btt-skr-mini-e3-v3.0";

const AXIS_X: &str = "axis \"x\" {\n position-min 0\n position-max 200\n}\nstepper \"stepper-x\" motor=\"main:X\" {\n rotation-distance 40\n run-current 0.5\n}\n";
const AXIS_Y: &str = "axis \"y\" {\n position-min 0\n position-max 200\n}\nstepper \"stepper-y\" motor=\"main:Y\" {\n rotation-distance 40\n run-current 0.5\n}\n";
const AXIS_Z: &str = "axis \"z\" {\n position-min 0\n position-max 200\n}\nstepper \"stepper-z\" motor=\"main:Z\" {\n rotation-distance 8\n run-current 0.5\n}\n";

/// A new board of the user's based on a shipped board (the setup page's
/// "Based on a shipped board"): its base is found through the board
/// search, the summary says where, and the hash is the loader's for the
/// same text beside its base. A printer config on it loads. An override
/// of the shipped base in the user board directory, itself based on the
/// shipped board, is used in its place, with a warning.
#[test]
fn a_user_board_based_on_a_shipped_one_loads() {
    let r = Rig::new(44);
    let c = r.client();
    let mine = format!("format-version 1\nbased-on \"{SKR}\"\nboard {{ name \"mine\"; }}\n");
    let v = validate_with(&c, "board:my-board", &[("board:my-board", &mine)]);
    assert!(v.loads, "{:?}", v.diagnostics);
    assert!(v.diagnostics.is_empty(), "{:?}", v.diagnostics);
    let s = v.summary.unwrap().board.unwrap();
    assert_eq!(s.chip, "STM32G0B1RE");
    assert_eq!(s.bases.len(), 1);
    assert_eq!(s.bases[0].id, SKR);
    assert!(!s.bases[0].beside);
    assert!(
        s.bases[0]
            .path
            .ends_with(&format!("configs/boards/{SKR}.board.kdl")),
        "{:?}",
        s.bases
    );
    assert!(s.bases[0].shadows.is_empty());
    // The same text beside its base: the same hash.
    let together = r.dir.join("together");
    std::fs::create_dir_all(&together).unwrap();
    std::fs::copy(
        root().join(format!("configs/boards/{SKR}.board.kdl")),
        together.join(format!("{SKR}.board.kdl")),
    )
    .unwrap();
    std::fs::write(together.join("my-board.board.kdl"), &mine).unwrap();
    let b = Board::load(together.join("my-board.board.kdl")).unwrap();
    assert_eq!(s.hash, format!("{:016x}", b.hash()));

    // A printer config on it.
    let printer = format!(
        "format-version 1\ndevice \"main\" board=\"my-board\" {{\n    link \"usb\" sim=#true\n    jumper \"X-DIAG\" off\n    jumper \"Y-DIAG\" off\n    jumper \"Z-DIAG\" off\n}}\n\
         kinematics \"cartesian\" {{\n    max-velocity 200\n    max-accel 2000\n    x \"stepper-x\"\n    y \"stepper-y\"\n    z \"stepper-z\"\n}}\n\
         {}{}{}",
        AXIS_X, AXIS_Y, AXIS_Z
    );
    let p = validate_with(
        &c,
        "printer",
        &[("printer", &printer), ("board:my-board", &mine)],
    );
    assert!(p.loads, "{:?}", p.diagnostics);
    let dev = &p.summary.unwrap().devices[0];
    assert_eq!(dev.board, "my-board");

    // An override of the shipped base in the user board directory (written
    // by hand: the page writes no board of a shipped id), itself based on
    // the shipped board. The search looks there before the shipped boards
    // when they come from the release package (the tree here stands for
    // one).
    drop(r);
    let r = Rig::with(45, Vec::new(), Some(root()));
    let c = r.client();
    let over = format!("format-version 1\nbased-on \"{SKR}\"\nboard {{ revision \"9\"; }}\n");
    std::fs::create_dir_all(r.dir.join("boards")).unwrap();
    std::fs::write(r.dir.join(format!("boards/{SKR}.board.kdl")), over).unwrap();
    let o = validate_with(&c, "board:my-board", &[("board:my-board", &mine)]);
    assert!(o.loads, "{:?}", o.diagnostics);
    let s = o.summary.unwrap().board.unwrap();
    assert_eq!(s.bases.len(), 2);
    assert!(s.bases[0].beside);
    assert!(
        s.bases[0]
            .path
            .ends_with(&format!("boards/{SKR}.board.kdl"))
    );
    assert_eq!(s.bases[0].shadows.len(), 1);
    assert!(!s.bases[1].beside);
    assert_ne!(s.hash, format!("{:016x}", b.hash()));
    let w = o
        .diagnostics
        .iter()
        .find(|d| {
            d.message
                .contains(&format!("base board `{SKR}` also exists in"))
        })
        .unwrap();
    assert_eq!(w.file.as_deref(), Some("board:my-board"));
    assert_eq!(w.line, Some(2));
}
