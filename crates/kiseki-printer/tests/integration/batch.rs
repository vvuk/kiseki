// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `gcode.batch` and `exec --file` (binaries slice 2) on the simulated
//! Ender 3 in virtual time, through an in-process client: lookahead across
//! the lines (no stop between collinear moves, one run), refusal during a
//! job, the first-error stop, a stop (abort) and an emergency stop in the
//! middle of a batch, and the statistics report.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{BatchResult, Call, ErrorCode, GcodeBatchParams, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Out, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    _clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    /// A daemon as the one-shot builds it: no retry, no latch file, no
    /// journal. `fail`: the link source's error instead of a printer.
    fn new(seed: u64, fail: Option<&'static str>) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-batch-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..SimOptions::default()
        });
        let mut source = source;
        let source: kiseki_printer::LinkSource = Box::new(move |cfg, p| match fail {
            Some(e) => Err(e.into()),
            None => source(cfg, p),
        });
        let mut opts =
            DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(config()), source, &dir);
        opts.retry = None;
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            _clock: clock,
            daemon: Some(daemon),
            sim,
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn heaters_on(&self) -> bool {
        let g = self.sim.lock().unwrap();
        g.as_ref().is_some_and(|s| {
            s.device(0)
                .thermal()
                .lock()
                .unwrap()
                .heater_on
                .iter()
                .any(|h| *h)
        })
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

fn lines(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

fn batch(c: &LocalClient, l: &[&str], stats: bool) -> BatchResult {
    let v = c
        .call(Call::GcodeBatch(GcodeBatchParams {
            lines: lines(l),
            stats,
        }))
        .unwrap();
    serde_json::from_value(v).unwrap()
}

/// Ten collinear moves in one batch stream as one run with no stop
/// between them; the same moves as single `gcode.run` lines each end at
/// rest (one run per line).
#[test]
fn a_batch_plans_across_its_lines() {
    let r = Rig::new(11, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let b = batch(&c, &["M17", "G28", "G1 X10 Y10 F6000"], false);
    assert!(b.failed.is_none(), "{b:?}");
    let mut moves: Vec<String> = (2..=11).map(|i| format!("G1 X{} Y10", i * 10)).collect();
    moves.insert(0, "; a comment".into());
    moves.push("M114".into());
    let refs: Vec<&str> = moves.iter().map(String::as_str).collect();
    let b = batch(&c, &refs, true);
    assert!(b.failed.is_none(), "{b:?}");
    assert_eq!(b.lines, 12);
    assert_eq!(b.output.len(), 1, "{:?}", b.output);
    assert_eq!(b.output[0].line, 12);
    assert!(
        b.output[0].text.starts_with("X:110.0000 Y:10.0000"),
        "{:?}",
        b.output
    );
    let st = b.stats.unwrap();
    assert_eq!(st.moves, 10, "{st:?}");
    assert_eq!(st.queued_moves, 10, "{st:?}");
    assert_eq!(st.runs, 1, "{st:?}");
    assert_eq!(st.stops, 0, "{st:?}");
    assert!((st.distance_mm - 100.0).abs() < 1e-6, "{st:?}");
    // Collinear joins at full speed: mean entry speed well above 0.
    assert!(st.junction_mean > 50.0, "{st:?}");
    assert_eq!(st.devices.len(), 1);
    assert_eq!(st.devices[0].name, "main");
    assert!(
        st.devices[0].segments > 0 && st.devices[0].bytes > 0,
        "{st:?}"
    );
    assert!(st.machine_s > st.planned_s * 0.9, "{st:?}");
    let text = kiseki_api::text::batch_stats_lines(&st);
    assert!(
        text[0].starts_with("motion: 10 moves (10 queued), 0 dwells, 1 runs, 0 full stops"),
        "{text:?}"
    );

    // The same moves with an M400 after each (what one `gcode.run` per
    // line does): every move is a run of its own, from rest to rest.
    let mut back = Vec::new();
    for i in (1..=10).rev() {
        back.push(format!("G1 X{} Y10", i * 10));
        back.push("M400".into());
    }
    let refs: Vec<&str> = back.iter().map(String::as_str).collect();
    let st = batch(&c, &refs, true).stats.unwrap();
    assert_eq!((st.moves, st.runs), (10, 10), "{st:?}");
    assert!(st.junction_mean < 1e-6, "{st:?}");
}

#[test]
fn a_batch_stops_at_its_first_error_and_exec_batch_exits_1() {
    let r = Rig::new(12, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let b = batch(
        &c,
        &["M17", "G28", "G1 X60 F6000", "G1 X9999", "G1 X70"],
        false,
    );
    let f = b.failed.unwrap();
    assert_eq!((f.line, f.text.as_str()), (4, "G1 X9999"));
    assert_eq!(b.lines, 3);
    let x = c.state().unwrap().machine.unwrap().position[0].unwrap();
    assert!((x - 60.0).abs() < 1e-6, "{x}");
    let mut outs = Vec::new();
    let code = oneshot::exec_batch(
        &c,
        lines(&["G1 X20", "BOGUS_COMMAND_X", "G1 X30"]),
        true,
        &Signals::default(),
        &mut |o| outs.push(o),
    );
    // An unsupported command stops the batch; the statistics of what ran
    // still follow.
    assert_eq!(code, oneshot::EXIT_FAILED, "{outs:?}");
    assert!(
        matches!(&outs[0], Out::Error(e) if e.starts_with("line 2 `BOGUS_COMMAND_X`:")),
        "{outs:?}"
    );
    assert!(
        outs.iter()
            .any(|o| matches!(o, Out::Final(t) if t.starts_with("motion: 1 moves"))),
        "{outs:?}"
    );
    let mut outs = Vec::new();
    let code = oneshot::exec_batch(
        &c,
        lines(&["G1 X-50"]),
        false,
        &Signals::default(),
        &mut |o| outs.push(o),
    );
    assert_eq!(code, oneshot::EXIT_FAILED, "{outs:?}");
    assert!(
        matches!(outs.last(), Some(Out::Error(e)) if e.starts_with("line 1 `G1 X-50`:")),
        "{outs:?}"
    );
}

#[test]
fn a_batch_is_refused_while_a_job_runs() {
    let r = Rig::new(13, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let id = c.start_job_path(&root().join("configs/printers/small-print.gcode"));
    c.wait(Some(id), Duration::from_secs(600))
        .unwrap()
        .into_result()
        .unwrap();
    let e = c
        .call(Call::GcodeBatch(GcodeBatchParams {
            lines: lines(&["M114"]),
            stats: false,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(
        e.message.starts_with("gcode.batch: not while printing"),
        "{e:?}"
    );
    c.call(Call::JobCancel).unwrap();
}

/// A first stop in the middle of a batch: queue cleared, batch aborted
/// (the running move ends on the abort flag), exit 130, the rest never runs.
#[test]
fn a_stop_aborts_a_running_batch() {
    let r = Rig::new(14, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    assert!(batch(&c, &["M17", "G28"], false).failed.is_none());
    let clock = c.handle().clock().clone();
    let t0 = clock.now();
    let sig = std::sync::Arc::new(Signals::default());
    let s2 = sig.clone();
    let k = clock.clone();
    let t = clock
        .spawn("stopper", move || {
            k.sleep(Duration::from_secs(40));
            s2.stop();
        })
        .unwrap();
    let mut outs = Vec::new();
    let code = oneshot::exec_batch(
        &c,
        lines(&["G1 X200 F60", "G1 X10 F60"]),
        false,
        &sig,
        &mut |o| outs.push(o),
    );
    t.join().unwrap();
    assert_eq!(code, oneshot::EXIT_SIGNAL, "{outs:?}");
    assert!(
        clock.elapsed(t0) < Duration::from_secs(100),
        "{:?}",
        clock.elapsed(t0)
    );
    assert_eq!(c.state().unwrap().queue.running, None);
    // The 190 s of moves were cut short (abort faults the machine: the
    // position is unknown or short of the far end).
    let x = c.state().unwrap().machine.unwrap().position[0];
    assert!(x.is_none_or(|x| x < 150.0), "{x:?}");
}

/// An emergency stop in the middle of a batch ends it: the result names
/// the line it stopped on, the machine is faulted and latched.
#[test]
fn an_estop_ends_a_batch() {
    let r = Rig::new(15, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    assert!(batch(&c, &["M17", "G28"], false).failed.is_none());
    let clock = c.handle().clock().clone();
    let c2 = r.client();
    let k = clock.clone();
    let t = clock
        .spawn("estopper", move || {
            k.sleep(Duration::from_secs(30));
            c2.call(Call::Estop).unwrap();
        })
        .unwrap();
    let t0 = clock.now();
    let b = batch(&c, &["G1 X200 F60", "G1 X10 F60"], false);
    t.join().unwrap();
    assert!(clock.elapsed(t0) < Duration::from_secs(100));
    let f = b.failed.unwrap();
    assert_eq!(f.error.code, ErrorCode::Fault, "{f:?}");
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted);
    assert!(!r.heaters_on());
}

#[test]
fn a_long_batch_reports_its_line_count() {
    let r = Rig::new(13, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let mut ls = lines(&["M17", "G28"]);
    ls.extend((0..248).map(|i| format!("G1 X{} F6000", 10 + i % 5)));
    let mut outs = Vec::new();
    let code = oneshot::exec_batch(&c, ls, false, &Signals::default(), &mut |o| outs.push(o));
    assert_eq!(code, oneshot::EXIT_OK, "{outs:?}");
    let counts: Vec<usize> = outs
        .iter()
        .filter_map(|o| match o {
            Out::Lines(n) => Some(*n),
            _ => None,
        })
        .collect();
    // Never a count at a shorter step than 100 lines, ending on the total.
    assert!(!counts.is_empty(), "{outs:?}");
    assert!(counts.windows(2).all(|w| w[1] >= w[0] + 100 || w[1] == 250));
    assert_eq!(counts.last(), Some(&250), "{outs:?}");
    // At least one in-flight count (polled from the counter), not only the
    // final one from the batch result.
    assert!(counts.len() >= 2 && counts[0] < 250, "{counts:?}");
}
