// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate tab's tools: which are listed, which opens, what runs in
//! a tool not shown and its abort, the steps, the eddy probe's Z keys, the
//! heater's method and gains, the load cell. End to end against the
//! simulator: `tests_e2e.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::dump::{self, DashFixture};
use crate::oper::{self, OpEnd};
use crate::panel::PanelId;
use crate::shell::Tab;
use crate::tests_dash::{Tui, app};
use crate::tests_gate::model_with;
use kiseki_api::{Call, GcodeRunParams, HeaterCalibrateMethod, HeaterGains};
use kiseki_cli::console::Input;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use serde_json::{Value, json};
use std::time::Duration;

const TOOLS: [PanelId; 5] = [
    PanelId::Models,
    PanelId::Probe,
    PanelId::LoadCell,
    PanelId::Mesh,
    PanelId::Shaper,
];

fn key(c: char) -> TermEvent {
    TermEvent::Key(Key::Char(c))
}

/// The state of `stage3` changed by `f`.
fn state(a: &mut Tui, session: bool, f: impl Fn(&mut Value)) {
    let m = model_with("dash-idle.json", |o| {
        dump::stage3(o, session);
        f(o);
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
    let now = a.clock().now();
    crate::app::sync_for_dump(&mut a.screen, now);
}

fn cell(o: &mut Value) {
    o["probes.nozzle"] = json!({"kind": "load_cell"});
}

fn show(a: &mut Tui, id: PanelId) {
    a.screen.tab = Tab::Calibrate;
    a.screen.board_mut().unwrap().focus_on(id);
}

fn focused(a: &Tui) -> PanelId {
    a.screen.board().unwrap().focused().unwrap().id()
}

fn screen(a: &mut Tui) -> String {
    a.draw();
    dump::text(a.terminal().backend().buffer()).join("\n")
}

fn call(i: Option<Input>) -> Option<Call> {
    match i {
        Some(Input::Send { call, .. }) => Some(call),
        _ => None,
    }
}

/// An operation of ours in each tool, by its request.
fn op_call(id: PanelId) -> Call {
    let line = |l: &str| Call::GcodeRun(GcodeRunParams { line: l.into() });
    match id {
        PanelId::Models => Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None,
            method: HeaterCalibrateMethod::Pid,
        }),
        PanelId::Probe => Call::EddyAccept(kiseki_api::EddyAcceptParams { session: 7 }),
        PanelId::LoadCell => line(oper::CELL_DELAY_LINE),
        PanelId::Mesh => line(oper::MESH_LINE),
        _ => Call::ResonanceMeasure(kiseki_api::ResonanceParams {
            axis: "x".into(),
            ..Default::default()
        }),
    }
}

/// `c` runs, started here.
fn run(a: &mut Tui, c: &Call, with: impl Fn(&mut Value)) {
    state(a, false, |o| {
        o["daemon"]["queue_running"] = json!(c.method());
        with(o);
    });
    let mut o = oper::ours(c, 1_000_000, a.clock().now()).unwrap();
    o.seen_running = true;
    a.screen.extra.op = Some(o);
}

#[test]
fn only_the_tools_the_config_has_are_listed() {
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Models);
    let s = screen(&mut a);
    assert!(
        s.contains("[Heaters] Eddy probe  Bed mesh  Input shaper"),
        "{s}"
    );
    state(&mut a, false, |o| {
        cell(o);
        o.as_object_mut().unwrap().remove("calibration.eddy");
    });
    let s = screen(&mut a);
    assert!(
        s.contains("[Heaters] Load cell  Bed mesh  Input shaper"),
        "{s}"
    );
    // One that runs is listed whatever the config reports.
    run(&mut a, &op_call(PanelId::Probe), |o| {
        o.as_object_mut().unwrap().remove("calibration.eddy");
    });
    let now = a.clock().now();
    crate::app::sync_for_dump(&mut a.screen, now);
    let s = screen(&mut a);
    assert!(s.contains("▶ Eddy probe"), "{s}");
}

/// Opening the tab shows what runs or is open, else the tool shown last;
/// after that nothing but the user's key moves it.
#[test]
fn the_tab_opens_on_what_runs_and_then_stays() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let sync = |a: &mut Tui| {
        let now = a.clock().now();
        crate::app::sync_for_dump(&mut a.screen, now);
    };
    let go = |a: &mut Tui, c| {
        clock.sleep(Duration::from_secs(2));
        a.handle(key(c), clock.now());
        sync(a);
    };
    state(&mut a, false, |_| {});
    go(&mut a, '4');
    assert_eq!(focused(&a), PanelId::Models);
    a.handle(TermEvent::Key(Key::Tab), a.clock().now());
    a.handle(TermEvent::Key(Key::Tab), a.clock().now());
    assert_eq!(focused(&a), PanelId::Mesh);
    go(&mut a, '1');
    go(&mut a, '4');
    assert_eq!(focused(&a), PanelId::Mesh, "the one shown last");
    // Started elsewhere while the tab is shown: marked, not shown.
    run(&mut a, &op_call(PanelId::Shaper), |_| {});
    sync(&mut a);
    assert_eq!(focused(&a), PanelId::Mesh);
    go(&mut a, '4');
    assert_eq!(focused(&a), PanelId::Mesh, "4 on the tab itself");
    go(&mut a, '1');
    go(&mut a, '4');
    assert_eq!(focused(&a), PanelId::Shaper, "what runs");
    a.screen.extra.op = None;
    state(&mut a, true, |_| {});
    go(&mut a, '1');
    go(&mut a, '4');
    assert_eq!(focused(&a), PanelId::Probe, "the open session");
}

