// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate screen through the view with the daemon's state given
//! as fixtures (no session: the requests the screens make are read from
//! the queue): golden images of each page, what each start asks and
//! sends, the eddy session's steps as the daemon says them, the 500 ms
//! after a page or step, Abort, and the redraw of a mesh and of a
//! progress line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

#[path = "common/cal.rs"]
mod cal;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kiseki_api::{HeaterCalibrateMethod, HeaterGains, StateDoc};
use kiseki_gui::backend::Memory;
use kiseki_gui::defaults::{Choices, Preset};
use kiseki_gui::frame::{Frame, PixelFormat};
use kiseki_gui::msg::{Axis, Extra, Homing, Link, PartFan, Request, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::session::Requests;
use kiseki_gui::view::View;
use kiseki_gui::{model, png, ui};
use slint::{ComponentHandle as _, Model as _};

const CHANNEL: u8 = 8;
const SHARE: f64 = 0.0001;

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

fn extra() -> Extra {
    Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        factors: Some((100.0, 100.0)),
        part_fan: Some(PartFan {
            name: "part".into(),
            rule: None,
        }),
        hotend: Some("hotend".into()),
        mesh: Some(cal::mesh()),
        load_cell: true,
        shaper: Some(cal::shaper()),
        ..Default::default()
    }
}

struct Rig {
    g: Gui,
    requests: Arc<Requests>,
    /// `resonance.last` reads asked so far (not in [`Rig::sent`]).
    reads: usize,
}

fn rig(w: u32, h: u32, doc: StateDoc) -> Rig {
    rig_with(w, h, doc, Choices::default(), extra())
}

/// The rig with the settings file's `choices` and the objects `e`.
fn rig_with(w: u32, h: u32, doc: StateDoc, choices: Choices, e: Extra) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
        choices,
        Vec::new(),
    )));
    for m in [
        UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })),
        UiMsg::Session(SessionUi::Extra(Box::new(e))),
        UiMsg::Session(SessionUi::State(Box::new(doc))),
        UiMsg::Stop(StopUi::Line {
            up: true,
            why: None,
        }),
    ] {
        g.message(m);
    }
    g.app().set_screen(4);
    g.render().unwrap();
    let mut r = Rig {
        g,
        requests,
        reads: 0,
    };
    r.wait(600);
    r
}

impl Rig {
    fn state(&mut self, doc: StateDoc) {
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(doc))));
        self.g.render().unwrap();
    }
    fn msg(&mut self, m: SessionUi) {
        self.g.message(UiMsg::Session(m));
        self.g.render().unwrap();
    }
    fn page(&mut self, p: i32) {
        let c = self.g.app().global::<ui::Calib>();
        c.set_page(p);
        c.invoke_opened();
        self.g.render().unwrap();
    }
    fn wait(&mut self, ms: u64) {
        self.g.clock().clone().sleep(Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
        self.g.render().unwrap();
    }
    /// To the step where `key` is asked, settled.
    fn toward(&mut self, key: &str) {
        for _ in 0..6 {
            self.wait(600);
            if !cal::toward(self.g.app(), key) {
                break;
            }
        }
    }
    /// A step's button that asks nothing, then the new step's wait.
    fn go(&mut self, i: i32) {
        self.wait(600);
        self.calib().invoke_go(i);
        self.g.render().unwrap();
        self.wait(600);
    }
    fn body(&self) -> String {
        self.calib().get_body().to_string()
    }
    fn calib(&self) -> ui::Calib<'_> {
        self.g.app().global::<ui::Calib>()
    }
    fn ask(&self) -> String {
        self.g.app().global::<ui::Ask>().get_key().to_string()
    }
    fn arm(&mut self, key: &str) {
        self.g.app().global::<ui::Ask>().invoke_arm(key.into());
        self.g.render().unwrap();
    }
    fn yes(&mut self) {
        let k = self.ask();
        self.g.app().global::<ui::Ask>().invoke_yes(k.into());
        self.g.render().unwrap();
    }
    /// What was asked of the session since the last look (left waiting),
    /// the reads of the resonance results apart (counted, answered).
    fn sent(&mut self) -> Vec<Request> {
        let v = self.requests.drain();
        let mut out = Vec::new();
        for (token, r) in v {
            if matches!(r, Request::ResonanceLast | Request::HeaterLast) {
                self.reads += usize::from(r == Request::ResonanceLast);
                self.g.message(UiMsg::Session(SessionUi::Answered {
                    slot: r.slot(),
                    token,
                    ok: true,
                }));
            } else {
                out.push(r);
            }
        }
        out
    }
    /// The same, each answered `ok`.
    fn sent_answered(&mut self, ok: bool) -> Vec<Request> {
        let v = self.requests.drain();
        let mut out = Vec::new();
        for (token, r) in v {
            self.g.message(UiMsg::Session(SessionUi::Answered {
                slot: r.slot(),
                token,
                ok,
            }));
            if matches!(r, Request::ResonanceLast | Request::HeaterLast) {
                self.reads += usize::from(r == Request::ResonanceLast);
            } else {
                out.push(r);
            }
        }
        out
    }
}

fn snapshot(file: &str, f: &Frame) {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(file);
    let rgb = f.to_rgb8();
    if std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, png::encode(f.width(), f.height(), &rgb, false)).unwrap();
        return;
    }
    let want = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (KISEKI_UPDATE_SNAPSHOTS=1 writes it)",
            path.display()
        )
    });
    let (ww, wh, want) = png::decode(&want).unwrap();
    assert_eq!((ww, wh), (f.width(), f.height()), "{file}: size");
    let differ = rgb
        .chunks(3)
        .zip(want.chunks(3))
        .filter(|(a, b)| {
            a.iter()
                .zip(b.iter())
                .any(|(x, y)| x.abs_diff(*y) > CHANNEL)
        })
        .count();
    let allowed = (SHARE * f64::from(ww * wh)).floor() as usize;
    if differ > allowed {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(file);
        std::fs::write(&out, png::encode(f.width(), f.height(), &rgb, true)).unwrap();
        panic!(
            "{file}: {differ} pixels differ (at most {allowed}); this run's picture: {}",
            out.display()
        );
    }
}

/// A heater calibration's progress, as the daemon sends it.
const HEATING: &str = "heater-calibrate: heating to 215.0 °C, then switching around it until the \
                       swing is even";

fn output(what: &str, lines: Vec<String>) -> SessionUi {
    SessionUi::Output {
        what: what.into(),
        lines,
    }
}

fn idle_homed() -> StateDoc {
    cal::with(fixture("idle"), [true; 3], Some(cal::eddy(None, None)))
}

/// Each page at each of the four sizes.
fn goldens(w: u32, h: u32) {
    let mut r = rig(w, h, idle_homed());
    r.msg(SessionUi::Resonance(Box::new(cal::resonance())));
    let shot = |r: &mut Rig, name: &str| {
        r.wait(600);
        snapshot(&format!("calibrate-{name}-{w}x{h}.png"), r.g.frame());
    };
    for (p, name) in [(0, "mesh"), (1, "level"), (2, "probe"), (3, "shaper")] {
        r.page(p);
        shot(&mut r, name);
    }
    // The input shaper: Y failed; then the steps before a result.
    r.calib().invoke_choose_axis(1);
    shot(&mut r, "shaper-failed");
    r.calib().invoke_choose_axis(0);
    r.msg(SessionUi::Resonance(Box::default()));
    shot(&mut r, "shaper-measure");
    r.state(cal::with(fixture("idle"), [false; 3], None));
    shot(&mut r, "shaper-home");
    let mut d = idle_homed();
    d.queue.running = Some("resonance.measure".into());
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "resonance".into(),
        line: cal::RESONANCE_STEP.into(),
    });
    shot(&mut r, "shaper-running");
    r.state(idle_homed());
    // The heaters, step by step.
    r.page(4);
    shot(&mut r, "heater");
    r.calib().invoke_method(1);
    shot(&mut r, "heater-pid");
    r.go(1);
    shot(&mut r, "heater-target");
    r.arm("fit");
    shot(&mut r, "heater-ask");
    r.yes();
    r.sent();
    let mut d = idle_homed();
    d.queue.running = Some("heater.calibrate".into());
    d.heaters[0].control = Some("calibration".into());
    d.heaters[0].temp = Some(187.3);
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "heater-calibrate".into(),
        line: HEATING.into(),
    });
    shot(&mut r, "heater-running");
    r.state(idle_homed());
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_pid())));
    shot(&mut r, "heater-result-pid");
    // The model's result, of another client's run.
    r.msg(SessionUi::Link(Link::Lost { why: "x".into() }));
    r.msg(SessionUi::Link(Link::Up {
        printer: "p".into(),
    }));
    let mut d = idle_homed();
    d.queue.running = Some("heater.calibrate".into());
    r.state(d);
    r.state(idle_homed());
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_model(true))));
    shot(&mut r, "heater-result-model");
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_model(false))));
    shot(&mut r, "heater-not-saved");
    r.go(1);
    shot(&mut r, "heater-config");
    // The load cell, step by step.
    r.state(cal::with(fixture("idle"), [false; 3], None));
    r.page(5);
    shot(&mut r, "cell");
    r.msg(output("Read the load cell", cal::cell_read(-200025.3)));
    shot(&mut r, "cell-home");
    r.state(idle_homed());
    r.msg(output("Read the load cell", cal::cell_read(-198025.3)));
    shot(&mut r, "cell-delay");
    r.msg(output("Measure the delay", cal::cell_delay()));
    r.state(cal::with(fixture("idle"), [true, true, false], None));
    shot(&mut r, "cell-home-z");
    r.state(idle_homed());
    shot(&mut r, "cell-done");
    // Every reading failed; then a refusal: the nozzle may rest on the
    // bed, on this page, its question about homing, and another page.
    r.state(cal::with(fixture("idle"), [false; 3], None));
    r.msg(output("Read the load cell", cal::cell_dead()));
    shot(&mut r, "cell-dead");
    r.state(cal::with(fixture("idle"), [true, true, false], None));
    r.msg(SessionUi::NozzleOnBed);
    shot(&mut r, "cell-lift");
    r.arm("home-z");
    shot(&mut r, "cell-lift-home");
    r.g.app().global::<ui::Ask>().invoke_no();
    r.page(1);
    shot(&mut r, "level-lift");
    r.msg(SessionUi::OffBed);
    // The eddy session's lowering step, a question open, and an
    // operation running with its Abort.
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("open"), None)),
    ));
    r.page(2);
    r.wait(600);
    snapshot(&format!("calibrate-probe-lower-{w}x{h}.png"), r.g.frame());
    r.state(idle_homed());
    r.page(0);
    r.wait(600);
    r.arm("mesh");
    r.wait(600);
    snapshot(&format!("calibrate-ask-mesh-{w}x{h}.png"), r.g.frame());
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.g.app().global::<ui::Ask>().invoke_no();
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "bed-mesh".into(),
        line: cal::MESH_POINT.into(),
    });
    snapshot(&format!("calibrate-running-{w}x{h}.png"), r.g.frame());
    if w < 640 {
        r.page(-1);
        r.wait(600);
        snapshot(&format!("calibrate-menu-{w}x{h}.png"), r.g.frame());
    }
}

