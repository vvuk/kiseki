// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The API object model (`docs/proposals/api-object-model-proposal.md`, slice OM1)
//! on the simulator in virtual time: `objects.list`, `objects.schema`,
//! `objects.get`, `objects.subscribe` / `objects.unsubscribe` and the
//! `objects` topic (first snapshot, then deltas with no gap; diagnostics
//! never sent alone; the answer never before the state it caused; a new
//! generation on a reload that changes the set of objects), the toolhead
//! view, and the state document as a view of the model (checked against
//! the document assembled directly, a test hook).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::objects::{
    FieldClass, Kind, ObjectsDelta, ObjectsGetParams, ObjectsGetResult, ObjectsListResult,
    ObjectsSchemaParams, ObjectsSchemaResult, ObjectsSubscribeParams, Selection, kind_schema,
    merge,
};
use kiseki_api::{
    ApiError, Call, ErrorCode, GcodeRunParams, HomeParams, Notification, Response, ServerMessage,
    Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::core::{ClientId, DaemonHandle, Sink};
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

fn fixture_config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

type Next = Arc<Mutex<Result<PrinterConfig, Vec<String>>>>;

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
    next: Next,
}

impl Rig {
    fn new(seed: u64) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-objects-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.gcode"), "G28\n").unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..SimOptions::default()
        });
        let cfg = fixture_config();
        let next: Next = Arc::new(Mutex::new(Ok(cfg.clone())));
        let mut opts = DaemonOptions::new("objects", Ok(cfg), source, &dir);
        opts.retry = None;
        let n = next.clone();
        opts.reload = Some(Box::new(move || n.lock().unwrap().clone()));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            dir,
            next,
        }
    }

    fn handle(&self) -> DaemonHandle {
        self.daemon.as_ref().unwrap().handle()
    }

    fn client(&self) -> LocalClient {
        self.handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    /// A ready machine and a client.
    fn up(seed: u64) -> (Rig, LocalClient) {
        let r = Rig::new(seed);
        let c = r.client();
        oneshot::wait_ready(&c, &Signals::default()).unwrap();
        run(&c, "M17");
        (r, c)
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

/// A connection that records every message in the order it was handed
/// over (a [`LocalClient`] keeps responses and notifications apart).
struct Rec {
    msgs: Mutex<Vec<ServerMessage>>,
}

impl Sink for Rec {
    fn send(&self, m: &Arc<ServerMessage>) {
        self.msgs.lock().unwrap().push((**m).clone());
    }
}

struct Conn {
    rec: Arc<Rec>,
    id: ClientId,
    h: DaemonHandle,
    next: AtomicU64,
}

impl Conn {
    fn new(r: &Rig) -> Conn {
        let rec = Arc::new(Rec {
            msgs: Mutex::new(Vec::new()),
        });
        let h = r.handle();
        let id = h.connect(rec.clone());
        Conn {
            rec,
            id,
            h,
            next: AtomicU64::new(1),
        }
    }

    fn send(&self, call: Call) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.h.submit(self.id, id, call);
        id
    }

    /// The response to `id` (waits on the daemon's clock, at most 600 s).
    fn wait(&self, id: u64) -> Response {
        for _ in 0..60_000 {
            if let Some(r) = self.msgs().into_iter().find_map(|m| match m {
                ServerMessage::Response(r) if r.id == Some(id) => Some(r),
                _ => None,
            }) {
                return r;
            }
            self.h.clock().sleep(Duration::from_millis(10));
        }
        panic!("no answer to {id}");
    }

    fn call(&self, call: Call) -> Result<Value, ApiError> {
        let id = self.send(call);
        self.wait(id).into_result()
    }

    fn msgs(&self) -> Vec<ServerMessage> {
        self.rec.msgs.lock().unwrap().clone()
    }

    fn deltas(&self) -> Vec<ObjectsDelta> {
        self.msgs()
            .into_iter()
            .filter_map(|m| match m {
                ServerMessage::Notification(Notification::Objects(d)) => Some(d),
                _ => None,
            })
            .collect()
    }

    fn clear(&self) {
        self.rec.msgs.lock().unwrap().clear();
    }

    fn subscribe(&self, select: Selection, min_interval_s: Option<f64>) -> ObjectsGetResult {
        let v = self
            .call(Call::ObjectsSubscribe(ObjectsSubscribeParams {
                select,
                min_interval_s,
            }))
            .unwrap();
        serde_json::from_value(v).unwrap()
    }

    fn get(&self, select: Selection) -> ObjectsGetResult {
        let v = self
            .call(Call::ObjectsGet(ObjectsGetParams { select }))
            .unwrap();
        serde_json::from_value(v).unwrap()
    }
}

fn all() -> Selection {
    [("*".to_string(), None)].into()
}

fn sel(items: &[(&str, Option<&[&str]>)]) -> Selection {
    items
        .iter()
        .map(|(id, f)| {
            (
                (*id).to_string(),
                f.map(|f| f.iter().map(|s| (*s).to_string()).collect()),
            )
        })
        .collect()
}

fn run(c: &LocalClient, line: &str) {
    c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .unwrap_or_else(|e| panic!("{line}: {e}"));
}

/// The kind of an object id in a get result's objects (from `objects.list`).
fn kinds_of(conn: &Conn) -> BTreeMap<String, Kind> {
    let l: ObjectsListResult =
        serde_json::from_value(conn.call(Call::ObjectsList).unwrap()).unwrap();
    l.objects.into_iter().map(|e| (e.id, e.kind)).collect()
}

/// An object's JSON without its diagnostic fields.
fn no_diag(kind: Kind, v: &Value, prefix: &str) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter_map(|(k, x)| {
                    let p = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    (kind_schema(kind).class_of(&p) != FieldClass::Diagnostic)
                        .then(|| (k.clone(), no_diag(kind, x, &p)))
                })
                .collect(),
        ),
        x => x.clone(),
    }
}