/// Every operation, seen from every tool, bare and with help, a field or a
/// question open: marked in the strip, named with its abort, and one
/// Ctrl-C sends one `machine.abort`.
#[test]
fn ctrl_c_aborts_every_operation_from_every_tool() {
    for running in TOOLS {
        for shown in TOOLS {
            for mode in ["", "help", "field", "question"] {
                let ctx = format!("{running:?} from {shown:?} {mode}");
                let (mut a, clock) = app(DashFixture::Idle, (140, 42));
                state(&mut a, false, cell);
                show(&mut a, shown);
                // The field and the question opened before it started.
                match mode {
                    "help" => a.screen.help = true,
                    "field" => {
                        let mut f = crate::field::Field::new(
                            shown,
                            crate::calib::calibrate_spec("hotend", None),
                            crate::field::FieldUse::Calibrate("hotend".into()),
                            "2",
                        );
                        f.origin = Some(crate::panel::KeyId::Char('t'));
                        a.screen.field = Some(f);
                    }
                    "question" => {
                        a.screen.question = Some(crate::ask::Question {
                            panel: shown,
                            key: 'm',
                            text: "Go?".into(),
                            yes: "go".into(),
                            no: "keep".into(),
                            call: crate::panel::Req::Call(Call::MachineEnable),
                            what: "go".into(),
                            target: crate::ask::Target::Machine,
                            opened: clock.now(),
                        });
                    }
                    _ => {}
                }
                run(&mut a, &op_call(running), cell);
                let s = screen(&mut a);
                let what = a.screen.extra.op.as_ref().unwrap().what.clone();
                assert!(s.contains("▶ "), "{ctx}: {s}");
                assert!(s.contains(&what), "{ctx}: {s}");
                assert!(s.contains("Ctrl-C"), "{ctx}: {s}");
                if shown != running {
                    let mark = format!(
                        "▶ {}",
                        a.screen.board().unwrap().panel(running).unwrap().title()
                    );
                    assert!(s.contains(&mark), "{ctx}: {s}");
                    assert!(s.contains(&format!("▶ {what}")), "{ctx}: {s}");
                }
                clock.sleep(Duration::from_secs(1));
                let i = a.handle(TermEvent::Key(Key::Ctrl('c')), clock.now());
                assert_eq!(call(i), Some(Call::MachineAbort), "{ctx}");
                assert!(a.screen.field.is_none() && !a.screen.help, "{ctx}");
                assert!(a.screen.question.is_none(), "{ctx}");
                clock.sleep(Duration::from_millis(50));
                let i = a.handle(TermEvent::Key(Key::Ctrl('c')), clock.now());
                assert_eq!(call(i), None, "{ctx}: the held key");
            }
        }
    }
}

/// Another client's, from another tool: the question is drawn in the tool
/// shown, and `y` aborts.
#[test]
fn anothers_operation_asks_in_the_tool_shown() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |o| {
        o["daemon"]["queue_running"] = json!("heater.calibrate");
    });
    show(&mut a, PanelId::Mesh);
    a.screen.extra.op = Some(oper::foreign("heater-calibrate", "hold", 0, clock.now()));
    let i = a.handle(TermEvent::Key(Key::Ctrl('c')), clock.now());
    assert_eq!(call(i), None);
    let s = screen(&mut a);
    assert!(s.contains("Another client started it"), "{s}");
    clock.sleep(Duration::from_secs(1));
    assert_eq!(
        call(a.handle(key('y'), clock.now())),
        Some(Call::MachineAbort)
    );
}

#[test]
fn an_open_session_shows_from_another_tool() {
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    state(&mut a, true, |_| {});
    show(&mut a, PanelId::Mesh);
    let s = screen(&mut a);
    assert!(s.contains("● Eddy probe"), "{s}");
    assert!(s.contains("Tab to Eddy probe, d ends it"), "{s}");
}