#[test]
fn goldens_800x480() {
    goldens(800, 480);
}

#[test]
fn goldens_480x272() {
    goldens(480, 272);
}

#[test]
fn goldens_320x240() {
    goldens(320, 240);
}

#[test]
fn goldens_240x320() {
    goldens(240, 320);
}

/// Every start asks first, whatever the settings say; the answer counts
/// from 500 ms and sends exactly the call it names.
#[test]
fn every_start_asks_and_sends_its_call() {
    let mut r = rig(800, 480, idle_homed());
    r.msg(SessionUi::Resonance(Box::new(cal::resonance_both(100.0))));
    let cases: [(i32, &str, Request); 8] = [
        (
            0,
            "mesh",
            Request::Calibrate {
                line: "BED_MESH_CALIBRATE".into(),
                label: "Measure mesh".into(),
            },
        ),
        (
            0,
            "clear-mesh",
            Request::Calibrate {
                line: "BED_MESH_CLEAR".into(),
                label: "Clear the mesh".into(),
            },
        ),
        (
            1,
            "level",
            Request::Calibrate {
                line: "Z_TILT_ADJUST".into(),
                label: "Level Z".into(),
            },
        ),
        (3, "shaper-x", Request::Resonance(Axis::X)),
        (3, "shaper-y", Request::Resonance(Axis::Y)),
        (
            3,
            "apply-x",
            Request::ApplyShaper {
                axis: Axis::X,
                shaper: "mzv".into(),
                frequency: 52.4,
            },
        ),
        (
            3,
            "apply-y",
            Request::ApplyShaper {
                axis: Axis::Y,
                shaper: "mzv".into(),
                frequency: 41.0,
            },
        ),
        (
            4,
            "fit",
            Request::HeaterFit {
                heater: "hotend".into(),
                target: 215.0,
                method: HeaterCalibrateMethod::Model,
            },
        ),
    ];
    for (page, key, want) in cases {
        r.page(page);
        r.toward(key);
        r.sent_answered(true);
        r.arm(key);
        assert_eq!(r.ask(), key, "{key} asks");
        assert!(r.sent().is_empty(), "{key}: nothing sent by the asking tap");
        let text = r.g.app().global::<ui::Ask>().get_text().to_string();
        assert!(!text.is_empty(), "{key}: says what will happen");
        r.wait(499);
        r.yes();
        assert!(
            r.sent().is_empty(),
            "{key}: an answer before 500 ms sends nothing"
        );
        r.wait(2);
        r.yes();
        assert_eq!(r.sent_answered(true), vec![want], "{key}");
        eprintln!("{key}: {text}");
    }
}

/// A start or a Z key in the first 500 ms after its page or step
/// appeared does nothing; Abort never waits.
#[test]
fn a_page_or_step_waits_half_a_second() {
    let mut r = rig(800, 480, idle_homed());
    r.page(0);
    r.arm("mesh");
    assert_eq!(r.ask(), "", "asked before the page settled");
    assert!(!r.calib().get_ready());
    r.wait(600);
    assert!(r.calib().get_ready());
    r.arm("mesh");
    assert_eq!(r.ask(), "mesh");
    r.g.app().global::<ui::Ask>().invoke_no();
    // The eddy session's step 3 appears: its Z keys wait.
    r.page(2);
    r.wait(600);
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("open"), None)),
    ));
    assert_eq!(r.calib().get_step(), 3);
    r.calib().invoke_z(1);
    assert!(
        r.sent().is_empty(),
        "a Z key at once after the step appeared"
    );
    // Abort (End session) does not wait.
    r.calib().invoke_abort();
    assert_eq!(r.sent_answered(true), vec![Request::EddyEnd]);
    r.wait(600);
    r.calib().invoke_z(1);
    assert_eq!(r.sent_answered(true), vec![Request::ForceZ(-0.1)]);
    r.calib().invoke_z(5);
    assert_eq!(r.sent(), vec![Request::ForceZ(1.0)]);
    r.calib().invoke_z(5);
    assert!(r.sent().is_empty(), "one Z move at a time");
}

/// The eddy session goes step by step as the daemon's state says, never
/// on this display's own answer.
#[test]
fn the_eddy_steps_follow_the_daemon() {
    let mut r = rig(
        800,
        480,
        cal::with(fixture("idle"), [false; 3], Some(cal::eddy(None, None))),
    );
    r.page(2);
    r.wait(600);
    let step = |r: &Rig| (r.calib().get_step(), r.calib().get_step_key().to_string());
    assert_eq!(step(&r), (1, "eddy-home".into()));
    r.arm("eddy-home");
    r.wait(600);
    r.yes();
    assert_eq!(r.sent_answered(true), vec![Request::Home(Homing::Xy)]);
    assert_eq!(step(&r).0, 1, "answered, but the state still says unhomed");
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(None, None)),
    ));
    assert_eq!(step(&r), (2, "eddy-start".into()));
    r.wait(600);
    r.arm("eddy-start");
    r.wait(600);
    r.yes();
    assert_eq!(r.sent_answered(true), vec![Request::EddyStart]);
    assert_eq!(step(&r).0, 2);
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("open"), None)),
    ));
    assert_eq!(step(&r), (3, "eddy-accept".into()));
    // A double tap on Accept: asks, then lands on Keep.
    r.wait(600);
    r.arm("eddy-accept");
    r.g.app().global::<ui::Ask>().invoke_no();
    assert!(r.sent().is_empty());
    r.arm("eddy-accept");
    r.wait(600);
    r.yes();
    assert_eq!(
        r.sent(),
        vec![Request::EddyAccept(4242)],
        "the open session's id"
    );
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("sweeping"), None)),
    ));
    assert_eq!(step(&r), (4, String::new()));
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    r.calib().invoke_abort();
    assert_eq!(
        r.sent(),
        vec![Request::Abort],
        "a sweep is stopped by machine.abort"
    );
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(None, Some(true))),
    ));
    assert_eq!(step(&r), (5, "eddy-home-z".into()));
    r.state(cal::with(
        fixture("idle"),
        [true; 3],
        Some(cal::eddy(None, Some(true))),
    ));
    assert_eq!(step(&r).0, 6);
    // A failed accept goes back to Start and says why.
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(None, Some(false))),
    ));
    assert_eq!(step(&r).0, 2);
    assert!(
        r.calib()
            .get_step_text()
            .contains("the sweep saw no change")
    );
    // No eddy probe: no Probe entry.
    r.state(cal::with(fixture("idle"), [true; 3], None));
    assert!(!r.calib().get_titles().iter().any(|t| t == "Eddy probe"));
    assert_ne!(r.calib().get_page(), 2);
}

