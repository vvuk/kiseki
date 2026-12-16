// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The fix round of TUI stage 2's review (K-911): the key rules of
//! [`App::key`] (findings 1, 2), picks by name (3), uploads (4, 5, 6),
//! the abort question (7), and the questions' targets, the fetch
//! allow-list and the names sent (note 11's surviving mutations).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::app::{App, Inbox};
use crate::dump::{self, DashFixture};
use crate::input::ToMain;
use crate::panel::PanelId;
use crate::shell::Tab;
use crate::theme::Theme;
use kiseki_api::Call;
use kiseki_cli::console::Input;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Script(Rc<RefCell<VecDeque<ToMain>>>);

impl Inbox for Script {
    fn next(&mut self) -> Option<ToMain> {
        self.0.borrow_mut().pop_front()
    }
}

type Tui = App<TestBackend>;

/// The app on fixture `f` (stage 2's additions, `edit` applied to its
/// objects), on `tab` with panel `id` focused.
fn app_on(
    f: DashFixture,
    tab: Tab,
    id: PanelId,
    edit: impl FnOnce(&mut serde_json::Value),
) -> (Tui, Clock) {
    let clock = kiseki_time::World::new(1);
    let now = clock.now();
    let mut s = dump::dash(f, dump::fixture_dir(), Theme { colour: true }, now).unwrap();
    let m = model(f, edit);
    s.model.doc = Some(m.state_doc(0.0));
    s.objs = Some(m);
    let mut a = App::with(
        Terminal::new(TestBackend::new(140, 42)).unwrap(),
        Box::new(Script::default()),
        s,
        clock.clone(),
    );
    // No upload leaves a test: no TCP address.
    a.port = crate::upload::Port {
        addr: String::new(),
        token: None,
    };
    a.force_up();
    a.screen.tab = tab;
    a.screen.line_focus = false;
    a.screen.board_mut().unwrap().focus_on(id);
    a.poll_input();
    (a, clock)
}

/// Fixture `f`'s objects with stage 2's additions and `edit`.
fn model(f: DashFixture, edit: impl FnOnce(&mut serde_json::Value)) -> kiseki_api::objects::Model {
    dump::capture_edit(dump::fixture_dir(), f.file(), |v| {
        dump::stage2(v, f);
        edit(&mut v["get"]["objects"]);
    })
    .unwrap()
    .model
}

/// The objects now become `m` (as the runner applies them).
fn set(a: &mut Tui, m: kiseki_api::objects::Model) {
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
    a.poll_input();
}

fn k(c: char) -> TermEvent {
    TermEvent::Key(Key::Char(c))
}

fn enter() -> TermEvent {
    TermEvent::Key(Key::Enter)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn sent(r: &Option<Input>) -> Option<&Call> {
    match r {
        Some(Input::Send { call, .. }) => Some(call),
        _ => None,
    }
}

/// Type `s` at `at`, a millisecond apart.
fn typed(a: &mut Tui, s: &str, at: Instant) {
    for (i, c) in s.chars().enumerate() {
        a.handle(k(c), at + ms(i as u64));
    }
}

/// The files of the fixture with these instead.
fn files(names: &[(&str, u64)]) -> impl FnOnce(&mut serde_json::Value) {
    let fs: Vec<serde_json::Value> = names
        .iter()
        .map(|(n, s)| serde_json::json!({"name": n, "size": s}))
        .collect();
    move |o| o["files"]["files"] = serde_json::Value::Array(fs)
}

// --- Rule 2: a new mode never inherits a held key ------------------------

/// A held `u` opens the upload field once and types nothing into it; a
/// `u` typed after another key is text (typing stays fluent).
#[test]
fn a_held_opening_key_types_nothing_into_its_field() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    for i in 0..10 {
        a.handle(k('u'), t + ms(500 * i.min(1) + 33 * i));
    }
    let f = a.screen.field.as_ref().expect("the upload field");
    assert_eq!(f.text, "");
    typed(&mut a, "~/up", t + ms(900));
    assert_eq!(a.screen.field.as_ref().unwrap().text, "~/up");
}