/// The Z keys: only in an open session, one move of the step picked per
/// press, none while one is unanswered, one for a held key.
#[test]
fn the_z_keys_move_one_step_per_press() {
    let z = |i: Option<Input>| match call(i) {
        Some(Call::MachineForceMove(p)) => {
            assert!(p.x.is_none() && p.y.is_none());
            p.z
        }
        None => None,
        c => panic!("{c:?}"),
    };
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let down = TermEvent::Key(Key::Down);
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Probe);
    assert_eq!(z(a.handle(down, clock.now())), None, "no session");
    clock.sleep(Duration::from_secs(2));
    state(&mut a, true, |_| {});
    // Held for 3 s at 30 a second: one move, also once it is answered.
    let mut sent = Vec::new();
    for n in 0..90 {
        if let Some(Input::Send { call, tag }) = a.handle(down, clock.now()) {
            let Call::MachineForceMove(p) = call else {
                panic!("{call:?}");
            };
            sent.push(p.z);
            a.answer(tag, Ok(json!({})));
        }
        clock.sleep(Duration::from_millis(33));
        assert!(n < 90);
    }
    assert_eq!(sent, [Some(-0.25)]);
    // Nothing goes out after the release.
    clock.sleep(Duration::from_secs(2));
    assert!(a.poll_input().is_none());
    // Each step, down and up; a press while one is unanswered is dropped.
    for _ in 0..5 {
        a.handle(TermEvent::Key(Key::Left), clock.now());
    }
    for step in crate::calib_tools::NUDGES {
        let Some(Input::Send { call: c, tag }) = a.handle(down, clock.now()) else {
            panic!("{step}: nothing sent");
        };
        assert!(
            matches!(&c, Call::MachineForceMove(p) if p.z == Some(-step)),
            "{c:?}"
        );
        assert_eq!(
            z(a.handle(TermEvent::Key(Key::Up), clock.now())),
            None,
            "unanswered"
        );
        a.answer(tag, Ok(json!({})));
        clock.sleep(Duration::from_secs(2));
        let Some(Input::Send { call: c, tag }) = a.handle(TermEvent::Key(Key::Up), clock.now())
        else {
            panic!("{step}: nothing sent");
        };
        assert!(
            matches!(&c, Call::MachineForceMove(p) if p.z == Some(step)),
            "{c:?}"
        );
        a.answer(tag, Ok(json!({})));
        a.handle(TermEvent::Key(Key::Right), clock.now());
        clock.sleep(Duration::from_secs(2));
    }
    // The calibration moves run: no Z key.
    state(&mut a, true, |o| {
        o["calibration.eddy"]["session"]["step"] = json!("sweeping");
    });
    assert_eq!(z(a.handle(down, clock.now())), None);
}

/// A Z key held down in the app at the fine steps, at usual and slow
/// repeat rates: at most 0.25 mm, whatever is answered when; a pause of a
/// second lets it go on.
#[test]
fn a_held_z_key_stops_at_a_quarter_mm() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let down = TermEvent::Key(Key::Down);
    state(&mut a, true, |_| {});
    show(&mut a, PanelId::Probe);
    a.handle(TermEvent::Key(Key::Left), clock.now());
    a.handle(TermEvent::Key(Key::Left), clock.now());
    for (delay, every) in [(250, 25), (500, 33), (660, 100), (400, 250), (500, 500)] {
        for busy in [0, 400] {
            clock.sleep(Duration::from_secs(2));
            let (mut sum, mut wait, mut t) = (0.0, None, 0);
            while t < 20_000 {
                if wait.is_some_and(|(_, at)| t >= at) {
                    let (tag, _) = wait.take().unwrap();
                    a.answer(tag, Ok(json!({})));
                }
                if let Some(Input::Send { call, tag }) = a.handle(down, clock.now()) {
                    let Call::MachineForceMove(p) = call else {
                        panic!("{call:?}");
                    };
                    sum += p.z.unwrap();
                    wait = Some((tag, t + busy));
                }
                let d = if t == 0 { delay } else { every };
                clock.sleep(Duration::from_millis(d));
                t += d;
            }
            if let Some((tag, _)) = wait {
                a.answer(tag, Ok(json!({})));
            }
            assert!(
                (sum + 0.25_f64).abs() < 1e-9,
                "{delay} {every} {busy}: {sum}"
            );
            let s = screen(&mut a);
            assert!(s.contains("pause for a second"), "{s}");
            assert!(!s.contains("larger step"), "{s}");
        }
    }
}

/// What the eddy tool homes follows the state.
#[test]
fn the_eddy_tool_homes_what_its_step_needs() {
    let homes = |x: bool, z: bool, session: bool| {
        let (mut a, clock) = app(DashFixture::Idle, (100, 30));
        state(&mut a, session, |o| {
            o["toolhead"]["homed"] = json!({"x": x, "y": x, "z": z});
        });
        show(&mut a, PanelId::Probe);
        match call(a.handle(key('h'), clock.now())) {
            Some(Call::MachineHome(p)) => Some(p.axes),
            None => None,
            c => panic!("{c:?}"),
        }
    };
    assert_eq!(
        homes(false, false, false),
        Some(vec!["x".into(), "y".into()])
    );
    assert_eq!(homes(true, false, false), Some(vec!["z".into()]));
    assert_eq!(homes(true, true, false), None);
    assert_eq!(homes(true, false, true), None);
}

