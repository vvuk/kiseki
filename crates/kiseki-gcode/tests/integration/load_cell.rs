// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `LOAD_CELL_READ` on the Sovol SV06 ACE (`sovol-sv06-ace.kdl`) on the
//! simulator, in virtual time: the reply summarises the toolhead's load
//! cell, a missing chip shows as failed readings, and a parse error names
//! the usage.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::{GcodeError, Interpreter};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use std::path::Path;

#[test]
fn load_cell_read_replies_with_the_summary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/sovol-sv06-ace.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([110.0, 110.0, 20.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    let r = it
        .run_line(&m, "LOAD_CELL_READ SECONDS=2", 1)
        .unwrap()
        .unwrap();
    println!("{r}");
    let lines: Vec<&str> = r.lines().collect();
    assert_eq!(lines.len(), 5, "{r}");
    assert!(
        lines[0].starts_with("load cell `nozzle`: 16")
            && lines[0].ends_with(" readings in 2.0 s, 80 SPS configured, 0 failed, 0 dropped"),
        "{r}"
    );
    assert!(
        lines[1].starts_with("interval of good readings: mean 12.50"),
        "{r}"
    );
    assert!(lines[1].contains(", 80.0 readings/s,"), "{r}");
    assert!(lines[2].starts_with("raw: mean -2000"), "{r}");
    assert!(lines[3].starts_with("drift: "), "{r}");
    assert_eq!(
        lines[4],
        "failed: no-data-ready 0, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0"
    );
    // A missing chip.
    sim.load_cells()[0].lock().unwrap().fault = kiseki_sim::SimLoadCellFault::Missing;
    let r = it
        .run_line(&m, "LOAD_CELL_READ LOAD_CELL=nozzle SECONDS=1", 2)
        .unwrap()
        .unwrap();
    assert!(r.contains("\nraw: no good reading\n"), "{r}");
    assert!(r.contains("failed: no-data-ready 2"), "{r}");
    match it.run_line(&m, "LOAD_CELL_READ SECONDS=0", 3) {
        Err(GcodeError::Parse { line: 3, msg }) => {
            assert!(msg.contains("SECONDS must be more than 0"), "{msg}")
        }
        r => panic!("{r:?}"),
    }
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// `M999` whose load-cell configuration is refused: the machine recovers
/// and the reply says why the load cell is not configured.
#[test]
fn m999_replies_with_a_load_cell_that_failed_to_configure() {
    use kiseki_proto::EndpointId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/sovol-sv06-ace.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let tool = cfg.load_cells[0].device;
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([110.0, 110.0, 20.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    // The first configuration (bring-up) passes, later ones are refused.
    let n = std::sync::Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    sim.device(tool).hook_requests(Some(Box::new(move |key, _| {
        if key != kiseki_proto::LoadCellConfigEp::REQ_ID || c.fetch_add(1, Ordering::SeqCst) == 0 {
            kiseki_sim::RequestFate::Pass
        } else {
            kiseki_sim::RequestFate::answer(&Err::<(), _>(
                kiseki_proto::LoadCellError::NoSuchLoadCell,
            ))
        }
    })));
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.halt("test");
    let mut it = Interpreter::default();
    let r = it.run_line(&m, "M999", 1).unwrap().unwrap_or_default();
    assert!(
        r.starts_with(
            "load cell `nozzle` on device `toolhead`: this firmware image has no load cell"
        ),
        "{r}"
    );
    assert_eq!(n.load(Ordering::SeqCst), 2);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// `LOAD_CELL_CALIBRATE_DELAY` on the load-cell SV06 ACE
/// (`configs/sim/sovol-sv06-ace-load-cell.kdl`, copied so the saved data
/// goes to a scratch directory): the reply gives both speeds' contacts
/// and the saved delay.
#[test]
fn load_cell_calibrate_delay_replies_and_saves() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lc-delay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("p.kdl"),
        "format-version 1\ninclude \"sovol-sv06-ace-load-cell.kdl\"\n",
    )
    .unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            dir.join("p.kdl"),
            &LoadOptions {
                include_dirs: vec![root.join("configs/sim")],
                board_dirs: vec![root.join("configs/boards")],
                ..LoadOptions::default()
            },
        )
        .unwrap(),
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([110.0, 110.0, 6.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    it.run_line(&m, "G28", 1).unwrap();
    let r = it
        .run_line(&m, "LOAD_CELL_CALIBRATE_DELAY SAMPLES=3", 2)
        .unwrap()
        .unwrap();
    println!("{r}");
    let lines: Vec<&str> = r.lines().collect();
    assert_eq!(lines.len(), 5, "{r}");
    assert_eq!(lines[0], "load cell `nozzle` sample delay:");
    assert!(
        lines[1].starts_with("at 1 mm/s: 3 touches, mean contact Z "),
        "{r}"
    );
    assert!(
        lines[2].starts_with("at 2 mm/s: 3 touches, mean contact Z "),
        "{r}"
    );
    assert!(lines[3].starts_with("delay error "), "{r}");
    assert!(lines[3].contains("sample-delay 6.25 ms -> "), "{r}");
    assert!(lines[3].contains(" +- "), "{r}");
    assert!(lines[4].contains("Z is no longer homed"), "{r}");
    assert_eq!(m.homed(), [true, true, false]);
    let saved = std::fs::read_to_string(dir.join("p.saved-data.kdl")).unwrap();
    assert!(saved.contains("sample-delay"), "{saved}");
    drop(m);
    sim.stop();
}