/// A held `d` keeps its question (the repeats are neither an answer nor
/// a withdrawal); `y` after the guard deletes.
#[test]
fn a_held_d_keeps_its_question() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    a.handle(k('d'), t);
    for i in 0..10 {
        a.handle(k('d'), t + ms(500 + 33 * i));
    }
    assert!(a.screen.question.is_some());
    clock.sleep(ms(1_000));
    let r = a.handle(k('y'), clock.now());
    assert!(
        matches!(sent(&r), Some(Call::FilesDelete(p)) if p.name == "-rf --leading-dash.gcode"),
        "{r:?}"
    );
}

// --- Rule 1: Enter's run --------------------------------------------------

/// A held Enter on a macro whose parameters all have defaults opens its
/// form once and does not run it (finding 1).
#[test]
fn a_held_enter_opens_a_form_of_defaults_and_runs_nothing() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    // LOAD_FILAMENT (TEMP, default 220) is the first macro listed.
    let mut got = Vec::new();
    for i in 0..20 {
        let at = if i == 0 { t } else { t + ms(500 + 33 * i) };
        got.push(a.handle(enter(), at));
    }
    assert!(got.iter().all(|r| sent(r).is_none()), "{got:?}");
    assert!(a.screen.field.is_some(), "the form stays open");
    // A new press a second after the last repeat runs it, once.
    let r = a.handle(enter(), t + ms(500 + 33 * 19 + 1_000));
    assert!(
        matches!(sent(&r), Some(Call::GcodeRun(p)) if p.line == "LOAD_FILAMENT"),
        "{r:?}"
    );
}

/// An Enter after an edit is a new press: a form or field typed quickly
/// submits at once.
#[test]
fn enter_after_an_edit_is_a_new_press() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    assert!(sent(&a.handle(enter(), t)).is_none());
    typed(&mut a, "200", t + ms(100));
    let r = a.handle(enter(), t + ms(200));
    assert!(
        matches!(sent(&r), Some(Call::GcodeRun(p)) if p.line == "LOAD_FILAMENT TEMP=200"),
        "{r:?}"
    );
}

/// The Enter that closes the search, held, prints nothing (finding 2); a
/// new press prints the match.
#[test]
fn a_held_enter_closing_the_search_prints_nothing() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    a.handle(k('/'), t);
    typed(&mut a, "cube", t + ms(100));
    let mut got = vec![a.handle(enter(), t + ms(300))];
    for i in 0..20 {
        got.push(a.handle(enter(), t + ms(800 + 33 * i)));
    }
    assert!(got.iter().all(|r| sent(r).is_none()), "{got:?}");
    assert!(a.screen.field.is_none());
    assert!(
        a.screen.flash.as_deref().unwrap().contains("held key"),
        "{:?}",
        a.screen.flash
    );
    let r = a.handle(enter(), t + ms(800 + 33 * 19 + 1_000));
    assert!(
        matches!(sent(&r), Some(Call::JobStart(p)) if p.file == "cube.gcode"),
        "{r:?}"
    );
}

/// A held Enter that submits the upload path does not answer the
/// question it opens (a file of that name is replaced: asks).
#[test]
fn a_held_enter_does_not_answer_the_replace_question() {
    let dir = scratch("replace");
    let local = dir.join("cube.gcode");
    std::fs::write(&local, "G28\n").unwrap();
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    a.handle(k('u'), t);
    typed(&mut a, local.to_str().unwrap(), t + ms(100));
    a.handle(enter(), t + ms(2_000));
    for i in 0..20 {
        a.handle(enter(), t + ms(2_500 + 33 * i));
    }
    let q = a.screen.question.as_ref().expect("the replace question");
    assert!(q.text.starts_with("Replace cube.gcode"), "{}", q.text);
    let _ = std::fs::remove_dir_all(dir);
}