/// The method, the target and the fan reach the question and the request.
#[test]
fn a_heater_is_calibrated_by_the_method_picked() {
    let ask = |keys: &str| {
        let (mut a, clock) = app(DashFixture::Idle, (100, 30));
        state(&mut a, false, |_| {});
        show(&mut a, PanelId::Models);
        for c in keys.chars().chain("t210".chars()) {
            clock.sleep(Duration::from_millis(1100));
            assert_eq!(call(a.handle(key(c), clock.now())), None);
        }
        let s = screen(&mut a);
        assert!(s.contains("Step 2 of 4: Target"), "{s}");
        a.handle(TermEvent::Key(Key::Enter), clock.now());
        let s = screen(&mut a);
        clock.sleep(Duration::from_secs(1));
        match call(a.handle(key('y'), clock.now())) {
            Some(Call::HeaterCalibrate(p)) => (s, p),
            c => panic!("{c:?}"),
        }
    };
    let (s, p) = ask("");
    assert!(
        s.contains("Calibrate hotend at 210 °C, method model?"),
        "{s}"
    );
    assert_eq!((p.method, p.fan), (HeaterCalibrateMethod::Model, None));
    let (s, p) = ask("f");
    let fan = p.fan.expect("the first fan");
    assert!(s.contains(&format!("the fan {fan}")), "{s}");
    // PID takes no fan, also with one picked before.
    let (s, p) = ask("fp");
    assert!(s.contains("Calibrate hotend at 210 °C, method PID?"), "{s}");
    assert_eq!((p.method, p.fan), (HeaterCalibrateMethod::Pid, None));
}

/// The result the daemon keeps: where it is saved, the gains switched
/// through a question, and the reason with the config text when not saved.
#[test]
fn the_heater_result_is_the_daemons() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let off = |o: &mut Value| o["heaters.hotend"]["target"] = json!(0.0);
    state(&mut a, false, off);
    show(&mut a, PanelId::Models);
    a.screen.extra.heat_last = Some(Ok(dump::fixture_heat(true)));
    let s = screen(&mut a);
    assert!(
        s.contains("Saved to /etc/kiseki/ender3.saved-data.kdl, in force"),
        "{s}"
    );
    assert!(!s.contains("control \"pid\""), "nothing to paste: {s}");
    let apply = |a: &mut Tui| {
        clock.sleep(Duration::from_secs(2));
        assert_eq!(call(a.handle(key('g'), clock.now())), None, "it asks");
        clock.sleep(Duration::from_secs(1));
        match a.handle(key('y'), clock.now()) {
            Some(Input::Send {
                call: Call::HeaterApply(p),
                tag,
            }) => {
                a.answer(tag, Ok(json!({})));
                Some(p.gains)
            }
            _ => None,
        }
    };
    assert_eq!(apply(&mut a), Some(HeaterGains::Aggressive));
    let mut l = dump::fixture_heat(true);
    l.heaters[0].gains = Some(HeaterGains::Aggressive);
    a.screen.extra.heat_last = Some(Ok(l.clone()));
    assert_eq!(apply(&mut a), Some(HeaterGains::Standard));
    // Off while the heater is on; not offered once cleared.
    state(&mut a, false, |_| {});
    assert_eq!(apply(&mut a), None);
    assert!(screen(&mut a).contains("The heater is on: turn it off first"));
    state(&mut a, false, off);
    l.heaters[0].cleared = true;
    a.screen.extra.heat_last = Some(Ok(l));
    assert!(!screen(&mut a).contains("gains…"));
    a.screen.extra.heat_last = Some(Ok(dump::fixture_heat(false)));
    let s = screen(&mut a);
    assert!(
        s.contains("Not saved and not in force: cannot write"),
        "{s}"
    );
    assert!(s.contains("control \"pid\" { kp 0.1673;"), "{s}");
    // None is saved: either set can be.
    assert!(s.contains("s  save the standard gains…"), "{s}");
    assert!(s.contains("g  use the more aggressive gains…"), "{s}");
    clock.sleep(Duration::from_secs(2));
    assert!(a.handle(key('s'), clock.now()).is_none());
    clock.sleep(Duration::from_secs(1));
    assert!(matches!(
        call(a.handle(key('y'), clock.now())),
        Some(Call::HeaterApply(p)) if p.gains == HeaterGains::Standard
    ));
}

/// The gains are read again when another client changes them or the config
/// is loaded again.
#[test]
fn the_heater_results_are_read_again_after_a_change_elsewhere() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let asked = |a: &mut Tui| {
        clock.sleep(Duration::from_secs(1));
        match a.poll_input() {
            Some(Input::Send {
                call: Call::HeaterLast,
                tag,
            }) => {
                a.answer(tag, Ok(json!({"heaters": []})));
                true
            }
            _ => false,
        }
    };
    let run = |a: &mut Tui, r: &str| {
        state(a, false, |o| o["daemon"]["queue_running"] = json!(r));
    };
    run(&mut a, "");
    for _ in 0..5 {
        asked(&mut a);
    }
    assert!(!asked(&mut a), "nothing changed");
    for cmd in ["heater.apply", "config.reload", "heater.calibrate"] {
        run(&mut a, cmd);
        assert!(!asked(&mut a), "{cmd} runs");
        run(&mut a, "");
        assert!(asked(&mut a), "{cmd} ended");
        assert!(!asked(&mut a), "once");
    }
    // Too quick to be seen running: the heater's control tells.
    state(&mut a, false, |o| {
        o["daemon"]["queue_running"] = json!("");
        o["heaters.hotend"]["control"] = json!("pid");
    });
    assert!(asked(&mut a));
}

/// The tool shown comes back when its object does, unless a key moved on.
#[test]
fn a_tool_that_went_is_shown_again() {
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, cell);
    show(&mut a, PanelId::LoadCell);
    for moved in [false, true] {
        state(&mut a, false, |_| {});
        assert_eq!(focused(&a), PanelId::Mesh);
        if moved {
            a.handle(TermEvent::Key(Key::Tab), a.clock().now());
        }
        state(&mut a, false, cell);
        let want = if moved {
            PanelId::Shaper
        } else {
            PanelId::LoadCell
        };
        assert_eq!(focused(&a), want);
    }
}

