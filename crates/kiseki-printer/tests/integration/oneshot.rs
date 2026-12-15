// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one-shot commands (`kiseki_printer::oneshot`, binaries slice 1) on
//! the simulated Ender 3 in virtual time, through an in-process client:
//! `run` by path, its exit codes (done, cancelled by another client, a
//! first and a second stop, an emergency stop), `exec` stopping at the
//! first error, bring-up once with the not-ready code and the owner hint.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, Summary, Topic, TopicsParams};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Out, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    /// A daemon as the one-shot builds it: no retry, no latch file, no
    /// journal. `fail`: the link source's error instead of a printer.
    fn new(seed: u64, fail: Option<&'static str>) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-oneshot-{}-{}",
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
            clock,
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

/// The test print, from its own directory (not the G-code directory).
fn print_file() -> PathBuf {
    root().join("configs/printers/small-print.gcode")
}

#[test]
fn run_prints_a_file_by_path_and_exits_0() {
    let r = Rig::new(1, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let mut outs = Vec::new();
    let code = oneshot::run_job(&c, &print_file(), &Signals::default(), &mut |o| {
        outs.push(o)
    });
    assert_eq!(code, oneshot::EXIT_OK, "{outs:?}");
    let jobs = outs.iter().filter(|o| matches!(o, Out::Job(..))).count();
    assert!(jobs > 3, "progress shown: {jobs}");
    // The progress lines follow the object model's deltas.
    assert_bed_heats(&outs);
    // The end line, then the heater hold summary.
    let finals: Vec<&str> = outs
        .iter()
        .filter_map(|o| match o {
            Out::Final(f) => Some(f.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        finals[0].starts_with("job done: 58 lines of 58"),
        "{finals:?}"
    );
    assert!(
        finals[1..]
            .iter()
            .any(|f| f.starts_with("  heater bed: held 60.0 °C within")),
        "{finals:?}"
    );
    assert!(matches!(outs.last(), Some(Out::Final(_))));
    // Nothing was copied into the G-code directory.
    assert_eq!(std::fs::read_dir(r.dir.as_path()).unwrap().count(), 0);
    let d = c.state().unwrap();
    assert_eq!(d.last_job.unwrap().status.name, "small-print.gcode");
}

/// The bed's temperature on the progress lines rises from the one before
/// the job towards its 60 °C target.
fn assert_bed_heats(outs: &[Out]) {
    let temps: Vec<f64> = outs
        .iter()
        .filter_map(|o| match o {
            Out::Job(_, h) => h.iter().find(|h| h.name == "bed")?.temp,
            _ => None,
        })
        .collect();
    let first = *temps.first().expect("the bed on a progress line");
    assert!(first < 40.0, "{temps:?}");
    assert!(temps.iter().any(|t| *t > 55.0), "{temps:?}");
}

/// A refused `objects.subscribe` (injected) is said once, and the run then
/// follows `state.get`.
#[test]
fn run_follows_state_get_when_the_object_subscription_is_refused() {
    let r = Rig::new(6, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let mut outs = Vec::new();
    let code = oneshot::run_job_with(&c, &print_file(), &Signals::default(), |_| None, &mut |o| {
        outs.push(o)
    });
    assert_eq!(code, oneshot::EXIT_OK, "{outs:?}");
    let errors = outs.iter().filter(|o| matches!(o, Out::Error(_))).count();
    assert_eq!(errors, 1, "{outs:?}");
    assert_bed_heats(&outs);
}

/// With the subscription refused and the `job` notifications gone after
/// the first, only the `state.get` poll can see the job end.
#[test]
fn run_ends_from_state_get_when_the_final_job_notification_is_missed() {
    let r = Rig::new(7, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    // A run that never ends is stopped after 10 virtual minutes (131).
    let sig = Arc::new(Signals::default());
    let done = Arc::new(AtomicBool::new(false));
    let (s, d, clock) = (sig.clone(), done.clone(), r.clock.clone());
    let watchdog = r
        .clock
        .spawn("watchdog", move || {
            for _ in 0..600 {
                if d.load(Ordering::SeqCst) {
                    return;
                }
                clock.sleep(Duration::from_secs(1));
            }
            s.stop();
            s.stop();
        })
        .unwrap();
    let mut jobs = 0;
    let code = oneshot::run_job_with(&c, &print_file(), &sig, |_| None, &mut |o| {
        if matches!(o, Out::Job(..)) {
            jobs += 1;
            if jobs == 1 {
                c.call(Call::Unsubscribe(TopicsParams {
                    topics: vec![Topic::Job],
                }))
                .unwrap();
            }
        }
    });
    done.store(true, Ordering::SeqCst);
    watchdog.join().unwrap();
    assert_eq!(code, oneshot::EXIT_OK);
}

/// The first stop cancels the job cleanly (heaters off) and the code is
/// 130; a cancel from another client is 2.
#[test]
fn a_first_stop_cancels_with_130_and_another_clients_cancel_is_2() {
    for by_signal in [true, false] {
        let r = Rig::new(2, None);
        let c = r.client();
        let other = r.client();
        oneshot::wait_ready(&c, &Signals::default()).unwrap();
        let sig = Signals::default();
        let mut sent = false;
        let code = oneshot::run_job(&c, &print_file(), &sig, &mut |o| {
            if let Out::Job(st, _) = &o
                && st.state == "running"
                && st.line >= 20
                && !sent
            {
                sent = true;
                if by_signal {
                    sig.stop();
                } else {
                    other.send(Call::JobCancel);
                }
            }
        });
        let want = if by_signal {
            oneshot::EXIT_SIGNAL
        } else {
            oneshot::EXIT_CANCELLED
        };
        assert_eq!(code, want, "by signal: {by_signal}");
        let d = c.state().unwrap();
        assert_eq!(d.last_job.unwrap().status.state, "cancelled");
        assert_eq!(d.summary, Summary::Idle);
        assert!(!r.heaters_on(), "heaters off after the cancel");
    }
}

/// A second stop ends the loop at once with 131 (the binary's signal
/// thread sends the emergency stop); an emergency stop (SIGUSR1) ends the
/// job with exit 1.
#[test]
fn a_second_stop_is_131_and_an_estop_is_1() {
    let r = Rig::new(3, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let sig = Signals::default();
    let h = c.handle().clone();
    let code = oneshot::run_job(&c, &print_file(), &sig, &mut |o| {
        if let Out::Job(st, _) = &o
            && st.line >= 20
            && sig.stops() == 0
        {
            sig.stop();
            sig.stop();
            h.estop_from_signal();
        }
    });
    assert_eq!(code, oneshot::EXIT_HALTED);
    drop(r);

    let r = Rig::new(4, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let sig = Signals::default();
    let h = c.handle().clone();
    let code = oneshot::run_job(&c, &print_file(), &sig, &mut |o| {
        if let Out::Job(st, _) = &o
            && st.line >= 20
            && !sig.estopped()
        {
            sig.estop();
            h.estop_from_signal();
        }
    });
    assert_eq!(code, oneshot::EXIT_FAILED);
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    assert!(!r.heaters_on());
}

#[test]
fn exec_runs_lines_in_order_and_stops_at_the_first_error() {
    let r = Rig::new(5, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let lines: Vec<String> = ["M17", "G28", "G1 X50 Y40 F6000", "M114"]
        .map(String::from)
        .to_vec();
    let mut outs = Vec::new();
    let code = oneshot::exec_lines(&c, &lines, &Signals::default(), &mut |o| outs.push(o));
    assert_eq!(code, oneshot::EXIT_OK, "{outs:?}");
    assert!(
        outs.iter()
            .any(|o| matches!(o, Out::Text(t) if t.starts_with("X:50.0000 Y:40.0000"))),
        "{outs:?}"
    );

    let lines: Vec<String> = ["G1 X60", "G1 X9999", "G1 X70", "M114"]
        .map(String::from)
        .to_vec();
    let mut outs = Vec::new();
    let code = oneshot::exec_lines(&c, &lines, &Signals::default(), &mut |o| outs.push(o));
    assert_eq!(code, oneshot::EXIT_FAILED);
    assert!(
        matches!(outs.last(), Some(Out::Error(e)) if e.starts_with("G1 X9999:")),
        "{outs:?}"
    );
    // The lines after the failing one never ran: X stayed at 60.
    let d = c.state().unwrap();
    let x = d.machine.unwrap().position[0].unwrap();
    assert!((x - 60.0).abs() < 1e-6, "{x}");
}

/// A stop during a long line aborts it: exit 130, the rest never runs.
#[test]
fn a_stop_aborts_the_running_exec_line() {
    let r = Rig::new(6, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let sig = Signals::default();
    sig.stop();
    let lines: Vec<String> = ["G28", "G1 X200 F60", "M114"].map(String::from).to_vec();
    let code = oneshot::exec_lines(&c, &lines, &sig, &mut |_| {});
    assert_eq!(code, oneshot::EXIT_SIGNAL);
    // Stopped before any line was sent: nothing is queued or running.
    assert_eq!(c.state().unwrap().queue.running, None);

    let sig = Signals::default();
    let clock = c.handle().clock().clone();
    let t0 = clock.now();
    c.call(Call::MachineEnable).unwrap();
    // The stop comes while the slow move runs (the test's out callback is not
    // called before the answer, so it is set by a timer participant).
    let s2 = std::sync::Arc::new(sig);
    let s3 = s2.clone();
    let k = clock.clone();
    let t = clock
        .spawn("stopper", move || {
            k.sleep(Duration::from_secs(40));
            s3.stop();
        })
        .unwrap();
    let code = oneshot::exec_lines(&c, &lines, &s2, &mut |_| {});
    t.join().unwrap();
    assert_eq!(code, oneshot::EXIT_SIGNAL);
    // The 200 s move was aborted.
    assert!(
        clock.elapsed(t0) < Duration::from_secs(100),
        "{:?}",
        clock.elapsed(t0)
    );
    let x = c.state().unwrap().machine.unwrap().position[0];
    assert!(x.is_none_or(|x| x < 150.0), "{x:?}");
}

#[test]
fn a_failed_bring_up_is_not_ready_once_with_the_owner_hint() {
    let r = Rig::new(
        7,
        Some(
            "main: /dev/ttyACM0 is in use by another Kiseki process (pid 1, ks-printer); stop that process",
        ),
    );
    let c = r.client();
    let (code, why) = oneshot::wait_ready(&c, &Signals::default()).unwrap_err();
    assert_eq!(code, oneshot::EXIT_NOT_READY);
    assert!(why.contains("in use by another Kiseki process"), "{why}");
    assert!(why.contains(oneshot::OWNED_HINT), "{why}");
    let r = Rig::new(8, Some("simulated: no device"));
    let c = r.client();
    let (code, why) = oneshot::wait_ready(&c, &Signals::default()).unwrap_err();
    assert_eq!(code, oneshot::EXIT_NOT_READY);
    assert!(!why.contains("hint"), "{why}");
}

/// ksk-gkco: the first stop during `exec 'G4 S600'` ends the idle dwell
/// at once (no fault): exit 130 promptly, the machine stays ready.
#[test]
fn a_first_stop_ends_an_exec_dwell_promptly() {
    let r = Rig::new(8, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    c.call(Call::MachineEnable).unwrap();
    let clock = c.handle().clock().clone();
    let s2 = std::sync::Arc::new(Signals::default());
    let s3 = s2.clone();
    let k = clock.clone();
    let t = clock
        .spawn("stopper", move || {
            k.sleep(Duration::from_secs(5));
            s3.stop();
        })
        .unwrap();
    let t0 = clock.now();
    let lines: Vec<String> = ["G4 S600", "M114"].map(String::from).to_vec();
    let code = oneshot::exec_lines(&c, &lines, &s2, &mut |o| {
        if let Out::Error(e) = o {
            eprintln!("{e}");
        }
    });
    t.join().unwrap();
    assert_eq!(code, oneshot::EXIT_SIGNAL);
    let took = clock.elapsed(t0);
    assert!(took < Duration::from_secs(7), "{took:?}");
    let d = c.state().unwrap();
    assert_ne!(d.summary, Summary::Faulted, "{d:?}");
}

#[test]
fn exec_reports_the_line_count_every_hundred_lines() {
    let r = Rig::new(5, None);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    let lines: Vec<String> = (0..120).map(|_| "M114".to_string()).collect();
    let mut outs = Vec::new();
    let code = oneshot::exec_lines(&c, &lines, &Signals::default(), &mut |o| outs.push(o));
    assert_eq!(code, oneshot::EXIT_OK);
    let counts: Vec<usize> = outs
        .iter()
        .filter_map(|o| match o {
            Out::Lines(n) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(counts, [100, 120]);
}