// --- Finding 3: picks by name ----------------------------------------------

/// The picked file goes (another client deleted it): nothing is picked,
/// the panel says so, Enter and `d` do nothing until a new pick.
#[test]
fn a_picked_file_that_goes_leaves_nothing_picked() {
    let (mut a, clock) = app_on(
        DashFixture::Idle,
        Tab::Files,
        PanelId::Files,
        files(&[("a.gcode", 10), ("b.gcode", 20)]),
    );
    let t = clock.now();
    a.handle(TermEvent::Key(Key::Down), t);
    set(&mut a, model(DashFixture::Idle, files(&[("a.gcode", 10)])));
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("b.gcode is not listed any more"), "{all}");
    let r = a.handle(enter(), t + ms(2_000));
    assert!(sent(&r).is_none(), "{r:?}");
    a.handle(k('d'), t + ms(3_000));
    assert!(a.screen.question.is_none());
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("not listed any more"),
        "{:?}",
        a.screen.flash
    );
    // The arrows pick again.
    a.handle(TermEvent::Key(Key::Up), t + ms(4_000));
    let r = a.handle(enter(), t + ms(5_000));
    assert!(
        matches!(sent(&r), Some(Call::JobStart(p)) if p.file == "a.gcode"),
        "{r:?}"
    );
}

/// The pick stays on its file when rows come and go before it, and
/// when nothing was moved yet (the first row is pinned by name).
#[test]
fn the_pick_follows_its_name() {
    let (mut a, clock) = app_on(
        DashFixture::Idle,
        Tab::Files,
        PanelId::Files,
        files(&[("m.gcode", 10), ("z.gcode", 20)]),
    );
    let t = clock.now();
    // Nothing moved: m.gcode is shown picked; a file before it comes.
    set(
        &mut a,
        model(
            DashFixture::Idle,
            files(&[("a.gcode", 1), ("m.gcode", 10), ("z.gcode", 20)]),
        ),
    );
    let r = a.handle(enter(), t);
    assert!(
        matches!(sent(&r), Some(Call::JobStart(p)) if p.file == "m.gcode"),
        "{r:?}"
    );
}

/// Macros, objects and fans keep their pick by name too; when it goes,
/// their action does nothing.
#[test]
fn macros_objects_and_fans_pick_by_name() {
    // Macros: PARK picked, then the list comes without it.
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    for i in 0..4 {
        a.handle(TermEvent::Key(Key::Down), t + ms(i));
    }
    let mut ms_ = dump::fixture_macros();
    ms_.retain(|m| m.name != "PARK");
    a.screen.extra.macros = Some(Ok(ms_));
    a.poll_input();
    let r = a.handle(enter(), t + ms(2_000));
    assert!(sent(&r).is_none() && a.screen.field.is_none(), "{r:?}");
    // Objects: the first picked, then the plate comes without it.
    let (mut a, clock) = app_on(DashFixture::Printing, Tab::Tune, PanelId::Objects, |_| {});
    let t = clock.now();
    let p = a.screen.extra.plate.as_mut().unwrap();
    if let Ok(r) = &mut p.got {
        r.objects.remove(0);
    }
    a.poll_input();
    a.handle(k('x'), t);
    assert!(a.screen.question.is_none());
    // Fans: the second (the hotend's fan) picked, then it goes.
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Tune, PanelId::Fans, |_| {});
    let t = clock.now();
    a.handle(TermEvent::Key(Key::Down), t);
    set(
        &mut a,
        model(DashFixture::Idle, |o| {
            o.as_object_mut().unwrap().remove("fans.hotend-fan");
        }),
    );
    let r = a.handle(TermEvent::Key(Key::Right), t + ms(2_000));
    assert!(sent(&r).is_none(), "{r:?}");
    a.handle(k('e'), t + ms(3_000));
    assert!(a.screen.field.is_none());
}

