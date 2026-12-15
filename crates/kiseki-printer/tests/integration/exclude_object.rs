// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `job.objects` and `job.exclude_object` through the daemon on the
//! simulated Ender 3, in virtual time (`docs/exclude-object-proposal.md`
//! section 7, slice 2), on the reduced OrcaSlicer files in
//! `configs/printers/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, EstopResult, ExcludeObjectParams, GcodeRunParams, JobObjectsResult,
    JobStartParams, LogGetParams, LogResult, QueueClearResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const LEFT: &str = "left_cube.stl_id_0_copy_0";
const MIDDLE: &str = "middle.stl_id_1_copy_0";
const RIGHT: &str = "right.stl_id_2_copy_0";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn orca() -> String {
    std::fs::read_to_string(root().join("configs/printers/orca-exclude-object.gcode")).unwrap()
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: kiseki_time::Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
    c: LocalClient,
}

impl Rig {
    fn up(seed: u64, files: &[(&str, &str)]) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-xo-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let mut opts =
            DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(config()), source, &dir);
        opts.job_status_interval = Duration::from_millis(100);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let c = daemon.handle().client();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
            c,
        };
        let d = r.wait(30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        r
    }

    fn wait(&self, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
        match self.c.wait_state(Duration::from_secs(secs), pred) {
            Some(d) => d,
            None => panic!("state not reached within {secs} s: {:#?}", self.c.state()),
        }
    }

    fn start(&self, file: &str) {
        self.c
            .call(Call::JobStart(JobStartParams {
                file: file.into(),
                run: None,
            }))
            .unwrap();
    }

    fn objects(&self) -> Result<JobObjectsResult, ApiError> {
        self.c
            .call(Call::JobObjects)
            .map(|v| serde_json::from_value(v).unwrap())
    }

    fn exclude(&self, name: &str) -> Result<(), ApiError> {
        self.c
            .call(Call::JobExcludeObject(ExcludeObjectParams {
                name: name.into(),
                job: None,
            }))
            .map(|_| ())
    }

    fn exclude_in(&self, name: &str, job: &str) -> Result<(), ApiError> {
        self.c
            .call(Call::JobExcludeObject(ExcludeObjectParams {
                name: name.into(),
                job: Some(job.into()),
            }))
            .map(|_| ())
    }

    fn log(&self) -> Vec<String> {
        let r: LogResult =
            serde_json::from_value(self.c.call(Call::LogGet(LogGetParams::default())).unwrap())
                .unwrap();
        r.events.into_iter().map(|e| e.message).collect()
    }

    fn steps(&self) -> Vec<i64> {
        self.sim.lock().unwrap().as_ref().unwrap().motor_steps()
    }

    fn finish(&self) -> StateDoc {
        let d = self.wait(1800, |d| d.job.is_none());
        let last = d.last_job.as_ref().expect("last_job");
        assert_eq!(last.status.state, "done", "{:?}", last.output);
        d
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

/// The text of a refusal.
fn refusal(r: Result<impl std::fmt::Debug, ApiError>) -> ApiError {
    let e = r.expect_err("refused");
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    e
}

/// The file with `EXCLUDE_OBJECT NAME=<name>` after the last
/// `EXCLUDE_OBJECT_DEFINE`.
fn with_exclude_line(text: &str, name: &str) -> String {
    let last = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("EXCLUDE_OBJECT_DEFINE"))
        .map(|(i, _)| i)
        .last()
        .unwrap();
    let mut out = String::new();
    for (i, l) in text.lines().enumerate() {
        out += l;
        out.push('\n');
        if i == last {
            out += &format!("EXCLUDE_OBJECT NAME={name}\n");
        }
    }
    out
}