/// What runs is the daemon's, from any client: shown with its progress
/// and Abort; the starts are disabled with the reason.
#[test]
fn a_calibration_from_elsewhere_is_shown_and_abortable() {
    let mut r = rig(800, 480, idle_homed());
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.state(d.clone());
    assert_eq!(
        r.calib().get_running().as_str(),
        "A G-code command is running"
    );
    r.msg(SessionUi::Progress {
        op: "z-tilt".into(),
        line: cal::ZTILT_ROUND.into(),
    });
    assert_eq!(r.calib().get_running().as_str(), "Levelling Z");
    // The operation's name once: the line's own `z-tilt: ` is not said
    // again after `Levelling Z`.
    assert_eq!(
        r.calib().get_progress().as_str(),
        "round 1 corrections: z-front-left +0.2788 mm, z-rear +0.2500 mm, z-front-right -0.5287 mm"
    );
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    assert!(r.calib().get_why_probe().contains("one at a time"));
    r.arm("mesh");
    assert_eq!(r.ask(), "", "nothing starts while one runs");
    r.calib().invoke_abort();
    assert_eq!(r.sent(), vec![Request::Abort]);
    r.calib().invoke_abort();
    assert!(r.sent().is_empty(), "one abort at a time");
    // It ends: the line goes, the starts come back.
    r.state(idle_homed());
    assert_eq!(r.calib().get_running().as_str(), "");
    assert_eq!(r.calib().get_why_probe().as_str(), "");
    // A heater fit: no halt on abort.
    d.queue.running = Some("heater.calibrate".into());
    r.state(d);
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort");
}

/// The reasons: not homed, a job, a hot heater, nothing to apply.
#[test]
fn starts_are_disabled_with_the_true_reason() {
    let mut r = rig(
        800,
        480,
        cal::with(fixture("idle"), [true, true, false], None),
    );
    assert_eq!(r.calib().get_why_probe().as_str(), "Home X, Y and Z first.");
    r.arm("mesh");
    r.arm("level");
    assert_eq!(r.ask(), "");
    // Home all is offered in their place.
    r.page(0);
    r.wait(600);
    assert!(r.calib().get_need_home());
    r.arm("home-all");
    assert_eq!(r.ask(), "home-all");
    r.wait(600);
    r.yes();
    assert_eq!(r.sent_answered(true), vec![Request::Home(Homing::All)]);
    assert_eq!(
        r.calib().get_why_apply_x().as_str(),
        "No X result to apply."
    );
    r.arm("apply-x");
    assert_eq!(r.ask(), "");
    let mut d = cal::with(fixture("printing"), [true; 3], None);
    d.heaters[0].target = 0.0;
    r.state(d);
    for w in [
        r.calib().get_why_probe(),
        r.calib().get_why_resonance_x(),
        r.calib().get_why_heat(),
    ] {
        assert_eq!(w.as_str(), "Not during a job.");
    }
    assert!(r.calib().get_why_abort().starts_with("Not during a job"));
    r.calib().invoke_abort();
    for k in ["mesh", "shaper-x", "fit", "gains", "home-all", "cell-delay"] {
        r.arm(k);
    }
    assert_eq!(r.ask(), "");
    assert!(r.sent().is_empty());
    let mut d = idle_homed();
    d.heaters[0].target = 200.0;
    r.state(d);
    assert!(r.calib().get_why_heat().contains("is on"));
}

/// A new mesh redraws the grid's panel; a progress line its own line.
#[test]
fn redraws_of_a_mesh_and_a_progress_line() {
    let mut r = rig(800, 480, idle_homed());
    r.page(0);
    r.wait(600);
    assert_eq!(r.g.render().unwrap(), None, "idle: nothing to draw");
    let mut e = extra();
    let mut m = cal::mesh();
    m.z[2][2] = 0.07;
    e.mesh = Some(m);
    r.g.message(UiMsg::Session(SessionUi::Extra(Box::new(e))));
    let wall = kiseki_time::Clock::real();
    let t = wall.now();
    let d = r.g.render().unwrap().expect("the mesh");
    let took = wall.elapsed(t);
    eprintln!(
        "a new mesh: {} pixels in {:?}, {took:?}",
        d.pixels(),
        d.rects
    );
    assert!(d.pixels() < 800 * 480 / 3, "{:?}", d.rects);
    let mut doc = idle_homed();
    doc.queue.running = Some("gcode.run".into());
    r.state(doc);
    r.msg(SessionUi::Progress {
        op: "bed-mesh".into(),
        line: cal::MESH_POINT.into(),
    });
    r.g.render().unwrap();
    r.g.message(UiMsg::Session(SessionUi::Progress {
        op: "bed-mesh".into(),
        line: cal::MESH_POINT.replace("point 7/25", "point 8/25"),
    }));
    let t = wall.now();
    let d = r.g.render().unwrap().expect("the progress");
    let took = wall.elapsed(t);
    eprintln!(
        "a progress line: {} pixels in {:?}, {took:?}",
        d.pixels(),
        d.rects
    );
    assert!(d.pixels() < 800 * 480 / 20, "{:?}", d.rects);
    assert_eq!(r.g.render().unwrap(), None, "nothing more");
}

/// Abort's place at 800 x 480: the status line's right end.
const ABORT_800: (f32, f32) = (700.0, 322.0);

/// Abort is a tap on its button at once after a page appeared (it takes
/// no 500 ms), and End session withdraws the question still up.
#[test]
fn abort_is_one_tap_at_once_and_withdraws_a_question() {
    let mut r = rig(800, 480, idle_homed());
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "bed-mesh".into(),
        line: cal::MESH_POINT.into(),
    });
    // The page again: the starts wait, Abort does not.
    r.page(0);
    assert!(!r.calib().get_ready());
    let (x, y) = ABORT_800;
    r.g.dispatch(Input::Press { x, y });
    r.g.dispatch(Input::Release { x, y });
    r.g.render().unwrap();
    assert_eq!(r.sent_answered(true), vec![Request::Abort]);
    // The eddy session open, Accept asking: End session takes the
    // question with it.
    r.state(cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("open"), None)),
    ));
    r.page(2);
    r.wait(600);
    r.arm("eddy-accept");
    assert_eq!(r.ask(), "eddy-accept");
    r.calib().invoke_abort();
    assert_eq!(r.sent(), vec![Request::EddyEnd]);
    assert_eq!(r.ask(), "", "the question went with the abort");
}

/// A tap aimed at a start never lands on Abort: Abort has a place of its
/// own (nothing is there while nothing runs), another client's ordinary
/// command gets no Abort at all, and a press that began before Abort
/// appeared does not abort when it lifts on it.
#[test]
fn a_tap_aimed_at_a_start_never_lands_on_abort() {
    let mut r = rig(800, 480, idle_homed());
    r.page(0);
    r.wait(600);
    // Where Measure mesh is (it asks), and where Abort will be (nothing).
    let measure = (380.0, 432.0);
    r.g.dispatch(Input::Press {
        x: measure.0,
        y: measure.1,
    });
    r.g.dispatch(Input::Release {
        x: measure.0,
        y: measure.1,
    });
    assert_eq!(r.ask(), "mesh");
    r.g.app().global::<ui::Ask>().invoke_no();
    let (ax, ay) = ABORT_800;
    r.g.dispatch(Input::Press { x: ax, y: ay });
    r.g.dispatch(Input::Release { x: ax, y: ay });
    assert_eq!(
        (r.ask(), r.sent()),
        (String::new(), vec![]),
        "nothing at Abort's place"
    );
    // Another client's jog: shown, no Abort; the tap on Measure mesh's
    // place does nothing.
    let mut d = idle_homed();
    d.queue.running = Some("machine.jog".into());
    r.state(d);
    assert_eq!(r.calib().get_running().as_str(), "A jog is running");
    assert!(!r.calib().get_abortable());
    for (x, y) in [measure, ABORT_800] {
        r.g.dispatch(Input::Press { x, y });
        r.g.dispatch(Input::Release { x, y });
        r.g.render().unwrap();
        assert!(
            r.sent().is_empty(),
            "({x}, {y}) during another client's jog"
        );
    }
    r.calib().invoke_abort();
    assert!(r.sent().is_empty(), "no Abort for a jog");
    // A mesh from another client: Abort (halts), at its own place only.
    r.state(idle_homed());
    r.wait(10);
    r.g.dispatch(Input::Press { x: ax, y: ay });
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "bed-mesh".into(),
        line: cal::MESH_POINT.into(),
    });
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    // The press began before Abort appeared: its release does nothing.
    r.g.dispatch(Input::Release { x: ax, y: ay });
    r.g.render().unwrap();
    assert!(
        r.sent().is_empty(),
        "a press from before Abort appeared aborted"
    );
    r.g.dispatch(Input::Press {
        x: measure.0,
        y: measure.1,
    });
    r.g.dispatch(Input::Release {
        x: measure.0,
        y: measure.1,
    });
    r.g.render().unwrap();
    assert!(r.sent().is_empty(), "Measure mesh's place is not Abort's");
    r.g.dispatch(Input::Press { x: ax, y: ay });
    r.g.dispatch(Input::Release { x: ax, y: ay });
    r.g.render().unwrap();
    assert_eq!(r.sent(), vec![Request::Abort], "one tap, at once");
}