// --- Note 11: the mutations that survived ----------------------------------

/// `fetch` sends only the reads it lists (mutation 2).
#[test]
fn fetch_refuses_what_is_not_a_listed_read() {
    let (mut a, _) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    a.settle();
    assert!(
        a.fetch(PanelId::Machine, Call::MachineRecover, "x")
            .is_none()
    );
    assert!(
        a.fetch(PanelId::Machine, Call::MachineDisable, "x")
            .is_none()
    );
    assert!(a.pending_methods().is_empty());
    assert!(a.fetch(PanelId::Files, Call::FilesList, "x").is_some());
}

/// The delete question goes when its file changes size, `y` sends
/// nothing (mutation 3).
#[test]
fn the_delete_question_goes_when_its_file_changes() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    a.handle(k('d'), t);
    assert!(a.screen.question.is_some());
    set(
        &mut a,
        model(DashFixture::Idle, |o| {
            o["files"]["files"][3]["size"] = serde_json::json!(999);
        }),
    );
    assert!(a.screen.question.is_none());
    clock.sleep(ms(1_000));
    let r = a.handle(k('y'), clock.now());
    assert!(sent(&r).is_none(), "{r:?}");
}

/// The exclude question goes when the job changes under it, though the
/// object is still listed and live (mutation 4).
#[test]
fn the_exclude_question_goes_when_its_job_changes() {
    let (mut a, clock) = app_on(DashFixture::Printing, Tab::Tune, PanelId::Objects, |_| {});
    let t = clock.now();
    a.handle(k('x'), t);
    assert!(a.screen.question.is_some());
    let m = model(DashFixture::Printing, |o| {
        o["job"]["id"] = serde_json::json!("another-job");
    });
    let p = a.screen.extra.plate.as_mut().unwrap();
    p.key.0 = "another-job".into();
    set(&mut a, m);
    assert!(a.screen.question.is_none());
    clock.sleep(ms(1_000));
    let r = a.handle(k('y'), clock.now());
    assert!(sent(&r).is_none(), "{r:?}");
}

/// A question whose opening key goes off is withdrawn, its target
/// unchanged (mutation 8): recover asked while idle, then a job runs.
#[test]
fn a_question_goes_when_its_key_goes_off() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Machine, PanelId::Machine, |_| {});
    let t = clock.now();
    a.handle(k('r'), t);
    assert!(a.screen.question.is_some());
    set(&mut a, model(DashFixture::Printing, |_| {}));
    assert!(a.screen.question.is_none());
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("question withdrawn"),
        "{:?}",
        a.screen.flash
    );
}

/// Print and delete send the daemon's name byte for byte: blanks around
/// it, a bidi control (mutations 5, 6).
#[test]
fn print_and_delete_send_the_name_as_listed() {
    let odd = " \u{202e}lead and trail.gcode ";
    let (mut a, clock) = app_on(
        DashFixture::Idle,
        Tab::Files,
        PanelId::Files,
        files(&[(odd, 5)]),
    );
    let t = clock.now();
    let r = a.handle(enter(), t);
    assert!(
        matches!(sent(&r), Some(Call::JobStart(p)) if p.file == odd),
        "{r:?}"
    );
    a.settle();
    a.handle(k('d'), t + ms(2_000));
    clock.sleep(ms(1_000));
    let r = a.handle(k('y'), clock.now());
    assert!(
        matches!(sent(&r), Some(Call::FilesDelete(p)) if p.name == odd),
        "{r:?}"
    );
}

// --- Finding 7: the abort question ------------------------------------------