/// A measured delay is over once Z was homed with it and is lost again,
/// and with a new daemon; a good reading before it does not matter.
#[test]
fn a_measured_delay_does_not_stay_for_ever() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let z = |a: &mut Tui, z: bool| {
        state(a, false, |o| {
            cell(o);
            o["toolhead"]["homed"] = json!({"x": true, "y": true, "z": z});
        });
    };
    let measured = |a: &mut Tui| {
        let mut o = oper::ours(&op_call(PanelId::LoadCell), 7, clock.now()).unwrap();
        o.finish(clock.now(), OpEnd::Done(vec!["delay error, saved".into()]));
        a.screen.extra.op = Some(o);
        // The answer may come before the state that shows Z lost.
        z(a, true);
        z(a, false);
    };
    show(&mut a, PanelId::LoadCell);
    measured(&mut a);
    let s = screen(&mut a);
    assert!(s.contains("Z was homed with the old one"), "{s}");
    z(&mut a, true);
    assert!(screen(&mut a).contains("Done: the delay is saved"));
    z(&mut a, false);
    let s = screen(&mut a);
    assert!(
        !s.contains("delay is saved") && !s.contains("Step 4"),
        "{s}"
    );
    measured(&mut a);
    assert!(screen(&mut a).contains("Step 4 of 4"));
    a.screen.extra.instance += 1;
    z(&mut a, false);
    let s = screen(&mut a);
    assert!(!s.contains("Step 4 of 4"), "{s}");
}

/// An older daemon ran the model for a PID request and keeps no result.
#[test]
fn an_older_daemon_that_ran_the_model_is_named() {
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Models);
    a.screen.extra.heat_last = Some(Err("unknown method".into()));
    let Call::HeaterCalibrate(p) = op_call(PanelId::Models) else {
        panic!();
    };
    let mut r = dump::fixture_heat(true).heaters[0].result.clone().unwrap();
    r.pid = None;
    r.saved = None;
    a.screen.extra.heat_asked = Some((p, Some(r)));
    let s = screen(&mut a);
    assert!(s.contains("it measured the model, not PID"), "{s}");
    assert!(s.contains("this daemon does not save it"), "{s}");
}

/// The load cell's four steps, from the state.
#[test]
fn the_load_cell_steps() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let homed = |xy: bool, z: bool| {
        move |o: &mut Value| {
            cell(o);
            o["toolhead"]["homed"] = json!({"x": xy, "y": xy, "z": z});
        }
    };
    let press = |a: &mut Tui, c: char| {
        clock.sleep(Duration::from_secs(2));
        a.handle(key(c), clock.now())
    };
    state(&mut a, false, homed(false, false));
    show(&mut a, PanelId::LoadCell);
    assert!(screen(&mut a).contains("Step 1 of 4: Check the reading"));
    let Some(Input::Send {
        call: Call::GcodeRun(p),
        tag,
    }) = press(&mut a, 'v')
    else {
        panic!("not read");
    };
    assert_eq!(p.line, "LOAD_CELL_READ SECONDS=10");
    a.answer(tag, Ok(dump::fixture_cell(-200_025.3)));
    state(&mut a, false, homed(false, false));
    let s = screen(&mut a);
    assert!(s.contains("Step 2 of 4: Home all axes"), "{s}");
    assert!(s.contains("spread 594 counts"), "{s}");
    assert!(matches!(
        call(press(&mut a, 'h')),
        Some(Call::MachineHome(p)) if p.axes.is_empty()
    ));
    state(&mut a, false, homed(true, true));
    assert!(screen(&mut a).contains("Step 3 of 4: Measure the delay"));
    assert!(press(&mut a, 'm').is_none());
    clock.sleep(Duration::from_secs(1));
    let Some(Input::Send {
        call: Call::GcodeRun(p),
        tag,
    }) = a.handle(key('y'), clock.now())
    else {
        panic!("not measured");
    };
    assert_eq!(p.line, "LOAD_CELL_CALIBRATE_DELAY");
    a.answer(tag, Ok(json!({"output": ["delay error +18.90 ms, saved"]})));
    state(&mut a, false, homed(true, false));
    let s = screen(&mut a);
    assert!(s.contains("Step 4 of 4: Home Z again"), "{s}");
    assert!(s.contains("delay error +18.90 ms"), "{s}");
}

/// A failed calibration leaves no step ticked as done, and is said once.
#[test]
fn a_failed_calibration_is_no_result() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Models);
    let mut l = dump::fixture_heat(true);
    l.heaters[0].result = None;
    l.heaters[0].error = Some("heater calibration aborted".into());
    a.screen.extra.heat_last = Some(Ok(l));
    let mut o = oper::ours(&op_call(PanelId::Models), 5, clock.now()).unwrap();
    o.finish(
        clock.now(),
        OpEnd::Failed {
            code: kiseki_api::ErrorCode::Refused,
            why: "heater calibration aborted".into(),
        },
    );
    a.screen.extra.op = Some(o);
    let s = screen(&mut a);
    assert_eq!(s.matches("calibration aborted").count(), 1, "{s}");
    assert!(!s.contains('✓'), "{s}");
}

