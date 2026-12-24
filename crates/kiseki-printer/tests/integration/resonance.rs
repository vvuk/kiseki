// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The resonance measurement through the daemon, in virtual time:
//! `resonance.check`, `resonance.measure`, `resonance.last`,
//! `resonance.apply` on the simulated CoreXY with the EBB36's ADXL345
//! (`configs/sim/corexy-accel-ebb36.kdl`, plant X 48 Hz ζ 0.08, Y 37 Hz
//! ζ 0.12).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    AbortEffect, AbortResult, Call, ErrorCode, GcodeRunParams, JobStartParams, Notification,
    ResonanceApplyParams, ResonanceApplyResult, ResonanceCheckResult, ResonanceLastResult,
    ResonanceParams, ResonanceResult, Summary, Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    _sim: SimSlot,
    _dir: TempDir,
}

impl Rig {
    fn new(seed: u64) -> Rig {
        Rig::with_reload(seed, false)
    }

    /// With `reload`, the first `config.reload` loads the same printer
    /// unchanged and the later ones with `resonance-test max-accel` lowered
    /// to 5000 (a changed config).
    fn with_reload(seed: u64, reload: bool) -> Rig {
        Rig::build(seed, reload, |_| {})
    }

    fn build(seed: u64, reload: bool, edit: impl FnOnce(&mut PrinterConfig)) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-resonance-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("wait.gcode"), "G4 P20000\n").unwrap();
        // The printer in a file of the test's own, so that what is saved
        // beside it is loaded again.
        let file = dir.join("p.kdl");
        std::fs::write(
            &file,
            "format-version 1\ninclude \"corexy-accel-ebb36.kdl\"\n",
        )
        .unwrap();
        let load = move || {
            let opts = LoadOptions {
                board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                include_dirs: vec![root().join("configs/sim")],
                ..Default::default()
            };
            kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&file, &opts).unwrap())
        };
        let mut cfg = load();
        edit(&mut cfg);
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([150.0, 150.0, 20.0]),
            ..SimOptions::default()
        });
        let reloads = AtomicU32::new(0);
        let mut opts = DaemonOptions::new("resonance", Ok(cfg), source, &dir);
        opts.retry = None;
        if reload {
            opts.reload = Some(Box::new(move || {
                let mut cfg = load();
                if reloads.fetch_add(1, Ordering::SeqCst) > 0 {
                    cfg.resonance_test.max_accel = 5000.0;
                }
                Ok(cfg)
            }));
        }
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            _sim: sim,
            _dir: TempDir(dir),
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    /// Ready, homed, the toolhead in the middle.
    fn ready(&self) -> LocalClient {
        let c = self.client();
        oneshot::wait_ready(&c, &Signals::default()).unwrap();
        c.call(Call::MachineEnable).unwrap();
        run(&c, "G28");
        run(&c, "G1 X150 Y150 F6000");
        run(&c, "M400");
        c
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
    }
}

fn run(c: &LocalClient, line: &str) -> Vec<String> {
    let v = c
        .call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    serde_json::from_value::<kiseki_api::OutputResult>(v)
        .unwrap()
        .output
}

fn params(axis: &str, band: Option<(f64, f64)>) -> ResonanceParams {
    ResonanceParams {
        axis: axis.into(),
        f_min: band.map(|b| b.0),
        f_max: band.map(|b| b.1),
        ..ResonanceParams::default()
    }
}

fn last(c: &LocalClient) -> ResonanceLastResult {
    serde_json::from_value(c.call(Call::ResonanceLast).unwrap()).unwrap()
}

/// Wait (virtual time) for a progress event of the measurement whose
/// message contains `what`.
fn wait_progress(c: &LocalClient, what: &str) {
    for _ in 0..10_000 {
        match c.next_notification(Duration::from_secs(600)) {
            Some(Notification::Event(e))
                if e.progress.as_deref() == Some("resonance") && e.message.contains(what) =>
            {
                return;
            }
            Some(_) => {}
            None => panic!("no progress event with `{what}`"),
        }
    }
    panic!("no progress event with `{what}` in 10000 notifications");
}

fn subscribe_events(c: &LocalClient) {
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    c.take_notifications();
}