/// The operation's name of one command never labels the next: a
/// resonance run, then a G-code command from elsewhere, then a recover
/// (which cannot be aborted): each named for what it is, without Abort.
#[test]
fn a_stale_name_never_labels_the_next_command() {
    let mut r = rig(800, 480, idle_homed());
    let mut d = idle_homed();
    d.queue.running = Some("resonance.measure".into());
    r.state(d.clone());
    r.msg(SessionUi::Progress {
        op: "resonance".into(),
        line: cal::RESONANCE_STEP.into(),
    });
    let c = |r: &Rig| {
        (
            r.calib().get_running().to_string(),
            r.calib().get_progress().to_string(),
            r.calib().get_abortable(),
            r.calib().get_abort_text().to_string(),
        )
    };
    assert_eq!(
        c(&r),
        (
            "Measuring resonances".into(),
            "X: 50 Hz".into(),
            true,
            "Abort".into()
        )
    );
    d.queue.running = Some("gcode.run".into());
    r.state(d.clone());
    let (running, progress, abortable, _) = c(&r);
    assert_eq!(
        (running.as_str(), progress.as_str(), abortable),
        ("A G-code command is running", "", false)
    );
    d.queue.running = Some("machine.recover".into());
    r.state(d);
    let (running, _, abortable, _) = c(&r);
    assert_eq!((running.as_str(), abortable), ("Recover is running", false));
    r.calib().invoke_abort();
    assert!(r.sent().is_empty());
}

/// Homing (the eddy session's steps, or another client's) is offered
/// Abort, which says it halts.
#[test]
fn homing_abort_says_it_halts() {
    let mut r = rig(800, 480, idle_homed());
    let mut d = idle_homed();
    d.queue.running = Some("machine.home".into());
    r.state(d);
    assert_eq!(r.calib().get_running().as_str(), "Homing");
    assert!(r.calib().get_abortable());
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    r.calib().invoke_abort();
    assert_eq!(r.sent(), vec![Request::Abort]);
}

/// When a run ends (any client's: the state alone says so), the
/// resonance results are read again, and what is read is shown.
#[test]
fn the_results_are_read_again_when_a_run_ends() {
    let mut r = rig(800, 480, idle_homed());
    r.sent();
    let before = r.reads;
    let mut d = idle_homed();
    d.queue.running = Some("resonance.measure".into());
    r.state(d);
    assert_eq!(r.reads, before);
    r.state(idle_homed());
    r.sent();
    assert_eq!(r.reads, before + 1, "read again when the measurement ended");
    r.msg(SessionUi::Resonance(Box::new(cal::resonance_x(
        300.0, 47.9,
    ))));
    r.page(3);
    r.wait(600);
    r.sent();
    assert!(
        r.body().starts_with("X: MZV 47.9 Hz, 3 % left."),
        "{}",
        r.body()
    );
    // Shown now: any run's end reads them again (a jog of another client
    // included), and so does a connection made again.
    let before = r.reads;
    let mut d = idle_homed();
    d.queue.running = Some("machine.jog".into());
    r.state(d);
    r.state(idle_homed());
    r.sent();
    assert_eq!(r.reads, before + 1);
    r.msg(SessionUi::Link(Link::Lost { why: "x".into() }));
    r.msg(SessionUi::Link(Link::Up {
        printer: "p".into(),
    }));
    r.sent();
    assert_eq!(r.reads, before + 2, "read again on a new connection");
}

/// Clear mesh is never asked during a job, a halt or another run, and
/// its question is withdrawn when one begins.
#[test]
fn clear_mesh_is_not_asked_during_a_job_or_a_halt() {
    let mut r = rig(800, 480, idle_homed());
    r.page(0);
    r.wait(600);
    for (doc, why) in [
        (
            cal::with(fixture("printing"), [true; 3], None),
            "Not during a job.",
        ),
        (
            cal::with(fixture("halted"), [true; 3], None),
            "The machine is halted: Recover first.",
        ),
    ] {
        r.state(doc);
        assert_eq!(r.calib().get_why_clear().as_str(), why);
        r.arm("clear-mesh");
        assert_eq!(r.ask(), "", "{why}");
    }
    r.state(idle_homed());
    r.wait(600);
    r.arm("clear-mesh");
    assert_eq!(r.ask(), "clear-mesh");
    r.state(cal::with(fixture("printing"), [true; 3], None));
    assert_eq!(r.ask(), "", "a job withdraws it");
    r.state(idle_homed());
    r.wait(600);
    r.arm("clear-mesh");
    assert_eq!(r.ask(), "clear-mesh");
    r.state(cal::with(fixture("halted"), [true; 3], None));
    assert_eq!(r.ask(), "", "a halt withdraws it");
}

/// The heater's question says the temperature the calibration sends, for
/// each heater; a first preset of 0 for a heater, or above its highest
/// target, falls back to the default held to that limit; the button
/// never asks something it cannot send.
fn fit_case(choices: Choices, e: Extra, want: [f64; 2]) {
    let mut r = rig_with(800, 480, idle_homed(), choices, e);
    for (heater, v) in ["hotend", "bed"].into_iter().zip(want) {
        r.page(4);
        r.toward("fit");
        r.sent();
        assert_eq!(r.calib().get_heat_target().as_str(), format!("{v:.0}°"));
        r.arm("fit");
        assert_eq!(r.ask(), "fit", "{heater} {want:?}");
        assert_eq!(
            r.g.app().global::<ui::Ask>().get_text().as_str(),
            format!("Heat {heater} towards {v:.0}° at full power (Model)? It ends off.")
        );
        r.wait(600);
        r.yes();
        assert_eq!(
            r.sent_answered(true),
            vec![Request::HeaterFit {
                heater: heater.into(),
                target: v,
                method: HeaterCalibrateMethod::Model,
            }],
            "{heater} {want:?}"
        );
        r.go(0);
        r.calib().invoke_pick(1);
    }
}

fn preset(hotend: f64, bed: f64) -> Choices {
    Choices {
        presets: vec![Preset {
            name: "X".into(),
            hotend,
            bed,
        }],
        ..Choices::default()
    }
}

/// The objects with the hotend's highest target `hotend`.
fn hotend_limit(hotend: f64) -> Extra {
    Extra {
        limits: vec![("hotend".into(), Some(hotend)), ("bed".into(), Some(110.0))],
        ..extra()
    }
}

#[test]
fn the_fit_question_says_the_temperature_sent() {
    fit_case(preset(230.0, 70.0), extra(), [230.0, 70.0]);
}

#[test]
fn a_fit_preset_of_zero_falls_back_to_the_default() {
    fit_case(preset(0.0, 0.0), extra(), [215.0, 60.0]);
}

#[test]
fn a_fit_preset_above_the_limit_falls_back_to_the_default_held_to_it() {
    fit_case(preset(400.0, 70.0), extra(), [215.0, 70.0]);
}

#[test]
fn a_fit_default_above_the_limit_is_held_to_it() {
    fit_case(preset(400.0, 70.0), hotend_limit(200.0), [200.0, 70.0]);
}

/// The result line of a run from here is its last line (the whole Z
/// levelling report comes as one element of several lines); the mesh
/// page always says the mesh held, whoever measured it, with the colour
/// scale when it is wider than the mesh; a new Z levelling run makes the
/// old line go.
#[test]
fn a_run_shows_its_result_line() {
    let mut r = rig(800, 480, idle_homed());
    r.page(1);
    r.wait(600);
    r.msg(SessionUi::Output {
        what: "Level Z".into(),
        lines: cal::ztilt_output(),
    });
    assert_eq!(
        r.calib().get_outcome().as_str(),
        "z-tilt: done after 1 round(s), spread 0.0004 mm; total z-front-left +0.2788 mm, \
         z-rear +0.2500 mm, z-front-right -0.5287 mm; Z homed again"
    );
    // A new run of Z levelling (any client's): the old line goes.
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.state(d);
    r.msg(SessionUi::Progress {
        op: "z-tilt".into(),
        line: cal::ZTILT_ROUND.into(),
    });
    r.state(idle_homed());
    assert_eq!(r.calib().get_outcome().as_str(), "");
    // The mesh page after a mesh measured here: the range line, not the
    // dump.
    r.page(0);
    r.wait(600);
    r.msg(SessionUi::Output {
        what: "Measure mesh".into(),
        lines: vec!["bed-mesh: 5 x 5 points\nrow 0: ...\nbed-mesh: applied".into()],
    });
    assert_eq!(
        r.calib().get_outcome().as_str(),
        "Range 0.23 mm: \u{2212}0.11 to +0.12"
    );
    // Another client's mesh, nearly flat: the line follows, with the
    // colours' scale.
    let mut m = cal::mesh();
    for row in &mut m.z {
        for z in row.iter_mut() {
            *z *= 0.001;
        }
    }
    m.stats.min = -0.00011;
    m.stats.max = 0.00012;
    m.stats.range = 0.00023;
    r.msg(SessionUi::Extra(Box::new(Extra {
        mesh: Some(m),
        ..extra()
    })));
    assert_eq!(
        r.calib().get_outcome().as_str(),
        "Range 0.00 mm: 0.00 to 0.00; colours \u{2212}0.10 to +0.10"
    );
}