#[test]
fn no_job_no_labels_and_after_the_job() {
    let ring = kiseki_gcode::testprint::generate(&kiseki_gcode::testprint::TestPrint {
        layers: 1,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(kiseki_gcode::testprint::Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    });
    let r = Rig::up(1, &[("ring.gcode", &ring)]);
    // No job: both refused, the state error carries the summary.
    let e = refusal(r.objects());
    assert!(e.message.contains("job.objects: no job"), "{e:?}");
    assert_eq!(e.summary, Some(Summary::Idle));
    let e = refusal(r.exclude("a"));
    assert!(e.message.contains("job.exclude_object: no job"), "{e:?}");
    // A file without labels: an empty list, a refusal that says why, and
    // empty state fields.
    r.start("ring.gcode");
    let o = r.objects().unwrap();
    assert!(o.objects.is_empty(), "{o:?}");
    let e = refusal(r.exclude("a"));
    assert!(e.message.contains("labels no objects"), "{e:?}");
    let j = r.c.state().unwrap().job.unwrap();
    assert_eq!(
        (j.object_count, j.current_object, j.excluded_objects),
        (0, None, vec![])
    );
    let d = r.finish();
    let last = d.last_job.unwrap().status;
    assert_eq!((last.object_count, last.excluded_objects), (0, vec![]));
    // After the job: refused again; the refusals are in the event log.
    let e = refusal(r.objects());
    assert!(e.message.contains("no job"), "{e:?}");
    let e = refusal(r.exclude("a"));
    assert!(e.message.contains("no job"), "{e:?}");
    let log = r.log();
    assert!(
        log.iter()
            .any(|m| m.starts_with("exclude object `a` refused (by client ")
                && m.contains("labels no objects")),
        "{log:#?}"
    );
}

#[test]
fn objects_state_events_and_rules_through_a_job() {
    let text = orca();
    let r = Rig::up(2, &[("orca.gcode", &text)]);
    r.start("orca.gcode");
    // The three DEFINEs come before the start code (heating).
    let d = r.wait(600, |d| d.job.as_ref().is_some_and(|j| j.object_count == 3));
    assert_eq!(
        d.job.as_ref().unwrap().excluded_objects,
        Vec::<String>::new()
    );
    let o = r.objects().unwrap();
    let names: Vec<&str> = o.objects.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, [LEFT, MIDDLE, RIGHT]);
    assert_eq!(o.objects[0].center, Some([116.0, 116.0]));
    assert_eq!(o.objects[0].polygon.len(), 4);
    assert_eq!(o.objects[0].polygon[0], [111.0, 111.0]);
    assert!(o.objects.iter().all(|x| !x.excluded));
    // The bed is the config's X and Y limits.
    assert!(o.bed.x[1] > o.bed.x[0] && o.bed.y[1] > o.bed.y[0], "{o:?}");
    assert!(o.bed.x[0] <= 0.0 && o.bed.x[1] >= 200.0, "{o:?}");

    // Rules: unknown name (the known ones listed), then exclude, repeat
    // (idempotent), the last-object rule.
    let e = refusal(r.exclude("nope"));
    assert!(
        e.message.contains(&format!(
            "no object `nope` in this job (objects: {LEFT}, {MIDDLE}, {RIGHT})"
        )),
        "{e:?}"
    );
    r.exclude(MIDDLE).unwrap();
    r.exclude(MIDDLE).unwrap();
    let d = r.c.state().unwrap();
    assert_eq!(d.job.as_ref().unwrap().excluded_objects, [MIDDLE]);
    assert!(r.objects().unwrap().objects[1].excluded);
    r.exclude(LEFT).unwrap();
    let e = refusal(r.exclude(RIGHT));
    assert!(
        e.message.contains("is the last object still printing"),
        "{e:?}"
    );
    let d = r.c.state().unwrap();
    assert_eq!(d.job.as_ref().unwrap().excluded_objects, [LEFT, MIDDLE]);

    // The log: one line per newly excluded object, none for the repeat,
    // one for each refusal.
    let log = r.log();
    let count = |p: &str| log.iter().filter(|m| m.starts_with(p)).count();
    assert_eq!(
        count(&format!("object excluded: {MIDDLE} (by client ")),
        1,
        "{log:#?}"
    );
    assert_eq!(count(&format!("object excluded: {LEFT} (by client ")), 1);
    assert_eq!(count("exclude object `nope` refused (by client "), 1);
    assert_eq!(
        count(&format!("exclude object `{RIGHT}` refused (by client ")),
        1
    );

    // The job ends: the same fields in last_job; the summary line in the
    // output; nothing more to ask.
    let d = r.finish();
    let last = d.last_job.unwrap();
    assert_eq!(last.status.object_count, 3);
    assert_eq!(last.status.current_object, None);
    assert_eq!(last.status.excluded_objects, [LEFT, MIDDLE]);
    assert!(
        last.output
            .iter()
            .any(|l| l == &format!("excluded objects: {LEFT}, {MIDDLE}")),
        "{:?}",
        last.output
    );
    refusal(r.objects());
    refusal(r.exclude(RIGHT));
    // The next job starts without them.
    r.start("orca.gcode");
    let d = r.wait(600, |d| d.job.as_ref().is_some_and(|j| j.object_count == 3));
    assert_eq!(d.job.unwrap().excluded_objects, Vec::<String>::new());
    assert!(d.last_job.is_none());
}