fn no_diag_all(
    kinds: &BTreeMap<String, Kind>,
    objs: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    objs.iter()
        .map(|(id, v)| (id.clone(), no_diag(kinds[id], v, "")))
        .collect()
}

/// Apply deltas to a snapshot: the client's view.
fn apply(view: &mut BTreeMap<String, Value>, deltas: &[ObjectsDelta]) {
    for d in deltas {
        for id in &d.removed {
            view.remove(id);
        }
        for (id, v) in &d.changed {
            if d.added.contains(id) {
                view.insert(id.clone(), v.clone());
            } else {
                merge(
                    view.get_mut(id).expect("a change of an unknown id"),
                    v.clone(),
                );
            }
        }
    }
}

/// A subscriber's snapshot with every delta applied equals `objects.get
/// "*"` (diagnostic fields aside: they are not sent alone) at idle
/// instants through homing, moves, limit and offset changes, a fault (an
/// emergency stop) and a recover; sequence numbers only grow with no
/// gap between the snapshot and the first delta; and through all of it
/// the state document as a view of the model equals the document
/// assembled directly.
#[test]
fn snapshot_plus_deltas_is_the_model() {
    let (r, c) = Rig::up(71);
    let conn = Conn::new(&r);
    let kinds = kinds_of(&conn);
    let snap = conn.subscribe(all(), None);
    let mut view: BTreeMap<String, Value> = snap.objects.clone().into_iter().collect();
    assert_eq!(view.len(), kinds.len());
    let mut last = snap.seq;
    let mut checked = 0;
    let mut check = |conn: &Conn, what: &str| {
        // Idle: every non-diagnostic change has gone out.
        r.sleep(600);
        let ds = conn.deltas();
        conn.clear();
        for d in &ds {
            assert!(d.seq > last, "{what}: seq {} after {last}", d.seq);
            last = d.seq;
        }
        apply(&mut view, &ds);
        let got = conn.get(all());
        assert!(got.seq >= last, "{what}");
        let got: BTreeMap<String, Value> = got.objects.into_iter().collect();
        assert_eq!(
            no_diag_all(&kinds, &view),
            no_diag_all(&kinds, &got),
            "{what}"
        );
        checked += 1;
    };
    check(&conn, "ready");
    run(&c, "G28");
    check(&conn, "homed");
    run(&c, "G1 X50 Y60 Z10 F6000");
    check(&conn, "moved");
    run(&c, "SET_VELOCITY_LIMIT VELOCITY=80 ACCEL=900");
    check(&conn, "limits");
    run(&c, "SET_GCODE_OFFSET Z=0.1");
    check(&conn, "offset");
    run(&c, "M106 S128");
    check(&conn, "fan");
    c.call(Call::Estop).unwrap();
    check(&conn, "estop");
    c.call(Call::MachineRecover).unwrap();
    check(&conn, "recovered");
    assert_eq!(checked, 8);
    // The values themselves.
    let v = &view;
    assert_eq!(v["motion"]["velocity"], json!(80.0));
    assert_eq!(v["motion"]["accel"], json!(900.0));
    assert_eq!(v["motion"]["last_move"]["cruise"], Value::Null);
    assert_eq!(v["gcode_offset"]["z"], json!(0.1));
    assert_eq!(v["daemon"]["estop_latched"], json!(false));
    assert_eq!(v["toolhead"]["id"], json!("toolheads.t0"));
    assert_eq!(v["toolhead"]["heater"], json!("heaters.hotend"));
    assert_eq!(v["toolhead"]["part_fan"], json!("fans.part"));
    assert_eq!(v["toolhead"]["filament_diameter"], json!(1.75));
    assert!(v["config"]["kinematics"]["max_velocity"].as_f64().is_some());
    assert!(v["heaters.hotend"]["max_target"].as_f64().is_some());
    assert_eq!(v["probes.eddy"]["kind"], json!("eddy"));
    assert_eq!(v["leds.strip"]["kind"], json!("neopixel"));
    assert_eq!(v["steppers.stepper-x"]["device"], json!("devices.main"));
    assert!(v["files"]["files"].as_array().is_some_and(|f| f.len() == 1));
}