/// Apply's subject is the result's identity (kind, frequency): a result
/// that changes withdraws the question and says so; the answer sends
/// exactly what was asked. Asking reads the results again.
#[test]
fn apply_is_about_the_result_shown() {
    let mut r = rig(800, 480, idle_homed());
    r.msg(SessionUi::Resonance(Box::new(cal::resonance_x(
        100.0, 52.4,
    ))));
    r.page(3);
    r.wait(600);
    r.sent();
    let before = r.reads;
    r.arm("apply-x");
    assert_eq!(r.ask(), "apply-x");
    r.sent();
    assert_eq!(r.reads, before + 1, "the results read again as it is asked");
    assert_eq!(
        r.g.app().global::<ui::Ask>().get_text().as_str(),
        "Use MZV 52.4 Hz on X from now on? It is saved."
    );
    // The same result read again: the question stays.
    r.msg(SessionUi::Resonance(Box::new(cal::resonance_x(
        100.0, 52.4,
    ))));
    assert_eq!(r.ask(), "apply-x");
    // Another result: withdrawn, and said.
    r.msg(SessionUi::Resonance(Box::new(cal::resonance_x(
        200.0, 48.1,
    ))));
    assert_eq!(r.ask(), "", "another result: another subject");
    assert_eq!(
        r.g.app().global::<ui::Notice>().get_text().as_str(),
        "Apply X: withdrawn."
    );
    // Asked about the new one, the answer sends exactly it.
    r.arm("apply-x");
    r.wait(600);
    r.yes();
    assert_eq!(
        r.sent(),
        vec![Request::ApplyShaper {
            axis: Axis::X,
            shaper: "mzv".into(),
            frequency: 48.1,
        }]
    );
    // A lost connection withdraws any calibration's question.
    r.sent_answered(true);
    r.arm("mesh");
    r.wait(600);
    r.page(0);
    r.wait(600);
    r.arm("mesh");
    assert_eq!(r.ask(), "mesh");
    r.msg(SessionUi::Link(Link::Lost { why: "x".into() }));
    assert_eq!(r.ask(), "");
}

/// The heaters, step by step: every heater of the config is reached, the
/// target keys are held to the heater's limit, the method chosen is
/// sent, a change withdraws the question, the run shows its heater and
/// line, and its end shows the daemon's result with the other gains to
/// choose, both ways.
#[test]
fn the_heater_steps() {
    let mut idle = idle_homed();
    let mut chamber = idle.heaters[1].clone();
    chamber.name = "chamber".into();
    idle.heaters.push(chamber);
    let mut e = extra();
    e.limits.push(("chamber".into(), Some(62.0)));
    let mut r = rig_with(800, 480, idle.clone(), Choices::default(), e);
    r.page(4);
    r.wait(600);
    let mut names = Vec::new();
    for _ in 0..4 {
        names.push(r.calib().get_heat_name().to_string());
        r.calib().invoke_pick(1);
    }
    assert_eq!(names, ["Hotend", "Bed", "Chamber", "Hotend"]);
    r.calib().invoke_pick(1);
    assert_eq!(r.calib().get_heat_name().as_str(), "Chamber");
    r.calib().invoke_method(1);
    r.go(1);
    assert_eq!(r.calib().get_heat_step(), 2);
    assert_eq!(r.calib().get_heat_target().as_str(), "60°");
    r.calib().invoke_target(1);
    assert_eq!(r.calib().get_heat_target().as_str(), "62°", "its limit");
    r.arm("fit");
    assert_eq!(r.ask(), "fit");
    r.calib().invoke_target(-1);
    assert_eq!(r.ask(), "", "another target withdraws the question");
    for _ in 0..20 {
        r.calib().invoke_target(-1);
    }
    assert_eq!(r.calib().get_heat_target().as_str(), "30°");
    r.sent();
    r.arm("fit");
    r.wait(600);
    r.yes();
    assert_eq!(
        r.sent(),
        vec![Request::HeaterFit {
            heater: "chamber".into(),
            target: 30.0,
            method: HeaterCalibrateMethod::Pid,
        }]
    );
    let mut d = idle.clone();
    d.queue.running = Some("heater.calibrate".into());
    d.heaters[2].control = Some("calibration".into());
    d.heaters[2].temp = Some(25.0);
    r.state(d.clone());
    r.msg(SessionUi::Progress {
        op: "heater-calibrate".into(),
        line: HEATING.into(),
    });
    assert_eq!(r.calib().get_heat_step(), 3);
    assert_eq!(r.calib().get_head().as_str(), "Step 3 of 4: Chamber");
    assert_eq!(r.calib().get_heat_temp().as_str(), "25° / 30°");
    assert!(r.body().starts_with("Heating to 215.0"), "{}", r.body());
    assert_eq!(r.calib().get_running_page(), 4);
    // It ends: step 4 of that heater, read from the daemon.
    r.state(idle.clone());
    assert_eq!(r.calib().get_heat_step(), 4);
    assert_eq!(r.calib().get_head().as_str(), "Step 4 of 4: Chamber");
    assert_eq!(r.calib().get_key().as_str(), "", "nothing to apply yet");
    // Another client calibrates the hotend: its result is shown. (A new
    // connection: this display waits for no answer.)
    r.msg(SessionUi::Link(Link::Lost { why: "x".into() }));
    r.msg(SessionUi::Link(Link::Up {
        printer: "p".into(),
    }));
    r.sent_answered(true);
    d.heaters[2].control = Some("pid".into());
    d.heaters[0].control = Some("calibration".into());
    r.state(d);
    r.state(idle);
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_pid())));
    assert_eq!(r.calib().get_head().as_str(), "Step 4 of 4: Hotend");
    assert!(r.body().contains("/etc/kiseki/printer.saved-data.kdl"));
    r.wait(600);
    r.sent();
    for (gains, next) in [
        (HeaterGains::Aggressive, "Standard gains"),
        (HeaterGains::Standard, "More aggressive"),
    ] {
        r.arm("gains");
        assert_eq!(r.ask(), "gains");
        r.wait(600);
        r.yes();
        assert_eq!(
            r.sent_answered(true),
            vec![Request::HeaterGains {
                heater: "hotend".into(),
                gains,
            }]
        );
        r.msg(SessionUi::HeaterApplied(Box::new(
            serde_json::from_value(serde_json::json!({
                "heater": "hotend", "gains": gains,
                "pid": {"kp": 1.0, "ki": 1.0, "kd": 1.0},
                "config_text": "c", "saved": "/f", "output": []
            }))
            .unwrap(),
        )));
        assert_eq!(r.calib().get_button().as_str(), next);
        r.wait(600);
    }
}

/// A run the daemon refused before it started shows no result page; an
/// unsaved result shows why, its config text on a tap, and no gains.
#[test]
fn a_refused_run_and_an_unsaved_result() {
    let mut r = rig(800, 480, idle_homed());
    r.page(4);
    r.go(1);
    let mut d = idle_homed();
    d.queue.running = Some("heater.calibrate".into());
    r.state(d);
    r.state(idle_homed());
    assert_eq!(r.calib().get_heat_step(), 2, "refused: still at the target");
    r.go(0);
    assert_eq!(r.calib().get_left().as_str(), "", "no result to look at");
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_model(false))));
    assert_eq!(r.calib().get_left().as_str(), "Last result");
    r.go(0);
    assert!(
        r.body()
            .starts_with("Not saved and not in use: printer.saved-data.kdl")
    );
    assert_eq!(r.calib().get_key().as_str(), "");
    r.arm("gains");
    assert_eq!(r.ask(), "");
    r.go(1);
    assert!(r.body().starts_with("control \"model\""));
}

/// The load cell: a reading moves nothing and asks nothing; homing and
/// the delay ask; the delay's own run is shown with an Abort that says
/// it halts; after it Z is homed again.
#[test]
fn the_load_cell_steps() {
    let head = |r: &Rig| r.calib().get_head().to_string();
    let mut r = rig(320, 240, cal::with(fixture("idle"), [false; 3], None));
    r.page(5);
    assert_eq!(head(&r), "Step 1 of 4: Reading");
    r.calib().invoke_go(0);
    assert!(r.sent().is_empty(), "a tap as the page appeared");
    r.go(0);
    assert_eq!(
        r.sent(),
        vec![Request::Calibrate {
            line: "LOAD_CELL_READ".into(),
            label: "Read the load cell".into(),
        }]
    );
    let mut d = cal::with(fixture("idle"), [false; 3], None);
    d.queue.running = Some("gcode.run".into());
    r.state(d);
    assert_eq!(r.calib().get_running().as_str(), "Reading the load cell");
    r.sent_answered(true);
    r.state(cal::with(fixture("idle"), [false; 3], None));
    r.msg(output("Read the load cell", cal::cell_read(-200025.3)));
    assert_eq!(head(&r), "Step 2 of 4: Home");
    r.wait(600);
    r.arm("home-all");
    r.wait(600);
    r.yes();
    assert_eq!(r.sent(), vec![Request::Home(Homing::All)]);
    r.state(idle_homed());
    assert_eq!(head(&r), "Step 3 of 4: Delay");
    r.msg(output("Read the load cell", cal::cell_read(-198025.3)));
    assert!(
        r.calib().get_body_short().contains("(+2000)"),
        "the press: {}",
        r.calib().get_body_short()
    );
}