/// Abort names the running command and goes when another one runs, or
/// none.
#[test]
fn the_abort_question_is_bound_to_its_command() {
    let running = |cmd: Option<&str>| {
        let cmd = cmd.map(str::to_string);
        move |o: &mut serde_json::Value| o["daemon"]["queue_running"] = serde_json::json!(cmd)
    };
    for next in [Some("G28"), None] {
        let (mut a, clock) = app_on(
            DashFixture::Idle,
            Tab::Machine,
            PanelId::Machine,
            running(Some("G4 P5000")),
        );
        let t = clock.now();
        a.handle(k('a'), t);
        let q = a.screen.question.as_ref().expect("the abort question");
        assert!(q.text.contains("(G4 P5000)"), "{}", q.text);
        set(&mut a, model(DashFixture::Idle, running(next)));
        assert!(a.screen.question.is_none(), "{next:?}");
        clock.sleep(ms(1_000));
        assert!(sent(&a.handle(k('y'), clock.now())).is_none());
    }
}

// --- Findings 4, 5, 6: uploads ----------------------------------------------

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ks-tui-s2fix-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A FIFO, a directory or a device as the upload path is refused in the
/// field with what it is; nothing starts (finding 5).
#[test]
fn only_a_regular_file_is_uploaded() {
    let d = scratch("kinds");
    let fifo = d.join("fifo.gcode");
    let ok = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let dir = d.join("dir.gcode");
    std::fs::create_dir(&dir).unwrap();
    for (path, what) in [
        (fifo.to_str().unwrap(), "a FIFO"),
        (dir.to_str().unwrap(), "a directory"),
        ("/dev/zero", "a device"),
        ("/nonexistent/x.gcode", "No such file"),
    ] {
        let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
        let t = clock.now();
        a.handle(k('u'), t);
        typed(&mut a, path, t + ms(100));
        a.handle(enter(), t + ms(2_000));
        let f = a.screen.field.as_ref().expect("the field stays");
        assert!(
            f.error.as_deref().unwrap_or("").contains(what),
            "{path}: {:?}",
            f.error
        );
        assert!(a.screen.extra.upload.is_none());
    }
    let _ = std::fs::remove_dir_all(d);
}

/// While halted, an upload path typed then is taken (as on the web page):
/// the field is not marked stale by the halt it was typed in (finding 6).
#[test]
fn an_upload_path_typed_while_halted_is_not_stale() {
    let d = scratch("halted");
    let local = d.join("new.gcode");
    std::fs::write(&local, "G28\n").unwrap();
    let (mut a, clock) = app_on(DashFixture::Halted, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    a.handle(k('u'), t);
    typed(&mut a, local.to_str().unwrap(), t + ms(100));
    for _ in 0..3 {
        a.poll_input();
    }
    assert_eq!(a.screen.field.as_ref().unwrap().stale, None);
    a.handle(enter(), t + ms(2_000));
    // The test's port has no address: refused for that, not the halt.
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("no TCP address"), "{e}");
    assert!(!e.contains("halted"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

/// `x` frees the panel at once, even with the upload's thread stuck; the
/// stuck one's end is said under its own name, never as the new one's
/// (findings 4 and 5).
#[test]
fn a_stopped_upload_is_abandoned_and_said_as_its_own() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    let (old, old_tx, old_p, old_stop) = crate::upload::Upload::stuck("old.gcode", 900);
    *old_p.lock().unwrap() = Some((10, 100));
    a.upload_for_test(old);
    assert!(a.screen.extra.upload.is_some());
    a.handle(k('x'), t);
    assert!(old_stop.load(std::sync::atomic::Ordering::SeqCst));
    assert!(a.screen.extra.upload.is_none());
    assert!(a.pending_methods().is_empty());
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("stopping the upload of old.gcode"),
        "{:?}",
        a.screen.flash
    );
    // A new upload can start.
    let (new, _new_tx, new_p, _) = crate::upload::Upload::stuck("new.gcode", 901);
    *new_p.lock().unwrap() = Some((5, 50));
    a.upload_for_test(new);
    old_tx
        .send(Err(crate::upload::stopped_why(10, 100)))
        .unwrap();
    a.poll_input();
    let log: Vec<String> = a.screen.model.log.iter().map(|e| e.text.clone()).collect();
    assert!(
        log.iter().any(|l| l
            == "upload old.gcode: stopped after 10 of 100 bytes: the daemon keeps nothing of it"),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("new.gcode")), "{log:?}");
    assert_eq!(a.screen.extra.upload.as_ref().unwrap().name, "new.gcode");
    // The new one still waits (the list is read again beside it).
    assert!(a.pending_methods().contains(&"upload"));
}

