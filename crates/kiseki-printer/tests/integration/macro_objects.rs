// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The macro rule of the object model (`docs/dev/09-host.md`, "The object
//! model"), generated from the types with no hand-kept table: on a simulated
//! printer, idle after homing and one move, every leaf of every object of the
//! model is a macro name (`printer.<id>.<leaf>`) that loads with the schema's
//! type and, run from the console, gives what `objects.get` gives for the
//! same leaf right after: the same value, or both no value (`null` in the
//! API, a run-time error in the macro). Enum words are the schema's.
//! `macro-only` leaves have a value in the macro and `null` in the API.
//! `printer.toolhead.<leaf>` equals `printer.toolheads.t0.<leaf>`. The
//! config's object ids are the model's. Two printers between them have every
//! kind: the Trident with its simulator extras, a neopixel chain, a plugin
//! with a motion stage and an input shaper, and the Ender fixture (the eddy
//! probe's kinds).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::objects::{
    FieldClass, KINDS, Kind, ObjectsGetParams, ObjectsGetResult, ObjectsListResult, kind_schema,
};
use kiseki_api::{Call, GcodeRunParams, JobStartParams, OutputResult, Summary};
use kiseki_config::macros::{self, Type};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Trident with its simulator-only extras (bound fans, standalone
/// sensors, an LED), flattened, plus a neopixel chain and the EBB36's
/// accelerometer measuring X.
fn trident_text() -> String {
    let printer =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let extras =
        std::fs::read_to_string(root().join("configs/sim/trident-manta-extras.kdl")).unwrap();
    let extras: String = extras
        .lines()
        .filter(|l| !l.starts_with("format-version") && !l.starts_with("include "))
        .map(|l| format!("{l}\n"))
        .collect();
    printer
        + "\n"
        + &extras
        + "\nneopixel \"strip\" output=\"tool:RGB\" {\n    count 3\n    default 0 0 0.2\n}\n"
        + "\nspi-bus \"accel\" from=\"tool:SPI2-BUS\"\naccelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"\nresonance-test {\n    accel \"toolhead\" axes=\"x\"\n}\n"
}

fn ender_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

fn load(path: &Path) -> PrinterConfig {
    PrinterConfig::load(
        path,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// One leaf: the macro that reads it, its object and path, its schema.
struct Leaf {
    id: String,
    path: String,
    kind: Kind,
    ty: Type,
}

/// The name as a macro writes it: a segment that is not an identifier
/// in `["..."]`.
fn written(id: &str, path: &str) -> String {
    format!("{id}.{path}")
        .split('.')
        .map(|s| {
            if s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                format!(".{s}")
            } else {
                format!("[\"{s}\"]")
            }
        })
        .collect::<String>()
}

fn gcode(c: &LocalClient, line: &str) -> Result<Vec<String>, String> {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .map(|v| serde_json::from_value::<OutputResult>(v).unwrap().output)
        .map_err(|e| e.message)
}

/// The job's clocks, where the macro's live read and the API's last look
/// differ by the rule 7.1 "sampling moment" alone: the macro reads the
/// job now, the API holds the last publisher pass. Both are numbers in
/// seconds that differ by at most the virtual time between the two reads
/// plus [`STALE_S`] (or both have no value).
const JOB_CLOCKS: &[&str] = &["elapsed_s", "paused_s", "remaining_s"];

/// How old the API's last look may be when it is read: one publisher
/// period (`STATE_INTERVAL`, 0.25 s) and a margin.
const STALE_S: f64 = 0.5;

/// What a sampling-moment leaf is checked against.
struct Moment<'a> {
    /// Virtual seconds from the start of the macro's read to the end of
    /// the API's.
    dt_s: f64,
    /// The daemon's method names (`hello.methods`): what
    /// `daemon.queue_running` can name.
    calls: &'a [String],
}

/// The macro's text against the API's leaf: `Err` says how they differ.
fn agree(
    leaf: &Leaf,
    class: FieldClass,
    enums: Option<&[String]>,
    got: &Result<Vec<String>, String>,
    api: &Value,
    at: &Moment<'_>,
) -> Result<(), String> {
    let text = match got {
        Ok(out) => Some(out.last().cloned().unwrap_or_default()),
        Err(_) => None,
    };
    // `queue_running` names the command running *now* (a macro reading it
    // is itself a running command), the API what the last pass saw:
    // no value, or one of the daemon's calls, on each side.
    if (leaf.id.as_str(), leaf.path.as_str()) == ("daemon", "queue_running") {
        let known = |s: &str| at.calls.iter().any(|c| c == s);
        let api_ok = match api {
            Value::Null => true,
            Value::String(s) => known(s),
            _ => false,
        };
        return match &text {
            Some(t) if !known(t) => Err(format!("macro `{t}` is not a call ({:?})", at.calls)),
            _ if !api_ok => Err(format!("api {api} is not a call")),
            _ => Ok(()),
        };
    }
    if leaf.id == "job" && JOB_CLOCKS.contains(&leaf.path.as_str()) {
        return match (&text, api.as_f64()) {
            (None, None) if api.is_null() => Ok(()),
            (Some(t), Some(a)) => match t.parse::<f64>() {
                Ok(m) if m >= 0.0 && a >= 0.0 && (m - a).abs() <= at.dt_s + STALE_S => Ok(()),
                _ => Err(format!(
                    "macro `{t}`, api {a}: more than {:.3} s apart",
                    at.dt_s + STALE_S
                )),
            },
            _ => Err(format!("macro {got:?}, api {api}")),
        };
    }
    if class == FieldClass::MacroOnly {
        return match (text, api) {
            (Some(_), Value::Null) => Ok(()),
            _ => Err(format!("macro-only: macro {got:?}, api {api}")),
        };
    }
    let (Some(t), false) = (&text, api.is_null()) else {
        // No value on both sides.
        return if text.is_none() && api.is_null() {
            Ok(())
        } else {
            Err(format!("macro {got:?}, api {api}"))
        };
    };
    if let Some(e) = enums
        && !e.contains(t)
    {
        return Err(format!("`{t}` is not a schema word ({e:?})"));
    }
    let same = match (leaf.ty, api) {
        (Type::Number, Value::Number(n)) => {
            // A diagnostic figure may move between the macro's read and the
            // API's look (clock samples, link counters, ages): the type
            // only.
            t.parse::<f64>()
                .is_ok_and(|x| class == FieldClass::Diagnostic || Some(x) == n.as_f64())
        }
        (Type::Bool, Value::Bool(b)) => *t == b.to_string(),
        (Type::Str, Value::String(s)) => t == s,
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(format!("macro `{t}`, api {api}"))
    }
}

/// The every-leaf comparison run once, in one state.
struct Compare {
    failures: Vec<String>,
    /// Leaves with a value on both sides (a macro answer and a non-null
    /// API value).
    valued: BTreeSet<(String, String)>,
    /// The macro's read per leaf (for the `toolhead` == `toolheads.t0`
    /// cross-check).
    by_name: BTreeMap<(String, String), Result<Vec<String>, String>>,
}

/// Run the every-leaf comparison once on `c`, idle or in a chosen state:
/// for each leaf the macro `LEAF_<i>` is read and compared with
/// `objects.get` of the same leaf right after (the two agree, or both
/// have no value). `keep` limits the leaves (a chosen state; by default
/// every leaf).
fn compare_where(c: &LocalClient, leaves: &[Leaf], keep: impl Fn(&Leaf) -> bool) -> Compare {
    let mut out = Compare {
        failures: Vec::new(),
        valued: BTreeSet::new(),
        by_name: BTreeMap::new(),
    };
    let calls = c.hello().unwrap().methods;
    for (i, leaf) in leaves.iter().enumerate() {
        if !keep(leaf) {
            continue;
        }
        let clock = c.handle().clock();
        let t0 = clock.now();
        let got = gcode(c, &format!("LEAF_{i}"));
        let res: ObjectsGetResult = serde_json::from_value(
            c.call(Call::ObjectsGet(ObjectsGetParams {
                select: [(leaf.id.clone(), Some(vec![leaf.path.clone()]))].into(),
            }))
            .unwrap(),
        )
        .unwrap();
        let at = Moment {
            dt_s: clock.now().saturating_duration_since(t0).as_secs_f64(),
            calls: &calls,
        };
        let mut api = &res.objects[&leaf.id];
        for s in leaf.path.split('.') {
            api = api.get(s).unwrap_or(&Value::Null);
        }
        let fs = kind_schema(leaf.kind)
            .fields
            .iter()
            .find(|f| f.path == leaf.path)
            .unwrap();
        let class = kind_schema(leaf.kind).class_of(&leaf.path);
        if got.is_ok() && !api.is_null() {
            out.valued.insert((leaf.id.clone(), leaf.path.clone()));
        }
        if let Err(why) = agree(leaf, class, fs.values.as_deref(), &got, api, &at) {
            out.failures
                .push(format!("printer.{}.{}: {why}", leaf.id, leaf.path));
        }
        out.by_name
            .insert((leaf.id.clone(), leaf.path.clone()), got);
    }
    out
}

/// [`compare_where`] over every leaf.
fn compare_now(c: &LocalClient, leaves: &[Leaf]) -> Compare {
    compare_where(c, leaves, |_| true)
}

/// `toolhead` is `toolheads.t0` (the active one).
fn toolhead_equals_t0(c: &Compare) -> Vec<String> {
    let mut failures = Vec::new();
    for ((id, path), got) in &c.by_name {
        if id == "toolhead" && path != "id" {
            let t0 = &c.by_name[&("toolheads.t0".to_string(), path.clone())];
            if got.as_ref().ok() != t0.as_ref().ok() {
                failures.push(format!(
                    "printer.toolhead.{path} {got:?} != printer.toolheads.t0.{path} {t0:?}"
                ));
            }
        }
    }
    failures
}

/// One leaf of the model via `objects.get`, as a JSON value.
fn api_leaf(c: &LocalClient, id: &str, path: &str) -> Value {
    let res: ObjectsGetResult = serde_json::from_value(
        c.call(Call::ObjectsGet(ObjectsGetParams {
            select: [(id.to_string(), Some(vec![path.to_string()]))].into(),
        }))
        .unwrap(),
    )
    .unwrap();
    let mut v = &res.objects[id];
    for s in path.split('.') {
        v = v.get(s).unwrap_or(&Value::Null);
    }
    v.clone()
}

/// One printer under the daemon: its config text with the `LEAF_<i>`
/// macros added, and the leaves.
struct RuleRig {
    clock: kiseki_time::Clock,
    daemon: Option<Daemon>,
    sim: kiseki_printer::SimSlot,
    dir: PathBuf,
    ids: Vec<(String, Kind)>,
    leaves: Vec<Leaf>,
}

impl RuleRig {
    fn spawn(tag: &str, text: &str, seed: u64, sim: SimOptions, setup: &[&str]) -> RuleRig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-macro-objects-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A plugin with an object of its own, for a config that names it.
        std::fs::create_dir(dir.join("lag")).unwrap();
        std::fs::write(
            dir.join("lag/plugin.kdl"),
            "plugin \"lag\" version=\"1\" api=0 license=\"MPL-2.0\"\nneeds \"stage\"\n\
             stage \"lead\" kind=\"motor-offset\" lib=\"lead.so\"\n",
        )
        .unwrap();
        let f = dir.join("p.kdl");
        std::fs::write(&f, text).unwrap();
        let base = load(&f);
        // One macro per leaf of every object the config gives.
        let ids = macros::object_ids(&base);
        let mut leaves = Vec::new();
        let mut more = String::new();
        for (id, kind) in &ids {
            let schema = kind_schema(*kind);
            for path in macros::macro_leaves(*kind) {
                let fs = schema.fields.iter().find(|f| f.path == path).unwrap();
                more += &format!(
                    "gcode-macro \"LEAF_{}\" {{\n    gcode #\"ECHO {{printer{}}}\"#\n}}\n",
                    leaves.len(),
                    written(id, path)
                );
                leaves.push(Leaf {
                    id: id.clone(),
                    path: path.to_string(),
                    kind: *kind,
                    ty: macros::leaf_type(&fs.ty).unwrap(),
                });
            }
        }
        std::fs::write(&f, format!("{text}\n{more}")).unwrap();
        // Every name loads, with the schema's type (the loader checks it).
        let cfg = kiseki_machine::sim::with_model_calibration(load(&f));
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..sim
        });
        let mut opts = DaemonOptions::new(tag, Ok(cfg), source, &dir);
        opts.retry = None;
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let c = daemon.handle().client();
        oneshot::wait_ready(&c, &Signals::default()).unwrap();
        for l in setup {
            gcode(&c, l).unwrap_or_else(|e| panic!("{l}: {e}"));
        }
        RuleRig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
            ids,
            leaves,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for RuleRig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
                assert!(self.sim.lock().unwrap().is_none());
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run the rule on one printer: `text` is its config. Returns the kinds
/// its model has.
fn rule(
    tag: &str,
    text: &str,
    seed: u64,
    start: Option<[f64; 3]>,
    setup: &[&str],
) -> BTreeSet<Kind> {
    let r = RuleRig::spawn(
        tag,
        text,
        seed,
        SimOptions {
            start,
            ..SimOptions::default()
        },
        setup,
    );
    let c = r.client();
    // The config's ids are the model's, in its order.
    let list: ObjectsListResult =
        serde_json::from_value(c.call(Call::ObjectsList).unwrap()).unwrap();
    let model_ids: Vec<(String, Kind)> = list.objects.into_iter().map(|e| (e.id, e.kind)).collect();
    assert_eq!(
        model_ids, r.ids,
        "{tag}: the config's object ids are not the model's"
    );
    let cmp = compare_now(&c, &r.leaves);
    let mut failures = toolhead_equals_t0(&cmp);
    failures.extend(cmp.failures);
    // Not a comparison of nulls: most leaves have a value on both sides.
    assert!(
        cmp.valued.len() * 2 > r.leaves.len(),
        "{tag}: only {} of {} leaves have a value",
        cmp.valued.len(),
        r.leaves.len()
    );
    assert!(
        failures.is_empty(),
        "{tag}: {} of {} leaves differ:\n{}",
        failures.len(),
        r.leaves.len(),
        failures.join("\n")
    );
    r.ids.iter().map(|(_, k)| *k).collect()
}

#[test]
fn every_object_leaf_reads_in_a_macro_as_objects_get_gives_it() {
    let mut kinds = rule(
        "trident",
        &(trident_text() + "\nplugin \"lag\" path=\"lag\"\n"),
        11,
        Some([150.0, 150.0, 20.0]),
        &[
            "M17",
            "G28",
            "SET_INPUT_SHAPER AXIS=X TYPE=mzv FREQUENCY=40 DAMPING=0.1",
            "G1 X120 Y110 F6000",
            "M400",
        ],
    );
    kinds.extend(rule(
        "ender",
        &ender_text(),
        12,
        None,
        &["M17", "G28", "G1 X50 Y60 F6000", "M400"],
    ));
    let missing: Vec<Kind> = KINDS
        .iter()
        .copied()
        .filter(|k| !kinds.contains(k))
        .collect();
    assert!(missing.is_empty(), "kinds no printer here has: {missing:?}");
}

/// Job/console macros for the state-driven tests (finding 1 to 4 of the
/// OM1b review).
const STATE_MACROS: &str = r#"
gcode-macro "JOBREAD" {
    gcode """
        LET n={printer.job.name}
        ECHO jr {n} {printer.daemon.summary} {printer.job.state}
        """
}
gcode-macro "QR" {
    gcode "ECHO qr {printer.daemon.queue_running}"
}
gcode-macro "LIVE" {
    gcode "ECHO live {printer.toolhead.live_position.x} {printer.machine.motor_position.x}"
}
"#;

/// Finding 1 of the review: `toolhead.live_position` is the live nozzle
/// position mid-move, the same value `machine.motor_position` holds (no
/// mesh), and a macro reading it agrees.
#[test]
fn toolhead_live_position_follows_a_move() {
    let text = format!("{}\n{}", ender_text(), STATE_MACROS);
    let r = RuleRig::spawn(
        "ender-move",
        &text,
        50,
        SimOptions::default(),
        &["M17", "G28"],
    );
    let c = r.client();
    gcode(&c, "G1 X10 Y10 F6000").unwrap();
    gcode(&c, "M400").unwrap();
    assert_eq!(gcode(&c, "LIVE").unwrap(), vec!["live 10 10"]);
    let cc = r.client();
    let mover = r.clock.spawn("mover", move || gcode(&cc, "G1 X200 F600"));
    let mut moving = 0usize;
    for _ in 0..8 {
        r.clock.sleep(Duration::from_millis(2000));
        let lx = api_leaf(&c, "toolhead", "live_position.x")
            .as_f64()
            .unwrap();
        let mx = api_leaf(&c, "machine", "motor_position.x")
            .as_f64()
            .unwrap();
        assert!((lx - mx).abs() < 1e-6, "live {lx} vs motor {mx}");
        if lx > 10.0 + 1.0 && lx < 200.0 - 1.0 {
            moving += 1;
        }
    }
    mover.unwrap().join().unwrap().unwrap();
    // At the end both sides settle at the move's end.
    assert!(moving > 0, "no sample taken mid-move");
    assert_eq!(
        api_leaf(&c, "toolhead", "live_position.x")
            .as_f64()
            .unwrap(),
        200.0
    );
    assert_eq!(gcode(&c, "LIVE").unwrap(), vec!["live 200 200"]);
}

/// Finding 2 of the review: a job's first macro reads the job's own
/// fields (`name`) and agrees with `daemon.summary` and `job.state` at
/// that moment, before any publisher pass has seen the job.
#[test]
fn a_jobs_first_macro_reads_its_own_fields() {
    let text = format!("{}\n{}", ender_text(), STATE_MACROS);
    let r = RuleRig::spawn(
        "ender-job",
        &text,
        51,
        SimOptions::default(),
        &["M17", "G28"],
    );
    let c = r.client();
    c.call(Call::JobStart(JobStartParams {
        file: String::new(),
        run: Some("JOBREAD".into()),
    }))
    .unwrap();
    let d = c
        .wait_state(Duration::from_secs(60), |d| d.job.is_none())
        .unwrap_or_else(|| panic!("job did not end: {:#?}", c.state()));
    let last = d.last_job.as_ref().expect("last_job");
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    assert!(
        last.output
            .iter()
            .any(|o| o == "jr JOBREAD printing running"),
        "{:?}",
        last.output
    );
}

/// Finding 3 of the review: inside a console command
/// `printer.daemon.queue_running` is the running command.
#[test]
fn daemon_queue_running_inside_a_console_command() {
    let text = format!("{}\n{}", ender_text(), STATE_MACROS);
    let r = RuleRig::spawn(
        "ender-qr",
        &text,
        52,
        SimOptions::default(),
        &["M17", "G28"],
    );
    let c = r.client();
    assert_eq!(gcode(&c, "QR").unwrap(), vec!["qr gcode.run"]);
}

/// Finding 4 of the review: the every-leaf comparison also during a
/// paused job (console macros reading the paused job's `job.*` and
/// `daemon.*`), after a finished job (`last_job.*`), and after a fault
/// (`machine.reason` and the release leaves), with real values.
#[test]
fn leaves_agree_during_a_job_after_a_job_and_after_a_fault() {
    let text = format!("{}\n{}", ender_text(), STATE_MACROS);
    let r = RuleRig::spawn(
        "ender-states",
        &text,
        53,
        SimOptions::default(),
        &["M17", "G28"],
    );
    let c = r.client();
    // A job whose heater wait keeps it running long enough to pause: the
    // console macros then read the paused job's state.
    std::fs::write(r.dir.join("job.gcode"), "M140 S40\nM190 S40\n").unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "job.gcode".into(),
        run: None,
    }))
    .unwrap();
    c.wait_state(Duration::from_secs(120), |d| {
        d.job.as_ref().is_some_and(|j| j.state == "running")
    })
    .unwrap_or_else(|| panic!("job did not run: {:#?}", c.state()));
    c.call(Call::JobPause).unwrap();
    let d = c
        .wait_state(Duration::from_secs(120), |d| {
            d.job.as_ref().is_some_and(|j| j.state == "paused")
        })
        .unwrap_or_else(|| panic!("job did not pause: {:#?}", c.state()));
    assert_eq!(d.summary, Summary::Paused, "{d:?}");
    // The job and daemon leaves, from the console through the paused job's
    // interpreter: `job.*` has the paused job, `daemon.summary` `paused`.
    let cmp = compare_where(&c, &r.leaves, |l| l.id == "job" || l.id == "daemon");
    assert!(
        cmp.failures.is_empty(),
        "paused: {}",
        cmp.failures.join("\n")
    );
    assert!(
        cmp.valued
            .contains(&("job".to_string(), "name".to_string()))
            && cmp
                .valued
                .contains(&("daemon".to_string(), "summary".to_string())),
        "job leaves not valued while paused: {:?}",
        cmp.valued
    );
    // Resume and let it finish: `last_job` holds the done job.
    c.call(Call::JobResume).unwrap();
    c.wait_state(Duration::from_secs(120), |d| d.job.is_none())
        .unwrap_or_else(|| panic!("job did not finish: {:#?}", c.state()));
    let cmp = compare_where(&c, &r.leaves, |l| l.id == "last_job");
    assert!(
        cmp.failures.is_empty(),
        "last_job: {}",
        cmp.failures.join("\n")
    );
    assert!(
        cmp.valued
            .contains(&("last_job".to_string(), "status.state".to_string())),
        "last_job not valued: {:?}",
        cmp.valued
    );
    // A fault: the reason and release leaves get real values. A macro
    // cannot run while the machine is faulted (`gcode.run` is refused), so
    // these are checked through the API; the rule holds trivially there.
    c.call(Call::Estop).unwrap();
    c.wait_state(Duration::from_secs(120), |d| {
        d.machine.as_ref().is_some_and(|m| m.state == "faulted")
    })
    .unwrap_or_else(|| panic!("not faulted: {:#?}", c.state()));
    assert!(
        api_leaf(&c, "machine", "reason").is_string(),
        "fault reason not set: {:#?}",
        c.state()
    );
    assert!(
        api_leaf(&c, "machine", "release_in_s").as_f64().is_some(),
        "release_in_s not set while faulted: {:#?}",
        c.state()
    );
}

