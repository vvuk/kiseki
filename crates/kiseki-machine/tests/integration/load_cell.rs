// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The SV06 ACE's load cell on the simulator, in virtual time: bring-up
//! configures it, `load_cell_read` summarises its raw readings (rate,
//! noise, drift, failures), recover configures it again, and an image
//! without the reader is a bring-up warning and a refused read.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::PrinterConfig;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{EndpointId, LoadCellConfigEp, LoadCellError, LoadCellStream, LoadCellStreamEp};
use kiseki_sim::{RequestFate, SimLoadCellFault, SimLoadCellSpec};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn sv06() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap(),
    )
}

/// The SV06 ACE spawned, `hook` answering the toolhead's load-cell
/// configurations (`None`: as the device does), brought up; the number of
/// configurations the toolhead was sent so far.
fn start(
    so: &SimOptions,
    refuse: Option<LoadCellError>,
) -> (Machine, SimPrinter, Arc<Mutex<usize>>) {
    let cfg = sv06();
    let tool = cfg.load_cells[0].device;
    let (sim, links) = SimPrinter::spawn(&cfg, so).unwrap();
    let n = Arc::new(Mutex::new(0usize));
    let c = n.clone();
    sim.device(tool).hook_requests(Some(Box::new(move |key, _| {
        if key != LoadCellConfigEp::REQ_ID {
            return RequestFate::Pass;
        }
        *c.lock().unwrap() += 1;
        match refuse {
            Some(e) => RequestFate::answer(&Err::<(), _>(e)),
            None => RequestFate::Pass,
        }
    })));
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    (m, sim, n)
}