/// `x` once the whole file was handed to the socket says the daemon may
/// keep it, and the list is read again (finding 4).
#[test]
fn a_stop_after_the_last_byte_says_the_file_may_be_kept() {
    assert_eq!(
        crate::upload::stopped_why(100, 100),
        "stopped after the whole file was sent: the daemon may keep the file (the list is \
         read again)"
    );
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let (u, tx, p, _) = crate::upload::Upload::stuck("big.gcode", 902);
    *p.lock().unwrap() = Some((100, 100));
    a.upload_for_test(u);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("sent big.gcode, awaiting the daemon"), "{all}");
    a.handle(k('x'), clock.now());
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("may keep the file"),
        "{:?}",
        a.screen.flash
    );
    a.settle();
    tx.send(Err(crate::upload::stopped_why(100, 100))).unwrap();
    // The list is asked again when the stopped upload ends.
    let r = a.poll_input();
    assert!(matches!(sent(&r), Some(Call::FilesList)), "{r:?}");
}

// --- The delta review's findings 1, 2 and mutations M1, M2, M4 -----------

/// What `got` ran: the requests sent and the lines submitted.
fn runs(got: &[Option<Input>]) -> Vec<String> {
    got.iter()
        .filter_map(|r| match r {
            Some(Input::Send { call, .. }) => Some(format!("{call:?}")),
            Some(Input::Line(l)) => Some(format!("LINE {l}")),
            _ => None,
        })
        .collect()
}

/// A key's result, its request answered at once (the worst case for
/// the busy rule: it never holds a repeat back).
fn press(a: &mut Tui, e: TermEvent, at: Instant) -> Option<Input> {
    let r = a.handle(e, at);
    if let Some(Input::Send { tag, .. }) = &r {
        a.answer(*tag, Ok(serde_json::Value::Null));
    }
    r
}

/// Enter alternated with `other` at 33 ms (66 ms a pair) for 3 s,
/// starting at `t`: what ran.
fn alternate(a: &mut Tui, other: TermEvent, t: Instant) -> Vec<String> {
    let mut got = Vec::new();
    for i in 0..45u64 {
        got.push(press(a, enter(), t + ms(66 * i)));
        got.push(press(a, other, t + ms(66 * i + 33)));
    }
    runs(&got)
}

/// The Macros panel with PARK (a macro without parameters) picked.
fn on_park() -> (Tui, Clock, Instant) {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    for i in 0..4 {
        a.handle(TermEvent::Key(Key::Down), t + ms(i));
    }
    (a, clock, t + ms(2_000))
}

/// Delta finding 1: Enter alternated with a key that changes nothing,
/// over a form of defaults, submits nothing (the form opens once).
#[test]
fn enter_alternated_with_left_on_a_form_of_defaults_submits_nothing() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let got = alternate(&mut a, TermEvent::Key(Key::Left), clock.now());
    assert!(got.is_empty(), "{got:?}");
    assert!(a.screen.field.is_some(), "the form stays open");
}