/// Full 5 to 130 Hz measurements of X and Y through the API find the
/// plant's modes (f within 2 %, ζ within 0.03), with progress events and
/// readable output; `resonance.last` keeps both; `resonance.apply` sets the
/// suggestion at run time (seen by `SET_INPUT_SHAPER`), and another type
/// on request; the axis is back where it started.
#[test]
fn measure_x_and_y_through_the_api() {
    let r = Rig::new(51);
    let c = r.ready();
    subscribe_events(&c);
    let before = run(&c, "M114");
    for (axis, f, z) in [("x", 48.0, 0.08), ("y", 37.0, 0.12)] {
        let v = c
            .call(Call::ResonanceMeasure(params(axis, None)))
            .unwrap_or_else(|e| panic!("{axis}: {e}"));
        let res: ResonanceResult = serde_json::from_value(v).unwrap();
        for l in &res.output {
            eprintln!("{l}");
        }
        eprintln!("{}", res.config_text);
        let m0 = &res.modes[0];
        assert!((m0.frequency / f - 1.0).abs() < 0.02, "{axis}: {m0:?}");
        assert!((m0.damping - z).abs() < 0.03, "{axis}: {m0:?}");
        assert_eq!(res.candidates.len(), 3);
        assert_eq!(res.check.band, [5.0, 130.0]);
        assert!(res.plot.frequency.len() > 100);
        assert!(
            res.config_text
                .starts_with(&format!("axis \"{axis}\" {{ input-shaper ")),
            "{}",
            res.config_text
        );
        assert!(res.output.iter().any(|l| l.contains("<- suggested")));
    }
    let progress: Vec<String> = c
        .take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) if e.progress.as_deref() == Some("resonance") => Some(e.message),
            _ => None,
        })
        .collect();
    assert!(
        progress.iter().any(|m| m.contains("X: 60 Hz")),
        "{progress:?}"
    );
    assert_eq!(run(&c, "M114"), before, "back at the start");
    let l = last(&c);
    let (x, y) = (l.x.result.clone().unwrap(), l.y.result.clone().unwrap());
    assert!(l.x.error.is_none() && l.y.error.is_none());
    // Apply now: the suggestion, then another type.
    let a: ResonanceApplyResult = serde_json::from_value(
        c.call(Call::ResonanceApply(ResonanceApplyParams {
            axis: "x".into(),
            shaper: None,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(a.shaper, x.candidates[x.suggested]);
    // The web page reads the applied axis from this event.
    assert!(
        c.take_notifications().iter().any(
            |n| matches!(n, Notification::Event(e) if e.message.starts_with("resonance.apply: X "))
        ),
        "no apply event"
    );
    let saved = r._dir.0.join("p.saved-data.kdl");
    assert_eq!(a.saved.as_deref(), Some(&*saved.display().to_string()));
    assert!(a.output[0].contains("saved to"), "{:?}", a.output);
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(
        text.contains(&format!(
            "axis \"x\" {{\n    depends-on axis \"x\"\n    {}\n}}",
            a.shaper.config_line
        )),
        "{text}"
    );
    let shown = run(&c, "SET_INPUT_SHAPER").join("\n");
    assert!(
        shown.contains(&format!(
            " {} Hz",
            (a.shaper.frequency * 10.0).round() / 10.0
        )),
        "{shown}"
    );
    let a: ResonanceApplyResult = serde_json::from_value(
        c.call(Call::ResonanceApply(ResonanceApplyParams {
            axis: "y".into(),
            shaper: Some("zvd".into()),
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(a.shaper.shaper, "zvd");
    assert_eq!(
        &a.shaper,
        y.candidates.iter().find(|c| c.shaper == "zvd").unwrap()
    );
    let e = c
        .call(Call::ResonanceApply(ResonanceApplyParams {
            axis: "y".into(),
            shaper: Some("ei".into()),
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    // A new session starts with both.
    let shown = run(&c, "SET_INPUT_SHAPER");
    c.call(Call::SessionReconnect).unwrap();
    assert_eq!(run(&c, "SET_INPUT_SHAPER"), shown);
}

/// `resonance.check` moves nothing and refuses with the machine's
/// messages; a refused `resonance.measure` (pre-flight) leaves
/// `resonance.last` as it was; `resonance.apply` without a measurement is
/// refused; bad parameters are `bad_request`.
#[test]
fn check_and_refusals() {
    let r = Rig::new(52);
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    c.call(Call::MachineEnable).unwrap();
    let e = c.call(Call::ResonanceCheck(params("x", None))).unwrap_err();
    assert!(e.message.contains("not homed"), "{e:?}");
    run(&c, "G28");
    run(&c, "G1 X150 Y150 F6000");
    let before = run(&c, "M114");
    let ck: ResonanceCheckResult =
        serde_json::from_value(c.call(Call::ResonanceCheck(params("x", None))).unwrap()).unwrap();
    assert_eq!(ck.band, [5.0, 130.0]);
    assert_eq!(ck.max_accel, 6000.0);
    assert_eq!(ck.sample_rate, 1600);
    assert_eq!(run(&c, "M114"), before, "the check moves nothing");
    // A run may go beyond the config's range (5 to 130 Hz).
    let wide = c.call(Call::ResonanceCheck(params("x", Some((5.0, 135.0)))));
    let wide: ResonanceCheckResult = serde_json::from_value(wide.unwrap()).unwrap();
    assert_eq!(wide.band, [5.0, 135.0]);
    for (p, want) in [
        (
            params("x", Some((2.0, 100.0))),
            "a sweep can go from 5 to 150 Hz",
        ),
        (
            ResonanceParams {
                max_accel: Some(9000.0),
                ..params("y", None)
            },
            "may only lower",
        ),
        (
            ResonanceParams {
                accel: Some("bed".into()),
                ..params("x", None)
            },
            "no accelerometer `bed`",
        ),
    ] {
        let e = c.call(Call::ResonanceCheck(p.clone())).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
        assert!(e.message.contains(want), "{e:?}");
        let e = c.call(Call::ResonanceMeasure(p)).unwrap_err();
        assert!(e.message.contains(want), "{e:?}");
    }
    assert_eq!(
        last(&c),
        ResonanceLastResult::default(),
        "refusals are not kept"
    );
    let e = c.call(Call::ResonanceCheck(params("z", None))).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e:?}");
    let e = c
        .call(Call::ResonanceApply(ResonanceApplyParams {
            axis: "x".into(),
            shaper: None,
        }))
        .unwrap_err();
    assert!(e.message.contains("no measurement of X"), "{e:?}");
}

/// The measurement belongs to the daemon: the client that asked for it
/// goes away, the measurement runs to its end and its result is kept.
#[test]
fn a_disconnecting_client_does_not_stop_it() {
    let r = Rig::new(53);
    let c = r.ready();
    let other = r.client();
    c.send(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))));
    r.clock.sleep(Duration::from_secs(3));
    drop(c);
    let mut done = false;
    for _ in 0..600 {
        r.clock.sleep(Duration::from_millis(100));
        let d = other.state().unwrap();
        if d.queue.running.is_none() {
            done = true;
            break;
        }
    }
    assert!(done, "the measurement did not end");
    let l = last(&other);
    let x = l.x.result.expect("kept");
    assert!((x.modes[0].frequency / 48.0 - 1.0).abs() < 0.03, "{x:?}");
}

/// A sweep that ends below the mode gives no result, but what it measured:
/// why (still rising), the response in `resonance.last` and the samples by
/// `resonance.data`, whole over two pages. The next run of the axis takes
/// both away, here one that is aborted.
#[test]
fn a_run_without_a_result_keeps_its_response_and_samples() {
    let r = Rig::new(58);
    let c = r.ready();
    let data = |axis: &str, from: u64| {
        c.call(Call::ResonanceData(kiseki_api::ResonanceDataParams {
            axis: axis.into(),
            from,
            count: 1_000_000,
        }))
        .map(|v| serde_json::from_value::<kiseki_api::ResonanceDataResult>(v).unwrap())
    };
    assert!(data("x", 0).is_err() && last(&c).x.samples == 0);
    let e = c
        .call(Call::ResonanceMeasure(params("x", Some((15.0, 40.0)))))
        .unwrap_err();
    assert!(e.message.contains("still rising at"), "{e:?}");
    let l = last(&c);
    let p = l.x.response.expect("the response");
    println!("{}", p.output.join("\n"));
    assert_eq!(p.band, [15.0, 40.0]);
    assert!(p.plot.gain.len() > 20 && p.plot.gain.len() == p.plot.frequency.len());
    assert!(p.output[0].starts_with("measured gain"), "{:?}", p.output);
    assert!(
        p.output
            .iter()
            .any(|l| l.starts_with("sample times within"))
    );
    let (a, b) = (data("x", 0).unwrap(), data("x", 4096).unwrap());
    assert_eq!((a.total, a.rows.len()), (l.x.samples, 4096));
    assert_eq!((b.t_s, b.from), (a.t_s, 4096));
    assert!(b.rows[0][0] > a.rows[4095][0], "times go on");
    assert!(a.rows.iter().all(|r| r.len() == a.columns.len()));
    assert!(data("x", a.total).unwrap().rows.is_empty());
    assert!(data("y", 0).is_err());

    subscribe_events(&c);
    let id = c.send(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))));
    wait_progress(&c, "X: 30 Hz");
    c.call(Call::MachineAbort).unwrap();
    let _ = c.wait(Some(id), Duration::from_secs(5)).unwrap();
    let l = last(&c);
    assert!(l.x.error.unwrap().contains("aborted"));
    assert!(l.x.response.is_none() && l.x.samples == 0 && data("x", 0).is_err());
}

/// `machine.abort` mid-measurement stops the excitation at rest, no fault,
/// the error kept in `resonance.last` (the earlier result kept too);
/// `estop` halts the machine (faulted), and the measurement ends.
#[test]
fn abort_and_estop_mid_measurement() {
    let r = Rig::new(54);
    let c = r.ready();
    subscribe_events(&c);
    c.call(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))))
        .unwrap();
    c.take_notifications();
    let id = c.send(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))));
    wait_progress(&c, "X: 30 Hz");
    let a: AbortResult = serde_json::from_value(c.call(Call::MachineAbort).unwrap()).unwrap();
    assert_eq!(a.effect, AbortEffect::Signalled, "{a:?}");
    assert_eq!(a.running.as_deref(), Some("resonance.measure"));
    let e = c
        .wait(Some(id), Duration::from_secs(5))
        .expect("ends within 5 s of the abort")
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message.contains("aborted") && e.message.contains("at rest"),
        "{e:?}"
    );
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    let l = last(&c);
    assert!(l.x.result.is_some(), "the earlier result is kept");
    assert!(l.x.error.as_deref().unwrap().contains("aborted"), "{l:?}");
    // The machine takes motion again.
    run(&c, "G1 X140 F3000");
    run(&c, "M400");
    run(&c, "G1 X150 F3000");
    run(&c, "M400");

    c.take_notifications();
    let id = c.send(Call::ResonanceMeasure(params("y", Some((20.0, 70.0)))));
    wait_progress(&c, "Y: 30 Hz");
    c.call(Call::Estop).unwrap();
    let e = c
        .wait(Some(id), Duration::from_secs(5))
        .expect("ends within 5 s of the estop")
        .into_result()
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Fault, "{e:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
}