const REFUSED: &str = "refused: probe: load cell `nozzle`: the nozzle may be resting on the bed: lift Z (with Z not homed: FORCE_MOVE Z=2) and try again";

/// The daemon refuses a Z homing onto a pressed nozzle only once: until Z
/// is lifted, every tool that homes Z keeps the refusal on the screen,
/// offers the lift first, and asks before homing.
#[test]
fn after_a_nozzle_on_the_bed_the_lift_comes_before_homing() {
    for id in [
        PanelId::Probe,
        PanelId::LoadCell,
        PanelId::Mesh,
        PanelId::Shaper,
    ] {
        let (mut a, clock) = app(DashFixture::Idle, (100, 30));
        let xy = |o: &mut Value| {
            cell(o);
            o["toolhead"]["homed"] = json!({"x": true, "y": true, "z": false});
        };
        state(&mut a, false, xy);
        show(&mut a, id);
        let Some(Input::Send {
            call: Call::MachineHome(_),
            tag,
        }) = a.handle(key('h'), clock.now())
        else {
            panic!("{id:?}: homes at once");
        };
        a.answer(
            tag,
            Err(kiseki_cli::console::AnswerError {
                code: Some(kiseki_api::ErrorCode::Refused),
                text: REFUSED.into(),
            }),
        );
        // Longer than a note stays.
        clock.sleep(Duration::from_secs(60));
        let s = screen(&mut a);
        assert!(
            s.contains("the nozzle may be resting on the bed"),
            "{id:?}: {s}"
        );
        assert!(s.contains("u lifts Z 2 mm"), "{id:?}: {s}");
        let first = a.screen.board().unwrap().panel(id).unwrap();
        let now = clock.now();
        assert_eq!(
            first.keys(&a.screen.cx(now), crate::panel::View::Zoomed)[0].shown,
            "u"
        );
        // Home asks, and says to lift.
        assert!(a.handle(key('h'), now).is_none(), "{id:?}");
        assert!(screen(&mut a).contains("lift Z first (u)"), "{id:?}");
        clock.sleep(Duration::from_secs(1));
        a.handle(key('n'), clock.now());
        // The lift asks, goes up, and only then home is as before.
        clock.sleep(Duration::from_secs(1));
        assert!(a.handle(key('u'), clock.now()).is_none());
        clock.sleep(Duration::from_secs(1));
        let Some(Input::Send {
            call: Call::MachineForceMove(p),
            tag,
        }) = a.handle(key('y'), clock.now())
        else {
            panic!("{id:?}: no lift");
        };
        assert_eq!((p.x, p.y, p.z), (None, None, Some(2.0)));
        assert!(
            a.screen.extra.bed_press.is_some(),
            "{id:?}: not answered yet"
        );
        a.answer(tag, Ok(json!({})));
        assert!(!screen(&mut a).contains("u lifts"), "{id:?}");
        clock.sleep(Duration::from_secs(2));
        assert!(
            matches!(
                call(a.handle(key('h'), clock.now())),
                Some(Call::MachineHome(_))
            ),
            "{id:?}"
        );
    }
}

/// The same refusal from a typed line or in an event is kept as well; it
/// goes when Z is seen lost and homed again; the Dashboard's `h` asks too.
#[test]
fn a_refusal_from_anywhere_is_kept_until_z_is_homed() {
    use kiseki_cli::console::{Front, Kind};
    let (a, clock) = app(DashFixture::Idle, (100, 30));
    let a = std::rc::Rc::new(std::cell::RefCell::new(a));
    let z = |h: bool| {
        let mut a = a.borrow_mut();
        state(&mut a, false, |o| {
            o["toolhead"]["homed"] = json!({"x": true, "y": true, "z": h});
        });
        clock.sleep(Duration::from_secs(1));
        a.poll_input();
    };
    let kept = || a.borrow().screen.extra.bed_press.is_some();
    let mut f = crate::app::AppFront(a.clone());
    f.line(Kind::Error, "error: refused: homing Z: something else");
    f.line(Kind::Out, REFUSED);
    assert!(!kept());
    for by_event in [false, true] {
        // The state may still show Z homed when the refusal comes.
        z(true);
        if by_event {
            f.event(&kiseki_api::Event {
                level: kiseki_api::Level::Error,
                message: REFUSED.into(),
                ..serde_json::from_value(json!({
                    "seq": 1, "t_s": 1.0, "level": "error", "message": ""
                }))
                .unwrap()
            });
        } else {
            f.line(Kind::Error, &format!("error: {REFUSED}"));
        }
        z(true);
        assert!(kept(), "homed before, not again");
        z(false);
        assert!(kept());
        {
            let mut a = a.borrow_mut();
            a.screen.tab = Tab::Dashboard;
            a.screen.dash.focus_on(PanelId::Toolhead);
            clock.sleep(Duration::from_secs(2));
            assert!(a.handle(key('h'), clock.now()).is_none(), "it asks");
            let q = a.screen.question.take().unwrap();
            assert!(q.text.contains("lift Z first (4, then u)"), "{}", q.text);
        }
        z(true);
        assert!(!kept());
    }
}