#[test]
fn bring_up_configures_the_load_cell_and_a_read_summarises_it() {
    let so = SimOptions {
        load_cell_spec: Some(SimLoadCellSpec {
            drift_per_s: 50.0,
            ..Default::default()
        }),
        ..sim_opts([110.0, 110.0, 20.0])
    };
    let (m, sim, configs) = start(&so, None);
    assert_eq!(*configs.lock().unwrap(), 1, "bring-up configures it once");
    assert!(
        !m.warnings().iter().any(|w| w.contains("load cell")),
        "{:?}",
        m.warnings()
    );
    let r = m.load_cell_read(None, 10.0).unwrap();
    println!("{r:?}");
    let s = &r.summary;
    assert_eq!((r.name.as_str(), r.rate_sps, r.dropped), ("nozzle", 80, 0));
    // 80 SPS for 10 s (the window's edges may cut one either way).
    assert!((799..=801).contains(&s.count), "{s:?}");
    assert_eq!(s.failed_total(), 0);
    let (mean, lo, hi) = s.interval_s.unwrap();
    // The device clock drifts 75 ppm; one reader poll (0.5 ms) of jitter.
    assert!((mean - 0.0125).abs() < 5e-6, "{mean}");
    assert!(lo > 0.0115 && hi < 0.0135, "{lo} {hi}");
    let raw = s.raw.unwrap();
    // ±300 uniform noise (173 rms) on a ramp of 50 counts/s (500 counts
    // over the read, 144 rms about its mean): 225 rms about the mean. The
    // slope of 800 readings over 10 s with that noise is good to about
    // 130 counts/min (one standard deviation).
    assert!((raw.std_dev - 225.0).abs() < 20.0, "{raw:?}");
    assert!(raw.max - raw.min <= 600 + 50 * 11, "{raw:?}");
    assert!(f64::from(raw.min) <= raw.mean && raw.mean <= f64::from(raw.max));
    assert!(
        (raw.drift_per_min.unwrap() - 3000.0).abs() < 400.0,
        "{raw:?}"
    );
    // The nozzle never touched the bed.
    let lc = sim.load_cells()[0].clone();
    assert_eq!(lc.lock().unwrap().max_penetration, 0.0);

    // A missing chip: every reading failed, by kind.
    lc.lock().unwrap().fault = SimLoadCellFault::Missing;
    let r = m.load_cell_read(Some("nozzle"), 1.0).unwrap();
    println!("{r:?}");
    assert!(r.summary.raw.is_none(), "{r:?}");
    assert!(r.summary.failed[0] >= 20, "{r:?}");
    assert_eq!(r.summary.failed_total(), r.summary.count);
    lc.lock().unwrap().fault = SimLoadCellFault::None;

    // Refusals: a name that is not there, a time out of range.
    let e = m.load_cell_read(Some("bed"), 1.0).unwrap_err().to_string();
    assert!(
        e.contains("no load cell `bed`") && e.contains("`nozzle`"),
        "{e}"
    );
    for t in [0.0, -1.0, 121.0, f64::NAN] {
        assert!(m.load_cell_read(None, t).is_err(), "{t}");
    }
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn recover_configures_the_load_cell_again() {
    let (m, sim, configs) = start(&sim_opts([110.0, 110.0, 20.0]), None);
    assert_eq!(*configs.lock().unwrap(), 1);
    let tool = m.config().load_cells[0].device;
    sim.device(tool).inject_fault(
        kiseki_proto::Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::Late,
            severity: kiseki_proto::Severity::StopMotion,
            tick: 0,
            detail: 0,
        },
        false,
    );
    m.clock().sleep(std::time::Duration::from_millis(20));
    m.recover().unwrap();
    assert_eq!(*configs.lock().unwrap(), 2, "recover configures it again");
    // The chip was reset: the first readings come after its settling time
    // (50 ms at 80 SPS, four readings fewer).
    let r = m.load_cell_read(None, 1.0).unwrap();
    assert!((75..=78).contains(&r.summary.count), "{r:?}");
    assert_eq!(r.summary.failed_total(), 0);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn an_image_without_the_reader_is_a_warning_and_a_refused_read() {
    let (m, sim, _) = start(
        &sim_opts([110.0, 110.0, 20.0]),
        Some(LoadCellError::NoSuchLoadCell),
    );
    // The machine runs.
    assert_eq!(m.state(), State::Configured);
    let w = m
        .warnings()
        .iter()
        .find(|w| w.contains("load cell `nozzle` on device `toolhead`"))
        .cloned()
        .unwrap_or_else(|| panic!("{:?}", m.warnings()));
    assert!(w.contains("no load cell") && w.contains("rebuild"), "{w}");
    // The rebuild names the device and the config file; the host's layers
    // are not repeated.
    let file = m.config().file.display().to_string();
    assert!(
        w.contains(&format!(
            "`cargo fw build --config {file} --device toolhead`"
        )),
        "{w}"
    );
    assert!(!w.contains("invalid:") && !w.contains('<'), "{w}");
    let e = m.load_cell_read(None, 1.0).unwrap_err().to_string();
    assert!(
        e.contains("load cell `nozzle` is not configured") && e.contains("rebuild"),
        "{e}"
    );
    assert!(!e.contains("load cell 0: configuration refused"), "{e}");
    m.shutdown().unwrap();
    sim.stop();
}

type Hook = Arc<Mutex<Box<dyn FnMut(kiseki_proto::WireKey, &[u8]) -> RequestFate + Send>>>;

/// The SV06 ACE with `hook` deciding the fate of every toolhead request
/// (key, body), brought up.
fn start_hooked(so: &SimOptions, hook: Hook) -> (Machine, SimPrinter) {
    let cfg = sv06();
    let tool = cfg.load_cells[0].device;
    let (sim, links) = SimPrinter::spawn(&cfg, so).unwrap();
    sim.device(tool)
        .hook_requests(Some(Box::new(move |key, body| {
            (hook.lock().unwrap())(key, body)
        })));
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    (m, sim)
}

fn pass() -> Hook {
    Arc::new(Mutex::new(Box::new(|_, _| RequestFate::Pass)))
}

/// A device fault the machine notices, for a recover.
fn fault(sim: &SimPrinter, m: &Machine) {
    let tool = m.config().load_cells[0].device;
    sim.device(tool).inject_fault(
        kiseki_proto::Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::Late,
            severity: kiseki_proto::Severity::StopMotion,
            tick: 0,
            detail: 0,
        },
        false,
    );
    m.clock().sleep(Duration::from_millis(20));
    let _ = m.status();
}