/// During a job a measurement and "apply now" are refused; during a
/// measurement a job is refused.
#[test]
fn jobs_and_measurements_exclude_each_other() {
    let r = Rig::new(55);
    let c = r.ready();
    c.call(Call::JobStart(JobStartParams {
        file: "wait.gcode".into(),
        run: None,
    }))
    .unwrap();
    let e = c
        .call(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    let e = c
        .call(Call::ResonanceApply(ResonanceApplyParams {
            axis: "x".into(),
            shaper: None,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    let e = apply_named(&c, "x", "zv").unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    c.call(Call::JobCancel).unwrap();
    for _ in 0..300 {
        if c.state().unwrap().summary == Summary::Idle {
            break;
        }
        r.clock.sleep(Duration::from_millis(100));
    }
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    let id = c.send(Call::ResonanceMeasure(params("x", Some((20.0, 40.0)))));
    r.clock.sleep(Duration::from_secs(3));
    let e = c
        .call(Call::JobStart(JobStartParams {
            file: "wait.gcode".into(),
            run: None,
        }))
        .unwrap_err();
    assert!(
        e.message.contains("resonance measurement is running"),
        "{e:?}"
    );
    let _ = c.wait(Some(id), Duration::from_secs(120));
}

/// `accel.record` (K-635): refused during a job (`state`, "not while
/// printing"); during a recording `job.start` is refused instead of
/// waiting, and `accel.data` with id 0 reads the latest recording.
#[test]
fn accel_record_and_jobs_exclude_each_other() {
    let r = Rig::new(56);
    let c = r.ready();
    let rec = |seconds: f64| {
        Call::AccelRecord(kiseki_api::AccelRecordParams {
            accel: "toolhead".into(),
            rate: 800,
            range: 16,
            seconds,
        })
    };
    let job = || {
        Call::JobStart(JobStartParams {
            file: "wait.gcode".into(),
            run: None,
        })
    };
    c.call(job()).unwrap();
    let e = c.call(rec(1.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(e.message.contains("not while printing"), "{e:?}");
    c.call(Call::JobCancel).unwrap();
    for _ in 0..300 {
        if c.state().unwrap().summary == Summary::Idle {
            break;
        }
        r.clock.sleep(Duration::from_millis(100));
    }
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    let id = c.send(rec(6.0));
    r.clock.sleep(Duration::from_secs(2));
    let e = c.call(job()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message.contains("accelerometer recording is running"),
        "{e:?}"
    );
    let done: kiseki_api::AccelRecordResult = serde_json::from_value(
        c.wait(Some(id), Duration::from_secs(60))
            .expect("the recording ends")
            .into_result()
            .unwrap(),
    )
    .unwrap();
    // The latest recording by id 0, as when the answer was lost.
    let d: kiseki_api::AccelDataResult = serde_json::from_value(
        c.call(Call::AccelData(kiseki_api::AccelDataParams {
            id: 0,
            part: "samples".into(),
            from: 0,
            count: 5,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!((d.id, d.total), (done.id, done.samples));
    assert_eq!(d.samples.len(), 5);
}

fn apply(c: &LocalClient, axis: &str) -> Result<ResonanceApplyResult, kiseki_api::ApiError> {
    c.call(Call::ResonanceApply(ResonanceApplyParams {
        axis: axis.into(),
        shaper: None,
    }))
    .map(|v| serde_json::from_value(v).unwrap())
}

/// As [`apply`], with the shaper named: the user's own choice.
fn apply_named(
    c: &LocalClient,
    axis: &str,
    shaper: &str,
) -> Result<ResonanceApplyResult, kiseki_api::ApiError> {
    c.call(Call::ResonanceApply(ResonanceApplyParams {
        axis: axis.into(),
        shaper: Some(shaper.into()),
    }))
    .map(|v| serde_json::from_value(v).unwrap())
}

/// Review ksk-wrp4 finding 5: `resonance.apply` takes the latest run of the
/// axis. A run that gave no result (here aborted) is not replaced by the
/// older result: apply is refused and says so; a new result applies again.
/// An unresolved result (no figure backs it) is refused. Both are applied
/// when the shaper is named, and the reply says what is not known. A flagged but resolved one
/// (nothing reaches the 10 % target) is applied and the reply says it is
/// above the target with its predicted figures. A reconnect and a config
/// reload that changes the config clear the kept results, and the refusal
/// says so; an unchanged reload keeps them.
#[test]
fn apply_takes_the_latest_run_and_results_end_with_the_machine() {
    let r = Rig::with_reload(56, true);
    let c = r.ready();
    subscribe_events(&c);
    let band = Some((20.0, 70.0));
    c.call(Call::ResonanceMeasure(params("x", band))).unwrap();
    apply(&c, "x").unwrap();
    c.take_notifications();
    let id = c.send(Call::ResonanceMeasure(params("x", band)));
    wait_progress(&c, "X: 30 Hz");
    c.call(Call::MachineAbort).unwrap();
    let _ = c.wait(Some(id), Duration::from_secs(5)).unwrap();
    let e = apply(&c, "x").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(
        e.message
            .contains("the latest measurement of X gave no result (")
            && e.message.contains("aborted")
            && e.message.contains("an older result is not applied"),
        "{e:?}"
    );
    // Named: taken from the older result, and said.
    let a = apply_named(&c, "x", "mzv").unwrap();
    assert_eq!(a.shaper.shaper, "mzv");
    assert!(a.saved.is_some());
    assert!(a.output[1].contains("from an earlier measurement"), "{a:?}");
    // Older and unresolved: both are said.
    let h = r.daemon.as_ref().unwrap().handle();
    h.edit_resonance_last(|l| l.x.result.as_mut().unwrap().unresolved = true);
    let a = apply_named(&c, "x", "zv").unwrap();
    assert!(
        a.output[1].contains("from an earlier measurement") && a.output[2].contains("is not known"),
        "{a:?}"
    );
    run(&c, "G1 X150 F3000");
    run(&c, "M400");
    c.call(Call::ResonanceMeasure(params("x", band))).unwrap();
    apply(&c, "x").unwrap();
    // Unresolved: the suggestion is refused, a named shaper is not.
    h.edit_resonance_last(|l| l.x.result.as_mut().unwrap().unresolved = true);
    let e = apply(&c, "x").unwrap_err();
    assert!(
        e.message
            .contains("the resonance frequency of X is not clear")
            && e.message.contains("`resonance apply x mzv`"),
        "{e:?}"
    );
    for k in ["zv", "mzv", "zvd"] {
        let a = apply_named(&c, "x", k).unwrap();
        assert_eq!(a.shaper.shaper, k);
        assert_eq!(a.output.len(), 2, "{a:?}");
        assert!(a.output[1].contains("is not known"), "{a:?}");
    }
    assert_eq!(
        apply_named(&c, "x", "nope").unwrap_err().code,
        ErrorCode::BadRequest
    );
    // A slow glide: refused with what to run.
    h.edit_resonance_last(|l| {
        l.x.result.as_mut().unwrap().advice = Some("the glide was too slow: do this".into());
    });
    let e = apply(&c, "x").unwrap_err();
    assert!(
        e.message
            .ends_with("not applied: the glide was too slow: do this"),
        "{e:?}"
    );
    apply_named(&c, "x", "zv").unwrap();
    h.edit_resonance_last(|l| l.x.result.as_mut().unwrap().advice = None);
    // Clear with a shape that is not ideal: applied, with the warning.
    h.edit_resonance_last(|l| {
        let x = l.x.result.as_mut().unwrap();
        x.unresolved = false;
        x.warning = Some(kiseki_machine::resonance::ESTIMATE.into());
    });
    let a = apply(&c, "x").unwrap();
    assert_eq!(
        a.output[1],
        format!(
            "X: {} Check with a test print.",
            kiseki_machine::resonance::ESTIMATE
        )
    );
    h.edit_resonance_last(|l| l.x.result.as_mut().unwrap().warning = None);
    // Flagged and resolved: applied, said plainly.
    h.edit_resonance_last(|l| {
        let x = l.x.result.as_mut().unwrap();
        x.unresolved = false;
        x.flagged = true;
        for c in &mut x.candidates {
            c.passes = false;
            c.remaining = 0.12;
            c.worst = 0.3;
        }
    });
    let a = apply(&c, "x").unwrap();
    let text = a.output.join("\n");
    assert!(
        text.contains("above the 10 % target: this shaper leaves 12 % of the vibration predicted (30 % at worst")
            && text.contains("no candidate reaches the target, this is the best"),
        "{text}"
    );
    // Another than the suggestion is not called the best.
    let other = if a.shaper.shaper == "zvd" {
        "zv"
    } else {
        "zvd"
    };
    let text = apply_named(&c, "x", other).unwrap().output.join("\n");
    assert!(
        text.contains("above the 10 % target") && !text.contains("this is the best"),
        "{text}"
    );
    // An unchanged reload keeps the results.
    let kept = last(&c);
    c.call(Call::ConfigReload).unwrap();
    assert_eq!(last(&c), kept);
    apply(&c, "x").unwrap();
    // A reconnect clears them; Y was never measured and stays so.
    let cleared = |c: &LocalClient| {
        let l = last(c);
        assert!(
            l.x.result.is_none() && l.x.error.is_none() && l.x.cleared,
            "{l:?}"
        );
        assert!(!l.y.cleared, "{l:?}");
        let e = apply(c, "x").unwrap_err();
        assert!(
            e.message
                .contains("X was cleared by a config reload or reconnect; measure again"),
            "{e:?}"
        );
        assert_eq!(
            apply_named(c, "x", "zv").unwrap_err().message,
            e.message,
            "a name does not bring a cleared result back"
        );
        let e = apply(c, "y").unwrap_err();
        assert!(
            e.message
                .contains("no measurement of Y since the daemon started"),
            "{e:?}"
        );
    };
    c.call(Call::SessionReconnect).unwrap();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    cleared(&c);
    // So does a reload that changes the config.
    let c = r.ready();
    c.call(Call::ResonanceMeasure(params("x", band))).unwrap();
    assert!(last(&c).x.result.is_some() && !last(&c).x.cleared);
    c.call(Call::ConfigReload).unwrap();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    cleared(&c);
}

/// Delta review N1: under a velocity limit the sweep from 5 Hz exceeds, the
/// refusal names a starting frequency and a check from there passes.
#[test]
fn the_velocity_refusal_names_a_frequency_that_passes() {
    let r = Rig::build(59, false, |c| c.kinematics.max_velocity = 25.0);
    let c = r.ready();
    let still = |band| ResonanceParams {
        glide_distance: Some(0.0),
        ..params("x", band)
    };
    // The glide alone is faster than that, and the refusal says so.
    let e = c.call(Call::ResonanceCheck(params("x", None))).unwrap_err();
    assert!(
        e.message.contains("above the velocity limit 25.0 mm/s")
            && e.message.contains("`--glide-distance 0`"),
        "{e:?}"
    );
    let e = c.call(Call::ResonanceCheck(still(None))).unwrap_err();
    assert!(
        e.message
            .contains("above the velocity limit 25.0 mm/s: start the sweep at 7 Hz or higher"),
        "{e:?}"
    );
    c.call(Call::ResonanceCheck(still(Some((7.0, 130.0)))))
        .unwrap();
}

/// Review ksk-wrp4 finding 11: the daemon serialises commands, so a move
/// sent during a measurement waits and runs after it, from where the
/// measurement left the head: back at the start after a complete sweep,
/// displaced after an aborted one. A `job.start` queued behind it runs
/// after it too (only one sent while the measurement runs is refused).
#[test]
fn a_move_sent_during_a_measurement_runs_after_it() {
    let r = Rig::new(57);
    let c = r.ready();
    subscribe_events(&c);
    let band = Some((20.0, 70.0));
    // Complete sweep, then the move.
    let id = c.send(Call::ResonanceMeasure(params("x", band)));
    wait_progress(&c, "X: 30 Hz");
    let mv = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X160 F3000".into(),
    }));
    c.wait(Some(id), Duration::from_secs(120))
        .unwrap()
        .into_result()
        .unwrap();
    c.wait(Some(mv), Duration::from_secs(30))
        .unwrap()
        .into_result()
        .unwrap();
    run(&c, "M400");
    assert!(
        run(&c, "M114")[0].contains("X:160.0000 "),
        "{:?}",
        run(&c, "M114")
    );
    // Aborted sweep (its glide leaves the head far from the start), then the
    // move: it plans from the displaced position and lands exactly.
    run(&c, "G1 X150 F3000");
    run(&c, "M400");
    c.take_notifications();
    let id = c.send(Call::ResonanceMeasure(params("x", Some((5.0, 30.0)))));
    r.clock.sleep(Duration::from_millis(1300));
    let mv = c.send(Call::GcodeRun(GcodeRunParams {
        line: "G1 X160 F3000".into(),
    }));
    c.call(Call::MachineAbort).unwrap();
    let e = c
        .wait(Some(id), Duration::from_secs(5))
        .unwrap()
        .into_result()
        .unwrap_err();
    let moved: f64 = e
        .message
        .split_once("at rest ")
        .and_then(|(_, r)| r.split_once(" mm"))
        .unwrap()
        .0
        .parse()
        .unwrap();
    assert!(moved > 5.0, "{e:?}");
    // The abort was the measurement's: the queued line runs after it.
    c.wait(Some(mv), Duration::from_secs(30))
        .unwrap()
        .into_result()
        .unwrap();
    run(&c, "M400");
    let at = run(&c, "M114");
    assert!(at[0].contains("X:160.0000 "), "{at:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
}

/// Delta review N2: the abort that ended a measurement ends with it. Without
/// the clear the machine's flag stays raised until an operation that starts
/// afresh (a move or dwell, homing, a job) drops it; a console
/// `TEMPERATURE_WAIT` sent before one is refused as aborted and turns every
/// heater off.
#[test]
fn an_aborted_measurement_leaves_no_abort_behind() {
    let r = Rig::new(58);
    let c = r.ready();
    subscribe_events(&c);
    let id = c.send(Call::ResonanceMeasure(params("x", Some((20.0, 70.0)))));
    wait_progress(&c, "X: 30 Hz");
    c.call(Call::MachineAbort).unwrap();
    c.wait(Some(id), Duration::from_secs(5))
        .unwrap()
        .into_result()
        .unwrap_err();
    let h = r.daemon.as_ref().unwrap().handle();
    assert_eq!(h.abort_flag_raised(), Some(false));
    run(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=40");
    run(&c, "TEMPERATURE_WAIT HEATER=bed MINIMUM=0");
    let t = run(&c, "M105");
    assert!(t[0].contains("/40.0"), "the heater stays on: {t:?}");
    run(&c, "SET_HEATER_TEMPERATURE HEATER=bed TARGET=0");
}