/// Delta finding 1: over a bare macro, Enter alternated with Left, a
/// letter that does nothing, Esc or a tab switch runs it once.
#[test]
fn enter_alternated_with_a_harmless_key_runs_a_bare_macro_once() {
    for other in [
        TermEvent::Key(Key::Left),
        k('w'),
        TermEvent::Key(Key::Esc),
        TermEvent::Key(Key::Tab),
    ] {
        let (mut a, _, t) = on_park();
        let got = alternate(&mut a, other, t);
        assert_eq!(got.len(), 1, "{other:?}: {got:?}");
        assert!(got[0].contains("PARK"), "{got:?}");
    }
    // Held across a tab switch (the delta review's dx experiment): the
    // switch does not end the run.
    let (mut a, _, t) = on_park();
    let mut got = vec![press(&mut a, enter(), t)];
    for i in 0..10 {
        got.push(press(&mut a, enter(), t + ms(500 + 33 * i)));
    }
    got.push(press(&mut a, TermEvent::Key(Key::Alt('1')), t + ms(840)));
    got.push(press(&mut a, TermEvent::Key(Key::Alt('3')), t + ms(850)));
    for i in 0..10 {
        got.push(press(&mut a, enter(), t + ms(866 + 33 * i)));
    }
    assert_eq!(runs(&got).len(), 1, "{:?}", runs(&got));
}

/// Delta finding 1: on the Files list, Enter alternated with Left
/// prints once; Enter, Down, Enter within a second prints once and the
/// footer says why.
#[test]
fn enter_alternated_on_the_files_list_prints_once() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let got = alternate(&mut a, TermEvent::Key(Key::Left), clock.now());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("JobStart"), "{got:?}");
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let t = clock.now();
    let first = press(&mut a, enter(), t);
    assert!(matches!(sent(&first), Some(Call::JobStart(_))), "{first:?}");
    press(&mut a, TermEvent::Key(Key::Down), t + ms(300));
    let r = press(&mut a, enter(), t + ms(600));
    assert!(sent(&r).is_none(), "{r:?}");
    assert!(
        a.screen.flash.as_deref().unwrap_or("").contains("held key"),
        "{:?}",
        a.screen.flash
    );
}

/// The positive cases: Enter opens a form, a value typed (a cursor move
/// after it changes nothing), Enter submits at once; two deliberate
/// Enters 1.1 s apart both act.
#[test]
fn an_edit_or_a_second_of_quiet_makes_enter_a_new_press() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    assert!(sent(&press(&mut a, enter(), t)).is_none());
    // A cursor move first, then the edit, then a cursor move.
    press(&mut a, TermEvent::Key(Key::Left), t + ms(30));
    press(&mut a, TermEvent::Key(Key::Backspace), t + ms(60));
    typed(&mut a, "205", t + ms(90));
    press(&mut a, TermEvent::Key(Key::Left), t + ms(120));
    let r = press(&mut a, enter(), t + ms(150));
    assert!(
        matches!(sent(&r), Some(Call::GcodeRun(p)) if p.line == "LOAD_FILAMENT TEMP=205"),
        "{r:?}"
    );
    let (mut a, _, t) = on_park();
    let one = press(&mut a, enter(), t);
    let two = press(&mut a, enter(), t + ms(1_100));
    assert_eq!(runs(&[one, two]).len(), 2);
    // A paste into the form is an edit too.
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Macros, |_| {});
    let t = clock.now();
    press(&mut a, enter(), t);
    press(&mut a, TermEvent::Key(Key::Ctrl('u')), t + ms(30));
    a.paste_for_test("190");
    let r = press(&mut a, enter(), t + ms(90));
    assert!(
        matches!(sent(&r), Some(Call::GcodeRun(p)) if p.line == "LOAD_FILAMENT TEMP=190"),
        "{r:?}"
    );
}

/// Mutation M1 of the delta review: Enter on the Console tab's line
/// acts even when it continues Enter's run (a history recall is not an
/// edit, so only the line's exemption lets it through).
#[test]
fn enter_on_the_console_line_is_exempt_from_the_run() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Dashboard, PanelId::Temps, |_| {});
    let t = clock.now();
    let c = char::from_digit(Tab::Console.key() as u32, 10).unwrap();
    a.handle(TermEvent::Key(Key::Alt(c)), t);
    assert_eq!(a.screen.tab, Tab::Console);
    let t = t + ms(2_000);
    typed(&mut a, "G4 P1", t);
    let one = press(&mut a, enter(), t + ms(100));
    press(&mut a, TermEvent::Key(Key::Up), t + ms(116));
    let two = press(&mut a, enter(), t + ms(133));
    assert_eq!(
        runs(&[one, two]),
        vec!["LINE G4 P1".to_string(), "LINE G4 P1".to_string()]
    );
}