/// The board says 80 SPS, the chip runs at 10 (its RATE pin low): the
/// reader reports a missing data-ready each 37.5 ms (three periods)
/// without a conversion, two between good readings. The interval of the
/// good readings is the chip's 100 ms, 10 readings/s.
#[test]
fn a_chip_slower_than_the_board_says_shows_its_own_rate() {
    let so = SimOptions {
        load_cell_chip_rate_sps: Some(10.0),
        ..sim_opts([110.0, 110.0, 20.0])
    };
    let (m, sim) = start_hooked(&so, pass());
    // Past the 10 SPS chip's 0.4 s settling after the configuration.
    m.clock().sleep(Duration::from_millis(500));
    let r = m.load_cell_read(None, 10.0).unwrap();
    println!("{r:?}");
    let s = &r.summary;
    let good = s.raw.unwrap().count;
    assert!((99..=101).contains(&good), "{s:?}");
    let (mean, lo, hi) = s.interval_s.unwrap();
    // The device clock drifts 75 ppm.
    assert!((mean - 0.1).abs() < 2e-5, "{mean}");
    assert!((1.0 / mean - 10.0).abs() < 0.01, "{mean}");
    assert!(lo > 0.099 && hi < 0.101, "{lo} {hi}");
    let nd = s.failed[0];
    assert!(nd + 2 >= 2 * good && nd <= 2 * good + 2, "{s:?}");
    assert_eq!(s.failed_total(), nd);
    m.shutdown().unwrap();
    sim.stop();
}

/// A recover whose load-cell configuration is refused or lost: the
/// machine recovers and says why the load cell is not configured, once.
#[test]
fn a_failed_configuration_at_recover_is_a_warning() {
    let mode = Arc::new(Mutex::new(0));
    let md = mode.clone();
    let hook: Hook = Arc::new(Mutex::new(Box::new(move |key, _| {
        if key != LoadCellConfigEp::REQ_ID {
            return RequestFate::Pass;
        }
        match *md.lock().unwrap() {
            1 => RequestFate::answer(&Err::<(), _>(LoadCellError::NoSuchLoadCell)),
            2 => RequestFate::Lose,
            _ => RequestFate::Pass,
        }
    })));
    let (m, sim) = start_hooked(&sim_opts([110.0, 110.0, 20.0]), hook);
    assert!(m.take_warnings().is_empty());
    for (k, want) in [
        (1, "rebuild it with `cargo fw build --config "),
        (2, "timeout"),
    ] {
        *mode.lock().unwrap() = k;
        fault(&sim, &m);
        m.recover().unwrap();
        let w = m.take_warnings();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(
            w[0].starts_with("load cell `nozzle` on device `toolhead`: ") && w[0].contains(want),
            "{w:?}"
        );
        assert!(m.take_warnings().is_empty());
        let e = m.load_cell_read(None, 1.0).unwrap_err().to_string();
        assert!(e.contains("is not configured"), "{e}");
    }
    // Configured again at the next recover: no warning, a read works.
    *mode.lock().unwrap() = 0;
    fault(&sim, &m);
    m.recover().unwrap();
    assert!(m.take_warnings().is_empty());
    assert!(m.load_cell_read(None, 1.0).is_ok());
    m.shutdown().unwrap();
    sim.stop();
}

/// The machine is not held for the read: status, heaters and fans answer
/// at once meanwhile; the longest hold stays short.
#[test]
fn a_read_leaves_the_machine_free_between_polls() {
    let (m, sim) = start_hooked(&sim_opts([110.0, 110.0, 20.0]), pass());
    let heater = m.config().heaters[0].name.clone();
    let (r, waits) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "read", || m.load_cell_read(None, 5.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(1000));
        let mut waits = Vec::new();
        for _ in 0..5 {
            let t0 = m.clock().now();
            let _ = m.status();
            m.set_temperature(&heater, 50.0).unwrap();
            m.set_temperature(&heater, 0.0).unwrap();
            waits.push(m.clock().elapsed(t0));
            m.clock().sleep(Duration::from_millis(500));
        }
        (h.join().unwrap(), waits)
    });
    let r = r.unwrap();
    assert!((399..=401).contains(&r.summary.count), "{r:?}");
    assert!(
        waits.iter().all(|w| *w < Duration::from_millis(50)),
        "{waits:?}"
    );
    let (hold, at) = m.longest_lock_hold();
    assert!(hold < Duration::from_millis(500), "{hold:?} at {at:?}");
    m.shutdown().unwrap();
    sim.stop();
}