#[test]
fn the_api_request_prints_what_the_gcode_command_prints() {
    let text = orca();
    // The request lands in the heating wait, before any START.
    let via_api = {
        let r = Rig::up(3, &[("orca.gcode", &text)]);
        r.start("orca.gcode");
        r.wait(600, |d| d.job.as_ref().is_some_and(|j| j.object_count == 3));
        r.exclude(MIDDLE).unwrap();
        let d = r.finish();
        (r.steps(), d.last_job.unwrap().status.excluded_objects)
    };
    // The same exclusion as a line of the file, at the same place.
    let via_gcode = {
        let file = with_exclude_line(&text, MIDDLE);
        let r = Rig::up(3, &[("orca.gcode", &file)]);
        r.start("orca.gcode");
        let d = r.finish();
        (r.steps(), d.last_job.unwrap().status.excluded_objects)
    };
    // And the plain run, which must differ (the check can fail).
    let plain = {
        let r = Rig::up(3, &[("orca.gcode", &text)]);
        r.start("orca.gcode");
        r.finish();
        r.steps()
    };
    assert_eq!(via_api.1, [MIDDLE]);
    assert_eq!(via_gcode.1, [MIDDLE]);
    assert_ne!(via_api.0, plain, "excluding the object changed nothing");
    assert_eq!(via_api.0, via_gcode.0, "API and G-code exclusions differ");
}

#[test]
fn excluding_while_paused_and_a_cancel() {
    let text = orca();
    let r = Rig::up(4, &[("orca.gcode", &text)]);
    r.start("orca.gcode");
    // Inside an object: pause, exclude the current one, check the state.
    let d = r.wait(900, |d| {
        d.job.as_ref().is_some_and(|j| j.current_object.is_some())
    });
    let cur = d.job.unwrap().current_object.unwrap();
    r.c.call(Call::JobPause).unwrap();
    r.wait(60, |d| d.summary == Summary::Paused);
    let current = r
        .objects()
        .unwrap()
        .objects
        .into_iter()
        .filter(|o| o.current)
        .map(|o| o.name)
        .collect::<Vec<_>>();
    assert_eq!(current.len(), 1, "one current object while paused");
    // The job reads ahead, so the current object may have moved on; any
    // object not yet excluded can be excluded while paused.
    r.exclude(&current[0]).unwrap();
    let d = r.c.state().unwrap();
    assert_eq!(d.summary, Summary::Paused);
    assert_eq!(d.job.as_ref().unwrap().excluded_objects.len(), 1);
    assert!(!cur.is_empty());
    r.c.call(Call::JobResume).unwrap();
    r.wait(60, |d| d.summary == Summary::Printing);
    // Cancel: the fields end up in last_job.
    r.c.call(Call::JobCancel).unwrap();
    let d = r.wait(120, |d| d.job.is_none());
    let last = d.last_job.unwrap().status;
    assert_eq!(last.state, "cancelled");
    assert_eq!(last.object_count, 3);
    assert_eq!(last.excluded_objects, [current[0].clone()]);
    refusal(r.exclude(RIGHT));
}

#[test]
fn exclude_right_after_a_cancel_is_refused() {
    let text = orca();
    let r = Rig::up(4, &[("orca.gcode", &text)]);
    r.start("orca.gcode");
    r.wait(900, |d| {
        d.job.as_ref().is_some_and(|j| j.current_object.is_some())
    });
    r.c.call(Call::JobCancel).unwrap();
    // At once, before the runner's status shows the cancel.
    let e = r.exclude(MIDDLE).unwrap_err();
    assert!(e.message.contains("the job is cancelling"), "{e:?}");
    let d = r.wait(120, |d| d.job.is_none());
    let last = d.last_job.unwrap().status;
    assert_eq!(last.state, "cancelled");
    assert!(last.excluded_objects.is_empty(), "{last:?}");
    let log = r.log();
    assert!(
        !log.iter().any(|m| m.starts_with("object excluded")),
        "{log:?}"
    );
}

