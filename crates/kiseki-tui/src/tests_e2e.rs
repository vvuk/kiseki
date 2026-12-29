// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-tui` end to end against an in-process `ks-printer` on the
//! simulated Ender 3, in virtual time: the input thread with a scripted
//! terminal and its stop line over an in-process connection, the main
//! thread's console runner with the app on ratatui's test backend.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::app::{App, AppFront, Inbox};
use crate::input::{EventSource, ToMain};
use crate::shell::{Screen, Tab};
use crate::stop::{StopLine, StopNote};
use crate::theme::Theme;
use kiseki_api::Summary;
use kiseki_cli::client::{Conn, EXIT_OK, Fail, Res, Transport};
use kiseki_cli::console::{self, Front, Input, Kind};
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use kiseki_cli::test_support::Local;
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
    /// The config written for this rig ([`TAP`]: saving reads it again).
    config: Option<PathBuf>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        if let Some(c) = &self.config {
            let _ = std::fs::remove_file(c);
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl Rig {
    fn up(seed: u64) -> Rig {
        Rig::with(seed, "")
    }

    /// The test fixture with `extra` KDL appended to its config.
    fn with(seed: u64, extra: &str) -> Rig {
        // Low: with the hop of Z a `G28` takes about as long as the scripts
        // of keys allow for.
        Rig::from(seed, extra, 1.0)
    }

    /// [`Rig::with`], Z starting at `z`.
    fn from(seed: u64, extra: &str, z: f64) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-tui-e2e-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = root().join("configs/printers/ender3-skr-mini-test-fixture.kdl");
        let path = if extra.is_empty() {
            src
        } else {
            // Next to the original, so its includes resolve.
            let text = std::fs::read_to_string(&src).unwrap();
            // `tap`: the probe gets a `tap` block instead.
            let text = if extra == TAP {
                let at = "    home-trigger-height 2 ";
                assert!(text.contains(at));
                text.replace(at, &format!("    tap\n{at}"))
            } else {
                text + "\n" + extra
            };
            let p = src.with_file_name(format!(
                "tui-e2e-{}-{}.kdl",
                std::process::id(),
                DIRS.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::write(&p, text).unwrap();
            p
        };
        let loaded = PrinterConfig::load(&path, &LoadOptions::default());
        let config = (extra == TAP).then(|| path.clone());
        if !extra.is_empty() && config.is_none() {
            let _ = std::fs::remove_file(&path);
        }
        let mut cfg = kiseki_machine::sim::with_model_calibration(loaded.unwrap());
        // A calibration here never writes beside the example config.
        cfg.saved_data = dir.join("saved-data.kdl");
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, z]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            config,
        };
        let d = r
            .local()
            .wait_state(Duration::from_secs(30), |d| {
                d.summary != Summary::Connecting
            })
            .unwrap();
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        r
    }

    fn local(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn conn(&self) -> Conn {
        Conn::new(Box::new(Local::with_hello(self.local()))).unwrap()
    }

    fn summary(&self) -> Summary {
        self.local().state().unwrap().summary
    }

    /// A stop line over in-process connections, refused while `reachable`
    /// is false.
    fn stop_line(&self, reachable: Arc<AtomicBool>) -> StopLine {
        let h = self.daemon.as_ref().unwrap().handle().clone();
        StopLine::new(
            Box::new(move || {
                if !reachable.load(Ordering::SeqCst) {
                    return Err(Fail::no_daemon("connection refused"));
                }
                Ok(Some(
                    Box::new(Local::with_hello(h.client())) as Box<dyn Transport + Send>
                ))
            }),
            self.clock.now(),
        )
    }
}

fn key(c: KeyCode, m: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(c, m))
}

/// Ctrl-\ as crossterm reports it in raw mode.
fn stop_key() -> Event {
    key(KeyCode::Char('4'), KeyModifiers::CONTROL)
}

/// A line typed at `ms`: its keys and Enter.
fn typed(ms: u64, s: &str) -> Vec<(u64, Event)> {
    s.chars()
        .map(|c| key(KeyCode::Char(c), KeyModifiers::NONE))
        .chain([key(KeyCode::Enter, KeyModifiers::NONE)])
        .map(|e| (ms, e))
        .collect()
}

/// Keys pressed at `ms`, no Enter.
fn keys_at(ms: u64, s: &str) -> Vec<(u64, Event)> {
    s.chars()
        .map(|c| (ms, key(KeyCode::Char(c), KeyModifiers::NONE)))
        .collect()
}

/// A named key at `ms`.
fn at(ms: u64, c: KeyCode) -> (u64, Event) {
    (ms, key(c, KeyModifiers::NONE))
}

/// A console line from the Dashboard: `/`, the line, Enter, then Esc
/// (the line stays open after Enter).
fn colon(ms: u64, s: &str) -> Vec<(u64, Event)> {
    let mut v = keys_at(ms, "/");
    v.extend(typed(ms, s));
    v.push(at(ms, KeyCode::Esc));
    v
}

type Probe = (Duration, Box<dyn FnMut() + Send>);

/// The terminal of the input thread: events at their times, probes run
/// from the thread at theirs.
struct Script {
    clock: Clock,
    t0: Instant,
    v: VecDeque<(Duration, Event)>,
    probes: Vec<Probe>,
}

impl EventSource for Script {
    fn next(&mut self, wait: Duration) -> Option<Event> {
        let now = self.clock.now();
        let mut i = 0;
        while i < self.probes.len() {
            if now >= self.t0 + self.probes[i].0 {
                let (_, mut f) = self.probes.remove(i);
                f();
            } else {
                i += 1;
            }
        }
        if let Some((at, _)) = self.v.front()
            && now >= self.t0 + *at
        {
            return self.v.pop_front().map(|x| x.1);
        }
        self.clock.sleep(wait);
        None
    }
}

type Got = Rc<RefCell<Vec<(Duration, ToMain)>>>;

/// The main thread's inbox, recording what came with its time.
struct Rec {
    rx: std::sync::mpsc::Receiver<ToMain>,
    clock: Clock,
    t0: Instant,
    got: Got,
}

impl Inbox for Rec {
    fn next(&mut self) -> Option<ToMain> {
        let m = self.rx.try_recv().ok()?;
        self.got
            .borrow_mut()
            .push((self.clock.elapsed(self.t0), m.clone()));
        Some(m)
    }
}

type TestApp = App<TestBackend>;

/// The app as the runner's front, taking screens at given times.
struct Shots {
    app: Rc<RefCell<TestApp>>,
    inner: AppFront<TestBackend>,
    clock: Clock,
    t0: Instant,
    at: VecDeque<Duration>,
    shots: Rc<RefCell<Vec<String>>>,
    /// The session is ended here if it has not ended by itself (a
    /// scripted `q` that a field took as text would hang the test run):
    /// the test then fails.
    deadline: Instant,
    capped: Rc<std::cell::Cell<bool>>,
}

/// How long after its last scripted key a session may run, virtual time.
const SESSION_CAP: Duration = Duration::from_secs(60);

impl Front for Shots {
    fn poll(&mut self) -> Option<Input> {
        if self.clock.now() >= self.deadline {
            self.capped.set(true);
            return Some(Input::Terminate);
        }
        let i = self.inner.poll();
        if let Some(at) = self.at.front()
            && self.clock.now() >= self.t0 + *at
        {
            self.at.pop_front();
            let a = self.app.borrow();
            let b = a.terminal().backend().buffer();
            self.shots
                .borrow_mut()
                .push(crate::dump::text(b).join("\n"));
        }
        i
    }
    fn line(&mut self, kind: Kind, text: &str) {
        self.inner.line(kind, text);
    }
    fn event(&mut self, e: &kiseki_api::Event) {
        self.inner.event(e);
    }
    fn busy(&mut self, running: Option<&str>) {
        self.inner.busy(running);
    }
    fn state(&mut self, d: &kiseki_api::StateDoc) {
        self.inner.state(d);
    }
    fn state_failed(&mut self, why: &str) {
        self.inner.state_failed(why);
    }
    fn wants_state(&self) -> bool {
        true
    }
    fn objects(&mut self, m: &kiseki_api::objects::Model, t_s: f64) {
        self.inner.objects(m, t_s);
    }
    fn answer(&mut self, tag: u64, r: Result<serde_json::Value, kiseki_cli::console::AnswerError>) {
        self.inner.answer(tag, r);
    }
}

/// What a session gave.
struct Out {
    res: Res<u8>,
    shots: Vec<String>,
    app: Rc<RefCell<TestApp>>,
    got: Got,
}