/// Finding 4 of the review: with a bed mesh in force, the mesh leaves
/// (`machine.mesh_correction.*`) are compared with real values.
#[test]
fn mesh_leaves_agree_when_a_mesh_is_loaded() {
    let r = RuleRig::spawn(
        "trident-mesh",
        &trident_text(),
        54,
        SimOptions {
            start: Some([150.0, 150.0, 20.0]),
            bed_tilt: [0.0, 0.002, -0.001],
            can_bus: true,
            ..SimOptions::default()
        },
        &[
            "M17",
            "G28",
            "BED_MESH_CALIBRATE",
            "G1 X60 Y200 Z1 F6000",
            "M400",
        ],
    );
    let c = r.client();
    let cmp = compare_now(&c, &r.leaves);
    assert!(cmp.failures.is_empty(), "mesh: {}", cmp.failures.join("\n"));
    assert!(
        cmp.valued
            .contains(&("machine".to_string(), "mesh_correction.mesh".to_string())),
        "mesh correction not valued: {:?}",
        cmp.valued
    );
}

/// `PROBE` and `probe.at` set `probes.<name>.last`, and the statement after
/// a `PROBE` in the same macro reads that `PROBE`'s result: never an earlier
/// one, and an error once there is none.
#[test]
fn a_macro_reads_the_probe_it_just_ran() {
    const MACROS: &str = r#"
gcode-macro "TWO" {
    gcode """
        PROBE X=60 Y=100
        LET a={printer.probes.eddy.last.z}
        ECHO a {printer.probes.eddy.last.x} {a}
        PROBE X=160 Y=100 METHOD=scan
        ECHO b {printer.probes.eddy.last.x} {printer.probes.eddy.last.z} {printer.probes.eddy.last.method} {printer.probes.eddy.last.samples}
        """
}
gcode-macro "READ" {
    gcode "ECHO {printer.probes.eddy.last.z}"
}
gcode-macro "HOMED" {
    gcode """
        PROBE X=60 Y=100
        G28 Z
        ECHO {printer.probes.eddy.last.z}
        """
}
"#;
    let r = RuleRig::spawn(
        "probe-last",
        &format!("{}\n{MACROS}", ender_text()),
        57,
        SimOptions {
            bed_tilt: [0.0, 0.002, 0.0],
            ..SimOptions::default()
        },
        &["M17", "G28"],
    );
    let c = r.client();
    let none = |what: &str| {
        assert_eq!(api_leaf(&c, "probes.eddy", "last"), Value::Null, "{what}");
        let e = gcode(&c, "READ").unwrap_err();
        assert!(e.contains("no value now"), "{what}: {e}");
    };
    none("before the first");
    let out = gcode(&c, "TWO").unwrap();
    let words = |tag: &str| -> Vec<String> {
        let mut lines = out.iter().flat_map(|o| o.lines());
        let l = lines
            .find(|l| l.starts_with(tag))
            .unwrap_or_else(|| panic!("{tag}: {out:?}"));
        l.split(' ').skip(1).map(String::from).collect()
    };
    let (a, b) = (words("a "), words("b "));
    assert_eq!((a[0].as_str(), b[0].as_str()), ("60", "160"), "{out:?}");
    let z = |w: &[String]| w[1].parse::<f64>().unwrap();
    // 100 mm along a bed that falls 0.002 mm a mm.
    assert!((z(&a) - z(&b) - 0.2).abs() < 0.02, "{out:?}");
    assert_eq!(b[2], "scan");
    // The API has the same, in the delta before the answer.
    assert_eq!(api_leaf(&c, "probes.eddy", "last.z").as_f64(), Some(z(&b)));
    assert_eq!(api_leaf(&c, "probes.eddy", "last.x").as_f64(), Some(160.0));
    assert_eq!(
        api_leaf(&c, "probes.eddy", "last.samples").to_string(),
        b[3]
    );
    // `probe.at` sets it too, and a line that fails drops it.
    c.call(Call::ProbeAt(kiseki_api::ProbeAtParams {
        x: 80.0,
        y: 90.0,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(api_leaf(&c, "probes.eddy", "last.x").as_f64(), Some(80.0));
    gcode(&c, "READ").unwrap();
    // A line that cannot be read runs nothing, so it keeps the last one.
    for l in [
        "PROBE X=a",
        "PROBE Z=1",
        "PROBE METHOD=static",
        "PROBE X=1 X=2",
    ] {
        gcode(&c, l).unwrap_err();
        assert_eq!(
            api_leaf(&c, "probes.eddy", "last.x").as_f64(),
            Some(80.0),
            "{l}"
        );
    }
    gcode(&c, "PROBE METHOD=tap").unwrap_err();
    none("after a refused PROBE");
    gcode(&c, "TWO").unwrap();
    c.call(Call::ProbeAt(kiseki_api::ProbeAtParams {
        x: 999.0,
        y: 90.0,
        ..Default::default()
    }))
    .unwrap_err();
    none("after a failed probe.at");
    // Homed in between: no height of the old reference.
    let e = gcode(&c, "HOMED").unwrap_err();
    assert!(e.contains("no value now"), "{e}");
    none("after homing Z");
}