/// A halt or an abort ends a read at once: the halt faults the machine
/// (its reason), the abort leaves it as it was.
#[test]
fn a_halt_or_an_abort_ends_the_read() {
    let (m, sim) = start_hooked(&sim_opts([110.0, 110.0, 20.0]), pass());
    m.enable().unwrap();
    let state = m.state();
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "read", || {
                let t0 = m.clock().now();
                (m.load_cell_read(None, 10.0), m.clock().elapsed(t0))
            })
            .unwrap();
        m.clock().sleep(Duration::from_millis(1000));
        m.abort();
        h.join().unwrap()
    });
    assert!(
        matches!(&r.0, Err(MachineError::Refused(e)) if e.contains("aborted")),
        "{r:?}"
    );
    assert!(r.1 < Duration::from_millis(1100), "{r:?}");
    assert_eq!(m.state(), state);
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "read", || {
                let t0 = m.clock().now();
                (m.load_cell_read(None, 10.0), m.clock().elapsed(t0))
            })
            .unwrap();
        m.clock().sleep(Duration::from_millis(1000));
        m.halt("estop test");
        h.join().unwrap()
    });
    assert!(
        matches!(&r.0, Err(MachineError::Faulted(e)) if e.contains("estop test")),
        "{r:?}"
    );
    assert!(r.1 < Duration::from_millis(1100), "{r:?}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    assert!(matches!(
        m.load_cell_read(None, 1.0),
        Err(MachineError::Faulted(_))
    ));
    m.recover().unwrap();
    let r = m.load_cell_read(None, 1.0).unwrap();
    assert_eq!(r.dropped, 0, "{r:?}");
    m.shutdown().unwrap();
    sim.stop();
}

/// A lost reply to the stream's start (the device did start it): the
/// stream is turned off again before the error.
#[test]
fn a_lost_stream_start_reply_turns_the_stream_off() {
    let log: Arc<Mutex<Vec<LoadCellStream>>> = Arc::default();
    let l = log.clone();
    let hook: Hook = Arc::new(Mutex::new(Box::new(move |key, body| {
        if key != LoadCellStreamEp::REQ_ID {
            return RequestFate::Pass;
        }
        let s: LoadCellStream = kiseki_proto::decode(body).unwrap();
        let on = s.decimate != 0;
        l.lock().unwrap().push(s);
        if on {
            RequestFate::LoseReply
        } else {
            RequestFate::Pass
        }
    })));
    let (m, sim) = start_hooked(&sim_opts([110.0, 110.0, 20.0]), hook);
    let e = m.load_cell_read(None, 1.0).unwrap_err();
    assert!(matches!(e, MachineError::Device { .. }), "{e:?}");
    let sent: Vec<u16> = log.lock().unwrap().iter().map(|s| s.decimate).collect();
    assert_eq!(sent, [1, 0], "{e:?}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Reads shorter than two conversions, or with no reading at all.
#[test]
fn a_read_without_readings_says_why() {
    let (m, sim) = start_hooked(&sim_opts([110.0, 110.0, 20.0]), pass());
    let e = m.load_cell_read(None, 0.001).unwrap_err().to_string();
    assert!(
        e.contains(
            "no reading in 0.001 s, shorter than two conversions at 80 SPS: read for longer"
        ),
        "{e}"
    );
    sim.load_cells()[0].lock().unwrap().fault = SimLoadCellFault::Silent;
    let e = m.load_cell_read(None, 1.0).unwrap_err().to_string();
    assert!(
        e.contains("no reading in 1.0 s: check that the chip is powered"),
        "{e}"
    );
    assert!(!e.contains('('), "{e}");
    m.shutdown().unwrap();
    sim.stop();
}
