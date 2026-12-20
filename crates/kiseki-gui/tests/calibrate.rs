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

use kiseki_api::StateDoc;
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
            if r == Request::ResonanceLast {
                self.reads += 1;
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
            if r == Request::ResonanceLast {
                self.reads += 1;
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

fn idle_homed() -> StateDoc {
    cal::with(fixture("idle"), [true; 3], Some(cal::eddy(None, None)))
}

/// Each page at each of the four sizes.
fn goldens(w: u32, h: u32) {
    let mut r = rig(w, h, idle_homed());
    r.msg(SessionUi::Resonance(Box::new(cal::resonance())));
    for (p, name) in [
        (0, "mesh"),
        (1, "level"),
        (2, "probe"),
        (3, "shaper"),
        (4, "heater"),
    ] {
        r.page(p);
        r.wait(600);
        snapshot(&format!("calibrate-{name}-{w}x{h}.png"), r.g.frame());
    }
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
    let cases: [(i32, &str, Request); 9] = [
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
            "fit-hotend",
            Request::HeaterFit {
                heater: "hotend".into(),
                target: 215.0,
            },
        ),
        (
            4,
            "fit-bed",
            Request::HeaterFit {
                heater: "bed".into(),
                target: 60.0,
            },
        ),
    ];
    for (page, key, want) in cases {
        r.page(page);
        r.wait(600);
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
    assert!(!r.calib().get_titles().iter().any(|t| t == "Probe"));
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
    assert_eq!(
        r.calib().get_why_probe().as_str(),
        "Home X, Y and Z first (Move)."
    );
    r.arm("mesh");
    r.arm("level");
    assert_eq!(r.ask(), "");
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
        r.calib().get_why_fit_a(),
    ] {
        assert_eq!(w.as_str(), "Not during a job.");
    }
    assert!(r.calib().get_why_abort().starts_with("Not during a job"));
    r.calib().invoke_abort();
    for k in ["mesh", "shaper-x", "fit-hotend", "fit-bed"] {
        r.arm(k);
    }
    assert_eq!(r.ask(), "");
    assert!(r.sent().is_empty());
    let mut d = idle_homed();
    d.heaters[0].target = 200.0;
    r.state(d);
    assert!(r.calib().get_why_fit_a().contains("is on"));
}

/// A new mesh redraws the grid's panel; a progress line its own line.
#[test]
fn redraws_of_a_mesh_and_a_progress_line() {
    let mut r = rig(800, 480, idle_homed());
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
        r.calib()
            .get_shaper_results()
            .starts_with("X: MZV 47.9 Hz, 3 % left."),
        "{}",
        r.calib().get_shaper_results()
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

/// The heater fit's question says the temperature the fit sends, for
/// each heater; a first preset of 0 for a heater, or above its highest
/// target, falls back to the default held to that limit; the button
/// never asks something it cannot send.
fn fit_case(choices: Choices, e: Extra, want: [f64; 2]) {
    let mut r = rig_with(800, 480, idle_homed(), choices, e);
    r.page(4);
    r.wait(600);
    for (i, (key, heater, label)) in [
        ("fit-hotend", "hotend", "Hotend"),
        ("fit-bed", "bed", "Bed"),
    ]
    .into_iter()
    .enumerate()
    {
        let v = want[i];
        let button = if i == 0 {
            r.calib().get_fit_a()
        } else {
            r.calib().get_fit_b()
        };
        assert_eq!(button.as_str(), format!("{label} {v:.0}°"));
        r.arm(key);
        assert_eq!(r.ask(), key, "{key} {want:?}");
        assert_eq!(
            r.g.app().global::<ui::Ask>().get_text().as_str(),
            format!("Heat {heater} to {v:.0}° and hold it there? It ends off.")
        );
        r.wait(600);
        r.yes();
        assert_eq!(
            r.sent_answered(true),
            vec![Request::HeaterFit {
                heater: heater.into(),
                target: v,
            }],
            "{key} {want:?}"
        );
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
        "Use MZV 52.4 Hz on X until a restart or reload? Not saved."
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
    assert_eq!(r.calib().get_page(), 0);
    assert!(!r.calib().get_titles().iter().any(|t| t == "Level Z"));
    assert!(r.calib().get_titles().iter().any(|t| t == "Input shaper"));
    assert_eq!(r.calib().get_why_resonance_x().as_str(), "");
    assert_eq!(
        r.calib().get_why_resonance_y().as_str(),
        "no accelerometer measures Y"
    );
}