fn notes(got: &Got) -> Vec<StopNote> {
    got.borrow()
        .iter()
        .filter_map(|(_, m)| match m {
            ToMain::Stop(n) | ToMain::Chip(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn log_of(app: &Rc<RefCell<TestApp>>) -> String {
    app.borrow()
        .screen
        .model
        .log
        .iter()
        .map(|e| e.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Out {
    fn count(&self, f: impl Fn(&StopNote) -> bool) -> usize {
        notes(&self.got).iter().filter(|n| f(n)).count()
    }
    fn log(&self) -> String {
        log_of(&self.app)
    }
}

struct Session {
    /// Sixel images on (as if detected), written to a buffer.
    gfx: bool,
    size: (u16, u16),
    keys: Vec<(u64, Event)>,
    shots: Vec<u64>,
    probes: Vec<Probe>,
    reachable: Arc<AtomicBool>,
    tab: Tab,
    port: Option<crate::upload::Port>,
    /// The Monitor tab's feed: its connector and where it points.
    feed: Option<(crate::feed::Connector, crate::feed::FeedConfig)>,
    /// The mouse on (`--no-mouse`: off).
    mouse: bool,
}

impl Session {
    fn new(size: (u16, u16), keys: Vec<(u64, Event)>, shots: &[u64]) -> Session {
        Session {
            gfx: false,
            size,
            keys,
            shots: shots.to_vec(),
            probes: Vec::new(),
            reachable: Arc::new(AtomicBool::new(true)),
            tab: Tab::Console,
            port: None,
            feed: None,
            mouse: true,
        }
    }

    /// The same on the Dashboard.
    fn dash(size: (u16, u16), keys: Vec<(u64, Event)>, shots: &[u64]) -> Session {
        Session {
            tab: Tab::Dashboard,
            ..Session::new(size, keys, shots)
        }
    }
}

struct Started {
    app: Rc<RefCell<TestApp>>,
    got: Got,
    t0: Instant,
    shots: Vec<u64>,
    /// The last scripted key's time.
    last_key: Duration,
}

impl Rig {
    /// The app and its input thread, without a session yet.
    fn app(&self, s: Session) -> Started {
        let t0 = self.clock.now();
        let last_key = Duration::from_millis(s.keys.iter().map(|k| k.0).max().unwrap_or(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let got = Rc::new(RefCell::new(Vec::new()));
        let src = Script {
            clock: self.clock.clone(),
            t0,
            v: s.keys
                .into_iter()
                .map(|(ms, e)| (Duration::from_millis(ms), e))
                .collect(),
            probes: s.probes,
        };
        let spot = crate::mouse::ChipSpot::new();
        let core =
            crate::input::InputCore::with_mouse(self.stop_line(s.reachable), s.mouse, spot.clone());
        crate::input::spawn_with(&self.clock, Box::new(src), core, tx).unwrap();
        let inbox = Rec {
            rx,
            clock: self.clock.clone(),
            t0,
            got: got.clone(),
        };
        let screen = Screen::new("", Theme::dark(), s.tab);
        let mut app = App::with(
            Terminal::new(TestBackend::new(s.size.0, s.size.1)).unwrap(),
            Box::new(inbox),
            screen,
            self.clock.clone(),
        );
        // No upload leaves a test unless it gives the port.
        app.port = s.port.clone().unwrap_or(crate::upload::Port {
            addr: String::new(),
            token: None,
        });
        if let Some((c, cfg)) = s.feed {
            app.feed_connector = c;
            app.set_monitor(Some(cfg));
        }
        app.share_chip(spot);
        app.screen.mouse = s.mouse;
        if s.gfx {
            app.gfx.state = crate::gfx::State::On(crate::gfx::Caps {
                proto: crate::gfx::Proto::Sixel,
                cell: (10, 20),
                regs: 256,
                tmux: false,
            });
        }
        let app = Rc::new(RefCell::new(app));
        Started {
            app,
            got,
            t0,
            shots: s.shots,
            last_key,
        }
    }

    /// One session of the console runner with the app as its front.
    fn tui(&self, s: Session) -> Out {
        let st = self.app(s);
        let c = self.conn();
        st.app.borrow_mut().connected(&c.hello);
        let shots = Rc::new(RefCell::new(Vec::new()));
        let capped = Rc::new(std::cell::Cell::new(false));
        let front = Shots {
            app: st.app.clone(),
            inner: AppFront(st.app.clone()),
            clock: self.clock.clone(),
            t0: st.t0,
            at: st
                .shots
                .iter()
                .map(|ms| Duration::from_millis(*ms))
                .collect(),
            shots: shots.clone(),
            deadline: st.t0 + st.last_key + SESSION_CAP,
            capped: capped.clone(),
        };
        let res = console::run_front(c, Box::new(front), true);
        assert!(
            !capped.get(),
            "the session did not end within {SESSION_CAP:?} of its last key (a field open \
             at the scripted `q`?); log:\n{}",
            log_of(&st.app)
        );
        let shots = shots.borrow().clone();
        Out {
            res,
            shots,
            app: st.app,
            got: st.got,
        }
    }
}

// --- The Console tab (today's `ks tui`) inside the shell -----------------

#[test]
fn the_console_tab_shows_the_job_in_progress_and_the_log() {
    let r = Rig::up(11);
    let mut g = String::from("G28\nG1 X20 Y20 F6000\n");
    for i in 0..40 {
        g += &format!("G1 X{} F3000\nG4 S1\n", 20 + i % 2 * 10);
    }
    std::fs::write(r.dir.join("cube.gcode"), g).unwrap();
    let mut keys = typed(0, "enable");
    keys.extend(typed(100, "print cube.gcode"));
    keys.extend(typed(30_000, "quit"));
    let o = r.tui(Session::new((120, 32), keys, &[20_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let s = &o.shots[0];
    // The shell: the printer, the pill with the job's progress, heaters,
    // the STOP chip with its keys, the tabs, the footer.
    let top = s.lines().next().unwrap();
    assert!(
        top.starts_with(" KISEKI  ender3-skr-mini-test-fixture"),
        "{top}"
    );
    assert!(top.contains("● printing "), "{top}");
    assert!(top.contains("hotend "), "{top}");
    assert!(top.ends_with(" STOP ^\\^\\ "), "{top}");
    assert!(s.contains(" 6 Console "), "{s}");
    // The Console tab: job with the file, a bar and percent, thermal.
    assert!(s.contains("file    cube.gcode"), "{s}");
    assert!(s.contains("state   printing"), "{s}");
    assert!(s.contains('░') && s.contains('%'), "{s}");
    // Log: the typed lines echoed, the answer, the stamp column.
    assert!(s.contains("kiseki> print cube.gcode"), "{s}");
    assert!(s.contains("job cube.gcode started"), "{s}");
    let a = o.app.borrow();
    assert!(
        a.screen
            .model
            .log
            .iter()
            .any(|e| e.kind == Kind::Echo && e.text == "enable")
    );
}

#[test]
fn typed_estop_still_halts_and_ctrl_c_aborts_the_running_line() {
    let r = Rig::up(12);
    let mut keys = typed(0, "enable");
    keys.extend(typed(100, "G4 S600"));
    keys.push((5_000, key(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    keys.extend(typed(6_000, "estop"));
    keys.extend(typed(9_000, "quit"));
    let o = r.tui(Session::new((100, 30), keys, &[4_000, 8_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains(" Ctrl-C  abort the line"),
        "{}",
        o.shots[0]
    );
    let s = &o.shots[1];
    assert!(s.contains("abort requested for gcode.run"), "{s}");
    assert!(s.contains("● HALTED "), "{s}");
    assert!(s.contains(" HALTED  emergency stop (api)"), "{s}");
    assert!(s.contains("type `recover` once the cause is fixed"), "{s}");
    assert!(s.contains("emergency stop requested"), "{s}");
    assert_eq!(r.summary(), Summary::Faulted);
    // Typed, not the key: no stop note at all.
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
}

#[test]
fn scrollback_follows_again_on_end_and_the_view_is_compact_when_small() {
    let r = Rig::up(13);
    let mut keys = Vec::new();
    for i in 0..6 {
        keys.extend(typed(i * 100, "status"));
    }
    keys.push((2_000, key(KeyCode::PageUp, KeyModifiers::NONE)));
    keys.push((2_000, key(KeyCode::Up, KeyModifiers::SHIFT)));
    keys.push((3_000, key(KeyCode::End, KeyModifiers::NONE)));
    keys.extend(typed(4_000, "quit"));
    let o = r.tui(Session::new((80, 30), keys, &[1_500, 2_500, 3_500]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(!o.shots[0].contains("rows back"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("rows back · End follows"),
        "{}",
        o.shots[1]
    );
    assert!(!o.shots[2].contains("rows back"), "{}", o.shots[2]);
    // A tiny terminal: the status line with the STOP chip, the log, the
    // input line, the footer.
    let mut keys = typed(0, "status");
    keys.extend(typed(1_000, "quit"));
    let o = r.tui(Session::new((40, 7), keys, &[500]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let rows: Vec<&str> = o.shots[0].lines().collect();
    assert_eq!(rows.len(), 7);
    assert!(rows[0].starts_with(" idle "), "{}", o.shots[0]);
    assert!(rows[0].ends_with(" STOP ^\\^\\ "), "{}", o.shots[0]);
    assert!(rows[5].starts_with("kiseki> "), "{}", o.shots[0]);
}

// --- The emergency stop ---------------------------------------------------

/// Stage 6: with Sixel images on, on the Calibrate tab, two presses halt
/// the machine at the second press as without graphics, and graphics stay
/// on (no image write took long).
#[test]
fn the_stop_halts_with_graphics_on() {
    let r = Rig::up(26);
    let mut keys = typed(0, "enable");
    keys.extend(typed(100, "G4 S600"));
    keys.push((3_000, stop_key()));
    keys.push((3_300, stop_key()));
    keys.extend(typed(8_000, "quit"));
    let mut s = Session::new((140, 42), keys, &[3_350]);
    s.gfx = true;
    s.tab = Tab::Calibrate;
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    let got = o.got.borrow();
    let sent_at = got
        .iter()
        .find(|(_, m)| matches!(m, ToMain::Stop(StopNote::Sent { .. })))
        .unwrap()
        .0;
    assert!(sent_at < Duration::from_millis(3_400), "{sent_at:?}");
    drop(got);
    assert!(o.app.borrow().gfx.caps().is_some());
}

/// Two presses within the window send one `estop` on the stop line and
/// the machine halts, while the session's line runs a long dwell; the key
/// never reaches the main thread.
#[test]
fn two_presses_halt_the_machine_while_a_line_runs() {
    let r = Rig::up(21);
    let mut keys = typed(0, "enable");
    keys.extend(typed(100, "G4 S600"));
    keys.push((3_000, stop_key()));
    keys.push((3_300, stop_key()));
    keys.extend(typed(8_000, "quit"));
    let o = r.tui(Session::new((140, 42), keys, &[3_100, 3_350, 6_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    // Exactly one estop, answered.
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert_eq!(
        o.count(|n| matches!(n, StopNote::Answered(a) if a.halted)),
        1
    );
    // Sent at the second press, not later: the main thread was busy with
    // the dwell all along.
    let got = o.got.borrow();
    let sent_at = got
        .iter()
        .find(|(_, m)| matches!(m, ToMain::Stop(StopNote::Sent { .. })))
        .unwrap()
        .0;
    assert!(sent_at < Duration::from_millis(3_400), "{sent_at:?}");
    // The key itself never reached the main thread.
    assert!(
        !got.iter()
            .any(|(_, m)| matches!(m, ToMain::Term(TermEvent::Key(Key::Ctrl('4' | '\\')), _))),
        "{got:?}"
    );
    drop(got);
    // The armed hint, then the sent note, then halted.
    assert!(
        o.shots[0].contains("press Ctrl-\\ again to stop"),
        "{}",
        o.shots[0]
    );
    let top = o.shots[1].lines().next().unwrap();
    assert!(top.contains("STOP sent"), "{top}");
    assert!(o.shots[2].contains("● HALTED "), "{}", o.shots[2]);
    // The dwell ended (cancelled by the stop), so `quit` ran.
    let log = o.log();
    assert!(log.contains("STOP sent (Ctrl-\\ twice)"), "{log}");
    assert!(log.contains("STOP sent: halted"), "{log}");
    assert!(!o.app.borrow().screen.ed.line().contains('4'));
}

/// Stage 4: on the Monitor tab with its feed stalled (a server that takes
/// the connection and never answers, then one that answers and goes
/// silent), the stop still halts the machine at the second press, and
/// the keys and quit work.
#[test]
fn the_stop_halts_with_the_monitor_feed_stalled() {
    let r = Rig::up(23);
    let seen = Arc::new(crate::tests_feed::Seen::default());
    // Holds every connection open and silent.
    let stall: Arc<dyn Fn(crate::tests_feed::End) + Send + Sync> = Arc::new(|mut e| {
        use std::io::Read as _;
        let mut b = [0u8; 4096];
        while matches!(e.read(&mut b), Ok(n) if n > 0) {}
    });
    let mut keys = colon(0, "enable");
    keys.extend(colon(100, "G4 S600"));
    keys.push((3_000, stop_key()));
    keys.push((3_300, stop_key()));
    keys.push(at(4_000, KeyCode::Char(' ')));
    keys.extend(colon(8_000, "quit"));
    let mut s = Session::new((140, 42), keys, &[3_350, 6_000]);
    s.tab = Tab::Monitor;
    s.feed = Some((
        crate::tests_feed::mem(&r.clock, stall, seen.clone()),
        crate::feed::FeedConfig {
            target: kiseki_cli::monitor_cmd::Target::parse("printer.local:8780").unwrap(),
            credential: Some("tok".into()),
        },
    ));
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    let got = o.got.borrow();
    let sent_at = got
        .iter()
        .find(|(_, m)| matches!(m, ToMain::Stop(StopNote::Sent { .. })))
        .unwrap()
        .0;
    assert!(sent_at < Duration::from_millis(3_400), "{sent_at:?}");
    drop(got);
    assert!(seen.conns.load(Ordering::SeqCst) >= 1);
    // The tab drew the stalled feed and the halt.
    assert!(o.shots[0].contains("STOP sent"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("Connecting to ws://printer.local:8780/monitor/ws"),
        "{}",
        o.shots[1]
    );
    assert!(o.shots[1].contains("● HALTED "), "{}", o.shots[1]);
}

#[test]
fn a_single_press_sends_nothing_another_key_disarms_a_third_press_fires_again() {
    let r = Rig::up(22);
    // A single press, then nothing for 5 s, then one more: nothing sent.
    let mut keys = vec![(500, stop_key()), (6_000, stop_key())];
    keys.extend(typed(9_000, "quit"));
    let o = r.tui(Session::new((100, 30), keys, &[1_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("press Ctrl-\\ again to stop"),
        "{}",
        o.shots[0]
    );
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
    assert_eq!(o.count(|n| matches!(n, StopNote::Armed { .. })), 2);
    assert_eq!(r.summary(), Summary::Idle);
    // Press, another key, press: armed twice, nothing sent; the key goes
    // to the line.
    let mut keys = vec![
        (500, stop_key()),
        (700, key(KeyCode::Char('x'), KeyModifiers::NONE)),
        (900, stop_key()),
        (1_000, key(KeyCode::Backspace, KeyModifiers::NONE)),
    ];
    keys.extend(typed(4_000, "quit"));
    let o = r.tui(Session::new((100, 30), keys, &[800]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("kiseki> x"), "{}", o.shots[0]);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
    assert_eq!(r.summary(), Summary::Idle);
    // Three presses: two estops, each answered.
    let mut keys = vec![(500, stop_key()), (700, stop_key()), (900, stop_key())];
    keys.extend(typed(4_000, "quit"));
    let o = r.tui(Session::new((100, 30), keys, &[]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 2);
    assert_eq!(
        o.count(|n| matches!(n, StopNote::Answered(a) if a.halted)),
        2
    );
    assert_eq!(r.summary(), Summary::Faulted);
}

/// The stop line down: the second press sends nothing, says NOT sent, and
/// nothing goes once the line is back.
#[test]
fn a_stop_while_its_line_is_down_is_never_sent() {
    let r = Rig::up(23);
    let reachable = Arc::new(AtomicBool::new(false));
    let back = reachable.clone();
    let mut keys = vec![(1_000, stop_key()), (1_300, stop_key())];
    keys.extend(typed(8_000, "quit"));
    let mut s = Session::new((120, 32), keys, &[500, 1_500, 4_000]);
    s.reachable = reachable;
    s.probes.push((
        Duration::from_millis(2_000),
        Box::new(move || back.store(true, Ordering::SeqCst)),
    ));
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    // Down from the start: the chip says so.
    let top = o.shots[0].lines().next().unwrap();
    assert!(top.ends_with(" STOP (no link) "), "{top}");
    assert_eq!(
        o.count(|n| matches!(n, StopNote::NotSent { why } if why == "no connection to the daemon")),
        1
    );
    assert!(
        o.shots[1].contains("printer NOT stopped (no connection to the daemon"),
        "{}",
        o.shots[1]
    );
    assert!(
        o.log()
            .contains("printer NOT stopped (no connection to the daemon")
    );
    // Back up (the chip says so), and nothing was sent then or later.
    assert_eq!(o.count(|n| *n == StopNote::LineUp), 1);
    let top = o.shots[2].lines().next().unwrap();
    assert!(top.ends_with(" STOP ^\\^\\ "), "{top}");
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
    assert_eq!(r.summary(), Summary::Idle);
}

/// The main thread blocked (here: in `Conn::new`'s own 10 s wait for a
/// hello that never comes; the TUI's session no longer waits there, see
/// below, but any wait of the main thread stands for it): the stop still
/// goes at once.
#[test]
fn a_blocked_console_runner_does_not_delay_the_stop() {
    let r = Rig::up(24);
    let seen: Arc<Mutex<Option<Summary>>> = Arc::new(Mutex::new(None));
    let seen2 = seen.clone();
    let probe_client = r.local();
    let keys = vec![(200, stop_key()), (400, stop_key())];
    let mut s = Session::new((100, 30), keys, &[]);
    s.probes.push((
        Duration::from_millis(1_000),
        Box::new(move || {
            *seen2.lock().unwrap() = probe_client.state().ok().map(|d| d.summary);
        }),
    ));
    let st = r.app(s);
    // The main thread: a connection whose hello never comes.
    let e = Conn::new(Box::new(Local::new(r.local(), None)))
        .err()
        .unwrap();
    assert!(e.msg.contains("no hello"), "{e:?}");
    assert!(r.clock.elapsed(st.t0) >= Duration::from_secs(10));
    // Meanwhile, 1 s in, the machine was halted already.
    assert_eq!(*seen.lock().unwrap(), Some(Summary::Faulted));
    // The notes waited in the channel for the main thread.
    st.app.borrow_mut().poll_input();
    let n = notes(&st.got);
    assert!(
        n.iter().any(|n| matches!(n, StopNote::Sent { .. })),
        "{n:?}"
    );
    assert!(
        n.iter()
            .any(|n| matches!(n, StopNote::Answered(a) if a.halted)),
        "{n:?}"
    );
}

/// Review finding 6: while the session waits for a hello that never
/// comes, the main thread takes the stop's notes as they come (so they are
/// drawn at once), and `quit` leaves at once.
#[test]
fn the_stop_is_drawn_and_quit_works_while_no_hello_comes() {
    let r = Rig::up(26);
    let mut keys = vec![(200, stop_key()), (400, stop_key())];
    keys.extend(typed(2_000, "quit"));
    let st = r.app(Session::new((100, 30), keys, &[]));
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let mut connect = move || -> Res<Option<Box<dyn Transport>>> {
        Ok(Some(Box::new(Local::new(h.client(), None))))
    };
    let code = crate::session::run(st.app.clone(), &mut connect);
    assert_eq!(code, EXIT_OK);
    let took = r.clock.elapsed(st.t0);
    assert!(took < Duration::from_secs(3), "{took:?}");
    let answered = st
        .got
        .borrow()
        .iter()
        .find(|(_, m)| matches!(m, ToMain::Stop(StopNote::Answered(a)) if a.halted))
        .map(|(t, _)| *t);
    assert!(
        answered.is_some_and(|t| t < Duration::from_millis(1000)),
        "the answer reached the screen at {answered:?}"
    );
    let top = crate::dump::text(st.app.borrow().terminal().backend().buffer())[0].clone();
    assert!(top.contains("STOP sent: halted"), "{top}");
    assert_eq!(r.summary(), Summary::Faulted);
}

/// Review finding 1, the main thread's side: a connect that never ends (a
/// daemon that does not accept) does not block the app: it says so after
/// 10 s, keys and the stop's notes go on, and `q` leaves.
#[test]
fn a_daemon_that_never_accepts_does_not_block_the_tui() {
    let r = Rig::up(27);
    let mut keys = vec![(500, stop_key()), (700, stop_key())];
    keys.push((11_000, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.push((11_100, key(KeyCode::Char('q'), KeyModifiers::NONE)));
    let s = Session::new((100, 30), keys, &[]);
    s.reachable.store(false, Ordering::SeqCst);
    let st = r.app(s);
    let mut connect = || -> Res<Option<Box<dyn Transport>>> { Ok(None) };
    let code = crate::session::run(st.app.clone(), &mut connect);
    assert_eq!(code, EXIT_OK);
    let took = r.clock.elapsed(st.t0);
    assert!(took < Duration::from_secs(12), "{took:?}");
    let log = log_of(&st.app);
    assert!(
        log.contains("the daemon does not accept the connection"),
        "{log}"
    );
    let not_sent = st
        .got
        .borrow()
        .iter()
        .find(|(_, m)| matches!(m, ToMain::Stop(StopNote::NotSent { .. })))
        .map(|(t, _)| *t);
    assert!(
        not_sent.is_some_and(|t| t < Duration::from_millis(1000)),
        "{not_sent:?}"
    );
    assert!(log.contains("printer NOT stopped"), "{log}");
}

/// Review finding 4: a bracketed paste of one line goes into the console
/// line without its control characters (two 0x1C in it are neither a stop
/// nor text) and is not run; a paste of several lines is refused whole.
#[test]
fn a_paste_never_stops_and_never_runs_a_line() {
    let r = Rig::up(28);
    let keys = vec![
        (200, Event::Paste("M104\x1c\x1c S0".into())),
        (300, Event::Paste("G28\nG1 X10\r\nM104 S200\n".into())),
    ];
    let o = r.tui(Session::new(
        (100, 30),
        [keys, typed(600, " ; end"), typed(900, "quit")].concat(),
        &[],
    ));
    assert_eq!(*o.res.as_ref().unwrap(), EXIT_OK);
    let log = o.log();
    assert!(
        log.contains("paste of 3 lines refused, nothing inserted"),
        "{log}"
    );
    assert!(log.contains("M104 S0 ; end"), "{log}");
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
    assert_eq!(o.count(|n| matches!(n, StopNote::Armed { .. })), 0);
    let d = r.local().state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert!(
        d.machine.as_ref().unwrap().homed.iter().all(|h| !h),
        "{d:?}"
    );
}

/// Review finding 3: when the input thread is gone, the app leaves (the
/// caller restores the terminal and says why), instead of running on with
/// no key and no stop.
#[test]
fn the_app_leaves_when_the_input_thread_is_gone() {
    let clock = Clock::real();
    let (tx, rx) = std::sync::mpsc::channel::<ToMain>();
    let screen = Screen::new("p", Theme::plain(), Tab::Console);
    let mut app = App::with(
        Terminal::new(TestBackend::new(100, 30)).unwrap(),
        Box::new(rx),
        screen,
        clock,
    );
    assert_eq!(app.poll_input(), None);
    tx.send(ToMain::Ended("boom".into())).unwrap();
    assert_eq!(app.poll_input(), Some(Input::Terminate));
    assert_eq!(app.input_ended(), Some("boom"));
    // Gone without a word: the closed channel says it.
    drop(tx);
    let (tx, rx) = std::sync::mpsc::channel::<ToMain>();
    drop(tx);
    let screen = Screen::new("p", Theme::plain(), Tab::Console);
    let mut app = App::with(
        Terminal::new(TestBackend::new(100, 30)).unwrap(),
        Box::new(rx),
        screen,
        Clock::real(),
    );
    assert_eq!(app.poll_input(), Some(Input::Terminate));
    assert_eq!(app.input_ended(), Some("it stopped"));
    // Only the main thread's panic puts the terminal back (raw mode stays
    // on, so Ctrl-\ stays a key while the main thread runs).
    assert!(crate::app::restores_on_panic(Some("main")));
    assert!(!crate::app::restores_on_panic(Some(crate::input::THREAD)));
    assert!(!crate::app::restores_on_panic(None));
}

/// Review finding 7 (rv-3): one stop outcome at a time, the newest: a
/// stop sent and answered takes the place of an earlier NOT sent alarm,
/// and a NOT sent one the place of an earlier note.
#[test]
fn the_newest_stop_outcome_wins() {
    struct Q(VecDeque<ToMain>);
    impl Inbox for Q {
        fn next(&mut self) -> Option<ToMain> {
            self.0.pop_front()
        }
    }
    let clock = Clock::real();
    let now = clock.now();
    let halted = kiseki_api::EstopResult {
        halted: true,
        pending: false,
        dropped: 0,
    };
    let q = Q(VecDeque::from(vec![
        ToMain::Stop(StopNote::NotSent {
            why: crate::stop::NO_LINK.into(),
        }),
        ToMain::Stop(StopNote::LineUp),
        ToMain::Stop(StopNote::Sent { at: now }),
        ToMain::Stop(StopNote::Answered(halted)),
    ]));
    let mut screen = Screen::new("p", Theme::plain(), Tab::Console);
    screen.session = crate::shell::Session::Up;
    let mut app = App::with(
        Terminal::new(TestBackend::new(120, 30)).unwrap(),
        Box::new(q),
        screen,
        clock.clone(),
    );
    app.poll_input();
    // The top bar and the banner rows (the log keeps every line).
    let top = crate::dump::text(app.terminal().backend().buffer())[..4].join("\n");
    assert!(top.contains("STOP sent: halted"), "{top}");
    assert!(!top.contains("printer NOT stopped"), "{top}");
    let q = Q(VecDeque::from(vec![
        ToMain::Stop(StopNote::Sent { at: now }),
        ToMain::Stop(StopNote::NoAnswer { lost: false }),
        ToMain::Stop(StopNote::NotSent { why: "x".into() }),
    ]));
    let mut screen = Screen::new("p", Theme::plain(), Tab::Console);
    screen.session = crate::shell::Session::Up;
    let mut app = App::with(
        Terminal::new(TestBackend::new(120, 30)).unwrap(),
        Box::new(q),
        screen,
        clock,
    );
    app.poll_input();
    let top = crate::dump::text(app.terminal().backend().buffer())[..4].join("\n");
    assert!(top.contains("printer NOT stopped (x)"), "{top}");
    assert!(!top.contains("no answer"), "{top}");
}

// --- A lost session --------------------------------------------------------

/// A transport that can be cut (the daemon gone, for this connection).
struct Cut {
    inner: Local,
    cut: Arc<AtomicBool>,
}

impl Transport for Cut {
    fn send(&mut self, call: &kiseki_api::Call) -> Res<u64> {
        if self.cut.load(Ordering::SeqCst) {
            return Err(Fail::no_daemon(
                "the connection to the daemon was lost: broken pipe",
            ));
        }
        self.inner.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<kiseki_api::ServerMessage>> {
        if self.cut.load(Ordering::SeqCst) {
            return Err(Fail::no_daemon(
                "the connection to the daemon was lost: the daemon closed it",
            ));
        }
        self.inner.poll(wait)
    }
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
}

/// No daemon at start, then a session, then the session lost: the TUI
/// stays, says what was not sent, sends none of it later, and reconnects.
#[test]
fn the_tui_stays_up_reconnects_and_sends_nothing_typed_while_down() {
    let r = Rig::up(25);
    let mut keys = typed(300, "G28");
    keys.extend(typed(3_500, "M104 S200"));
    keys.extend(typed(9_000, "quit"));
    let st = r.app(Session::new((100, 30), keys, &[]));
    let cut = Arc::new(AtomicBool::new(false));
    let tries = Rc::new(RefCell::new(0));
    let (c2, t2) = (cut.clone(), tries.clone());
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let mut connect = move || -> Res<Option<Box<dyn Transport>>> {
        *t2.borrow_mut() += 1;
        let n = *t2.borrow();
        if n == 1 {
            return Err(Fail::no_daemon("/run/kiseki.sock: connection refused"));
        }
        // The second session is cut 3 s in; the later ones stay.
        let cut = if n == 2 {
            c2.clone()
        } else {
            Arc::new(AtomicBool::new(false))
        };
        Ok(Some(Box::new(Cut {
            inner: Local::with_hello(h.client()),
            cut,
        })))
    };
    let clock = r.clock.clone();
    let at = st.t0 + Duration::from_secs(3);
    let _cutter = r
        .clock
        .spawn_daemon("cutter", move || {
            clock.sleep_until(at);
            cut.store(true, Ordering::SeqCst);
        })
        .unwrap();
    let code = crate::session::run(st.app.clone(), &mut connect);
    assert_eq!(code, EXIT_OK);
    assert!(*tries.borrow() >= 3, "{}", tries.borrow());
    let log = log_of(&st.app);
    assert!(
        log.contains("no connection: /run/kiseki.sock: connection refused"),
        "{log}"
    );
    assert!(log.contains("not connected: not sent: G28"), "{log}");
    assert!(log.contains("connection lost: "), "{log}");
    assert!(log.contains("not connected: not sent: M104 S200"), "{log}");
    // None of it reached the daemon, then or later.
    let d = r.local().state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert!(
        d.machine.as_ref().unwrap().homed.iter().all(|h| !h),
        "{d:?}"
    );
    assert!(d.heaters.iter().all(|h| h.target == 0.0), "{d:?}");
}

/// Screens of the app taken when its clock passes the times asked (ms
/// from `t0`), from wherever the session's loop runs: the connect and the
/// transport's poll.
struct Snap {
    app: Rc<RefCell<TestApp>>,
    clock: Clock,
    t0: Instant,
    due: VecDeque<u64>,
    shots: Vec<String>,
}

impl Snap {
    fn take(&mut self) {
        let now = self.clock.now();
        while self
            .due
            .front()
            .is_some_and(|ms| now >= self.t0 + Duration::from_millis(*ms))
        {
            self.due.pop_front();
            let Ok(a) = self.app.try_borrow() else {
                return;
            };
            let b = crate::dump::render(&a.screen, 140, 42, now);
            self.shots.push(crate::dump::text(&b).join("\n"));
        }
    }
}

/// A transport whose polls take the due screens.
struct Watched {
    inner: Box<dyn Transport>,
    snap: Rc<RefCell<Snap>>,
}

impl Transport for Watched {
    fn send(&mut self, call: &kiseki_api::Call) -> Res<u64> {
        self.inner.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<kiseki_api::ServerMessage>> {
        self.snap.borrow_mut().take();
        self.inner.poll(wait)
    }
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
}

/// Delta review finding 2 on the in-process daemon: the session is cut
/// while our heater calibration runs, and restored. While down the panel
/// says "connection lost during WHAT: it may still be running on the
/// printer", never ended; after the reconnect the state shows it running,
/// read "running (started here before the connection dropped; …)", and
/// Ctrl-C at once asks ("abort whatever calibration is running? it may be
/// another client's"); `y` aborts it on the daemon and it ends.
#[test]
fn a_session_cut_during_a_calibration_keeps_it_as_maybe_running() {
    let r = Rig::up(77);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.push((30_000, ctrl('c')));
    keys.extend(keys_at(30_700, "y"));
    keys.extend(keys_at(37_000, "q"));
    let st = r.app(on_tab(Tab::Calibrate, (140, 42), keys, &[]));
    let snap = Rc::new(RefCell::new(Snap {
        app: st.app.clone(),
        clock: r.clock.clone(),
        t0: st.t0,
        due: VecDeque::from([23_000, 28_000, 30_400, 35_000]),
        shots: Vec::new(),
    }));
    let cut = Arc::new(AtomicBool::new(false));
    let tries = Rc::new(RefCell::new(0));
    let (c2, t2, s2) = (cut.clone(), tries.clone(), snap.clone());
    let down = Rc::new(RefCell::new(None));
    let d2 = down.clone();
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let mut connect = move || -> Res<Option<Box<dyn Transport>>> {
        *t2.borrow_mut() += 1;
        let n = *t2.borrow();
        // The first session is cut 20 s in; the next stays.
        let cut = if n == 1 {
            c2.clone()
        } else {
            if d2.borrow().is_none() {
                let a = s2.borrow().app.clone();
                let b = crate::dump::render(&a.borrow().screen, 140, 42, s2.borrow().clock.now());
                *d2.borrow_mut() = Some(crate::dump::text(&b).join("\n"));
            }
            Arc::new(AtomicBool::new(false))
        };
        Ok(Some(Box::new(Watched {
            inner: Box::new(Cut {
                inner: Local::with_hello(h.client()),
                cut,
            }),
            snap: s2.clone(),
        })))
    };
    let clock = r.clock.clone();
    let at = st.t0 + Duration::from_secs(20);
    let _cutter = r
        .clock
        .spawn_daemon("cutter", move || {
            clock.sleep_until(at);
            cut.store(true, Ordering::SeqCst);
        })
        .unwrap();
    let code = crate::session::run(st.app.clone(), &mut connect);
    assert_eq!(code, EXIT_OK);
    assert!(*tries.borrow() >= 2, "{}", tries.borrow());
    let shots = snap.borrow().shots.clone();
    assert_eq!(shots.len(), 4, "{shots:#?}");
    assert!(
        shots[0].contains("▶ calibrate hotend at 200 °C · running"),
        "{}",
        shots[0]
    );
    // Down: may still be running, not ended.
    let down = down.borrow().clone().expect("a reconnect");
    assert!(
        down.contains("▶ calibrate hotend at 200 °C · connection lost"),
        "{down}"
    );
    assert!(
        down.contains("connection lost during calibrate hotend at 200 °C: it may still"),
        "{down}"
    );
    assert!(!down.contains("■ calibrate"), "{down}");
    // Up again: the state shows it running, started here.
    assert!(
        shots[1].contains("▶ calibrate hotend at 200 °C · running (started here before the c"),
        "{}",
        shots[1]
    );
    assert!(
        !shots[1].contains("started by another client"),
        "{}",
        shots[1]
    );
    assert!(
        shots[1].contains("(may be another client's)"),
        "{}",
        shots[1]
    );
    // Ctrl-C asks.
    assert!(
        shots[2].contains("Abort whatever calibration is running? It may be another client's"),
        "{}",
        shots[2]
    );
    // `y` aborted it: ended, the heater off.
    assert!(
        shots[3].contains("■ calibrate hotend at 200 °C · ended (started here before the con"),
        "{}",
        shots[3]
    );
    let log = log_of(&st.app);
    assert_eq!(log.matches("→ abort:").count(), 1, "{log}");
    let op = st.app.borrow().screen.extra.op.clone().unwrap();
    assert!(!op.running(), "{op:?}");
    let d = r.local().state().unwrap();
    assert_eq!(d.summary, Summary::Idle);
    assert!(d.queue.running.is_none(), "{:?}", d.queue);
    let hot = d.heaters.iter().find(|h| h.name == "hotend").unwrap();
    assert_eq!((hot.target, hot.duty), (0.0, 0.0), "{hot:?}");
    assert_ne!(hot.control.as_deref(), Some("calibration"), "{hot:?}");
}

// --- Fixtures for the screens ---------------------------------------------

/// The state documents the screens example and the snapshot tests draw,
/// captured from the simulator; `KISEKI_UPDATE_FIXTURES=1` captures them
/// again. Without it, they must parse (a schema change fails here first).
#[test]
fn fixtures_parse_and_can_be_captured_again() {
    let dir = crate::dump::fixture_dir();
    if std::env::var_os("KISEKI_UPDATE_FIXTURES").is_some() {
        let r = Rig::up(31);
        // Paths of this checkout (the config's, in its warnings) are
        // written repo-relative: no home directory or user name goes into
        // the fixtures, and a capture elsewhere gives the same text.
        let repo = format!("{}/", root().display());
        let save = |name: &str, d: &kiseki_api::StateDoc| {
            let text = serde_json::to_string_pretty(d).unwrap().replace(&repo, "");
            std::fs::write(dir.join(name), text + "\n").unwrap();
        };
        r.clock.sleep(Duration::from_secs(5));
        let mut c = r.conn();
        let mut out = Vec::new();
        let mut run = |w: &[&str]| {
            kiseki_cli::client::command(&mut c, w, &mut out, false).unwrap();
        };
        run(&["enable"]);
        save("idle.json", &r.local().state().unwrap());
        let mut g = String::from("G28\nG1 X20 Y20 F6000\n");
        for i in 0..40 {
            g += &format!("G1 X{} F3000\nG4 S1\n", 20 + i % 2 * 10);
        }
        std::fs::write(r.dir.join("cube.gcode"), g).unwrap();
        run(&["heater", "set", "hotend", "60"]);
        run(&["heater", "set", "bed", "40"]);
        run(&["print", "cube.gcode", "--no-wait"]);
        r.clock.sleep(Duration::from_secs(45));
        save("printing.json", &r.local().state().unwrap());
        run(&["estop"]);
        r.clock.sleep(Duration::from_secs(1));
        save("halted.json", &r.local().state().unwrap());
    }
    for name in ["idle.json", "printing.json", "halted.json"] {
        crate::dump::fixture_doc(dir, name).unwrap();
        // Review finding 9: no path of the machine they were captured on.
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        let home = std::env::var("HOME").unwrap_or_default();
        for bad in [root().display().to_string(), "/home/".into(), home] {
            assert!(
                bad.len() < 2 || !text.contains(&bad),
                "{name} holds {bad:?}"
            );
        }
    }
    let now = kiseki_time::World::new(1).now();
    for f in crate::dump::Fixture::ALL {
        crate::dump::fixture(f, dir, Theme::dark(), now).unwrap();
    }
}

/// The Dashboard's fixtures (objects and the heaters seen before),
/// captured from the simulator; `KISEKI_UPDATE_DASH_FIXTURES=1` captures
/// them again. Without it, they must parse into a model.
#[test]
fn dash_fixtures_parse_and_can_be_captured_again() {
    let dir = crate::dump::fixture_dir();
    if std::env::var_os("KISEKI_UPDATE_DASH_FIXTURES").is_some() {
        let r = Rig::up(33);
        let repo = format!("{}/", root().display());
        let mut c = r.conn();
        let mut hist: Vec<(f64, String, Option<f64>, f64)> = Vec::new();
        let sample = |hist: &mut Vec<(f64, String, Option<f64>, f64)>, secs: u64| {
            for _ in 0..secs {
                r.clock.sleep(Duration::from_secs(1));
                let d = r.local().state().unwrap();
                for h in &d.heaters {
                    hist.push((d.t_s, h.name.clone(), h.temp, h.target));
                }
            }
        };
        let save = |c: &mut Conn, name: &str, hist: &[(f64, String, Option<f64>, f64)]| {
            let list: kiseki_api::objects::ObjectsListResult =
                c.call(&kiseki_api::Call::ObjectsList, |_| {}).unwrap();
            let get: kiseki_api::objects::ObjectsGetResult = c
                .call(
                    &kiseki_api::Call::ObjectsGet(kiseki_api::objects::ObjectsGetParams {
                        select: kiseki_cli::client::every_object(),
                    }),
                    |_| {},
                )
                .unwrap();
            let t_s = r.local().state().unwrap().t_s;
            let ages: Vec<(f64, &String, Option<f64>, f64)> = hist
                .iter()
                .filter(|h| t_s - h.0 <= 1800.0)
                .map(|(t, n, v, g)| ((t_s - t).max(0.0), n, *v, *g))
                .collect();
            let v = serde_json::json!({ "t_s": t_s, "list": list, "get": get, "hist": ages });
            let text = serde_json::to_string_pretty(&v).unwrap().replace(&repo, "");
            std::fs::write(dir.join(name), text + "\n").unwrap();
        };
        let mut out = Vec::new();
        let mut run = |c: &mut Conn, w: &[&str]| {
            kiseki_cli::client::command(c, w, &mut out, false).unwrap();
        };
        run(&mut c, &["enable"]);
        run(&mut c, &["heater", "set", "hotend", "60"]);
        run(&mut c, &["heater", "set", "bed", "40"]);
        sample(&mut hist, 120);
        save(&mut c, "dash-idle.json", &hist);
        let mut g = String::from("G28\nG1 X20 Y20 F6000\n");
        for i in 0..80 {
            g += &format!(
                "G1 X{} Y{} F3000\nG4 S1\n",
                20 + i % 2 * 60,
                20 + i % 3 * 30
            );
        }
        std::fs::write(r.dir.join("cube.gcode"), g).unwrap();
        run(&mut c, &["print", "cube.gcode", "--no-wait"]);
        sample(&mut hist, 60);
        save(&mut c, "dash-printing.json", &hist);
        run(&mut c, &["pause"]);
        sample(&mut hist, 5);
        save(&mut c, "dash-paused.json", &hist);
        run(&mut c, &["estop"]);
        sample(&mut hist, 2);
        save(&mut c, "dash-halted.json", &hist);
    }
    let now = kiseki_time::World::new(1).now();
    for f in crate::dump::DashFixture::ALL {
        let s = crate::dump::dash(f, dir, Theme::dark(), now).unwrap();
        assert!(s.objs.is_some());
        let text = std::fs::read_to_string(dir.join(f.file())).unwrap();
        let home = std::env::var("HOME").unwrap_or_default();
        for bad in [root().display().to_string(), "/home/".into(), home] {
            assert!(
                bad.len() < 2 || !text.contains(&bad),
                "{} holds {bad:?}",
                f.file()
            );
        }
    }
}

/// A hello with another instance than the last one says the daemon
/// restarted; the same instance (a reconnect to the same daemon) does not.
#[test]
fn a_new_daemon_instance_is_logged_as_a_restart() {
    let r = Rig::up(32);
    let st = r.app(Session::new((100, 30), Vec::new(), &[]));
    let c = r.conn();
    let mut h = c.hello.clone();
    st.app.borrow_mut().connected(&h);
    st.app.borrow_mut().connected(&h);
    assert!(
        !log_of(&st.app).contains("the daemon restarted"),
        "{}",
        log_of(&st.app)
    );
    h.instance = format!("{}x", h.instance);
    st.app.borrow_mut().connected(&h);
    assert!(
        log_of(&st.app).contains("the daemon restarted"),
        "{}",
        log_of(&st.app)
    );
}

// --- The daemon's objects stop parsing ------------------------------------

/// A transport whose object deltas, once `bad` is set, carry a value of the
/// wrong type for every number they change (an object this client cannot
/// parse: a daemon of another build, or a bug).
struct Garble {
    inner: Local,
    bad: Arc<AtomicBool>,
    garbled: Arc<AtomicU32>,
}

impl Transport for Garble {
    fn send(&mut self, call: &kiseki_api::Call) -> Res<u64> {
        self.inner.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<kiseki_api::ServerMessage>> {
        use kiseki_api::{Notification, ServerMessage};
        let mut m = self.inner.poll(wait)?;
        if self.bad.load(Ordering::SeqCst)
            && let Some(ServerMessage::Notification(Notification::Objects(d))) = &mut m
        {
            for v in d.changed.values_mut() {
                if let Some(o) = v.as_object_mut() {
                    for f in o.values_mut().filter(|f| f.is_number()) {
                        *f = serde_json::Value::String("?".into());
                        self.garbled.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }
        Ok(m)
    }
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
}

/// Delta review finding 4: when the daemon's objects stop parsing in a
/// session, the last good state stays drawn but marked stale ("last
/// known, the state does not parse"), the pill no longer shows it as
/// live, and the error is logged once.
#[test]
fn a_state_that_stops_parsing_is_marked_stale() {
    let r = Rig::up(33);
    let st = r.app(Session::new((120, 32), typed(8_000, "quit"), &[]));
    let bad = Arc::new(AtomicBool::new(false));
    let garbled = Arc::new(AtomicU32::new(0));
    let (b2, g2) = (bad.clone(), garbled.clone());
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let mut connect = move || -> Res<Option<Box<dyn Transport>>> {
        Ok(Some(Box::new(Garble {
            inner: Local::with_hello(h.client()),
            bad: b2.clone(),
            garbled: g2.clone(),
        })))
    };
    let app = st.app.clone();
    let clock = r.clock.clone();
    let at = st.t0 + Duration::from_secs(3);
    let _garbler = r
        .clock
        .spawn_daemon("garbler", move || {
            clock.sleep_until(at);
            bad.store(true, Ordering::SeqCst);
        })
        .unwrap();
    let code = crate::session::run(app.clone(), &mut connect);
    assert_eq!(code, EXIT_OK);
    assert!(garbled.load(Ordering::SeqCst) > 0, "no delta was garbled");
    let a = st.app.borrow();
    assert!(a.screen.stale());
    assert_eq!(a.screen.stale_why(), Some(crate::shell::STATE_BAD));
    let (pill, _, _) = crate::shell::pill(&a.screen);
    assert_eq!(pill, "state unreadable");
    let b = crate::dump::render(&a.screen, 140, 42, a.clock().now());
    let all = crate::dump::text(&b).join("\n");
    assert!(
        all.contains("last known, the state does not parse"),
        "{all}"
    );
    assert!(!crate::dump::text(&b)[0].contains("idle"), "{all}");
    drop(a);
    let log = log_of(&st.app);
    assert_eq!(log.matches("objects: ").count(), 1, "{log}");
    assert!(log.contains("did not parse"), "{log}");
}

// --- How the stop's notes are logged (delta review) -----------------------

/// Delta review findings 1, 3 and note 6: a stop whose connection the
/// daemon lost says it will not act later (one still waiting says it may);
/// a reason the stop line never came up for is logged; repeats of the
/// same "not sent" reason count on one line.
#[test]
fn stop_notes_are_logged_as_they_mean() {
    struct Q(VecDeque<ToMain>);
    impl Inbox for Q {
        fn next(&mut self) -> Option<ToMain> {
            self.0.pop_front()
        }
    }
    let clock = Clock::real();
    let cap = "the daemon has not answered the 4 stops already sent";
    let mut v = vec![
        ToMain::Stop(StopNote::LineDown(
            "the daemon speaks API version 9, this client 1".into(),
        )),
        ToMain::Stop(StopNote::NoAnswer { lost: false }),
        ToMain::Stop(StopNote::NoAnswer { lost: true }),
    ];
    for _ in 0..10 {
        v.push(ToMain::Stop(StopNote::NotSent { why: cap.into() }));
    }
    v.push(ToMain::Stop(StopNote::NotSent { why: "x".into() }));
    v.push(ToMain::Stop(StopNote::NotSent { why: cap.into() }));
    let mut screen = Screen::new("p", Theme::plain(), Tab::Console);
    screen.session = crate::shell::Session::Up;
    let app = Rc::new(RefCell::new(App::with(
        Terminal::new(TestBackend::new(120, 30)).unwrap(),
        Box::new(Q(VecDeque::from(v))),
        screen,
        clock,
    )));
    for _ in 0..20 {
        app.borrow_mut().poll_input();
    }
    let log = log_of(&app);
    assert!(
        log.contains("stop line down: the daemon speaks API version 9, this client 1"),
        "{log}"
    );
    let waits = "STOP sent, no answer in 2 s: it waits in the daemon's socket and acts if \
                 the daemon reads it later";
    assert_eq!(log.matches(waits).count(), 1, "{log}");
    assert!(
        log.contains(
            "STOP sent, not answered, and the connection to the daemon is gone: it will not \
             act later"
        ),
        "{log}"
    );
    let lines: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("printer NOT stopped"))
        .collect();
    assert_eq!(
        lines.len(),
        3,
        "ten repeats on one line, another reason, the first again: {log}"
    );
    assert!(lines[0].ends_with(&format!("({cap}) (x 10)")), "{log}");
    assert!(lines[2].ends_with(&format!("({cap})")), "{log}");
}

/// Delta review finding 3: panics of other threads while the terminal is
/// the TUI's are kept for the exit, the first few only, then counted.
#[test]
fn late_panic_reports_are_capped() {
    crate::app::panic_hook();
    for _ in 0..10 {
        let h = Clock::real()
            .spawn("helper", || -> () { panic!("boom") })
            .unwrap();
        assert!(h.join().is_err());
    }
    let v = crate::app::late_panics();
    assert_eq!(v.len(), crate::app::LATE_KEPT + 1, "{v:?}");
    assert!(
        v[0].contains("thread `helper` panicked") && v[0].contains("boom"),
        "{v:?}"
    );
    assert_eq!(
        v[crate::app::LATE_KEPT],
        "... and 6 more panic reports like these"
    );
    assert!(crate::app::late_panics().is_empty());
}

// --- The Dashboard (stage 1) on the in-process daemon -------------------

/// A slow test print: two minutes of dwells.
fn slow_print(r: &Rig) {
    let mut g = String::from("G28\nG1 X20 Y20 F6000\n");
    for i in 0..120 {
        g += &format!("G1 X{} F3000\nG4 S1\n", 20 + i % 2 * 10);
    }
    std::fs::write(r.dir.join("cube.gcode"), g).unwrap();
}

/// Pause and resume from the Job panel; cancel through its question,
/// where a second `c` does not confirm and only `y` (after its guard)
/// does.
#[test]
fn the_job_panel_pauses_resumes_and_cancels_with_the_question() {
    let r = Rig::up(41);
    slow_print(&r);
    let mut keys = colon(0, "enable");
    keys.extend(colon(200, "print cube.gcode --no-wait"));
    // Pausing waits for the homing at the file's start (about 12 s).
    keys.extend(keys_at(3_000, "p"));
    keys.extend(keys_at(20_000, "r"));
    keys.extend(keys_at(25_000, "c"));
    keys.extend(keys_at(25_700, "c"));
    keys.extend(keys_at(26_500, "y"));
    keys.extend(keys_at(35_000, "q"));
    let o = r.tui(Session::dash(
        (140, 42),
        keys,
        &[2_500, 18_000, 23_000, 25_300, 26_000, 31_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("cube.gcode") && o.shots[0].contains("running"),
        "{}",
        o.shots[0]
    );
    assert!(o.shots[1].contains("paused"), "{}", o.shots[1]);
    assert!(o.shots[2].contains("running"), "{}", o.shots[2]);
    // The question, on the Job panel's last rows, and the footer.
    assert!(o.shots[3].contains("Cancel cube.gcode?"), "{}", o.shots[3]);
    let foot = o.shots[3].lines().last().unwrap().to_string();
    assert!(
        foot.contains(" y ") && foot.contains("any other key"),
        "{foot}"
    );
    // A second `c` was not a yes: still asking, still running.
    assert!(o.shots[4].contains("Cancel cube.gcode?"), "{}", o.shots[4]);
    assert!(o.shots[4].contains("● printing"), "{}", o.shots[4]);
    assert!(!o.shots[5].contains("● printing"), "{}", o.shots[5]);
    let log = o.log();
    assert!(log.contains("pause the job: done"), "{log}");
    assert!(log.contains("resume the job: done"), "{log}");
    assert!(log.contains("cancel cube.gcode: done"), "{log}");
    let d = r.local().state().unwrap();
    assert!(d.job.is_none(), "{:?}", d.job);
    assert_eq!(d.last_job.unwrap().status.state, "cancelled");
}

/// Home, then jog X while idle from the Toolhead panel; set a target
/// through the field (a bad number first, refused and not sent); speed up
/// from Live tune.
#[test]
fn jog_target_and_speed_from_the_dashboard() {
    let r = Rig::up(42);
    let mut keys = colon(0, "enable");
    keys.push(at(500, KeyCode::Tab));
    keys.extend(keys_at(600, "h"));
    // Homing takes about 12 s.
    keys.push(at(20_000, KeyCode::Right));
    keys.push(at(21_000, KeyCode::Right));
    // To Temperatures: a bad target, then 50.
    keys.push(at(23_000, KeyCode::Tab));
    keys.extend(keys_at(23_100, "t"));
    keys.extend(typed(23_200, "5O"));
    keys.push((23_300, key(KeyCode::Char('u'), KeyModifiers::CONTROL)));
    keys.extend(typed(23_400, "50"));
    // Past Console to Live tune, the speed row, +5 %.
    keys.push(at(24_000, KeyCode::Tab));
    keys.push(at(24_000, KeyCode::Tab));
    keys.push(at(24_000, KeyCode::Down));
    keys.push(at(24_100, KeyCode::Right));
    keys.extend(keys_at(27_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[19_000, 23_250, 26_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("● homed"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("refused, nothing sent"),
        "{}",
        o.shots[1]
    );
    let log = o.log();
    assert!(log.contains("home all axes: done"), "{log}");
    assert!(log.contains("jog X +1 mm: done"), "{log}");
    assert!(log.contains("speed 105 %: done"), "{log}");
    assert!(log.contains("hotend target 50 °C: done"), "{log}");
    assert!(!log.contains("5O"), "{log}");
    let d = r.local().state().unwrap();
    let m = d.machine.unwrap();
    assert!(m.homed.iter().all(|h| *h));
    let t = d
        .heaters
        .iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .target;
    assert_eq!(t, 50.0);
    // Two jogs of +1 mm from where homing left X.
    assert_eq!(log.matches("jog X +1 mm: done").count(), 2, "{log}");
}

/// A held arrow on the in-process daemon (review finding 1 of K-910):
/// the press and 30 repeats 33 ms apart after a 500 ms delay, step 10
/// mm. The first jog is in flight during the repeats (one request per
/// method) and a held key acts at most twice, so at most two jogs are
/// sent and nothing moves the printer after the key is let go.
#[test]
fn a_held_jog_key_leaves_no_moves_queued() {
    let r = Rig::up(43);
    let mut keys = colon(0, "enable");
    keys.push(at(500, KeyCode::Tab));
    keys.extend(keys_at(600, "h"));
    // Homing takes about 12 s; the step to 10 mm.
    keys.extend(keys_at(19_000, "]"));
    keys.push(at(20_000, KeyCode::Left));
    for i in 0..30 {
        keys.push(at(20_500 + 33 * i, KeyCode::Left));
    }
    // Let go at 21.5 s; the shot at 25 s and the state at the end.
    keys.extend(keys_at(30_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[19_500, 25_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    let sent = log.matches("→ jog X -10 mm").count();
    assert!((1..=2).contains(&sent), "{sent} jogs sent:\n{log}");
    assert_eq!(log.matches("jog X -10 mm: done").count(), sent, "{log}");
    // Where homing left X, then at most two steps of 10 mm.
    let x0: f64 = o.shots[0]
        .lines()
        .find_map(|l| l.split("│ X ").nth(1))
        .and_then(|t| t.split_whitespace().next())
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("{}", o.shots[0]));
    let d = r.local().state().unwrap();
    let x = d.machine.unwrap().position[0].unwrap();
    assert!(
        (x0 - x - 10.0 * sent as f64).abs() < 0.01,
        "X {x0} -> {x} with {sent} jogs"
    );
}

/// The stop through every new input mode: a double Ctrl-\ halts with a
/// question open (and withdraws it), a number field open, the `/` line
/// open, and a panel zoomed.
fn stop_in_mode(seed: u64, mode: &[(u64, Event)], printing: bool) -> Out {
    let r = Rig::up(seed);
    let mut keys = colon(0, "enable");
    if printing {
        slow_print(&r);
        keys.extend(colon(100, "print cube.gcode --no-wait"));
    }
    keys.extend(mode.iter().cloned());
    keys.push((5_000, stop_key()));
    keys.push((5_200, stop_key()));
    keys.push((9_000, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.push((9_100, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.extend(keys_at(9_200, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[4_900, 7_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(o.shots[1].contains("● HALTED "), "{}", o.shots[1]);
    let got = o.got.borrow();
    assert!(
        !got.iter()
            .any(|(_, m)| matches!(m, ToMain::Term(TermEvent::Key(Key::Ctrl('4' | '\\')), _))),
        "{got:?}"
    );
    drop(got);
    o
}

#[test]
fn a_double_stop_halts_with_a_question_open() {
    let o = stop_in_mode(43, &keys_at(4_000, "c"), true);
    assert!(o.shots[0].contains("Cancel cube.gcode?"), "{}", o.shots[0]);
    assert!(o.app.borrow().screen.question.is_none());
    assert!(!o.shots[1].contains("Cancel cube.gcode?"), "{}", o.shots[1]);
}

#[test]
fn a_double_stop_halts_with_a_number_field_open() {
    let mut mode = vec![at(3_000, KeyCode::Tab), at(3_000, KeyCode::Tab)];
    mode.extend(keys_at(3_100, "t2"));
    let o = stop_in_mode(44, &mode, false);
    assert!(
        o.shots[0].contains("hotend target (0 to 260 °C): 2"),
        "{}",
        o.shots[0]
    );
    // The field kept its text: the stop keys never reached it.
    let a = o.app.borrow();
    assert!(a.screen.field.is_none() || a.screen.field.as_ref().unwrap().text == "2");
}

#[test]
fn a_double_stop_halts_with_the_colon_line_open() {
    let mut mode = keys_at(3_000, "/");
    mode.extend(keys_at(3_000, "stat"));
    let o = stop_in_mode(45, &mode, false);
    assert!(o.shots[0].contains("kiseki> stat"), "{}", o.shots[0]);
    assert!(!o.app.borrow().screen.ed.line().contains('4'));
}

#[test]
fn a_double_stop_halts_with_a_panel_zoomed() {
    let o = stop_in_mode(46, &keys_at(3_000, "z"), true);
    assert!(
        o.shots[0].contains("╭ Job ") && !o.shots[0].contains("╭ Live tune"),
        "{}",
        o.shots[0]
    );
}

// --- Stage 2: the Tune, Files and Machine tabs on the in-process daemon --

/// The same session on tab `tab`.
fn on_tab(tab: Tab, size: (u16, u16), keys: Vec<(u64, Event)>, shots: &[u64]) -> Session {
    Session {
        tab,
        ..Session::new(size, keys, shots)
    }
}

/// A short print: home, a few moves.
fn short_print(r: &Rig, name: &str) {
    let g = "G28\nG1 X20 Y20 F6000\nG1 X40 F6000\nG1 X20 F6000\n";
    std::fs::write(r.dir.join(name), g).unwrap();
}

/// Print a file from the Files tab with a held Enter (one job.start
/// sent), then delete another file through its question: a second `d`
/// does not confirm, `y` after its guard does.
#[test]
fn files_print_and_delete_with_the_question() {
    let r = Rig::up(51);
    short_print(&r, "a.gcode");
    short_print(&r, "b.gcode");
    let mut keys = colon(0, "enable");
    // A held Enter on a.gcode (the first by name): the press and 20
    // repeats 33 ms apart after 500 ms.
    keys.push(at(1_000, KeyCode::Enter));
    for i in 0..20 {
        keys.push(at(1_500 + 33 * i, KeyCode::Enter));
    }
    // To b.gcode; delete asks; `d` again is not a yes; `y` is.
    keys.push(at(30_000, KeyCode::Down));
    keys.extend(keys_at(30_100, "d"));
    keys.extend(keys_at(30_800, "d"));
    keys.extend(keys_at(31_500, "y"));
    keys.extend(keys_at(34_000, "q"));
    let o = r.tui(on_tab(
        Tab::Files,
        (140, 42),
        keys,
        &[800, 3_000, 30_500, 31_200, 33_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("a.gcode") && o.shots[0].contains("b.gcode"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("a.gcode") && o.shots[1].contains("running"),
        "{}",
        o.shots[1]
    );
    assert!(o.shots[2].contains("Delete b.gcode"), "{}", o.shots[2]);
    // The second `d` kept the question and deleted nothing.
    assert!(o.shots[3].contains("Delete b.gcode"), "{}", o.shots[3]);
    // Deleted: its row went, and with it the pick (nothing else is
    // picked in its place).
    assert!(
        o.shots[4].contains("b.gcode is not listed any more"),
        "{}",
        o.shots[4]
    );
    assert_eq!(o.shots[4].matches("b.gcode").count(), 1, "{}", o.shots[4]);
    let log = o.log();
    assert_eq!(log.matches("→ print a.gcode").count(), 1, "{log}");
    assert!(log.contains("print a.gcode: done"), "{log}");
    assert!(log.contains("delete b.gcode: done"), "{log}");
    assert!(!r.dir.join("b.gcode").exists());
    assert!(r.dir.join("a.gcode").exists());
    let d = r.local().state().unwrap();
    assert_eq!(d.last_job.unwrap().status.state, "done");
}

/// Upload a local file from the Files tab over the daemon's TCP port
/// (the in-process server on loopback, no token): typed in the field,
/// its name kept as it is (spaces, a leading dash), the file arrives
/// whole and the list shows it.
#[test]
fn upload_from_the_files_tab() {
    let r = Rig::up(52);
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let srv = kiseki_printer::server::start(
        &h,
        kiseki_printer::server::ServerOptions {
            tcp: Some("127.0.0.1:0".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let addr = srv.tcp_addr().unwrap().to_string();
    let src_dir = r.dir.with_extension("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let name = "-x two  spaces.gcode";
    let body: Vec<u8> = (0..200_000u32)
        .map(|i| b"G1 X1\n"[i as usize % 6])
        .collect();
    let local = src_dir.join(name);
    std::fs::write(&local, &body).unwrap();
    let mut keys = keys_at(500, "u");
    keys.extend(typed(600, local.to_str().unwrap()));
    keys.extend(keys_at(5_000, "q"));
    let mut s = on_tab(Tab::Files, (140, 42), keys, &[550, 4_000]);
    s.port = Some(crate::upload::Port { addr, token: None });
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("upload local file"), "{}", o.shots[0]);
    let log = o.log();
    assert!(log.contains(&format!("upload {name}: done")), "{log}");
    assert_eq!(std::fs::read(r.dir.join(name)).unwrap(), body);
    assert!(o.shots[1].contains(name), "{}", o.shots[1]);
    let _ = std::fs::remove_dir_all(&src_dir);
    srv.shutdown();
}

/// Without a token the port refuses an upload when it needs one: the
/// field stays with the daemon's reason and what to do (K-889).
#[test]
fn an_upload_the_port_refuses_says_why() {
    let r = Rig::up(53);
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let tokens = r.dir.with_extension("tokens");
    let srv = kiseki_printer::server::start(
        &h,
        kiseki_printer::server::ServerOptions {
            tcp: Some("127.0.0.1:0".into()),
            require_token: true,
            tokens: Some({
                let t = kiseki_printer::auth::Tokens::open(&tokens);
                t.init_password(Some("a password"));
                t
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let addr = srv.tcp_addr().unwrap().to_string();
    let local = r.dir.with_extension("up.gcode");
    std::fs::write(&local, "G28\n").unwrap();
    let mut keys = keys_at(500, "u");
    keys.extend(typed(600, local.to_str().unwrap()));
    keys.extend(keys_at(5_000, "q"));
    let mut s = on_tab(Tab::Files, (140, 42), keys, &[4_000]);
    s.port = Some(crate::upload::Port { addr, token: None });
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(log.contains("--token"), "{log}");
    assert!(!r.dir.join("up.gcode").exists());
    let _ = std::fs::remove_file(&local);
    let _ = std::fs::remove_file(&tokens);
    srv.shutdown();
}

/// The macros of the test config: one with parameters, one hidden.
const MACROS: &str = r#"
gcode-macro "TUI_HEAT" group="test" {
    description "Set the hotend target"
    param "T" type="number" min=0 max=100
    param "NOTE" type="string" default="tui"
    gcode "M104 S{T}"
}
gcode-macro "TUI_HIDDEN" visible=#false {
    description "Not listed by default"
    gcode "M400"
}
"#;

/// Run a macro with parameters from the Files tab's Macros panel: a held
/// Enter opens the form once and the form takes no Enter of that run; a
/// value out of range is refused and not sent; the hidden macro is
/// listed only zoomed.
#[test]
fn a_macro_with_parameters_runs_from_its_form() {
    let r = Rig::with(54, MACROS);
    let mut keys = vec![at(500, KeyCode::Tab)];
    // A held Enter: the form opens; the repeats do not run it.
    keys.push(at(1_000, KeyCode::Enter));
    for i in 0..15 {
        keys.push(at(1_500 + 33 * i, KeyCode::Enter));
    }
    // Out of range first, then 45 and a note with a space.
    keys.extend(keys_at(3_000, "500"));
    keys.push(at(3_100, KeyCode::Enter));
    keys.push((3_200, key(KeyCode::Char('u'), KeyModifiers::CONTROL)));
    keys.extend(keys_at(3_300, "45"));
    keys.push(at(3_400, KeyCode::Down));
    keys.extend(keys_at(3_500, "a b"));
    keys.push(at(3_600, KeyCode::Enter));
    keys.extend(keys_at(6_000, "z"));
    keys.extend(keys_at(7_000, "q"));
    let o = r.tui(on_tab(
        Tab::Files,
        (140, 42),
        keys,
        &[900, 2_500, 3_150, 6_500],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("TUI_HEAT"), "{}", o.shots[0]);
    assert!(!o.shots[0].contains("TUI_HIDDEN"), "{}", o.shots[0]);
    assert!(o.shots[1].contains("run TUI_HEAT with"), "{}", o.shots[1]);
    assert!(o.shots[2].contains("run TUI_HEAT with"), "{}", o.shots[2]);
    assert!(o.shots[3].contains("TUI_HIDDEN"), "{}", o.shots[3]);
    let log = o.log();
    assert_eq!(log.matches("→ TUI_HEAT").count(), 1, "{log}");
    assert!(log.contains("→ TUI_HEAT T=45 NOTE=\"a b\""), "{log}");
    let d = r.local().state().unwrap();
    let t = d
        .heaters
        .iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .target;
    assert_eq!(t, 45.0);
}

/// Exclude an object of a labelled file from the Tune tab: the plate
/// and the list show its three objects; `x` asks naming it, `x` again is
/// not a yes, `y` after the guard excludes it.
#[test]
fn exclude_an_object_with_the_question() {
    let r = Rig::up(55);
    std::fs::copy(
        root().join("data/test-data/orca-exclude-object.gcode"),
        r.dir.join("orca.gcode"),
    )
    .unwrap();
    let mut keys = colon(0, "enable");
    keys.extend(colon(100, "print orca.gcode --no-wait"));
    // Live tune, Fans, Temperatures, Objects.
    for _ in 0..3 {
        keys.push(at(3_000, KeyCode::Tab));
    }
    keys.extend(keys_at(20_000, "x"));
    keys.extend(keys_at(20_700, "x"));
    keys.extend(keys_at(21_400, "y"));
    keys.extend(keys_at(30_000, "q"));
    let o = r.tui(on_tab(
        Tab::Tune,
        (140, 42),
        keys,
        &[19_000, 20_500, 21_200, 23_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("left_cube"), "{}", o.shots[0]);
    assert!(o.shots[0].contains("3 of 3 printing"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("Exclude left_cube.stl_id_0_copy_0"),
        "{}",
        o.shots[1]
    );
    assert!(
        o.shots[2].contains("Exclude left_cube.stl_id_0_copy_0"),
        "{}",
        o.shots[2]
    );
    assert!(o.shots[3].contains("2 of 3 printing"), "{}", o.shots[3]);
    let log = o.log();
    assert_eq!(log.matches("→ exclude left_cube").count(), 1, "{log}");
    assert!(
        log.contains("exclude left_cube.stl_id_0_copy_0: done"),
        "{log}"
    );
    let d = r.local().state().unwrap();
    let st = d.last_job.map(|l| l.status).or(d.job).unwrap();
    assert_eq!(st.excluded_objects, ["left_cube.stl_id_0_copy_0"]);
}

/// From the Machine tab: release the motors (asks), then the stop, then
/// recover (asks): the machine is up again.
#[test]
fn release_motors_and_recover_after_a_stop() {
    let r = Rig::up(56);
    let mut keys = colon(0, "enable");
    keys.extend(keys_at(1_000, "m"));
    keys.extend(keys_at(1_700, "y"));
    keys.push((4_000, stop_key()));
    keys.push((4_200, stop_key()));
    keys.extend(keys_at(7_000, "r"));
    keys.extend(keys_at(7_700, "y"));
    keys.extend(keys_at(12_000, "q"));
    let o = r.tui(on_tab(
        Tab::Machine,
        (140, 42),
        keys,
        &[1_300, 6_000, 7_300, 11_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("Release the motors?"), "{}", o.shots[0]);
    assert!(o.shots[1].contains("● HALTED "), "{}", o.shots[1]);
    assert!(
        o.shots[2].contains("Recover the machine?"),
        "{}",
        o.shots[2]
    );
    assert!(!o.shots[3].contains("HALTED"), "{}", o.shots[3]);
    let log = o.log();
    assert!(log.contains("release the motors: done"), "{log}");
    assert!(log.contains("recover: done"), "{log}");
    assert_eq!(r.summary(), Summary::Idle);
}

/// The stop from each new tab with a question open and with a field
/// open: the double Ctrl-\ halts, and neither got the stop's keys.
fn stop_on_tab(seed: u64, tab: Tab, mode: &[(u64, Event)], want: &str) {
    let r = Rig::up(seed);
    short_print(&r, "cube.gcode");
    let mut keys = colon(0, "enable");
    keys.extend(mode.iter().cloned());
    keys.push((5_000, stop_key()));
    keys.push((5_200, stop_key()));
    keys.push((9_000, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.push((9_100, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.extend(keys_at(9_200, "q"));
    let o = r.tui(on_tab(tab, (140, 42), keys, &[4_900, 7_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted, "{tab:?} {want}");
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(o.shots[0].contains(want), "{tab:?}: {}", o.shots[0]);
    assert!(o.shots[1].contains("● HALTED "), "{}", o.shots[1]);
    let got = o.got.borrow();
    assert!(
        !got.iter()
            .any(|(_, m)| matches!(m, ToMain::Term(TermEvent::Key(Key::Ctrl('4' | '\\')), _))),
        "{got:?}"
    );
    let a = o.app.borrow();
    assert!(a.screen.question.is_none(), "{tab:?}: the question stayed");
    if let Some(f) = &a.screen.field {
        assert!(
            !f.text.contains('\\') && !f.text.contains('4'),
            "{:?}",
            f.text
        );
    }
}

#[test]
fn a_double_stop_halts_on_the_tune_tab() {
    // A question: all heaters off (Temperatures, the third panel).
    let mut q = vec![at(3_000, KeyCode::Tab), at(3_000, KeyCode::Tab)];
    q.extend(keys_at(3_100, "o"));
    stop_on_tab(61, Tab::Tune, &q, "Turn every heater off");
    // A field: the fan's value (Fans and outputs, the second panel).
    let mut f = vec![at(3_000, KeyCode::Tab)];
    f.extend(keys_at(3_100, "e3"));
    stop_on_tab(62, Tab::Tune, &f, "fan");
}

#[test]
fn a_double_stop_halts_on_the_files_tab() {
    stop_on_tab(63, Tab::Files, &keys_at(3_000, "d"), "Delete cube.gcode");
    let mut f = keys_at(3_000, "u");
    f.extend(keys_at(3_100, "/tmp/x"));
    stop_on_tab(64, Tab::Files, &f, "/tmp/x");
}

#[test]
fn a_double_stop_halts_on_the_machine_tab() {
    stop_on_tab(65, Tab::Machine, &keys_at(3_000, "n"), "End the session");
    let mut f = vec![at(3_000, KeyCode::Tab)];
    f.extend(keys_at(3_100, "e3"));
    stop_on_tab(66, Tab::Machine, &f, "fan");
}

// --- The fix round of the stage 2 review (K-911) ------------------------

/// Macros whose parameters all have defaults, and one without any.
const OPT_MACROS: &str = r#"
gcode-macro "RV_OPT" group="test" {
    description "Only optional parameters"
    param "T" type="number" min=0 max=100 default=33
    gcode "M104 S{T}"
}
gcode-macro "RV_INJ" group="test" {
    description "A number and a string"
    param "T" type="number" min=0 max=100 default=0
    param "NOTE" type="string" default="tui"
    gcode "M104 S{T}"
}
gcode-macro "RV_BARE" group="bare" {
    description "No parameters"
    gcode "M104 S21"
}
"#;

fn hotend_target(r: &Rig) -> f64 {
    let d = r.local().state().unwrap();
    d.heaters
        .iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .target
}

/// Review finding 2 (its experiment R1): the Enter that closes the
/// Files search, held, prints nothing.
#[test]
fn a_held_enter_closing_the_search_does_not_print() {
    let r = Rig::up(71);
    short_print(&r, "a.gcode");
    short_print(&r, "b.gcode");
    let mut keys = colon(0, "enable");
    keys.extend(keys_at(1_000, "fb"));
    keys.push(at(1_200, KeyCode::Enter));
    for i in 0..20 {
        keys.push(at(1_700 + 33 * i, KeyCode::Enter));
    }
    keys.extend(keys_at(8_000, "q"));
    let o = r.tui(on_tab(Tab::Files, (140, 42), keys, &[1_100, 4_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert_eq!(log.matches("→ print").count(), 0, "{log}");
    assert!(o.shots[1].contains("▸ b.gcode"), "{}", o.shots[1]);
}

/// Review finding 1 (R2): a held Enter opens a form of defaults once and
/// does not run it (it set a heater target in the review).
#[test]
fn a_held_enter_does_not_run_a_form_of_defaults() {
    let r = Rig::with(72, OPT_MACROS);
    // The groups: bare (RV_BARE), test (RV_INJ, RV_OPT): to RV_OPT.
    let mut keys = vec![at(500, KeyCode::Tab), at(600, KeyCode::Down)];
    keys.push(at(700, KeyCode::Down));
    keys.push(at(1_000, KeyCode::Enter));
    for i in 0..15 {
        keys.push(at(1_500 + 33 * i, KeyCode::Enter));
    }
    keys.push((5_900, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.extend(keys_at(6_000, "q"));
    let o = r.tui(on_tab(Tab::Files, (140, 42), keys, &[900, 3_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(o.shots[1].contains("run RV_OPT with"), "{}", o.shots[1]);
    assert_eq!(log.matches("→ RV_").count(), 0, "{log}");
    assert_eq!(hotend_target(&r), 0.0);
}

/// A macro without parameters under a burst of Enters runs once.
#[test]
fn a_held_enter_runs_a_bare_macro_once() {
    let r = Rig::with(75, OPT_MACROS);
    let mut keys = vec![at(500, KeyCode::Tab)];
    keys.push(at(1_000, KeyCode::Enter));
    for i in 0..20 {
        keys.push(at(1_500 + 33 * i, KeyCode::Enter));
    }
    keys.extend(keys_at(6_000, "q"));
    let o = r.tui(on_tab(Tab::Files, (140, 42), keys, &[900]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("▸ RV_BARE"), "{}", o.shots[0]);
    let log = o.log();
    assert_eq!(log.matches("→ RV_BARE").count(), 1, "{log}");
    assert_eq!(hotend_target(&r), 21.0);
}

/// A number field's Enter in a burst submits once.
#[test]
fn a_field_enter_burst_submits_once() {
    let r = Rig::up(76);
    // Tune: Live tune, Fans, Temperatures.
    let mut keys = vec![at(500, KeyCode::Tab), at(510, KeyCode::Tab)];
    keys.extend(keys_at(1_000, "t"));
    keys.extend(typed(1_100, "50"));
    keys.push(at(2_000, KeyCode::Enter));
    for i in 0..20 {
        keys.push(at(2_500 + 33 * i, KeyCode::Enter));
    }
    keys.extend(keys_at(6_000, "q"));
    let o = r.tui(on_tab(Tab::Tune, (140, 42), keys, &[]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert_eq!(log.matches("→ hotend target 50").count(), 1, "{log}");
    assert_eq!(hotend_target(&r), 50.0);
}

/// R3: a string parameter cannot inject a parameter or a line; only T as
/// typed reaches the heater.
#[test]
fn a_macro_string_cannot_inject() {
    let r = Rig::with(73, OPT_MACROS);
    // To RV_INJ (bare, then test: RV_INJ first).
    let mut keys = vec![at(500, KeyCode::Tab), at(600, KeyCode::Down)];
    keys.push(at(1_000, KeyCode::Enter));
    keys.extend(keys_at(2_500, "5"));
    keys.push(at(2_600, KeyCode::Down));
    keys.extend(keys_at(2_700, "x\" T=90 Y=\" ; M104 S95 ; \\"));
    keys.push(at(2_800, KeyCode::Enter));
    keys.push((7_900, key(KeyCode::Esc, KeyModifiers::NONE)));
    keys.extend(keys_at(8_000, "q"));
    let o = r.tui(on_tab(Tab::Files, (140, 42), keys, &[2_750, 6_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(
        log.contains(r#"→ RV_INJ T=5 NOTE="x\" T=90 Y=\" ; M104 S95 ; \\""#),
        "{log}"
    );
    assert_eq!(hotend_target(&r), 5.0);
}

/// Review finding 3 (R4): the picked file goes (another client deletes
/// it): Enter prints nothing, the panel says so.
#[test]
fn enter_after_the_picked_file_went_prints_nothing() {
    let r = Rig::up(74);
    short_print(&r, "a.gcode");
    short_print(&r, "b.gcode");
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let mut keys = colon(0, "enable");
    keys.push(at(1_000, KeyCode::Down));
    keys.push(at(4_000, KeyCode::Enter));
    keys.extend(keys_at(4_100, "d"));
    keys.extend(keys_at(9_000, "q"));
    let mut s = on_tab(Tab::Files, (140, 42), keys, &[1_500, 3_900, 6_000]);
    s.probes.push((
        Duration::from_millis(2_000),
        Box::new(move || {
            let c = h.client();
            let _ = c.call(kiseki_api::Call::FilesDelete(
                kiseki_api::FilesDeleteParams {
                    name: "b.gcode".into(),
                },
            ));
        }),
    ));
    let o = r.tui(s);
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(o.shots[0].contains("▸ b.gcode"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("b.gcode is not listed any more"),
        "{}",
        o.shots[1]
    );
    assert_eq!(log.matches("→ print").count(), 0, "{log}");
    assert!(!o.shots[2].contains("Delete"), "{}", o.shots[2]);
    assert!(r.dir.join("a.gcode").exists());
}

/// The upload's token or password is never drawn or logged, refused or
/// taken (review finding 9).
#[test]
fn the_upload_credential_is_never_drawn_or_logged() {
    for (seed, given, ok) in [(77, "Wrong-Secret-4242", false), (78, "a password", true)] {
        let r = Rig::up(seed);
        let h = r.daemon.as_ref().unwrap().handle().clone();
        let tokens = r.dir.with_extension("tokens");
        let srv = kiseki_printer::server::start(
            &h,
            kiseki_printer::server::ServerOptions {
                tcp: Some("127.0.0.1:0".into()),
                require_token: true,
                tokens: Some({
                    let t = kiseki_printer::auth::Tokens::open(&tokens);
                    t.init_password(Some(&kiseki_api::password_credential("a password")));
                    t
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let addr = srv.tcp_addr().unwrap().to_string();
        let local = r.dir.with_extension("cred.gcode");
        std::fs::write(&local, "G28\n").unwrap();
        let mut keys = keys_at(500, "u");
        keys.extend(typed(600, local.to_str().unwrap()));
        keys.push((5_900, key(KeyCode::Esc, KeyModifiers::NONE)));
        keys.extend(keys_at(6_000, "q"));
        let mut s = on_tab(Tab::Files, (140, 42), keys, &[550, 3_000, 5_000]);
        s.port = Some(crate::upload::Port {
            addr,
            token: Some(given.into()),
        });
        let o = r.tui(s);
        assert_eq!(o.res, Ok(EXIT_OK));
        let log = o.log();
        assert_eq!(log.contains("cred.gcode: done"), ok, "{log}");
        let cred = kiseki_api::credential(given);
        let port_dbg = format!("{:?}", o.app.borrow().port);
        for text in o.shots.iter().chain([&log, &port_dbg]) {
            assert!(!text.contains(given), "{text}");
            assert!(!text.contains(&cred), "{text}");
        }
        let _ = std::fs::remove_file(&local);
        let _ = std::fs::remove_file(&tokens);
        srv.shutdown();
    }
}

// --- Stage 3: the Calibrate tab on the in-process daemon -----------------

impl Rig {
    /// The simulated CoreXY with an accelerometer on its toolhead board
    /// (`configs/sim/corexy-accel-ebb36.kdl`): resonance measures run.
    fn accel(seed: u64) -> Rig {
        Rig::accel_with(seed, true)
    }

    /// `accel`, with the setup homing only when `home` (without it the
    /// daemon refuses a measurement: axis not homed).
    /// The Sovol SV06 ACE homing Z on its load cell, homed, then the
    /// nozzle pressed 0.3 mm into the bed.
    fn load_cell(seed: u64) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-tui-e2e-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = PrinterConfig::load(
            root().join("configs/sim/sovol-sv06-ace-load-cell.kdl"),
            &LoadOptions::default(),
        )
        .unwrap();
        cfg.saved_data = dir.join("saved-data.kdl");
        // Homing starts on the bed: the hop would lift the nozzle off it.
        let h = cfg.axes[2].homing.as_mut().unwrap();
        (h.hop, h.hop_set) = (0.0, true);
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 5.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("load-cell", Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            config: None,
        };
        let c = r.local();
        c.wait_state(Duration::from_secs(30), |d| {
            d.summary != Summary::Connecting
        })
        .unwrap();
        let run = |l: &str| {
            c.call_within(
                kiseki_api::Call::GcodeRun(kiseki_api::GcodeRunParams { line: l.into() }),
                Duration::from_secs(300),
            )
            .unwrap_or_else(|e| panic!("{l}: {e:?}"));
        };
        for l in ["G28", "G1 Z0 F300", "FORCE_MOVE Z=-0.3"] {
            run(l);
        }
        r
    }

    fn accel_with(seed: u64, home: bool) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-tui-e2e-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = PrinterConfig::load(
            root().join("configs/sim/corexy-accel-ebb36.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap();
        let mut cfg = kiseki_machine::sim::with_model_calibration(cfg);
        cfg.saved_data = dir.join("saved-data.kdl");
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([150.0, 150.0, 20.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("resonance", Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            config: None,
        };
        let d = r
            .local()
            .wait_state(Duration::from_secs(30), |d| {
                d.summary != Summary::Connecting
            })
            .unwrap();
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        // Enabled and homed before the session (its homing is slower
        // than the Ender's).
        let c = r.local();
        c.call(kiseki_api::Call::MachineEnable).unwrap();
        for l in ["G28", "G1 X150 Y150 F6000", "M400"] {
            if !home {
                break;
            }
            c.call(kiseki_api::Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: l.into(),
            }))
            .unwrap();
        }
        r
    }
}

/// Input shaper's place on the Calibrate tab of the accelerometer rig (no
/// eddy probe: Heaters, Bed mesh, Input shaper).
const ACCEL_SHAPER: usize = 2;

/// To the Calibrate tab's panel `tabs` (from the first) at 1 s, the
/// machine already homed.
fn accel_ready(tabs: usize) -> Vec<(u64, Event)> {
    (0..tabs).map(|_| at(1_000, KeyCode::Tab)).collect()
}

/// Enable and home from the console line, then to the Calibrate tab's
/// panel `tabs` Tab presses from the first (Heaters 0, Eddy probe 1, Bed
/// mesh 2, Input shaper 3) at 16 s (`G28` ends at about 14.5 s).
fn calibrate_ready(tabs: usize) -> Vec<(u64, Event)> {
    let mut keys = colon(0, "enable");
    keys.extend(colon(500, "G28"));
    for _ in 0..tabs {
        keys.push(at(16_000, KeyCode::Tab));
    }
    keys
}

fn ctrl(c: char) -> Event {
    key(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// The Calibrate tab's operation as the app holds it at the end.
fn op_of(o: &Out) -> crate::oper::Op {
    o.app
        .borrow()
        .screen
        .extra
        .op
        .clone()
        .expect("an operation was shown")
}

/// The mesh measured from its question (one request, the progress in the
/// panel while it runs, the map after), then cleared.
#[test]
fn calibrate_measure_and_clear_the_bed_mesh() {
    let r = Rig::up(70);
    let mut keys = calibrate_ready(2);
    keys.extend(keys_at(17_000, "m"));
    // `m` again is not a yes; `y` after the guard is.
    keys.extend(keys_at(17_200, "m"));
    keys.extend(keys_at(17_300, "m"));
    keys.extend(keys_at(18_000, "y"));
    keys.extend(keys_at(18_100, "y"));
    keys.extend(keys_at(124_000, "c"));
    keys.extend(keys_at(127_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[17_400, 24_000, 123_000, 126_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("Measure the bed mesh?"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("▶ measure the bed mesh · running") && o.shots[1].contains("point "),
        "{}",
        o.shots[1]
    );
    // Another long operation is off meanwhile, with the reason.
    assert!(
        o.shots[1].contains("one long operation at a time"),
        "{}",
        o.shots[1]
    );
    assert!(o.shots[2].contains("5 × 5"), "{}", o.shots[2]);
    assert!(
        o.shots[2].contains("✓ measure the bed mesh · done"),
        "{}",
        o.shots[2]
    );
    assert!(o.shots[3].contains("No bed mesh held"), "{}", o.shots[3]);
    let log = o.log();
    assert_eq!(log.matches("→ measure the bed mesh").count(), 1, "{log}");
    assert!(log.contains("measure the bed mesh: done"), "{log}");
    assert!(log.contains("clear the bed mesh: done"), "{log}");
    let op = op_of(&o);
    assert!(
        matches!(op.end, Some((_, crate::oper::OpEnd::Done(_)))),
        "{op:?}"
    );
    assert!(
        op.lines.iter().any(|l| l.starts_with("point 25/25")),
        "{op:?}"
    );
}

/// A double Ctrl-\ during the mesh measure halts the machine; the
/// operation ends by its answer (the machine faulted), with the halt said
/// beside it (not running) in its panel.
#[test]
fn a_double_stop_halts_a_mesh_measure() {
    let r = Rig::up(71);
    let mut keys = calibrate_ready(2);
    keys.extend(keys_at(17_000, "m"));
    keys.extend(keys_at(17_700, "y"));
    keys.push((24_000, stop_key()));
    keys.push((24_200, stop_key()));
    keys.extend(keys_at(34_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[23_000, 29_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(o.shots[0].contains("· running"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("■ measure the bed mesh · failed: the machine faulted · mach")
            && o.shots[1].contains("machine halted: emergency stop (api)"),
        "{}",
        o.shots[1]
    );
    assert!(!o.shots[1].contains("· running"), "{}", o.shots[1]);
    let op = op_of(&o);
    assert!(!op.running(), "{op:?}");
}

/// Level Z on a printer without z-tilt: the key is dimmed with the
/// daemon's reason (from `capabilities`) and sends nothing.
#[test]
fn level_z_without_z_tilt_is_dimmed_with_the_reason() {
    let r = Rig::up(72);
    let mut keys = calibrate_ready(2);
    keys.extend(keys_at(17_000, "l"));
    keys.extend(keys_at(24_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[17_400]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(!o.shots[0].contains("Level Z?"), "{}", o.shots[0]);
    assert!(o.shots[0].contains("no `z-tilt`"), "{}", o.shots[0]);
    assert!(o.app.borrow().screen.extra.op.is_none());
    assert_eq!(r.summary(), Summary::Idle);
}

/// Calibrate the hotend from Heater models (the target field, then the
/// question bound to the heater), its progress in the panel; `x` aborts
/// it: the heater is off again, the machine idle.
#[test]
fn a_heater_calibration_runs_and_x_aborts_it() {
    let r = Rig::up(73);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.extend(keys_at(44_000, "x"));
    keys.extend(keys_at(49_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[17_500, 43_000, 48_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("Calibrate hotend"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("▶ calibrate hotend at 200 °C · running"),
        "{}",
        o.shots[1]
    );
    assert!(
        o.shots[1].contains("x  abort calibrate hotend"),
        "{}",
        o.shots[1]
    );
    assert!(!o.shots[2].contains("· running"), "{}", o.shots[2]);
    let log = o.log();
    assert!(
        log.contains("abort: calibrate hotend at 200 °C: done"),
        "{log}"
    );
    let op = op_of(&o);
    assert!(
        matches!(op.end, Some((_, crate::oper::OpEnd::Failed { .. }))),
        "{op:?}"
    );
    assert!(!op.lines.is_empty(), "{op:?}");
    assert_eq!(r.summary(), Summary::Idle);
}

/// The heater calibration followed from the Dashboard (the shell's line
/// with its abort key) and aborted there with Ctrl-C.
#[test]
fn ctrl_c_on_the_dashboard_aborts_a_heater_calibration() {
    let r = Rig::up(74);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.extend(keys_at(24_000, "1"));
    keys.push((34_000, ctrl('c')));
    keys.extend(keys_at(39_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[33_000, 38_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let s = &o.shots[0];
    assert!(s.contains("╭ Job"), "{s}");
    assert!(s.contains("▶ calibrate hotend at 200 °C · running"), "{s}");
    assert!(s.contains("Ctrl-C abort"), "{s}");
    assert!(s.contains("Ctrl-C  abort calibrate"), "{s}");
    assert!(!o.shots[1].contains("▶ calibrate"), "{}", o.shots[1]);
    let log = o.log();
    assert_eq!(log.matches("→ abort: calibrate hotend").count(), 1, "{log}");
    assert!(!op_of(&o).running());
    assert_eq!(r.summary(), Summary::Idle);
}

/// A double Ctrl-\ during a heater calibration halts the machine and
/// ends the operation by its answer, the halt said beside it.
#[test]
fn a_double_stop_halts_a_heater_calibration() {
    let r = Rig::up(75);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.push((29_000, stop_key()));
    keys.push((29_200, stop_key()));
    keys.extend(keys_at(36_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[28_000, 34_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(o.shots[0].contains("· running"), "{}", o.shots[0]);
    assert!(
        o.shots[1].contains("■ calibrate hotend at 200 °C · failed: the machine faulted · mach")
            && o.shots[1].contains("machine halted: emergency stop (api)"),
        "{}",
        o.shots[1]
    );
    assert!(!op_of(&o).running());
}

/// A resonance measure on a printer without an accelerometer: the key is
/// dimmed with the daemon's reason and sends nothing.
#[test]
fn a_resonance_measure_without_an_accelerometer_is_dimmed() {
    let r = Rig::up(76);
    let mut keys = calibrate_ready(3);
    keys.extend(keys_at(17_000, "r"));
    keys.extend(keys_at(24_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[17_400]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(!o.shots[0].contains("Measure the X axis"), "{}", o.shots[0]);
    assert!(
        o.shots[0].contains("no accelerometer measures X"),
        "{}",
        o.shots[0]
    );
    assert!(o.app.borrow().screen.extra.op.is_none());
}

/// On the CoreXY with an accelerometer: check X (moves nothing), measure
/// X (the progress, then the plot and the candidates), apply the
/// suggested shaper (asks), which is then in force.
#[test]
fn check_measure_and_apply_a_resonance_result() {
    let r = Rig::accel(77);
    let mut keys = accel_ready(ACCEL_SHAPER);
    keys.extend(keys_at(13_000, "k"));
    keys.extend(keys_at(15_000, "r"));
    keys.extend(keys_at(15_700, "y"));
    keys.extend(keys_at(300_000, "a"));
    keys.extend(keys_at(300_700, "y"));
    keys.extend(keys_at(305_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[14_000, 40_000, 299_000, 304_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(log.contains("check X: done"), "{log}");
    assert!(log.contains("measure X resonances: done"), "{log}");
    assert!(
        o.shots[1].contains("▶ measure X resonances · running"),
        "{}",
        o.shots[1]
    );
    assert!(o.shots[2].contains("shaper  freq Hz"), "{}", o.shots[2]);
    assert!(o.shots[2].contains("★"), "{}", o.shots[2]);
    assert!(o.shots[2].contains("peak"), "{}", o.shots[2]);
    assert!(log.contains(" to X: done"), "{log}");
    assert!(o.shots[3].contains("●"), "{}", o.shots[3]);
}

/// A double Ctrl-\ during a resonance measure halts the machine and ends
/// the operation by its answer, the halt said beside it.
#[test]
fn a_double_stop_halts_a_resonance_measure() {
    let r = Rig::accel(78);
    let mut keys = accel_ready(ACCEL_SHAPER);
    keys.extend(keys_at(13_000, "r"));
    keys.extend(keys_at(13_700, "y"));
    keys.push((30_000, stop_key()));
    keys.push((30_200, stop_key()));
    keys.extend(keys_at(40_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[29_000, 35_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Faulted, "{}", o.log());
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(
        o.shots[0].contains("▶ measure X resonances · running"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("■ measure X resonances · failed: the machine faulted · mach")
            && o.shots[1].contains("machine halted: emergency stop (api)"),
        "{}",
        o.shots[1]
    );
    assert!(!op_of(&o).running());
}

/// The eddy calibration session from the Probe panel: started (asks),
/// shown open, ended with `d` (no question).
#[test]
fn an_eddy_session_starts_and_x_aborts_it() {
    let r = Rig::up(79);
    let mut keys = calibrate_ready(1);
    keys.extend(keys_at(17_000, "e"));
    keys.extend(keys_at(17_700, "y"));
    keys.extend(keys_at(29_000, "d"));
    keys.extend(keys_at(34_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[17_400, 28_000, 33_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("Start the eddy probe calibration?"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("Step 3 of 5: Lower the nozzle"),
        "{}",
        o.shots[1]
    );
    assert!(o.shots[1].contains("s  set Z = 0 here…"), "{}", o.shots[1]);
    assert!(
        !o.shots[2].contains("Step 3 of 5") && o.shots[2].contains("e  start…"),
        "{}",
        o.shots[2]
    );
    let log = o.log();
    assert!(log.contains("start the eddy calibration: done"), "{log}");
    assert!(log.contains("abort the eddy session: done"), "{log}");
}

/// The eddy probe calibrated by the tool's keys alone: `h` homes X and Y,
/// the session started, the nozzle lowered with the arrows to the bed, the
/// height taken, and Z homed with the result.
#[test]
fn an_eddy_calibration_by_keys_to_a_homed_z() {
    let r = Rig::from(81, "", 10.0);
    let mut keys = colon(0, "enable");
    keys.push(at(1_000, KeyCode::Tab));
    keys.extend(keys_at(1_500, "h"));
    keys.extend(keys_at(16_000, "e"));
    keys.extend(keys_at(16_700, "y"));
    // The simulated nozzle is 10 mm above the bed: ten steps of 1 mm.
    keys.push(at(23_000, KeyCode::Right));
    for n in 0..EDDY_DOWN {
        keys.push(at(24_000 + 1_500 * n, KeyCode::Down));
    }
    keys.extend(keys_at(42_000, "s"));
    keys.extend(keys_at(42_700, "y"));
    keys.extend(keys_at(200_000, "h"));
    keys.extend(keys_at(260_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (100, 30),
        keys,
        &[15_500, 23_500, 41_500, 46_000, 199_000, 259_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    let want = [
        "Step 2 of 5: Start",
        "Step 3 of 5: Lower the nozzle",
        "Step 3 of 5: Lower the nozzle",
        "Step 4 of 5: Calibration moves",
        "Step 5 of 5: Home Z",
        "Done. e starts another calibration.",
    ];
    for (s, w) in o.shots.iter().zip(want) {
        assert!(s.contains(w), "{w}: {s}\n{}", o.log());
    }
    assert!(o.shots[4].contains("h  home Z"), "{}", o.shots[4]);
    assert!(o.shots[4].contains("saved-data.kdl"), "{}", o.shots[4]);
    let app = o.app.borrow();
    let cx = app.screen.cx(app.clock().now());
    assert!(
        cx.toolhead().unwrap().homed.z,
        "Z homed with the calibration"
    );
}

/// The load cell tool on the simulator: a good reading, the axes homed,
/// the delay measured and Z homed with it; the daemon's own answers take
/// each step on and are shown line by line.
#[test]
fn the_load_cell_tool_from_the_reading_to_a_homed_z() {
    let r = Rig::load_cell(91);
    let mut keys = vec![at(1_000, KeyCode::Tab)];
    // Off the bed (the rig presses the nozzle into it).
    keys.extend(colon(2_000, "FORCE_MOVE Z=5"));
    keys.extend(keys_at(6_000, "v"));
    keys.extend(keys_at(26_000, "h"));
    keys.extend(keys_at(120_000, "m"));
    keys.extend(keys_at(120_800, "y"));
    keys.extend(keys_at(400_000, "h"));
    keys.extend(keys_at(520_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (100, 30),
        keys,
        &[8_000, 24_000, 119_000, 125_000, 399_000, 519_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    let want: [&[&str]; 6] = [
        &[
            "Step 1 of 4: Check the reading",
            "read the load cell · running",
        ],
        &[
            "Step 2 of 4: Home all axes",
            "│ load cell `nozzle`: 800 readings in 10.0 s",
            "│ raw: mean -",
            "│ failed: no-data-ready 0",
        ],
        &["Step 3 of 4: Measure the delay", "│ raw: mean -"],
        &[
            "Step 3 of 4: Measure the delay",
            "load cell's delay · running",
        ],
        &[
            "Step 4 of 4: Home Z again",
            "│ load cell `nozzle` sample delay:",
            "│ at 1 mm/s: 5 touches",
            "h homes it again",
            "h  home Z",
        ],
        &["Done: the delay is saved", "│ at 2 mm/s: 5 touches"],
    ];
    for (s, w) in o.shots.iter().zip(want) {
        for w in w {
            assert!(s.contains(w), "{w}: {s}\n{}", o.log());
        }
        assert!(!s.contains("No reading was good"), "{s}");
        assert!(!s.contains('\u{fffd}'), "{s}");
    }
    assert!(o.app.borrow().screen.extra.bed_press.is_none());
}

/// A `G28` typed on the tab's line with the nozzle on the bed runs and
/// fails: no lift is asked for. With Z raised, `h` homes at once.
#[test]
fn a_typed_homing_on_the_bed_fails_and_asks_for_no_lift() {
    let r = Rig::load_cell(93);
    let mut keys = vec![at(1_000, KeyCode::Tab)];
    keys.extend(colon(2_000, "G28"));
    keys.extend(colon(40_000, "FORCE_MOVE Z=2"));
    keys.extend(keys_at(46_000, "h"));
    keys.extend(keys_at(200_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (100, 30), keys, &[39_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.log().contains("to where it started"), "{}", o.log());
    assert!(!o.shots[0].contains("u lifts"), "{}", o.shots[0]);
    let app = o.app.borrow();
    assert!(app.screen.extra.bed_press.is_none());
    let cx = app.screen.cx(app.clock().now());
    assert!(cx.toolhead().unwrap().homed.z, "{}", o.log());
}

/// Fine steps tapped twice a second in a real session: five act (each
/// answered before the next), then a pause.
#[test]
fn fine_z_steps_are_tapped_in_a_session() {
    let r = Rig::up(94);
    let mut keys = calibrate_ready(1);
    keys.extend(keys_at(17_000, "e"));
    keys.extend(keys_at(17_700, "y"));
    keys.push(at(29_000, KeyCode::Left));
    keys.push(at(29_050, KeyCode::Left));
    for n in 0..8 {
        keys.push(at(30_000 + 500 * n, KeyCode::Down));
    }
    keys.push(at(35_000, KeyCode::Down));
    keys.extend(keys_at(40_000, "d"));
    keys.extend(keys_at(45_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (100, 30), keys, &[33_600]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert_eq!(log.matches("→ move Z -0.05").count(), 6, "{log}");
    assert!(o.shots[0].contains("pause for a second"), "{}", o.shots[0]);
}

/// Another client's calibration that ran before `ks-tui` started has its
/// row and its abort at once, before its next progress line.
#[test]
fn a_calibration_already_running_can_be_aborted_at_once() {
    let r = Rig::up(99);
    let f = other_client(&r);
    f(kiseki_api::Call::MachineEnable);
    f(kiseki_api::Call::HeaterCalibrate(
        kiseki_api::HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 200.0,
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Pid,
        },
    ));
    r.clock.sleep(Duration::from_secs(60));
    let mut keys = vec![(900, ctrl('c'))];
    keys.extend(keys_at(1_800, "y"));
    keys.extend(keys_at(10_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (100, 30),
        keys,
        &[800, 1_500, 5_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    let s = &o.shots[0];
    assert!(s.contains("running (started by another client)"), "{s}");
    assert!(s.contains("x  abort… heater-calibrate"), "{s}");
    assert!(
        o.shots[1].contains("Another client started it"),
        "{}",
        o.shots[1]
    );
    assert!(o.log().contains("told to end"), "{}", o.log());
    assert!(o.shots[2].contains("Step 1 of 4"), "{}", o.shots[2]);
}

/// Steps of 1 mm from the session's start to the bed.
const EDDY_DOWN: u64 = 10;

/// [`Rig::with`]: the eddy probe with a `tap` block.
const TAP: &str = "tap";

/// A PID calibration by the tool's keys: the method, the target, the run,
/// the result saved and in force, then the more aggressive gains in place
/// of it; both in the saved data file.
#[test]
fn a_pid_calibration_then_the_more_aggressive_gains() {
    let r = Rig::up(82);
    let mut keys = colon(0, "enable");
    keys.extend(keys_at(1_000, "p"));
    keys.extend(keys_at(1_500, "t"));
    keys.extend(typed(1_600, "200"));
    keys.extend(keys_at(2_300, "y"));
    keys.extend(keys_at(900_000, "g"));
    keys.extend(keys_at(900_700, "y"));
    keys.extend(keys_at(910_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (100, 30),
        keys,
        &[2_000, 20_000, 899_000, 909_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    for (i, w) in [
        (0, "method PID?"),
        (1, "Step 3 of 4: Run"),
        (1, "▶ calibrate hotend at 200 °C (PID) · running"),
        (2, "Step 4 of 4: Result"),
        (2, "saved-data.kdl, in force"),
        (2, "g  use the more aggressive gains…"),
        (3, "g  use the standard gains…"),
        (3, "saved-data.kdl, in force"),
    ] {
        assert!(
            o.shots[i].contains(w),
            "{i} {w}: {}\n{}",
            o.shots[i],
            o.log()
        );
    }
    let line = |s: &str, l: &str| {
        s.lines()
            .find(|x| x.contains(l) && x.contains("kp "))
            .map(str::to_string)
            .unwrap_or_default()
    };
    assert!(line(&o.shots[2], "standard").contains("● saved"));
    assert!(line(&o.shots[3], "aggressive").contains("● saved"));
    // The file holds what the screen says is saved.
    let kp = line(&o.shots[3], "aggressive");
    let kp = kp
        .split_whitespace()
        .skip_while(|w| *w != "kp")
        .nth(1)
        .unwrap();
    let kp: f64 = kp.parse().unwrap();
    let file = std::fs::read_to_string(r.dir.join("saved-data.kdl")).unwrap();
    let got: f64 = file
        .split("kp ")
        .nth(1)
        .and_then(|t| t.split(&[';', '\n', ' '][..]).next())
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("{file}"));
    assert!((got - kp).abs() < 1e-3, "{kp} {file}");
}

/// The eddy session accepted (asks, bound to the session): the sweep
/// runs as the Probe panel's operation and ends with the daemon's answer.
#[test]
fn an_eddy_session_accepted_sweeps_as_an_operation() {
    let r = Rig::up(80);
    let mut keys = calibrate_ready(1);
    keys.extend(keys_at(17_000, "e"));
    keys.extend(keys_at(17_700, "y"));
    keys.extend(keys_at(24_000, "s"));
    keys.extend(keys_at(24_700, "y"));
    keys.extend(keys_at(204_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[24_400, 26_000, 203_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("Does the paper just drag"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("▶ eddy calibration sweep · running"),
        "{}",
        o.shots[1]
    );
    assert!(
        o.shots[1].contains("Ctrl-C  abort eddy calibration"),
        "{}",
        o.shots[1]
    );
    // The simulated nozzle was never lowered to the bed: the daemon
    // refuses the sweep (no height at the top of it), said in the panel.
    let op = op_of(&o);
    let Some((_, crate::oper::OpEnd::Failed { why, .. })) = &op.end else {
        panic!("{op:?}");
    };
    assert!(why.contains("eddy probe"), "{why}");
    assert!(
        o.shots[2].contains("■ eddy calibration sweep · failed"),
        "{}",
        o.shots[2]
    );
    assert!(o.shots[2].contains("Step 2 of 5: Start"), "{}", o.shots[2]);
}

// --- Stage 3 review: regression tests from the reviewer's experiments ---

/// A client that drops everything the daemon sends it: another client
/// (a web page, `ks`) for the TUI.
struct OtherClient;
impl kiseki_printer::core::Sink for OtherClient {
    fn send(&self, _m: &Arc<kiseki_api::ServerMessage>) {}
}

/// Submit `call` as another client (never blocks).
fn other_client(r: &Rig) -> impl Fn(kiseki_api::Call) + Send + Clone + 'static {
    let h = r.daemon.as_ref().unwrap().handle().clone();
    let c = h.connect(Arc::new(OtherClient));
    let id = Arc::new(AtomicU32::new(9_000));
    move |call| {
        let n = id.fetch_add(1, Ordering::SeqCst) as u64;
        h.submit(c, n, call);
    }
}

/// The hotend's target, duty and control and the summary, sampled.
type Samples = Arc<Mutex<Vec<(u64, f64, f64, Option<String>, Summary)>>>;

fn hotend_samples(r: &Rig, at_ms: &[u64], out: &Samples) -> Vec<Probe> {
    at_ms
        .iter()
        .map(|&ms| {
            let c = r.local();
            let out = out.clone();
            let p: Probe = (
                Duration::from_millis(ms),
                Box::new(move || {
                    let d = c.state().unwrap();
                    let h = d.heaters.iter().find(|h| h.name == "hotend").unwrap();
                    out.lock()
                        .unwrap()
                        .push((ms, h.target, h.duty, h.control.clone(), d.summary));
                }),
            );
            p
        })
        .collect()
}

/// Review E1: after `x` aborts a heater calibration the hotend is off
/// (target 0, duty 0) within a second, and the panel says how it ended
/// from the daemon's answer, its text unchanged.
#[test]
fn x_aborts_a_heater_calibration_and_the_heater_is_off() {
    let r = Rig::up(173);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.extend(keys_at(44_000, "x"));
    keys.extend(keys_at(52_000, "q"));
    let s: Samples = Arc::default();
    let mut sess = on_tab(Tab::Calibrate, (140, 42), keys, &[43_000, 46_000]);
    sess.probes = hotend_samples(&r, &[43_900, 45_000, 46_000, 49_000], &s);
    let o = r.tui(sess);
    assert_eq!(o.res, Ok(EXIT_OK));
    let s = s.lock().unwrap();
    assert_eq!(s[0].3.as_deref(), Some("calibration"), "{s:?}");
    for x in s.iter().skip(1) {
        assert_eq!((x.1, x.2), (0.0, 0.0), "{s:?}");
        assert_eq!(x.4, Summary::Idle, "{s:?}");
    }
    let op = op_of(&o);
    let Some((_, crate::oper::OpEnd::Failed { why, .. })) = &op.end else {
        panic!("{op:?}");
    };
    // The daemon's reason, as it said it.
    assert!(why.contains("aborted"), "{why}");
    let head = format!("■ calibrate hotend at 200 °C · {}", op.phase());
    assert!(o.shots[1].contains(&head), "{head}: {}", o.shots[1]);
    assert!(!o.shots[1].contains("✓"), "{}", o.shots[1]);
}

/// Review E2 (finding 1): another client calibrates the hotend and then
/// aborts it. The TUI follows it while it runs and shows it ended, its
/// result not known here: never "done".
#[test]
fn another_clients_calibration_ends_without_a_result() {
    let r = Rig::up(174);
    let f = other_client(&r);
    let f2 = f.clone();
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(64_000, "q"));
    let mut sess = on_tab(Tab::Calibrate, (140, 42), keys, &[29_000, 49_000]);
    sess.probes = vec![
        (
            Duration::from_millis(18_000),
            Box::new(move || {
                f(kiseki_api::Call::HeaterCalibrate(
                    kiseki_api::HeaterCalibrateParams {
                        heater: "hotend".into(),
                        target: 200.0,
                        fan: None,
                        method: kiseki_api::HeaterCalibrateMethod::Model,
                    },
                ))
            }),
        ),
        (
            Duration::from_millis(34_000),
            Box::new(move || f2(kiseki_api::Call::MachineAbort)),
        ),
    ];
    let o = r.tui(sess);
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("▶ heater-calibrate · running (started by another client)"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("■ heater-calibrate · ended (started by another client"),
        "{}",
        o.shots[1]
    );
    assert!(!o.shots[1].contains("✓"), "{}", o.shots[1]);
    let op = op_of(&o);
    assert_eq!(op.end.clone().map(|e| e.1), Some(crate::oper::OpEnd::Ended));
    assert!(!op.ours());
}

/// Review E3: a mesh measured inside a print sends no progress lines: no
/// operation is followed, and Ctrl-C sends nothing during the print.
#[test]
fn a_mesh_inside_a_print_is_no_operation() {
    let r = Rig::up(175);
    let mut g = String::from("G28\nBED_MESH_CALIBRATE\nG1 X20 Y20 F6000\n");
    for i in 0..5 {
        g += &format!("G1 X{} F3000\nG4 S1\n", 20 + i % 2 * 10);
    }
    std::fs::write(r.dir.join("meshy.gcode"), g).unwrap();
    let c = r.local();
    let mut keys = colon(0, "enable");
    keys.push((60_000, ctrl('c')));
    keys.extend(keys_at(253_000, "q"));
    let mut sess = on_tab(Tab::Calibrate, (140, 42), keys, &[50_000, 251_000]);
    sess.probes = vec![(
        Duration::from_millis(3_000),
        Box::new(move || {
            c.call(kiseki_api::Call::JobStart(kiseki_api::JobStartParams {
                file: "meshy.gcode".into(),
                run: None,
            }))
            .unwrap();
        }),
    )];
    let o = r.tui(sess);
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.app.borrow().screen.extra.op.is_none());
    assert!(!o.log().contains("→ abort"), "{}", o.log());
}

/// Review E4 (finding 5): a long operation the daemon refuses (the
/// printer is not homed; the key is not gated on that), then the stop
/// within a second: the refusal stays, with its reason; the halt does
/// not relabel it.
#[test]
fn a_refusal_then_a_stop_keeps_the_refusal() {
    let r = Rig::accel_with(176, false);
    let mut keys = accel_ready(ACCEL_SHAPER);
    keys.extend(keys_at(2_000, "r"));
    keys.extend(keys_at(2_700, "y"));
    keys.push((3_500, stop_key()));
    keys.push((3_700, stop_key()));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[2_300, 8_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(o.shots[0].contains("Measure the X axis"), "{}", o.shots[0]);
    assert_eq!(r.summary(), Summary::Faulted);
    let op = op_of(&o);
    assert_eq!(op.phase(), "failed", "{op:?}");
    assert!(op.halted.is_none(), "{op:?}");
    assert!(
        o.shots[1].contains("■ measure X resonances · failed"),
        "{}",
        o.shots[1]
    );
}

/// Review E5 (finding 3): Ctrl-C with help open during a heater
/// calibration aborts it (one `machine.abort`), closes help, and the
/// heater is off within a second.
#[test]
fn ctrl_c_with_help_open_aborts_a_heater_calibration() {
    let r = Rig::up(177);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.extend(keys_at(24_000, "?"));
    keys.push((25_000, ctrl('c')));
    keys.extend(keys_at(34_000, "q"));
    let s: Samples = Arc::default();
    let mut sess = on_tab(Tab::Calibrate, (140, 42), keys, &[24_500, 33_000]);
    sess.probes = hotend_samples(&r, &[24_900, 26_000], &s);
    let o = r.tui(sess);
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert_eq!(log.matches("→ abort: calibrate hotend").count(), 1, "{log}");
    assert!(!op_of(&o).running());
    assert!(!o.app.borrow().screen.help);
    let s = s.lock().unwrap();
    assert_eq!(s[0].3.as_deref(), Some("calibration"), "{s:?}");
    assert_eq!((s[1].1, s[1].2), (0.0, 0.0), "{s:?}");
}

/// Review E6: a heater calibration while an eddy session is open (the
/// daemon takes it) is shown as ours; `q` then asks, `y` leaves.
#[test]
fn a_heater_calibration_during_an_eddy_session() {
    let r = Rig::up(178);
    let mut keys = calibrate_ready(1);
    keys.extend(keys_at(17_000, "e"));
    keys.extend(keys_at(17_700, "y"));
    keys.push(at(24_000, KeyCode::BackTab));
    keys.extend(keys_at(24_100, "t"));
    keys.extend(typed(24_200, "200"));
    keys.extend(keys_at(24_900, "y"));
    keys.extend(keys_at(34_000, "q"));
    keys.extend(keys_at(34_700, "y"));
    let o = r.tui(on_tab(Tab::Calibrate, (140, 42), keys, &[29_000, 34_300]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0].contains("▶ calibrate hotend at 200 °C · running"),
        "{}",
        o.shots[0]
    );
    assert!(
        o.shots[1].contains("keeps running on the printer"),
        "{}",
        o.shots[1]
    );
}

/// Review E7 (finding 2): another client's calibration queued behind
/// ours starts when `x` aborts ours. Its lines are never ours: it is
/// followed as another client's from its first line, and Ctrl-C then asks
/// (naming it), sending nothing.
#[test]
fn a_queued_calibration_after_ours_is_another_clients() {
    let r = Rig::up(179);
    let f = other_client(&r);
    let mut keys = calibrate_ready(0);
    keys.extend(keys_at(17_000, "t"));
    keys.extend(typed(17_100, "200"));
    keys.extend(keys_at(17_800, "y"));
    keys.extend(keys_at(34_000, "x"));
    keys.push((36_000, ctrl('c')));
    keys.extend(keys_at(40_000, "n"));
    keys.extend(keys_at(49_000, "q"));
    let mut sess = on_tab(Tab::Calibrate, (140, 42), keys, &[35_500, 36_200, 48_000]);
    sess.probes = vec![(
        Duration::from_millis(24_000),
        Box::new(move || {
            f(kiseki_api::Call::HeaterCalibrate(
                kiseki_api::HeaterCalibrateParams {
                    heater: "hotend".into(),
                    target: 150.0,
                    fan: None,
                    method: kiseki_api::HeaterCalibrateMethod::Model,
                },
            ))
        }),
    )];
    let o = r.tui(sess);
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert_eq!(log.matches("→ abort").count(), 1, "{log}");
    assert!(
        o.shots[0].contains("▶ heater-calibrate · running (started by another client)"),
        "{}",
        o.shots[0]
    );
    assert!(o.shots[1].contains("another client's"), "{}", o.shots[1]);
    assert!(!op_of(&o).ours());
}

/// A mouse event at `ms` (left button or wheel) at a cell.
fn mouse_at(
    ms: u64,
    kind: ratatui::crossterm::event::MouseEventKind,
    x: u16,
    y: u16,
) -> (u64, Event) {
    (
        ms,
        Event::Mouse(ratatui::crossterm::event::MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }),
    )
}

/// A click (press, then release 80 ms later) at a cell.
fn click_at(ms: u64, x: u16, y: u16) -> Vec<(u64, Event)> {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind as K};
    vec![
        mouse_at(ms, K::Down(MouseButton::Left), x, y),
        mouse_at(ms + 80, K::Up(MouseButton::Left), x, y),
    ]
}

/// Two clicks on the STOP chip within 1.5 s send the stop at once, on
/// the stop's own line, with the keys' notes; the machine halts. The
/// first click only arms (the chip's hint), nothing is sent.
#[test]
fn a_click_on_the_stop_chip_halts() {
    let r = Rig::up(71);
    let mut keys = colon(0, "enable");
    // The chip is the top bar's last 11 cells at 140 columns.
    keys.extend(click_at(5_000, 133, 0));
    keys.extend(click_at(5_600, 135, 0));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[4_900, 5_300, 7_000]));
    assert_eq!(o.res, Ok(EXIT_OK));
    let top = o.shots[0].lines().next().unwrap_or("");
    assert!(top.ends_with("STOP ^\\^\\ "), "{top}");
    let armed = o.shots[1].lines().next().unwrap_or("");
    assert!(
        armed.ends_with("click STOP again to stop   AGAIN?   "),
        "{armed}"
    );
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    assert!(o.shots[2].contains("● HALTED "), "{}", o.shots[2]);
    assert!(
        o.log().contains("STOP sent (the STOP chip clicked twice)"),
        "{}",
        o.log()
    );
}

/// One click on the STOP chip arms it and sends nothing; the hint goes
/// after 1.5 s, and a click after that arms again (a click that only
/// brings the window to the front never stops the machine).
#[test]
fn one_click_on_the_stop_chip_only_arms() {
    let r = Rig::up(76);
    let mut keys = colon(0, "enable");
    keys.extend(click_at(5_000, 133, 0));
    keys.extend(click_at(6_700, 133, 0));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[5_300, 6_650]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert!(
        o.shots[0]
            .lines()
            .next()
            .unwrap_or("")
            .contains("click STOP again to stop"),
        "{}",
        o.shots[0]
    );
    assert!(
        !o.shots[1]
            .lines()
            .next()
            .unwrap_or("")
            .contains("again to stop"),
        "{}",
        o.shots[1]
    );
    assert_eq!(r.summary(), Summary::Idle);
    assert_eq!(
        o.count(|n| matches!(n, StopNote::Sent { .. } | StopNote::NotSent { .. })),
        0
    );
    assert_eq!(o.count(|n| matches!(n, StopNote::Armed { .. })), 2);
}

/// A press on the chip dragged off before the release takes it back; a
/// press elsewhere released on the chip, the wheel and another button
/// are no click on it either.
#[test]
fn a_click_taken_off_the_chip_sends_nothing() {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind as K};
    let r = Rig::up(72);
    let mut keys = colon(0, "enable");
    keys.push(mouse_at(5_000, K::Down(MouseButton::Left), 133, 0));
    keys.push(mouse_at(5_050, K::Drag(MouseButton::Left), 60, 10));
    keys.push(mouse_at(5_100, K::Up(MouseButton::Left), 60, 10));
    keys.push(mouse_at(6_000, K::Down(MouseButton::Left), 20, 0));
    keys.push(mouse_at(6_100, K::Up(MouseButton::Left), 133, 0));
    keys.push(mouse_at(6_500, K::ScrollUp, 133, 0));
    keys.push(mouse_at(6_600, K::Down(MouseButton::Right), 133, 0));
    keys.push(mouse_at(6_650, K::Up(MouseButton::Right), 133, 0));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[]));
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Idle);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
}

/// With the mouse off no mouse sequence does anything: a click on the
/// chip sends nothing, a click on a tab shows nothing else, and no mouse
/// event reaches the main thread.
#[test]
fn with_the_mouse_off_no_click_does_anything() {
    let r = Rig::up(73);
    let mut keys = colon(0, "enable");
    keys.extend(click_at(5_000, 133, 0));
    // "2 Tune" in the tab strip.
    keys.extend(click_at(5_500, 9, 1));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session {
        mouse: false,
        ..Session::dash((140, 42), keys, &[7_000])
    });
    assert_eq!(o.res, Ok(EXIT_OK));
    assert_eq!(r.summary(), Summary::Idle);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 0);
    assert!(o.shots[0].contains("[Job]") || o.shots[0].contains("╭ Job"));
    assert!(
        !o.got
            .borrow()
            .iter()
            .any(|(_, m)| matches!(m, ToMain::Mouse(..))),
        "a mouse event reached the main thread"
    );
}

/// The keys' stop works with mouse events between the presses that do
/// not disarm (the wheel, motion); a click on the chip after one Ctrl-\
/// disarms the keys and only arms the chip: one Ctrl-\ and one click send
/// nothing.
#[test]
fn the_keys_stop_beside_the_mouse() {
    use ratatui::crossterm::event::MouseEventKind as K;
    let r = Rig::up(74);
    let mut keys = colon(0, "enable");
    keys.push((5_000, stop_key()));
    keys.push(mouse_at(5_100, K::ScrollDown, 60, 10));
    keys.push(mouse_at(5_150, K::Moved, 61, 10));
    keys.push((5_200, stop_key()));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[]));
    assert_eq!(r.summary(), Summary::Faulted);
    assert_eq!(o.count(|n| matches!(n, StopNote::Sent { .. })), 1);
    drop(o);
    drop(r);
    let r = Rig::up(75);
    let mut keys = colon(0, "enable");
    keys.push((5_000, stop_key()));
    keys.extend(click_at(5_100, 133, 0));
    keys.extend(keys_at(9_000, "q"));
    let o = r.tui(Session::dash((140, 42), keys, &[]));
    assert_eq!(r.summary(), Summary::Idle);
    assert_eq!(
        o.count(|n| matches!(n, StopNote::Sent { .. } | StopNote::NotSent { .. })),
        0
    );
    // The keys disarmed by the click, the chip by its window passing.
    assert_eq!(o.count(|n| matches!(n, StopNote::Disarmed)), 2);
}

/// The tap by the tool's keys on a calibrated probe: the offset refused in
/// the daemon's words while Z is homed by scan, the sensitivity measured and
/// taken, Z homed by tap, the live offset saved into `adjust`.
#[test]
fn an_eddy_tap_by_keys() {
    let r = Rig::from(83, TAP, 10.0);
    let mut keys = colon(0, "enable");
    keys.push(at(1_000, KeyCode::Tab));
    keys.extend(keys_at(1_500, "h"));
    keys.extend(keys_at(16_000, "e"));
    keys.extend(keys_at(16_700, "y"));
    keys.push(at(23_000, KeyCode::Right));
    for n in 0..EDDY_DOWN {
        keys.push(at(24_000 + 1_500 * n, KeyCode::Down));
    }
    keys.extend(keys_at(42_000, "s"));
    keys.extend(keys_at(42_700, "y"));
    keys.extend(keys_at(200_000, "h"));
    keys.extend(keys_at(260_000, "o"));
    keys.extend(keys_at(261_000, "y"));
    keys.extend(keys_at(270_000, "m"));
    keys.extend(keys_at(271_000, "y"));
    keys.extend(keys_at(600_000, "a"));
    keys.extend(keys_at(601_000, "y"));
    keys.extend(keys_at(610_000, "t"));
    keys.extend(keys_at(611_000, "y"));
    keys.extend(colon(700_000, "SET_GCODE_OFFSET Z=0.1"));
    keys.extend(keys_at(705_000, "o"));
    keys.extend(keys_at(706_000, "y"));
    keys.extend(keys_at(715_000, "q"));
    let o = r.tui(on_tab(
        Tab::Calibrate,
        (140, 42),
        keys,
        &[264_000, 290_000, 599_000, 699_000, 714_000],
    ));
    assert_eq!(o.res, Ok(EXIT_OK));
    let log = o.log();
    assert!(log.contains("not last homed by tap"), "{log}");
    for (i, w) in [
        (1, "descent"),
        (2, "measured"),
        (3, "3 of 3 taps"),
        (4, "adjust 0.100 mm, live Z offset 0.000 mm"),
    ] {
        assert!(o.shots[i].contains(w), "{w}: {}\n{log}", o.shots[i]);
    }
    assert!(o.shots[3].contains("in force: offset"), "{}", o.shots[3]);
    assert!(!o.shots[3].contains("sensitivity 800 Hz"), "{}", o.shots[3]);
}