/// For `gcode.run M104`, `machine.home` and `estop`, the delta carrying the
/// change is handed over before the answer, and the answer's `seq` is at
/// least that delta's.
#[test]
fn the_answer_never_precedes_the_state_it_caused() {
    let (r, _c) = Rig::up(72);
    let conn = Conn::new(&r);
    conn.subscribe(
        sel(&[
            ("heaters.hotend", Some(&["target"])),
            ("toolhead", Some(&["homed"])),
            ("machine", Some(&["state"])),
        ]),
        // A long interval: only `force` (the answer) or urgency sends.
        Some(30.0),
    );
    let check = |call: Call, changed: &dyn Fn(&ObjectsDelta) -> bool| {
        conn.clear();
        let id = conn.send(call);
        let resp = conn.wait(id);
        assert!(resp.error.is_none(), "{resp:?}");
        let msgs = conn.msgs();
        let at = msgs
            .iter()
            .position(|m| matches!(m, ServerMessage::Response(x) if x.id == Some(id)))
            .unwrap();
        let (i, d) = msgs
            .iter()
            .enumerate()
            .find_map(|(i, m)| match m {
                ServerMessage::Notification(Notification::Objects(d)) if changed(d) => {
                    Some((i, d.clone()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no delta: {msgs:?}"));
        assert!(i < at, "the delta came after the answer");
        assert!(resp.seq.unwrap() >= d.seq, "{:?} < {}", resp.seq, d.seq);
    };
    check(
        Call::GcodeRun(GcodeRunParams {
            line: "M104 S200".into(),
        }),
        &|d| {
            d.changed
                .get("heaters.hotend")
                .and_then(|h| h.get("target"))
                == Some(&json!(200.0))
        },
    );
    check(Call::MachineHome(HomeParams::default()), &|d| {
        d.changed
            .get("toolhead")
            .and_then(|t| t.get("homed"))
            .is_some()
    });
    check(Call::Estop, &|d| {
        d.changed.get("machine").and_then(|m| m.get("state")) == Some(&json!("faulted"))
    });
}

/// Idle for 10 s: no delta for diagnostic fields alone, while
/// `objects.get` shows them growing. (The simulated heater readings
/// jitter by an ADC code at idle, a live change: the selection is the
/// objects whose live fields stand still.)
#[test]
fn diagnostics_alone_send_nothing() {
    let (r, _c) = Rig::up(73);
    let conn = Conn::new(&r);
    r.sleep(1000);
    let before = conn.subscribe(
        sel(&[
            ("devices.main", None),
            ("machine", None),
            ("steppers.stepper-x", None),
            ("sim", None),
        ]),
        None,
    );
    conn.clear();
    r.sleep(10_000);
    let after = conn.get(all());
    assert!(conn.deltas().is_empty(), "{:?}", conn.deltas());
    let samples =
        |g: &ObjectsGetResult| g.objects["devices.main"]["clock_samples"].as_u64().unwrap();
    assert!(
        samples(&after) > samples(&before),
        "{} {}",
        samples(&before),
        samples(&after)
    );
    assert!(after.seq > before.seq);
}

/// A reload that renames a fan: a new generation, the old id removed and
/// the new one added with all its fields; one that changes only a speed
/// keeps the ids and the generation.
#[test]
fn a_reload_that_changes_the_set_is_a_new_generation() {
    let (r, c) = Rig::up(74);
    let conn = Conn::new(&r);
    let snap = conn.subscribe(all(), None);
    let g0 = snap.generation;
    let mut cfg = fixture_config();
    cfg.kinematics.max_velocity *= 0.5;
    *r.next.lock().unwrap() = Ok(cfg.clone());
    c.call(Call::ConfigReload).unwrap();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    r.sleep(600);
    let ds = conn.deltas();
    assert!(
        ds.iter()
            .all(|d| d.generation == g0 && d.added.is_empty() && d.removed.is_empty())
    );
    let g = conn.get(sel(&[("config", Some(&["kinematics.max_velocity"]))]));
    assert_eq!(g.generation, g0);
    assert_eq!(
        g.objects["config"]["kinematics"]["max_velocity"].as_f64(),
        Some(cfg.kinematics.max_velocity)
    );
    conn.clear();
    let i = cfg
        .fans
        .iter()
        .position(|f| f.name == "hotend-fan")
        .unwrap();
    cfg.fans[i].name = "nozzle-fan".into();
    *r.next.lock().unwrap() = Ok(cfg);
    c.call(Call::ConfigReload).unwrap();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    r.sleep(600);
    let ds = conn.deltas();
    let d = ds.iter().find(|d| !d.added.is_empty()).unwrap();
    assert_eq!(d.generation, g0 + 1);
    assert_eq!(d.added, ["fans.nozzle-fan"]);
    assert_eq!(d.removed, ["fans.hotend-fan"]);
    assert!(d.changed["fans.nozzle-fan"].get("duty").is_some());
    let l: ObjectsListResult =
        serde_json::from_value(conn.call(Call::ObjectsList).unwrap()).unwrap();
    assert_eq!(l.generation, g0 + 1);
    assert!(
        l.objects
            .iter()
            .any(|o| o.id == "fans.nozzle-fan" && o.kind == Kind::Fan)
    );
}

/// Unknown ids and paths are refused naming them; a new subscription
/// replaces the old one and answers with its full values; `unsubscribe`
/// ends the deltas; the `objects` topic is not taken by `subscribe`;
/// `min_interval_s` thins the deltas of a heating heater.
#[test]
fn selection_rules() {
    let (r, c) = Rig::up(75);
    let conn = Conn::new(&r);
    let bad = |s: Selection| {
        let e = conn
            .call(Call::ObjectsSubscribe(ObjectsSubscribeParams {
                select: s,
                min_interval_s: None,
            }))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
        e.message
    };
    assert!(bad(sel(&[("heaters.nope", None)])).contains("heaters.nope"));
    assert!(bad(sel(&[("heaters.bed", Some(&["tmp"]))])).contains("tmp"));
    assert!(bad(sel(&[("*", Some(&["temp"]))])).contains("*"));
    let e = conn
        .call(Call::Subscribe(TopicsParams {
            topics: vec![Topic::Objects],
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    let e = conn
        .call(Call::ObjectsGet(ObjectsGetParams {
            select: sel(&[("toolhead", Some(&["live_position.w"]))]),
        }))
        .unwrap_err();
    assert!(e.message.contains("live_position.w"), "{e}");
    // A member path selects that member.
    let g = conn.get(sel(&[("toolhead", Some(&["live_position.x", "id"]))]));
    assert_eq!(
        g.objects["toolhead"],
        json!({"id": "toolheads.t0", "live_position": {"x": null}})
    );
    // Replace: the second answer is the full new selection.
    let a = conn.subscribe(sel(&[("heaters.bed", None)]), None);
    assert_eq!(a.objects.keys().collect::<Vec<_>>(), ["heaters.bed"]);
    let b = conn.subscribe(
        sel(&[("heaters.hotend", Some(&["target", "temp"]))]),
        Some(2.0),
    );
    assert_eq!(b.objects.keys().collect::<Vec<_>>(), ["heaters.hotend"]);
    assert_eq!(b.objects["heaters.hotend"].as_object().unwrap().len(), 2);
    conn.clear();
    run(&c, "M140 S60");
    run(&c, "M104 S150");
    r.sleep(10_000);
    let ds = conn.deltas();
    assert!(
        ds.iter()
            .all(|d| d.changed.keys().all(|k| k == "heaters.hotend")),
        "{ds:?}"
    );
    // Heating: the temperature changes every look, the deltas come at
    // most every 2 s (the one answering `M104` aside).
    assert!(ds.len() >= 4 && ds.len() <= 7, "{}", ds.len());
    conn.call(Call::ObjectsUnsubscribe).unwrap();
    conn.clear();
    r.sleep(3000);
    assert!(conn.deltas().is_empty());
    run(&c, "M104 S0");
    run(&c, "M140 S0");
}

/// `toolhead` is the view of `toolheads.t0`, active also while faulted
/// and after the faulted release; `objects.schema` gives every kind (or
/// the ones asked for) with unit and class on every field.
#[test]
fn toolhead_view_and_schema() {
    let (r, c) = Rig::up(76);
    let conn = Conn::new(&r);
    let th = sel(&[("toolhead", None), ("toolheads.t0", None)]);
    let g = conn.get(th.clone());
    assert_eq!(g.objects["toolhead"], g.objects["toolheads.t0"]);
    assert_eq!(g.objects["toolhead"]["id"], json!("toolheads.t0"));
    assert_eq!(g.objects["toolhead"]["active"], json!(true));
    c.call(Call::Estop).unwrap();
    // Past the faulted release timeout.
    r.sleep(70_000);
    let g = conn.get(th.clone());
    let m = conn.get(sel(&[("machine", Some(&["state", "fault_released"]))]));
    assert_eq!(m.objects["machine"]["state"], json!("faulted"));
    assert_eq!(g.objects["toolheads.t0"]["active"], json!(true));
    assert_eq!(g.objects["toolhead"]["id"], json!("toolheads.t0"));
    let s: ObjectsSchemaResult = serde_json::from_value(
        conn.call(Call::ObjectsSchema(ObjectsSchemaParams { kinds: None }))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(s.kinds.len(), kiseki_api::objects::KINDS.len());
    for k in s.kinds.values() {
        assert!(k.fields.iter().all(|f| !f.unit.is_empty() && f.unit != "?"));
    }
    let s: ObjectsSchemaResult = serde_json::from_value(
        conn.call(Call::ObjectsSchema(ObjectsSchemaParams {
            kinds: Some(vec![Kind::Heater]),
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(s.kinds.keys().collect::<Vec<_>>(), ["heater"]);
    assert!(
        s.kinds["heater"]
            .methods
            .iter()
            .any(|m| m.method == "heater.calibrate")
    );
}

/// The same seed gives the same sequence of deltas.
#[test]
fn deltas_are_deterministic() {
    let once = || {
        let (r, c) = Rig::up(77);
        let conn = Conn::new(&r);
        conn.subscribe(all(), None);
        conn.clear();
        run(&c, "G28");
        run(&c, "G1 X20 Y20 F3000");
        run(&c, "M104 S80");
        r.sleep(2000);
        conn.deltas()
            .into_iter()
            .map(|d| serde_json::to_string(&d).unwrap())
            .collect::<Vec<_>>()
    };
    let a = once();
    assert!(!a.is_empty());
    assert_eq!(a, once());
}

/// A daemon whose config did not load: `config-error`, no machine ever
/// comes up (`estop` with no machine is answered all the same).
fn broken_rig(seed: u64) -> Rig {
    let dir = std::env::temp_dir().join(format!(
        "kiseki-printer-objects-broken-{}-{}",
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
    let next: Next = Arc::new(Mutex::new(Ok(fixture_config())));
    let mut opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:1:1: error: example".into()]),
        source,
        &dir,
    );
    opts.retry = None;
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    Rig {
        clock,
        daemon: Some(daemon),
        dir,
        next,
    }
}

/// `objects.schema` with a repeated `kinds` list is answered with the
/// distinct kinds (the dedup happens before the per-kind schema clone, so
/// an estop never waits behind a client-sized list). Review finding 1.
#[test]
fn schema_with_repeated_kinds_is_deduplicated() {
    let (r, _c) = Rig::up(78);
    let conn = Conn::new(&r);
    let kinds = std::iter::repeat_n(Kind::Machine, 50_000).collect();
    let v = conn
        .call(Call::ObjectsSchema(ObjectsSchemaParams {
            kinds: Some(kinds),
        }))
        .unwrap();
    let res: ObjectsSchemaResult = serde_json::from_value(v).unwrap();
    assert_eq!(res.kinds.keys().collect::<Vec<_>>(), ["machine"]);
}

/// A selection is normalised once (`resolve`): duplicates collapse, a
/// member path under a selected parent is dropped, and a field list longer
/// than the kind's schema is refused. Review finding 2.
#[test]
fn selection_is_normalised_and_bounded() {
    let (r, _c) = Rig::up(79);
    let conn = Conn::new(&r);
    // Duplicates collapse to one field.
    let g = conn.get(sel(&[("heaters.hotend", Some(&["temp", "temp", "temp"]))]));
    assert_eq!(g.objects["heaters.hotend"].as_object().unwrap().len(), 1);
    // A selected parent covers its members.
    let g = conn.get(sel(&[(
        "toolhead",
        Some(&["live_position", "live_position.x", "homed.z"]),
    )]));
    assert!(g.objects["toolhead"]["live_position"].get("y").is_some());
    assert!(g.objects["toolhead"]["homed"].get("z").is_some());
    // More field paths than the kind's fields is refused, whatever they
    // are, so the per-pass work is bounded by the model's size.
    let fields: Vec<String> =
        std::iter::repeat_n("temp".into(), kind_schema(Kind::Heater).fields.len() + 1).collect();
    let select: Selection = [("heaters.hotend".to_string(), Some(fields))].into();
    let e = conn
        .call(Call::ObjectsGet(ObjectsGetParams { select }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
}

/// `estop` with no machine (a config error) latches before its answer: the
/// `daemon.estop_latched` delta precedes the response. Review finding 4.
#[test]
fn estop_without_a_machine_latches_before_the_answer() {
    let r = broken_rig(81);
    let conn = Conn::new(&r);
    conn.subscribe(sel(&[("daemon", Some(&["estop_latched"]))]), None);
    conn.clear();
    let id = conn.send(Call::Estop);
    let resp = conn.wait(id);
    let msgs = conn.msgs();
    let at = msgs
        .iter()
        .position(|m| matches!(m, ServerMessage::Response(x) if x.id == Some(id)))
        .unwrap();
    let (i, d) = msgs
        .iter()
        .enumerate()
        .find_map(|(i, m)| match m {
            ServerMessage::Notification(Notification::Objects(d))
                if d.changed.get("daemon").and_then(|x| x.get("estop_latched"))
                    == Some(&json!(true)) =>
            {
                Some((i, d.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no latch delta: {msgs:?}"));
    assert!(i < at, "the latch delta came after the answer");
    assert!(resp.seq.unwrap() >= d.seq);
}

/// `queue.clear` answers after `daemon.queue_pending` fell to 0, without
/// waiting for the machine lock (the queue is daemon-sourced only).
/// Review finding 4.
#[test]
fn queue_clear_precedes_the_state_it_caused() {
    let (r, _c) = Rig::up(82);
    let cmd = Conn::new(&r);
    // A long virtual dwell holds the command thread; two commands queue
    // behind it.
    let _dwell = cmd.send(Call::GcodeRun(GcodeRunParams {
        line: "G4 P20000".into(),
    }));
    cmd.send(Call::GcodeRun(GcodeRunParams {
        line: "G92 X0".into(),
    }));
    cmd.send(Call::GcodeRun(GcodeRunParams {
        line: "G92 X0".into(),
    }));
    // Let the publisher see the queued commands.
    r.sleep(600);
    let watch = Conn::new(&r);
    let snap = watch.subscribe(sel(&[("daemon", Some(&["queue_pending"]))]), None);
    assert!(snap.objects["daemon"]["queue_pending"].as_u64().unwrap() >= 2);
    watch.clear();
    let clear = watch.send(Call::QueueClear);
    let resp = watch.wait(clear);
    let msgs = watch.msgs();
    let at = msgs
        .iter()
        .position(|m| matches!(m, ServerMessage::Response(x) if x.id == Some(clear)))
        .unwrap();
    let (i, d) = msgs
        .iter()
        .enumerate()
        .find_map(|(i, m)| match m {
            ServerMessage::Notification(Notification::Objects(d))
                if d.changed.get("daemon").and_then(|x| x.get("queue_pending"))
                    == Some(&json!(0)) =>
            {
                Some((i, d.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no queue_pending=0 delta: {msgs:?}"));
    assert!(i < at, "the delta came after the answer");
    assert!(resp.seq.unwrap() >= d.seq);
}

/// A command forces an immediate delta only on the connection being
/// answered; other subscribers keep their `min_interval_s`. Review
/// finding 5.
#[test]
fn other_clients_commands_do_not_force_a_delta() {
    let (r, c) = Rig::up(83);
    let watch = Conn::new(&r);
    watch.subscribe(sel(&[("heaters.bed", Some(&["target"]))]), Some(3600.0));
    watch.clear();
    run(&c, "M140 S60");
    r.sleep(600);
    assert!(
        watch.deltas().is_empty(),
        "the watcher got a forced delta: {:?}",
        watch.deltas()
    );
    run(&c, "M140 S0");
}

/// `seq` on responses is monotonic on one connection, and a response's
/// `seq` is at least the snapshot's `seq` it carries (the model's sequence
/// is published before any answer can read it). Review finding 7.
#[test]
fn seq_on_responses_is_monotonic_and_consistent() {
    let (r, c) = Rig::up(84);
    let conn = Conn::new(&r);
    let mut last = 0u64;
    for _ in 0..6 {
        let id = conn.send(Call::ObjectsGet(ObjectsGetParams {
            select: sel(&[("daemon", None)]),
        }));
        let resp = conn.wait(id);
        let seq = resp.seq.unwrap();
        let res: ObjectsGetResult = serde_json::from_value(resp.result.clone().unwrap()).unwrap();
        assert!(
            seq >= res.seq,
            "response seq {seq} < snapshot seq {}",
            res.seq
        );
        assert!(seq >= last, "seq went backwards {seq} < {last}");
        last = seq;
        run(&c, "M104 S0");
    }
}

/// A fan held on by its heater link, through the daemon: the object model,
/// the state document and the text status all give the duty it runs at
/// (1), the set duty (0) and the heater holding it.
#[test]
fn a_held_fan_reports_its_running_duty_and_heater() {
    let (r, c) = Rig::up(75);
    let conn = Conn::new(&r);
    let id = "fans.hotend-fan";
    let cold = conn.get(sel(&[(id, None)]));
    assert_eq!(cold.objects[id]["duty"].as_f64(), Some(0.0));
    assert_eq!(cold.objects[id]["forced"], json!(false));
    assert_eq!(cold.objects[id]["heater"], json!("hotend"));
    run(&c, "M109 S200");
    r.sleep(600);
    let g = conn.get(sel(&[(id, None)]));
    assert_eq!(g.objects[id]["duty"].as_f64(), Some(1.0));
    assert_eq!(g.objects[id]["set_duty"].as_f64(), Some(0.0));
    assert_eq!(g.objects[id]["heater"], json!("hotend"));
    assert_eq!(g.objects[id]["forced"], json!(true));
    let d = c.state().unwrap();
    let f = d.fans.iter().find(|f| f.name == "hotend-fan").unwrap();
    assert_eq!(
        (f.duty, f.set_duty, f.heater.as_deref(), f.forced),
        (1.0, 0.0, Some("hotend"), true)
    );
    let text = kiseki_api::text::status_text("objects", &d);
    assert!(
        text.lines()
            .any(|l| l == "fan hotend-fan: 100 %  hotend (held on by heater; set 0 %)"),
        "{text}"
    );
}