/// The delay on the load cell page, from its question to homing Z again.
#[test]
fn the_load_cell_delay() {
    let mut r = rig(800, 480, idle_homed());
    r.page(5);
    r.wait(600);
    r.arm("cell-delay");
    r.wait(600);
    r.yes();
    assert_eq!(
        r.sent(),
        vec![Request::Calibrate {
            line: "LOAD_CELL_CALIBRATE_DELAY".into(),
            label: "Measure the delay".into(),
        }]
    );
    let mut d = idle_homed();
    d.queue.running = Some("gcode.run".into());
    r.state(d);
    assert_eq!(r.calib().get_running().as_str(), "Measuring the delay");
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    assert_eq!(r.calib().get_running_page(), 5);
    r.calib().invoke_abort();
    assert_eq!(r.sent(), vec![Request::Abort]);
    let z = cal::with(fixture("idle"), [true, true, false], None);
    r.state(z);
    r.msg(output("Measure the delay", cal::cell_delay()));
    assert_eq!(r.calib().get_head().as_str(), "Step 4 of 4: Home Z again");
    assert_eq!(r.calib().get_key().as_str(), "home-z");
    r.state(idle_homed());
    assert_eq!(r.calib().get_head().as_str(), "Load cell: done");
}

/// Calibrate opens on what runs, else where it was left; the list keeps
/// the common order, without the load cell where there is none.
#[test]
fn calibrate_opens_where_it_was_or_on_what_runs() {
    let mut r = rig(800, 480, idle_homed());
    assert_eq!(r.calib().get_page(), 4, "the first page: the heaters");
    let titles: Vec<String> = r.calib().get_titles().iter().map(|t| t.into()).collect();
    assert_eq!(
        titles,
        [
            "Heaters",
            "Eddy probe",
            "Load cell",
            "Level Z",
            "Bed mesh",
            "Input shaper"
        ]
    );
    let again = |r: &mut Rig| {
        r.g.app().set_screen(0);
        r.g.render().unwrap();
        r.g.app().set_screen(4);
        r.g.render().unwrap();
        r.wait(600);
    };
    r.page(1);
    again(&mut r);
    assert_eq!(r.calib().get_page(), 1, "where it was left");
    let mut d = idle_homed();
    d.queue.running = Some("resonance.measure".into());
    r.state(d);
    assert_eq!(r.calib().get_page(), 1, "never moved by a run");
    assert_eq!(r.calib().get_running_page(), 3, "marked in the list");
    again(&mut r);
    assert_eq!(r.calib().get_page(), 3);
    r.msg(SessionUi::Extra(Box::new(Extra {
        load_cell: false,
        ..extra()
    })));
    assert!(!r.calib().get_titles().iter().any(|t| t == "Load cell"));
}

/// The shown page goes with its capability (a config reload without the
/// `z-tilt`): Calibrate falls back to the first page, and an axis the
/// config does not measure has its Measure disabled with the reason.
#[test]
fn a_capability_that_goes_takes_its_page_and_axis_away() {
    use kiseki_api::objects::{CapabilitiesObj, Capability};
    let cap = |ok: bool| {
        Some(Capability {
            available: ok,
            reason: (!ok).then(|| "no accelerometer measures Y".to_string()),
        })
    };
    let caps = |z_tilt: bool, y: bool| {
        let mut e = extra();
        e.capabilities = Some(CapabilitiesObj {
            probe: cap(true),
            bed_mesh: cap(true),
            z_tilt: cap(z_tilt),
            quad_gantry_level: cap(false),
            eddy_calibration: cap(true),
            resonance_x: cap(true),
            resonance_y: cap(y),
        });
        e
    };
    let mut r = rig_with(800, 480, idle_homed(), Choices::default(), caps(true, true));
    r.calib().set_page(1);
    r.state(idle_homed());
    assert_eq!(r.calib().get_page(), 1);
    // A Level Z question open as the config reloads without z-tilt.
    r.arm("level");
    r.wait(600);
    r.arm("level");
    assert_eq!(r.ask(), "level");
    r.g.message(UiMsg::Session(SessionUi::Extra(Box::new(caps(
        false, false,
    )))));
    r.state(idle_homed());
    assert_eq!(
        r.ask(),
        "",
        "the question about a gone capability is withdrawn"
    );
    assert_eq!(r.calib().get_page(), 4);
    assert!(!r.calib().get_titles().iter().any(|t| t == "Level Z"));
    assert!(r.calib().get_titles().iter().any(|t| t == "Input shaper"));
    assert_eq!(r.calib().get_why_resonance_x().as_str(), "");
    assert_eq!(
        r.calib().get_why_resonance_y().as_str(),
        "no accelerometer measures Y"
    );
}

/// A gantry on four Z motors: the one Level Z page asks and sends
/// `QUAD_GANTRY_LEVEL`, its text names the gantry, and its progress shows
/// as Z levelling. A question open as the config goes to `z-tilt` is
/// withdrawn: it was about the other command.
#[test]
fn level_z_on_a_quad_gantry() {
    use kiseki_api::objects::{CapabilitiesObj, Capability};
    let caps = |gantry: bool| {
        let cap = |ok: bool| {
            Some(Capability {
                available: ok,
                reason: (!ok).then(|| "not in the config".to_string()),
            })
        };
        let mut e = extra();
        e.capabilities = Some(CapabilitiesObj {
            z_tilt: cap(!gantry),
            quad_gantry_level: cap(gantry),
            ..CapabilitiesObj::default()
        });
        e
    };
    let mut r = rig_with(800, 480, idle_homed(), Choices::default(), caps(true));
    r.calib().set_page(1);
    r.state(idle_homed());
    let text = r.calib().get_level_text();
    assert!(
        text.contains("gantry") && text.contains("quad-gantry-level") && !text.contains("bed"),
        "{text}"
    );
    r.wait(600);
    r.arm("level");
    assert_eq!(r.ask(), "level");
    r.msg(SessionUi::Extra(Box::new(caps(false))));
    r.state(idle_homed());
    assert_eq!(r.ask(), "", "asked about the other command");
    r.msg(SessionUi::Extra(Box::new(caps(true))));
    r.state(idle_homed());
    r.wait(600);
    r.arm("level");
    r.wait(600);
    r.yes();
    assert_eq!(
        r.sent(),
        vec![Request::Calibrate {
            line: "QUAD_GANTRY_LEVEL".into(),
            label: "Level Z".into(),
        }]
    );
    r.state(runs("gcode.run"));
    r.msg(SessionUi::Progress {
        op: "quad-gantry-level".into(),
        line: "quad-gantry-level: quad-gantry-level: correction 1: z +0.1000 mm".into(),
    });
    assert_eq!(r.calib().get_running().as_str(), "Levelling Z");
    assert_eq!(
        r.calib().get_progress().as_str(),
        "correction 1: z +0.1000 mm"
    );
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
}

fn runs(method: &str) -> StateDoc {
    let mut d = idle_homed();
    d.queue.running = Some(method.into());
    d
}

fn question(r: &Rig) -> (String, String) {
    let a = r.g.app().global::<ui::Ask>();
    (a.get_text().to_string(), a.get_short().to_string())
}