/// Mutation M4 of the delta review: rule 1 holds in a field opened by
/// another key: an Enter within a second of the last, with no edit
/// between, does not submit the field (the held-key note says why).
#[test]
fn a_field_opened_by_another_key_is_under_enters_run() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Dashboard, PanelId::Temps, |_| {});
    let t = clock.now();
    press(&mut a, enter(), t);
    press(&mut a, k('t'), t + ms(100));
    assert!(a.screen.field.is_some(), "the target field");
    let r = press(&mut a, enter(), t + ms(200));
    assert!(sent(&r).is_none(), "{r:?}");
    let f = a.screen.field.as_ref().expect("still open");
    assert_eq!(f.error, None);
    assert!(
        a.screen.flash.as_deref().unwrap_or("").contains("held key"),
        "{:?}",
        a.screen.flash
    );
    // An edit makes the next Enter a press.
    typed(&mut a, "60", t + ms(300));
    let r = press(&mut a, enter(), t + ms(400));
    assert!(sent(&r).is_some(), "{r:?}");
}

/// Mutation M2 of the delta review: a machine field is marked stale at
/// the step into halted, not at every poll while halted: once edited,
/// it stays fresh.
#[test]
fn a_halt_marks_a_field_stale_once() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Dashboard, PanelId::Temps, |_| {});
    let t = clock.now();
    a.handle(k('t'), t);
    typed(&mut a, "250", t + ms(10));
    let h = dump::capture(dump::fixture_dir(), "dash-halted.json").unwrap();
    a.screen.model.doc = Some(h.model.state_doc(h.t_s));
    a.screen.objs = Some(h.model);
    a.poll_input();
    assert!(a.screen.field.as_ref().unwrap().stale.is_some());
    a.handle(TermEvent::Key(Key::Backspace), t + ms(100));
    assert!(a.screen.field.as_ref().unwrap().stale.is_none());
    a.poll_input();
    a.poll_input();
    assert_eq!(a.screen.field.as_ref().unwrap().stale, None);
}

/// Delta finding 2: before its first byte an upload is "connecting" at
/// 0 %, never "sent"; `x` then says nothing was sent. Once connected
/// with nothing written yet, `x` says the same.
#[test]
fn an_upload_before_its_first_byte_is_connecting() {
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    // The thread is still connecting (an address that does not answer).
    let (u, _tx, _p, stop) = crate::upload::Upload::stuck("big.gcode", 903);
    a.upload_for_test(u);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(
        all.contains("connecting to 127.0.0.1:9 for big.gcode"),
        "{all}"
    );
    assert!(all.contains("  0%"), "{all}");
    assert!(
        !all.contains("sent big.gcode") && !all.contains("sending"),
        "{all}"
    );
    a.handle(k('x'), clock.now());
    assert!(stop.load(std::sync::atomic::Ordering::SeqCst));
    let f = a.screen.flash.clone().unwrap();
    assert!(f.contains("stopped before anything was sent"), "{f}");
    assert!(!f.contains("may keep"), "{f}");
    // Connected, nothing written yet (the first tick).
    let (mut a, clock) = app_on(DashFixture::Idle, Tab::Files, PanelId::Files, |_| {});
    let (u, _tx, p, _) = crate::upload::Upload::stuck("big.gcode", 904);
    *p.lock().unwrap() = Some((0, 100));
    a.upload_for_test(u);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("sending big.gcode"), "{all}");
    a.handle(k('x'), clock.now());
    let f = a.screen.flash.clone().unwrap();
    assert!(f.contains("stopped before anything was sent"), "{f}");
}