/// A PID run refused before it began, with an older model result held:
/// nothing says that the daemon ran the model.
#[test]
fn a_refused_pid_run_does_not_blame_the_daemon() {
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Models);
    let mut l = dump::fixture_heat(true);
    l.heaters[0].result.as_mut().unwrap().pid = None;
    l.heaters[0].gains = None;
    a.screen.extra.heat_last = Some(Ok(l));
    let Call::HeaterCalibrate(p) = op_call(PanelId::Models) else {
        panic!();
    };
    a.screen.extra.heat_asked = Some((p, None));
    assert!(!screen(&mut a).contains("measured the model"));
}

/// A reading without a good sample stays on step 1 and warns; a second
/// delay measurement that was aborted leaves no word of a saved delay.
#[test]
fn a_bad_load_cell_reading_and_an_aborted_delay_do_not_go_on() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    let homed = |o: &mut Value| cell(o);
    state(&mut a, false, homed);
    show(&mut a, PanelId::LoadCell);
    let end = |a: &mut Tui, line: &str, e: OpEnd| {
        let c = Call::GcodeRun(GcodeRunParams { line: line.into() });
        let o = oper::ours(&c, 7, clock.now()).unwrap();
        a.screen.extra.op = Some(o);
        state(a, false, homed);
        a.screen.extra.op.as_mut().unwrap().finish(clock.now(), e);
        state(a, false, homed);
    };
    let bad = vec!["raw: no good reading".to_string()];
    end(&mut a, oper::CELL_READ_LINE, OpEnd::Done(bad));
    let s = screen(&mut a);
    assert!(s.contains("Step 1 of 4"), "{s}");
    assert!(s.contains("No reading was good."), "{s}");
    end(
        &mut a,
        oper::CELL_READ_LINE,
        OpEnd::Done(oper::output(&dump::fixture_cell(1.0))),
    );
    end(
        &mut a,
        oper::CELL_DELAY_LINE,
        OpEnd::Done(vec!["ok".into()]),
    );
    assert!(screen(&mut a).contains("Step 4 of 4"));
    // A reading after the delay is shown beside it; a bad one ends it.
    let good = OpEnd::Done(oper::output(&dump::fixture_cell(2.0)));
    end(&mut a, oper::CELL_READ_LINE, good);
    let s = screen(&mut a);
    assert!(
        s.contains("Step 4 of 4") && s.contains("raw: mean 2.0"),
        "{s}"
    );
    let bad = OpEnd::Done(vec!["raw: no good reading".into()]);
    end(&mut a, oper::CELL_READ_LINE, bad.clone());
    let s = screen(&mut a);
    assert!(
        s.contains("Step 1 of 4") && s.contains("No reading was good."),
        "{s}"
    );
    // A delay measured after a bad reading counts.
    let ok = OpEnd::Done(vec!["ok".into()]);
    end(&mut a, oper::CELL_DELAY_LINE, ok);
    assert!(screen(&mut a).contains("Step 4 of 4"));
    end(
        &mut a,
        oper::CELL_READ_LINE,
        OpEnd::Done(oper::output(&dump::fixture_cell(1.0))),
    );
    end(
        &mut a,
        oper::CELL_DELAY_LINE,
        OpEnd::Failed {
            code: kiseki_api::ErrorCode::Fault,
            why: "fault: aborted".into(),
        },
    );
    let s = screen(&mut a);
    assert!(!s.contains("delay is saved"), "{s}");
    assert!(!s.contains("Step 4 of 4"), "{s}");
}

/// A daemon without `heater.last`: a failed run says so and is over.
#[test]
fn without_heater_last_a_failed_run_ends() {
    let (mut a, clock) = app(DashFixture::Idle, (100, 30));
    state(&mut a, false, |_| {});
    show(&mut a, PanelId::Models);
    a.screen.extra.heat_last = Some(Err("unknown method".into()));
    let mut o = oper::ours(&op_call(PanelId::Models), 5, clock.now()).unwrap();
    o.finish(
        clock.now(),
        OpEnd::Failed {
            code: kiseki_api::ErrorCode::Refused,
            why: "the sensor failed".into(),
        },
    );
    a.screen.extra.op = Some(o);
    let s = screen(&mut a);
    assert!(s.contains("Step 1 of 4"), "{s}");
    assert!(s.contains("the sensor failed"), "{s}");
}

/// The probe's tool with [`dump::tapped`] changed by `f`.
fn tap_tool(f: impl Fn(&mut Value)) -> (Tui, kiseki_time::Clock) {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    state(&mut a, false, |o| {
        dump::tapped(o);
        f(o);
    });
    show(&mut a, PanelId::Probe);
    (a, clock)
}