/// After a refusal that says the nozzle may rest on the bed every page
/// that homes or probes offers the lift first, until Z is lifted from
/// here or homed; Home is not the button to press next, and asks to lift.
#[test]
fn a_nozzle_on_the_bed_is_lifted_before_anything_homes() {
    let z = || cal::with(fixture("idle"), [true, true, false], None);
    let mut r = rig(800, 480, z());
    r.page(5);
    r.msg(output("Read the load cell", cal::cell_read(-200025.3)));
    assert_eq!(r.calib().get_key().as_str(), "home-z");
    r.wait(600);
    r.arm("home-z");
    r.wait(600);
    let plain = question(&r).0;
    r.msg(SessionUi::NozzleOnBed);
    assert_eq!(r.ask(), "", "the plain question is withdrawn");
    r.wait(20_000);
    let c = r.calib();
    assert_eq!(c.get_head().as_str(), "Lift Z first");
    assert_eq!(
        (c.get_key().as_str(), c.get_b_key().as_str()),
        ("lift-z", "home-z")
    );
    r.arm("home-z");
    let (full, short) = question(&r);
    assert!(full != plain && full.starts_with("Lift Z first"), "{full}");
    assert!(short.starts_with("Lift Z first"), "{short}");
    // Not homed, nothing probes from any page, whatever is homed.
    r.state(idle_homed());
    r.state(z());
    for (page, key) in [(0, "mesh"), (1, "level"), (3, "shaper-x")] {
        r.msg(SessionUi::NozzleOnBed);
        r.page(page);
        assert!(r.calib().get_lift());
        r.wait(600);
        r.arm(key);
        assert_eq!(r.ask(), "", "{key}");
        r.arm("lift-z");
        assert_eq!(r.ask(), "lift-z", "{key}");
        r.g.app().global::<ui::Ask>().invoke_no();
    }
    r.arm("lift-z");
    r.wait(600);
    r.sent();
    r.yes();
    assert_eq!(r.sent_answered(true), vec![Request::ForceZ(2.0)], "upwards");
    r.msg(SessionUi::OffBed);
    r.page(5);
    assert_eq!(r.calib().get_key().as_str(), "home-z", "back to Home");
}

/// Refused with Z homed (a delay measurement): the state's own "homed"
/// does not take the lift away; Z lost and homed again does.
#[test]
fn the_lift_goes_when_z_is_homed_again() {
    let mut r = rig(800, 480, idle_homed());
    r.page(5);
    r.msg(SessionUi::NozzleOnBed);
    r.state(idle_homed());
    assert!(r.calib().get_lift());
    r.state(cal::with(fixture("idle"), [true, true, false], None));
    assert!(r.calib().get_lift());
    r.state(idle_homed());
    assert!(!r.calib().get_lift());
}

/// Home and Move go to the lift too; X and Y alone home as before.
fn home_goes_to_the_lift(w: u32, h: u32) {
    let mut r = rig(w, h, cal::with(fixture("idle"), [false; 3], None));
    r.msg(SessionUi::NozzleOnBed);
    for (screen, axes) in [(0, 0), (2, 2)] {
        r.g.app().set_screen(screen);
        r.g.render().unwrap();
        r.wait(600);
        r.sent();
        r.g.app().global::<ui::Actions>().invoke_home(axes);
        r.g.render().unwrap();
        assert!(r.sent().is_empty(), "screen {screen}");
        assert_eq!(r.g.app().get_screen(), 4);
        r.wait(600);
        assert_eq!(r.calib().get_page(), 5);
        assert_eq!(r.calib().get_key().as_str(), "lift-z");
    }
    r.g.app().set_screen(2);
    r.wait(600);
    r.sent();
    r.g.app().global::<ui::Actions>().invoke_home(1);
    assert_eq!(r.sent(), vec![Request::Home(Homing::Xy)]);
}

#[test]
fn home_goes_to_the_lift_800x480() {
    home_goes_to_the_lift(800, 480);
}

#[test]
fn home_goes_to_the_lift_320x240() {
    home_goes_to_the_lift(320, 240);
}

/// Where Calibrate is not shown the refusal is said and nothing is sent.
fn home_says_to_lift(w: u32, h: u32, c: Choices) {
    let mut r = rig_with(
        w,
        h,
        cal::with(fixture("idle"), [false; 3], None),
        c,
        extra(),
    );
    r.g.app().set_screen(0);
    r.msg(SessionUi::NozzleOnBed);
    r.wait(600);
    r.sent();
    r.g.app().global::<ui::Actions>().invoke_home(0);
    assert!(r.sent().is_empty());
    assert_eq!(r.g.app().get_screen(), 0);
    let n = r.g.app().global::<ui::Notice>();
    assert!(
        n.get_detail().contains("FORCE_MOVE Z=2"),
        "{}",
        n.get_detail()
    );
}

#[test]
fn home_on_the_glance_says_to_lift() {
    home_says_to_lift(160, 160, Choices::default());
}

#[test]
fn home_without_a_calibrate_screen_says_to_lift() {
    let mut c = Choices::default();
    c.screens
        .retain(|s| *s != kiseki_gui::defaults::Screen::Calibrate);
    home_says_to_lift(800, 480, c);
}

/// "No PID method" is said of the run this display asked PID of, not of
/// an earlier or another client's model.
#[test]
fn a_refused_pid_says_nothing_of_the_last_model() {
    let mut r = rig(800, 480, idle_homed());
    let model = cal::heaters_model(true);
    r.msg(SessionUi::HeaterLast(Box::new(model.clone())));
    r.page(4);
    r.calib().invoke_method(1);
    let ask = |r: &mut Rig, ok: bool| {
        r.go(1);
        r.arm("fit");
        r.wait(600);
        r.yes();
        assert_eq!(r.sent_answered(ok).len(), 1);
        r.state(idle_homed());
    };
    ask(&mut r, false);
    r.go(0);
    r.go(0);
    assert!(r.body().starts_with("Saved and in use"), "{}", r.body());
    assert!(!r.body().contains("PID"), "{}", r.body());
    r.go(0);
    // An old daemon does run the model.
    r.go(1);
    r.arm("fit");
    r.wait(600);
    r.yes();
    r.state(runs("heater.calibrate"));
    r.msg(SessionUi::Progress {
        op: "heater-calibrate".into(),
        line: HEATING.into(),
    });
    let mut own = model.heaters[0].result.clone().unwrap();
    own.seconds = 222.0;
    r.msg(SessionUi::HeaterFit(Box::new(own)));
    r.sent_answered(true);
    r.state(idle_homed());
    assert!(
        r.body().contains("no PID method: it ran Model"),
        "{}",
        r.body()
    );
    // Another run's result replaces it.
    r.msg(SessionUi::HeaterLast(Box::new(model)));
    assert!(!r.body().contains("no PID method"), "{}", r.body());
}

/// The question names heater, method and target in its short form too,
/// and the target as it is sent; a heater that goes takes the page back
/// to its first step.
#[test]
fn the_fit_question_names_everything_in_short() {
    let mut r = rig_with(
        240,
        320,
        idle_homed(),
        Choices::default(),
        hotend_limit(214.6),
    );
    r.page(4);
    r.calib().invoke_method(1);
    r.go(1);
    assert_eq!(r.calib().get_heat_target().as_str(), "214.6°");
    r.arm("fit");
    assert_eq!(question(&r).1, "Hotend, PID, 214.6°?");
    let mut d = idle_homed();
    d.heaters[0].name = "nozzle".into();
    r.state(d);
    assert_eq!(r.ask(), "");
    assert_eq!(r.calib().get_heat_step(), 1, "the heater chosen went");
}

/// A reading that failed does not lead on to homing; Home stays there.
#[test]
fn a_dead_load_cell_does_not_lead_to_homing() {
    let mut r = rig(800, 480, cal::with(fixture("idle"), [false; 3], None));
    r.page(5);
    r.msg(output("Read the load cell", cal::cell_dead()));
    let c = r.calib();
    assert_eq!(c.get_head().as_str(), "Step 1 of 4: Reading");
    assert!(c.get_left_primary());
    assert_eq!((c.get_key().as_str(), c.get_on()), ("home-all", true));
    assert!(
        r.body().contains("Check the load cell first"),
        "{}",
        r.body()
    );
    r.msg(output("Read the load cell", cal::cell_read(1.0)));
    assert_eq!(r.calib().get_head().as_str(), "Step 2 of 4: Home");
}

/// What is next is said in the words of the button, and an aborted second
/// measurement leaves nothing of the first.
#[test]
fn the_delay_measured_again_and_aborted() {
    let homed = |h| cal::with(fixture("idle"), h, None);
    let mut r = rig(800, 480, homed([true, true, false]));
    r.page(5);
    r.msg(output("Read the load cell", cal::cell_read(1.0)));
    assert_eq!(r.calib().get_button().as_str(), "Home Z");
    assert!(r.body().ends_with("Next: home Z."), "{}", r.body());
    // Measured; the state still says homed: not done yet.
    r.state(idle_homed());
    r.msg(output("Measure the delay", cal::cell_delay()));
    r.state(idle_homed());
    assert_eq!(r.calib().get_head().as_str(), "Step 4 of 4: Home Z again");
    assert_eq!(r.calib().get_key().as_str(), "home-z");
    r.state(homed([false; 3]));
    assert_eq!(r.calib().get_button().as_str(), "Home all");
    assert!(
        r.body().contains("home all axes, now with the new"),
        "{}",
        r.body()
    );
    r.state(idle_homed());
    assert_eq!(r.calib().get_head().as_str(), "Load cell: done");
    assert!(r.calib().get_quiet(), "nothing is left to press");
    // Homing lost later: still done.
    r.state(homed([false; 3]));
    assert_eq!(r.calib().get_head().as_str(), "Load cell: done");
    // A dead cell found after it: that comes first.
    r.msg(output("Read the load cell", cal::cell_dead()));
    assert_eq!(r.calib().get_head().as_str(), "Step 1 of 4: Reading");
    assert!(r.calib().get_left_primary());
    r.msg(output("Read the load cell", cal::cell_read(1.0)));
    r.state(idle_homed());
    r.wait(600);
    r.arm("cell-delay");
    r.wait(600);
    r.yes();
    r.state(runs("gcode.run"));
    assert_eq!(r.calib().get_head().as_str(), "Step 3 of 4: Delay");
    r.sent_answered(false);
    r.state(homed([false; 3]));
    assert_eq!(r.calib().get_head().as_str(), "Step 1 of 4: Reading");
    assert!(!r.body().contains("delay"), "{}", r.body());
}