#[test]
fn a_request_for_the_previous_job_is_refused_in_the_next() {
    let text = orca();
    let r = Rig::up(5, &[("orca.gcode", &text)]);
    r.start("orca.gcode");
    let d = r.wait(600, |d| d.job.as_ref().is_some_and(|j| j.object_count == 3));
    let first = d.job.unwrap().id.expect("job id in state");
    // State, job topic summary and job.objects agree.
    let o = r.objects().unwrap();
    assert_eq!(o.job.as_deref(), Some(first.as_str()));
    // The daemon's own instance is part of it (unique across restarts).
    assert!(first.contains('-'), "{first}");
    r.c.call(Call::JobCancel).unwrap();
    let d = r.wait(120, |d| d.job.is_none());
    let last = d.last_job.unwrap().status;
    assert_eq!(last.id.as_deref(), Some(first.as_str()));

    // The same file again: a new identifier.
    r.start("orca.gcode");
    let d = r.wait(600, |d| d.job.as_ref().is_some_and(|j| j.object_count == 3));
    let second = d.job.unwrap().id.expect("second job id");
    assert_ne!(first, second);
    assert_eq!(r.objects().unwrap().job.as_deref(), Some(second.as_str()));
    // The old identifier: refused, nothing excluded.
    let e = refusal(r.exclude_in(MIDDLE, &first));
    assert!(e.message.contains("the job has changed"), "{e:?}");
    let j = r.c.state().unwrap().job.unwrap();
    assert!(j.excluded_objects.is_empty(), "{j:?}");
    assert!(
        !r.log().iter().any(|m| m.starts_with("object excluded")),
        "{:?}",
        r.log()
    );
    // An empty identifier is a value, not "absent": refused too.
    let e = refusal(r.exclude_in(MIDDLE, ""));
    assert!(e.message.contains("the job has changed"), "{e:?}");
    // The right identifier works, and so does none.
    r.exclude_in(MIDDLE, &second).unwrap();
    r.exclude(LEFT).unwrap();
    let j = r.c.state().unwrap().job.unwrap();
    assert_eq!(j.excluded_objects, [LEFT, MIDDLE]);
    assert_eq!(j.id.as_deref(), Some(second.as_str()));
    r.c.call(Call::JobCancel).unwrap();
    let d = r.wait(120, |d| d.job.is_none());
    assert_eq!(
        d.last_job.unwrap().status.id.as_deref(),
        Some(second.as_str())
    );
}

/// The intake never waits on the machine lock (K-705): while the job's
/// G28 holds it (the publisher's look grows old), `job.exclude_object` is
/// answered at once, so is a `queue.clear` that cancels a console line
/// waiting for the job (its refusal is answered on the intake), and an
/// `estop` sent after them halts within the usual bound.
#[test]
fn exclude_queue_clear_and_estop_answered_while_the_job_homes() {
    let text = orca();
    let r = Rig::up(6, &[("orca.gcode", &text)]);
    r.start("orca.gcode");
    // The DEFINEs are read, then the start code's G28 holds the machine.
    r.wait(600, |d| {
        d.job.as_ref().is_some_and(|j| j.object_count == 3) && d.machine_age_s > 0.3
    });
    let quick = |what: &str, t0: std::time::Instant, limit: Duration| {
        let took = r.clock.now() - t0;
        assert!(took < limit, "{what} answered after {took:?}");
    };
    let t0 = r.clock.now();
    r.exclude(MIDDLE).unwrap();
    quick("job.exclude_object", t0, Duration::from_millis(200));
    // A console line waits for the job (which is homing), then is
    // cancelled by queue.clear.
    let line = r.c.send(Call::GcodeRun(GcodeRunParams {
        line: "M105".into(),
    }));
    let t0 = r.clock.now();
    let q: QueueClearResult = serde_json::from_value(r.c.call(Call::QueueClear).unwrap()).unwrap();
    quick("queue.clear", t0, Duration::from_millis(200));
    assert_eq!(q.dropped, 1, "{q:?}");
    let e =
        r.c.wait(Some(line), Duration::from_secs(1))
            .expect("answered");
    assert_eq!(e.into_result().unwrap_err().code, ErrorCode::Cancelled);
    // Still homing: the look is still old.
    assert!(r.c.state().unwrap().machine_age_s > 0.3);
    // Fill the inbox (16 lines wait); the 17th is refused `busy` on the
    // intake, at once, without looking at the machine.
    let ids: Vec<u64> = (0..16)
        .map(|_| {
            r.c.send(Call::GcodeRun(GcodeRunParams {
                line: "M105".into(),
            }))
        })
        .collect();
    let t0 = r.clock.now();
    let e = r.c.call(Call::GcodeRun(GcodeRunParams {
        line: "M105".into(),
    }));
    quick("inbox-full refusal", t0, Duration::from_millis(200));
    assert_eq!(e.unwrap_err().code, ErrorCode::Busy);
    assert!(r.c.state().unwrap().machine_age_s > 0.3);
    let t0 = r.clock.now();
    let e: EstopResult = serde_json::from_value(r.c.call(Call::Estop).unwrap()).unwrap();
    quick("estop", t0, Duration::from_secs(1));
    assert!(e.halted, "{e:?}");
    assert_eq!(e.dropped, 16, "{e:?}");
    for id in ids {
        let a =
            r.c.wait(Some(id), Duration::from_secs(1))
                .expect("answered");
        assert_eq!(a.into_result().unwrap_err().code, ErrorCode::Cancelled);
    }
    let d = r.c.state().unwrap();
    assert_eq!(d.summary, Summary::Faulted, "{d:?}");
}