#[test]
fn the_tap_shows_only_with_a_tap_block() {
    let all = [
        "home Z by tap",
        "measure sensitivity",
        "save Z offset",
        "correction",
    ];
    let (mut a, _) = tap_tool(|_| {});
    let s = screen(&mut a);
    for w in all.iter().chain(&[
        "bed 0.012 mm from the old Z 0, spread 0.006 mm, 3 of 4 taps",
        "in force: offset -0.084 mm, scale 1.031",
        "bed Z 0.031 mm, spread 0.004 mm, 3 readings, by tap",
        "390 to 980 Hz, use 730 Hz, press 0.041 mm (at most 0.058)",
        "use 730 Hz…",
    ]) {
        assert!(s.contains(w), "{w}: {s}");
    }
    let (mut a, clock) = tap_tool(|o| o["calibration.eddy"]["tap"] = json!(null));
    let s = screen(&mut a);
    for w in all {
        assert!(!s.contains(w), "{w}: {s}");
    }
    for c in ['t', 'm', 'a', 'o'] {
        assert_eq!(call(a.handle(key(c), clock.now())), None);
        assert!(a.screen.question.is_none(), "{c}");
    }
    // Homed another way, nothing measured.
    let (mut a, _) = tap_tool(|o| {
        o["calibration.eddy"]["correction"] = json!(null);
        o["calibration.eddy"]["tap"]["homed"] = json!(null);
        o["calibration.eddy"]["tap"]["measured"] = json!(null);
    });
    let s = screen(&mut a);
    assert!(
        s.contains("none by tap yet") && s.contains("none in force"),
        "{s}"
    );
    assert!(!s.contains("use 730 Hz"), "{s}");
}

/// The last homing by tap does not read as Z's state when Z is lost, and
/// the row is whole at the smallest width.
#[test]
fn a_homing_by_tap_is_not_shown_as_the_present_state() {
    for z in [true, false] {
        let (mut a, _) = app(DashFixture::Idle, (80, 24));
        state(&mut a, false, |o| {
            dump::tapped(o);
            o["toolhead"]["homed"]["z"] = json!(z);
            o["calibration.eddy"]["tap"]["homed"]["z"] = json!(-0.412);
        });
        show(&mut a, PanelId::Probe);
        let s = screen(&mut a);
        let row = s.lines().find(|l| l.contains("last homing")).unwrap();
        assert!(
            row.contains("bed -0.412 mm from the old Z 0, spread 0.006 mm"),
            "{row}"
        );
        assert_eq!(row.contains("Z not homed; "), !z, "{row}");
        assert_eq!(row.contains("3 of 4 taps"), z, "{row}");
    }
}

/// Stopping a tap says to home all axes, or to raise Z first without a hop.
#[test]
fn stopping_a_tap_says_to_lift_the_nozzle() {
    let (mut a, _) = tap_tool(|_| {});
    run(&mut a, &Call::EddySensitivity, dump::tapped);
    let s = screen(&mut a);
    assert!(
        s.contains("home all axes, or raise Z first if its hop is 0"),
        "{s}"
    );
}

/// Each action asks, and `y` sends its own request; none during a job.
#[test]
fn the_taps_actions_ask_and_send() {
    let line = Call::GcodeRun(GcodeRunParams {
        line: "HOME_AXIS Z METHOD=tap".into(),
    });
    for (c, says, want) in [
        ('t', "must be clean", line),
        ('m', "must be clean", Call::EddySensitivity),
        ('a', "730 Hz", Call::EddySensitivityApply),
        ('o', "0.050 mm", Call::EddyOffsetApply),
    ] {
        let (mut a, clock) = tap_tool(|_| {});
        assert_eq!(call(a.handle(key(c), clock.now())), None, "{c} asks");
        let text = a.screen.question.as_ref().unwrap().text.clone();
        assert!(text.contains(says), "{text}");
        clock.sleep(Duration::from_secs(1));
        assert_eq!(call(a.handle(key('y'), clock.now())), Some(want));
        for summary in ["printing", "paused"] {
            let (mut a, clock) = tap_tool(|o| o["daemon"]["summary"] = json!(summary));
            assert_eq!(call(a.handle(key(c), clock.now())), None);
            assert!(a.screen.question.is_none(), "{c} {summary}");
        }
    }
}

/// A question about a value goes when the value changes.
#[test]
fn a_changed_value_withdraws_the_taps_question() {
    for (c, path) in [('a', "measured"), ('o', "offset")] {
        let (mut a, clock) = tap_tool(|_| {});
        a.handle(key(c), clock.now());
        assert!(a.screen.question.is_some());
        state(&mut a, false, |o| {
            dump::tapped(o);
            if path == "measured" {
                o["calibration.eddy"]["tap"]["measured"]["recommended_hz"] = json!(500.0);
            } else {
                o["gcode_offset"]["z"] = json!(0.06);
            }
        });
        clock.sleep(Duration::from_secs(1));
        assert_eq!(call(a.handle(key('y'), clock.now())), None, "{path}");
    }
}

/// The measurement runs: its progress, and one key aborts it.
#[test]
fn the_sensitivity_measurement_shows_and_aborts() {
    let (mut a, clock) = tap_tool(|_| {});
    let c = Call::EddySensitivity;
    run(&mut a, &c, dump::tapped);
    a.screen
        .extra
        .op
        .as_mut()
        .unwrap()
        .push("eddy-sensitivity: descent 4 of at most 27");
    let s = screen(&mut a);
    assert!(s.contains("descent 4 of at most 27"), "{s}");
    assert!(s.contains("halts the machine"), "{s}");
    assert_eq!(
        call(a.handle(key('x'), clock.now())),
        Some(Call::MachineAbort)
    );
}