/// The page is the running measurement's: another axis cannot be chosen.
#[test]
fn the_axis_measured_keeps_its_name() {
    let mut r = rig(800, 480, idle_homed());
    r.page(3);
    r.state(runs("resonance.measure"));
    assert_eq!(r.calib().get_head().as_str(), "Step 3 of 4: Measuring");
    r.msg(SessionUi::Progress {
        op: "resonance".into(),
        line: cal::RESONANCE_STEP.into(),
    });
    r.calib().invoke_choose_axis(1);
    assert_eq!(r.calib().get_head().as_str(), "Step 3 of 4: Measuring X");
    assert_eq!(r.calib().get_axis(), 0);
    assert!(!r.calib().get_axis_on());
    r.state(idle_homed());
    r.calib().invoke_choose_axis(1);
    assert_eq!(r.calib().get_axis(), 1);
}

/// A daemon without `heater.last`: a failed run ends with a text that
/// says so, not with a wait, nor with an older result.
#[test]
fn a_daemon_that_keeps_no_results() {
    let mut r = rig(800, 480, idle_homed());
    r.msg(SessionUi::NoHeaterLast);
    r.page(4);
    for _ in 0..2 {
        r.go(1);
        r.arm("fit");
        r.wait(600);
        r.yes();
        r.state(runs("heater.calibrate"));
        r.msg(SessionUi::Progress {
            op: "heater-calibrate".into(),
            line: HEATING.into(),
        });
        r.sent_answered(false);
        r.state(idle_homed());
        assert_eq!(r.calib().get_heat_step(), 4);
        assert_eq!(r.body(), "This ks-printer keeps no results.");
        // A run that worked in between: its result is not the next one's.
        let l = cal::heaters_model(true).heaters[0].result.clone().unwrap();
        r.msg(SessionUi::HeaterFit(Box::new(l)));
        assert!(r.body().starts_with("Saved"), "{}", r.body());
        r.go(0);
    }
}

/// Abort is one `machine.abort` from every page and the menu.
fn abort_from_every_page(w: u32, h: u32) {
    let mut r = rig(w, h, idle_homed());
    for m in ["heater.calibrate", "resonance.measure", "machine.home"] {
        for p in (if w == 800 { 0 } else { -1 })..6 {
            r.state(idle_homed());
            r.wait(600);
            r.state(runs(m));
            r.page(p);
            r.sent_answered(true);
            r.calib().invoke_abort();
            assert_eq!(r.sent_answered(true), vec![Request::Abort], "{m} page {p}");
        }
    }
}

#[test]
fn abort_from_every_page_800x480() {
    abort_from_every_page(800, 480);
}

#[test]
fn abort_from_every_page_240x320() {
    abort_from_every_page(240, 320);
}

/// What changes under an open question withdraws it, and a late yes
/// sends nothing.
#[test]
fn a_change_under_the_fit_question_withdraws_it() {
    type Change = fn(&mut StateDoc);
    let changes: [(&str, Change); 5] = [
        ("on", |d| d.heaters[0].target = 100.0),
        ("fault", |d| d.summary = kiseki_api::Summary::Faulted),
        ("runs", |d| d.queue.running = Some("machine.jog".into())),
        ("printing", |d| d.summary = kiseki_api::Summary::Printing),
        ("gone", |d| {
            d.heaters.remove(0);
        }),
    ];
    let mut r = rig(800, 480, idle_homed());
    r.page(4);
    r.go(1);
    for (n, f) in changes {
        r.state(idle_homed());
        r.wait(600);
        r.arm("fit");
        r.wait(600);
        assert_eq!(r.ask(), "fit", "{n}");
        let mut d = idle_homed();
        f(&mut d);
        r.state(d);
        assert_eq!(r.ask(), "", "{n}");
        r.g.app().global::<ui::Ask>().invoke_yes("fit".into());
        assert!(r.sent().is_empty(), "{n}");
    }
}

/// One request for a double yes, and none while it waits.
#[test]
fn a_double_yes_changes_the_gains_once() {
    let mut r = rig(800, 480, idle_homed());
    r.page(4);
    r.msg(SessionUi::HeaterLast(Box::new(cal::heaters_pid())));
    r.go(0);
    assert!(r.calib().get_left_primary(), "Done is the button to press");
    r.sent();
    for want in [1, 0] {
        r.arm("gains");
        r.wait(600);
        for _ in 0..2 {
            r.g.app().global::<ui::Ask>().invoke_yes("gains".into());
        }
        assert_eq!(r.sent().len(), want);
    }
}

/// The one figure of the shaper page: of an estimate the worst case as a
/// bound, of a result that is not clear none, and no word that Apply would
/// use it, also when it was fitted by magnitude and has no advice.
#[test]
fn a_shaper_figure_is_no_promise() {
    let mut r = rig(800, 480, idle_homed());
    let mut body = |edit: &dyn Fn(&mut kiseki_api::ResonanceResult)| {
        let mut last = cal::resonance();
        let x = last.x.result.as_mut().unwrap();
        let s = x.suggested;
        (x.candidates[s].remaining, x.candidates[s].worst) = (0.011, 0.071);
        edit(x);
        r.msg(SessionUi::Resonance(Box::new(last)));
        r.page(3);
        r.wait(600);
        r.body()
    };
    let good = body(&|_| {});
    assert!(
        good.contains(", 1 % left.") && good.contains("Apply uses"),
        "{good}"
    );
    let estimate = body(&|x| x.warning = Some("An estimate.".into()));
    assert!(estimate.contains("probably under 8 % left."), "{estimate}");
    let unclear = body(&|x| {
        (x.unresolved, x.by_magnitude, x.advice) = (true, true, None);
    });
    assert!(
        !unclear.contains("% left") && !unclear.contains("Apply uses"),
        "{unclear}"
    );
    assert!(unclear.contains("Not applied"), "{unclear}");
}

/// The tap: no way to it without a `tap` block; its steps say what the
/// daemon says, a measurement another client started opens it with Abort,
/// and nothing can be started during a job.
#[test]
fn the_tap_steps() {
    let mut r = rig(
        800,
        480,
        cal::with(
            fixture("idle"),
            [true; 3],
            Some(cal::eddy(None, Some(true))),
        ),
    );
    r.page(2);
    assert_eq!(r.calib().get_tap_button().as_str(), "");
    r.go(1);
    assert!(!r.calib().get_tap(), "no tap: nothing opens");

    let mut doc = cal::with(fixture("idle"), [true; 3], Some(cal::tapped()));
    doc.gcode_offset.z = 0.05;
    r.state(doc.clone());
    assert_eq!(r.calib().get_tap_button().as_str(), "Tap");
    r.go(1);
    let body = r.calib().get_body().to_string();
    for w in [
        "bed +0.012 mm from the Z 0 before, spread 0.006 mm, 3 of 4 taps",
        "offset -0.084 mm, scale 1.031",
    ] {
        assert!(body.contains(w), "{body}");
    }
    assert!(!body.contains("not homed"), "{body}");
    r.g.render().unwrap();
    snapshot("calibrate-tap-800x480.png", r.g.frame());
    let mut lost = doc.clone();
    lost.machine.as_mut().unwrap().homed = [false; 3];
    r.state(lost);
    for body in [r.calib().get_body(), r.calib().get_body_short()] {
        assert!(
            body.to_lowercase().contains("z") && body.contains("not homed"),
            "{body}"
        );
    }
    r.state(doc.clone());
    r.go(1);
    let body = r.calib().get_body().to_string();
    assert!(
        body.contains("offset +0.050 mm") && body.contains("adjust -0.020"),
        "{body}"
    );
    r.go(1);
    let body = r.calib().get_body().to_string();
    assert!(body.contains("390 to 980 Hz, best 730 Hz"), "{body}");
    assert_eq!(r.calib().get_b_key().as_str(), "tap-apply");

    // During a job nothing starts.
    let mut job = doc.clone();
    job.summary = kiseki_api::Summary::Paused;
    r.state(job);
    assert!(!r.calib().get_on() && !r.calib().get_b_on());

    doc.queue.running = Some("eddy.sensitivity".into());
    r.state(doc);
    assert!(r.calib().get_tap());
    assert_eq!(r.calib().get_head().as_str(), "Tap: measuring");
    assert_eq!(r.calib().get_abort_text().as_str(), "Abort (halts)");
    r.calib().invoke_abort();
    assert_eq!(r.sent(), vec![Request::Abort]);
}
