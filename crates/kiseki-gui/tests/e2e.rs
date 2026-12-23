// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-gui` end to end against an in-process `ks-printer` on a simulated
//! printer (the Ender 3; the Trident and a CoreXY with an accelerometer
//! for Calibrate), in virtual time: the screens' loop on the test's
//! thread (memory back end), the session thread, the touch thread with
//! the stop's own connection, both over in-process connections; a
//! scripted driver thread touches the screen and reads the screens'
//! state through tasks run on the loop's thread.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use slint::Model as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiseki_api::{Call, ServerMessage, Summary};
use kiseki_cli::client::{Fail, Res, Transport};
use kiseki_cli::test_support::Local;
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Inbox, Input};
use kiseki_gui::session::{Requests, Session};
use kiseki_gui::touch::{TouchCore, Touches};
use kiseki_gui::view::View;
use kiseki_gui::{session, touch, ui};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::{Clock, Monitor};
use kiseki_tui::stop::StopLine;
use slint::ComponentHandle as _;

static DIRS: AtomicU32 = AtomicU32::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// An in-process connection that fails (as a lost socket) while `cut`
/// is set; its next send fails alone (reads still work, as a socket
/// with no room to write) when `send_cut` is set.
struct Cuttable {
    t: Local,
    cut: Arc<AtomicBool>,
    send_cut: Arc<AtomicBool>,
    on_read: OnRead,
}

/// Run once before the next `resonance.last` is sent (on the session's
/// connection: the read before an apply), in the session's thread.
type OnRead = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

impl Transport for Cuttable {
    fn send(&mut self, call: &Call) -> Res<u64> {
        if matches!(call, Call::ResonanceLast) {
            let f = self.on_read.lock().unwrap().take();
            if let Some(f) = f {
                f();
            }
        }
        if self.send_cut.swap(false, Ordering::SeqCst) {
            return Err(Fail::no_daemon(
                "the daemon is not reading its connection (no room to write)",
            ));
        }
        if self.cut.load(Ordering::SeqCst) {
            return Err(Fail::no_daemon(
                "the connection to the daemon was lost: reset",
            ));
        }
        self.t.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>> {
        if self.cut.load(Ordering::SeqCst) {
            return Err(Fail::no_daemon(
                "the connection to the daemon was lost: reset",
            ));
        }
        self.t.poll(wait)
    }
    fn clock(&self) -> Clock {
        self.t.clock()
    }
}

/// Switches for one run.
#[derive(Clone, Default)]
struct Wires {
    /// The session's connection fails, and no new one is accepted.
    session_cut: Arc<AtomicBool>,
    /// The stop's connection fails, and no new one is accepted.
    stop_cut: Arc<AtomicBool>,
    /// When each session connect was attempted.
    attempts: Arc<Mutex<Vec<Instant>>>,
    /// The session's next send fails (its reads still work).
    send_cut: Arc<AtomicBool>,
    /// The touch thread's flag that the backlight is dimmed (the
    /// session follows the objects more slowly while it is set).
    dimmed: Arc<AtomicBool>,
    /// Run before the session's next `resonance.last`.
    on_read: OnRead,
}

struct Rig {
    /// The simulated printer (the nozzle's true height).
    sim: kiseki_printer::SimSlot,
    clock: Clock,
    daemon: Option<Daemon>,
    gui: Gui,
    inbox: Arc<Inbox>,
    touches: Arc<Touches>,
    wires: Wires,
    /// Last: removed after the daemon has stopped.
    scratch: Scratch,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
    }
}

/// A run's files outside the repository: the G-code directory, the
/// config beside it, and the saved-data file the daemon writes beside
/// the config (an eddy calibration). Made first, so it is removed
/// however the rig's making ends (a config that fails to load panics
/// before the rig exists).
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-gui-e2e-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let s = Scratch(dir);
        s.clean();
        std::fs::create_dir_all(&s.0).unwrap();
        s
    }

    fn clean(&self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(self.config());
        let _ = std::fs::remove_file(self.0.with_extension("saved-data.kdl"));
    }

    /// The config's file: beside the directory (in it, it would be
    /// listed as a print file).
    fn config(&self) -> PathBuf {
        self.0.with_extension("kdl")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.clean();
    }
}

/// The simulated printer a rig runs.
#[derive(Clone, Copy)]
struct Printer {
    /// The config included (from `configs/printers` or `configs/sim`).
    config: &'static str,
    /// Where its simulator-only boards are, besides `configs/boards`.
    boards: &'static str,
    /// Where the toolhead starts, mm.
    start: [f64; 3],
    /// The simulated bed's tilt (`SimOptions::bed_tilt`).
    bed_tilt: [f64; 3],
}

/// The Ender 3 (SKR Mini E3) test fixture.
const ENDER: Printer = Printer {
    config: "ender3-skr-mini-test-fixture.kdl",
    boards: "configs/boards",
    start: [100.0, 100.0, 10.0],
    bed_tilt: [0.0; 3],
};

/// The Trident with its simulator extras (Z tilt, a switch probe), on a
/// tilted bed.
const TRIDENT: Printer = Printer {
    config: "trident-manta-extras.kdl",
    boards: "configs/boards",
    start: [150.0, 150.0, 20.0],
    bed_tilt: [0.0, 0.002, -0.001],
};

/// The Sovol SV06 ACE that homes Z on its load cell.
const LOAD_CELL: Printer = Printer {
    config: "sovol-sv06-ace-load-cell.kdl",
    boards: "configs/sim",
    start: [60.0, 80.0, 6.0],
    bed_tilt: [0.0; 3],
};

/// A CoreXY with an accelerometer on its EBB36 toolhead.
const COREXY_ACCEL: Printer = Printer {
    config: "corexy-accel-ebb36.kdl",
    boards: "configs/sim",
    start: [150.0, 150.0, 20.0],
    bed_tilt: [0.0; 3],
};

impl Rig {
    fn up(seed: u64) -> Rig {
        Rig::with(seed, "", &[], kiseki_gui::defaults::Choices::default())
    }

    /// The simulated `printer`.
    fn on(seed: u64, printer: Printer) -> Rig {
        Rig::make(
            seed,
            printer,
            "",
            &[],
            kiseki_gui::defaults::Choices::default(),
        )
    }

    /// The simulated Ender 3 with `more` added to its config (macros),
    /// `files` in its G-code directory (name, text), and the screens'
    /// `choices` (as the settings file gives them).
    fn with(
        seed: u64,
        more: &str,
        files: &[(&str, &str)],
        choices: kiseki_gui::defaults::Choices,
    ) -> Rig {
        Rig::make(seed, ENDER, more, files, choices)
    }

    fn make(
        seed: u64,
        printer: Printer,
        more: &str,
        files: &[(&str, &str)],
        choices: kiseki_gui::defaults::Choices,
    ) -> Rig {
        let scratch = Scratch::new();
        let dir = scratch.0.clone();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        // The config always in the temporary directory (with `more`
        // added): whatever the daemon saves beside it stays out of the
        // repository.
        let path = scratch.config();
        std::fs::write(
            &path,
            format!("format-version 1\ninclude \"{}\"\n{more}", printer.config),
        )
        .unwrap();
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                &path,
                &LoadOptions {
                    board_dirs: vec![root().join(printer.boards), root().join("configs/boards")],
                    include_dirs: vec![root().join("configs/printers"), root().join("configs/sim")],
                    ..LoadOptions::default()
                },
            )
            .unwrap(),
        );
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some(printer.start),
            bed_tilt: printer.bed_tilt,
            ..SimOptions::default()
        });
        let name = printer.config.trim_end_matches(".kdl");
        let opts = DaemonOptions::new(name, Ok(cfg), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let local = daemon.handle().client();
        let d = local
            .wait_state(Duration::from_secs(30), |d| {
                d.summary != Summary::Connecting
            })
            .unwrap();
        assert_eq!(d.summary, Summary::Idle, "{d:?}");

        let mut gui = Gui::new(
            clock.clone(),
            Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
            Theme::Graphite,
        )
        .unwrap();
        let inbox = gui.inbox();
        let touches = Touches::new(&clock);
        let requests = Requests::new(&clock);
        let wires = Wires::default();

        // The stop's own connection.
        let h = daemon.handle().clone();
        let cut = wires.stop_cut.clone();
        let line = StopLine::new(
            Box::new(move || {
                if cut.load(Ordering::SeqCst) {
                    return Err(Fail::no_daemon("connection refused"));
                }
                Ok(Some(Box::new(Cuttable {
                    t: Local::with_hello(h.client()),
                    cut: cut.clone(),
                    send_cut: Arc::default(),
                    on_read: Arc::default(),
                }) as Box<dyn Transport + Send>))
            }),
            clock.now(),
        );
        let core = TouchCore::new(line, None);
        let dimmed = core.dimmed();
        let mut wires = wires;
        wires.dimmed = dimmed.clone();
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        clock
            .spawn_daemon("touch", move || touch::run(&c, core, &t, &i, None))
            .unwrap();

        // The session.
        let h = daemon.handle().clone();
        let (cut, attempts, c2, send_cut, on_read) = (
            wires.session_cut.clone(),
            wires.attempts.clone(),
            clock.clone(),
            wires.send_cut.clone(),
            wires.on_read.clone(),
        );
        let connect: session::Connect = Box::new(move || {
            attempts.lock().unwrap().push(c2.now());
            if cut.load(Ordering::SeqCst) {
                return Err(Fail::no_daemon("connection refused"));
            }
            Ok(Some(Box::new(Cuttable {
                t: Local::with_hello(h.client()),
                cut: cut.clone(),
                send_cut: send_cut.clone(),
                on_read: on_read.clone(),
            }) as Box<dyn Transport>))
        });
        let s = Session::new(
            &clock,
            connect,
            inbox.clone(),
            Some(touches.clone()),
            requests.clone(),
            dimmed,
        );
        clock.spawn_daemon("session", move || s.run()).unwrap();
        gui.set_shell(Box::new(View::configured(
            gui.app(),
            &clock,
            Some(requests),
            Some(touches.clone()),
            choices,
            Vec::new(),
        )));
        Rig {
            sim,
            clock,
            daemon: Some(daemon),
            gui,
            inbox,
            touches,
            wires,
            scratch,
        }
    }

    fn local(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    /// Run the screens' loop on this thread while `script` runs on a
    /// driver thread; the loop ends when the script does.
    fn run(&mut self, script: impl FnOnce(Driver) + Send + 'static) {
        let d = Driver {
            sim: self.sim.clone(),
            clock: self.clock.clone(),
            inbox: self.inbox.clone(),
            touches: self.touches.clone(),
            weak: self.gui.app().as_weak(),
            local: self.local(),
            wires: self.wires.clone(),
        };
        let inbox = self.inbox.clone();
        let j = self
            .clock
            .spawn("driver", move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| script(d)));
                inbox.quit();
                r
            })
            .unwrap();
        self.gui.run().unwrap();
        if let Err(e) = j.join().unwrap() {
            std::panic::resume_unwind(e);
        }
    }
}

/// What the driver reads from the screens.
#[derive(Debug, Clone, PartialEq, Default)]
struct Seen {
    state: String,
    link: String,
    armed: bool,
    halted: bool,
    halt_title: String,
    notice: String,
    notice_detail: String,
    stale: bool,
    heaters: Vec<String>,
    guard: bool,
    ask: String,
    ask_ready: bool,
    pad_note: String,
    pad_open: bool,
    busy_motion: bool,
    /// Every slot's busy flag: motion, heat, offset, factors, fan, job,
    /// recover.
    busy: [bool; 7],
    targets: Vec<String>,
    screen: i32,
    page: i32,
    files: Vec<String>,
    chosen: String,
    macros: Vec<String>,
    events: usize,
    busy_more: [bool; 3],
}

/// The answer of the Recover question on the medium banner: at the
/// banner's left end (Keep takes Recover's place under the stop).
const RECOVER_YES: (f32, f32) = (80.0, 100.0);

struct Driver {
    sim: kiseki_printer::SimSlot,
    clock: Clock,
    inbox: Arc<Inbox>,
    touches: Arc<Touches>,
    weak: slint::Weak<ui::App>,
    local: LocalClient,
    wires: Wires,
}

impl Driver {
    /// The screens' state, read on the loop's thread.
    fn seen(&self) -> Seen {
        let slot: Arc<Monitor<Option<Seen>>> = Arc::new(Monitor::new(&self.clock, None));
        let s2 = slot.clone();
        let weak = self.weak.clone();
        self.inbox.task(move || {
            use slint::Model as _;
            let app = weak.upgrade().unwrap();
            let p = app.global::<ui::Printer>();
            let n = app.global::<ui::Notice>();
            let seen = Seen {
                state: p.get_state_text().to_string(),
                link: format!("{:?}", app.global::<ui::Session>().get_link()),
                armed: app.global::<ui::Stop>().get_armed(),
                halted: app.global::<ui::Halt>().get_shown(),
                halt_title: app.global::<ui::Halt>().get_title().to_string(),
                notice: n.get_text().to_string(),
                notice_detail: n.get_detail().to_string(),
                stale: app.global::<ui::Ink>().get_stale(),
                heaters: p.get_heaters().iter().map(|h| h.name.to_string()).collect(),
                guard: app.global::<ui::Stop>().get_guard(),
                ask: app.global::<ui::Ask>().get_key().to_string(),
                ask_ready: app.global::<ui::Ask>().get_ready(),
                pad_note: app.global::<ui::Pad>().get_note().to_string(),
                pad_open: app.global::<ui::Pad>().get_open(),
                busy_motion: app.global::<ui::Busy>().get_motion(),
                busy: {
                    let b = app.global::<ui::Busy>();
                    [
                        b.get_motion(),
                        b.get_heat(),
                        b.get_offset(),
                        b.get_factors(),
                        b.get_fan(),
                        b.get_job(),
                        b.get_recover(),
                    ]
                },
                targets: p
                    .get_heaters()
                    .iter()
                    .map(|h| h.target.to_string())
                    .collect(),
                screen: app.get_screen(),
                page: app.global::<ui::More>().get_page(),
                files: app
                    .global::<ui::Lists>()
                    .get_files()
                    .iter()
                    .map(|r| r.name.to_string())
                    .collect(),
                chosen: app.global::<ui::Chosen>().get_name().to_string(),
                macros: app
                    .global::<ui::Lists>()
                    .get_macros()
                    .iter()
                    .map(|r| r.name.to_string())
                    .collect(),
                events: app.global::<ui::Lists>().get_events().row_count(),
                busy_more: {
                    let b = app.global::<ui::Busy>();
                    [b.get_files(), b.get_macro(), b.get_machine()]
                },
            };
            *s2.lock() = Some(seen);
            s2.notify_all();
        });
        slot.wait_until(Some(self.clock.now() + Duration::from_secs(30)), |s| {
            s.take()
        })
        .expect("the screens' loop answered")
    }

    /// Wait (at most `max`) until the screens show what `f` wants.
    fn until(&self, what: &str, max: Duration, f: impl Fn(&Seen) -> bool) -> Seen {
        let end = self.clock.now() + max;
        loop {
            let s = self.seen();
            if f(&s) {
                return s;
            }
            assert!(self.clock.now() < end, "{what}: not within {max:?}: {s:#?}");
            self.clock.sleep(ms(50));
        }
    }

    fn summary(&self) -> Summary {
        self.local.state().unwrap().summary
    }

    fn touch(&self, x: f32, y: f32) {
        self.touches.input(Input::Press { x, y });
        self.clock.sleep(ms(60));
        self.touches.input(Input::Release { x, y });
        self.clock.sleep(ms(40));
    }

    /// Run `f` on the screens' loop (a press on a control, read through
    /// its callback) and wait until it has run.
    fn ui(&self, f: impl FnOnce(&ui::App) + Send + 'static) {
        let done: Arc<Monitor<bool>> = Arc::new(Monitor::new(&self.clock, false));
        let d2 = done.clone();
        let weak = self.weak.clone();
        self.inbox.task(move || {
            f(&weak.upgrade().unwrap());
            *d2.lock() = true;
            d2.notify_all();
        });
        done.wait_until(Some(self.clock.now() + Duration::from_secs(30)), |d| {
            d.then_some(())
        })
        .expect("the screens' loop ran it");
    }

    /// Read `f` of the screens, on the loop's thread.
    fn get<T: Send + 'static>(&self, f: impl FnOnce(&ui::App) -> T + Send + 'static) -> T {
        let slot: Arc<Monitor<Option<T>>> = Arc::new(Monitor::new(&self.clock, None));
        let s2 = slot.clone();
        self.ui(move |app| {
            *s2.lock() = Some(f(app));
            s2.notify_all();
        });
        slot.wait_until(Some(self.clock.now() + Duration::from_secs(30)), |s| {
            s.take()
        })
        .expect("the screens' loop answered")
    }

    /// The nozzle's height over the simulated bed, mm.
    fn height(&self) -> f64 {
        let z = self.sim.lock().unwrap().as_ref().unwrap().toolhead()[2];
        z - SimOptions::default().bed_z
    }

    /// The daemon's state document now.
    fn doc(&self) -> kiseki_api::StateDoc {
        self.local.state().unwrap()
    }

    fn target(&self, heater: &str) -> f64 {
        self.doc()
            .heaters
            .iter()
            .find(|h| h.name == heater)
            .map(|h| h.target)
            .unwrap()
    }

    /// Wait (virtual time) until the daemon's state is as `f` wants.
    fn until_doc(&self, what: &str, max: Duration, f: impl Fn(&kiseki_api::StateDoc) -> bool) {
        let end = self.clock.now() + max;
        loop {
            let d = self.doc();
            if f(&d) {
                return;
            }
            assert!(self.clock.now() < end, "{what}: not within {max:?}: {d:#?}");
            self.clock.sleep(ms(50));
        }
    }

    /// Wait for the session's first state.
    fn connected(&self) {
        self.until("connected", Duration::from_secs(10), |s| {
            s.link == "Up" && !s.heaters.is_empty()
        });
    }

    /// Type `keys` on the number pad.
    fn keys(&self, keys: &'static [i32]) {
        self.ui(move |app| {
            for &k in keys {
                app.global::<ui::Pad>().invoke_key(k);
            }
        });
    }

    /// Two taps on the stop (medium layout: 660..792 x 6..58).
    fn stop_twice(&self) {
        self.touch(726.0, 32.0);
        self.clock.sleep(ms(300));
        self.touch(700.0, 20.0);
    }
}

/// Home follows the daemon; two taps on the stop halt it, the banner
/// says so; a further tap that lands a little low, on Recover, right
/// after, does not recover (the guard); the stop disarms after 3 s, and
/// Recover (a touch on the banner's button) then brings the machine
/// back.
#[test]
fn home_follows_the_daemon_and_two_taps_stop_it_then_recover() {
    let mut rig = Rig::up(11);
    rig.run(|d| {
        let s = d.until("connected", Duration::from_secs(10), |s| {
            s.link == "Up" && !s.heaters.is_empty()
        });
        assert_eq!(s.state, "Ready", "{s:#?}");
        assert!(!s.stale);
        // One tap: armed, nothing sent.
        d.touch(726.0, 32.0);
        let s = d.until("armed", Duration::from_secs(1), |s| s.armed);
        assert!(!s.halted);
        d.clock.sleep(ms(500));
        assert_eq!(d.summary(), Summary::Idle, "one tap sends nothing");
        // The second.
        d.touch(700.0, 20.0);
        let s = d.until("halted", Duration::from_secs(2), |s| s.halted);
        assert_eq!(d.summary(), Summary::Faulted);
        assert!(s.halt_title.starts_with("Halted"), "{s:#?}");
        assert_eq!(s.notice, "", "{s:#?}");
        assert!(s.guard, "{s:#?}");
        // A third tap 22 px under the stop: on Recover. It disarms the
        // stop and is handed to the screens, where Recover takes no
        // touch while the guard is on.
        d.touch(726.0, 80.0);
        let s = d.until("disarmed by the touch", Duration::from_secs(1), |s| {
            !s.armed
        });
        assert!(s.guard && s.halted, "{s:#?}");
        d.clock.sleep(ms(1000));
        assert_eq!(
            d.summary(),
            Summary::Faulted,
            "the near miss did not recover"
        );
        // The guard ends 2 s after that touch.
        d.until("the guard ends", Duration::from_secs(2), |s| !s.guard);
        // Recover, on the banner (800 x 480: right end of the banner under
        // the top bar), asks first; the answer left of Keep recovers.
        d.touch(720.0, 100.0);
        d.until("asked", Duration::from_secs(1), |s| s.ask == "recover");
        d.clock.sleep(ms(600));
        assert_eq!(d.summary(), Summary::Faulted, "asking sends nothing");
        d.touch(RECOVER_YES.0, RECOVER_YES.1);
        d.until("recovered", Duration::from_secs(10), |s| !s.halted);
        assert_ne!(d.summary(), Summary::Faulted);
    });
}

/// The screens' thread is stuck in a task: the stop still goes out on
/// two taps (the daemon halts) while it is stuck, and the screens catch
/// up once it runs again.
#[test]
fn the_stop_works_while_the_screens_thread_is_blocked() {
    let mut rig = Rig::up(12);
    rig.run(|d| {
        d.until("connected", Duration::from_secs(10), |s| s.link == "Up");
        let gate: Arc<Monitor<bool>> = Arc::new(Monitor::new(&d.clock, false));
        let entered: Arc<Monitor<bool>> = Arc::new(Monitor::new(&d.clock, false));
        let (g, e, c) = (gate.clone(), entered.clone(), d.clock.clone());
        d.inbox.task(move || {
            *e.lock() = true;
            e.notify_all();
            // Stuck until released (at most 60 s of virtual time).
            g.wait_until(Some(c.now() + Duration::from_secs(60)), |x| x.then_some(()));
        });
        entered
            .wait_until(Some(d.clock.now() + Duration::from_secs(5)), |x| {
                x.then_some(())
            })
            .expect("the loop took the task");
        let at = d.clock.now();
        d.stop_twice();
        // The daemon halts while the loop is still stuck.
        let mut halted = None;
        for _ in 0..100 {
            if d.summary() == Summary::Faulted {
                halted = Some(d.clock.elapsed(at));
                break;
            }
            d.clock.sleep(ms(10));
        }
        assert!(!*gate.lock(), "still stuck");
        let took = halted.expect("halted while the screens' thread was stuck");
        assert!(took < Duration::from_secs(1), "{took:?}");
        *gate.lock() = true;
        gate.notify_all();
        d.until("the banner", Duration::from_secs(2), |s| s.halted);
    });
}

/// The session's connection is lost: `Disconnected`, the values drawn
/// as stale, the line says why; it is tried again after 0.5 s, then 1 s,
/// 2 s, 4 s; once the daemon accepts again it is back. Meanwhile the
/// stop (its own connection) still halts the machine.
#[test]
fn a_lost_session_says_so_reconnects_and_the_stop_still_works() {
    let mut rig = Rig::up(13);
    rig.run(|d| {
        d.until("connected", Duration::from_secs(10), |s| {
            s.link == "Up" && !s.heaters.is_empty()
        });
        let first = d.wires.attempts.lock().unwrap().len();
        let cut_at = d.clock.now();
        d.wires.session_cut.store(true, Ordering::SeqCst);
        let s = d.until("lost", Duration::from_secs(1), |s| s.link == "Lost");
        assert_eq!(s.state, "Disconnected");
        assert!(s.stale);
        assert!(
            s.notice.starts_with("No connection to ks-printer"),
            "{s:#?}"
        );
        assert!(!s.heaters.is_empty(), "the last values stay");
        // The stop does not depend on the session.
        d.stop_twice();
        let mut halted = false;
        for _ in 0..100 {
            if d.summary() == Summary::Faulted {
                halted = true;
                break;
            }
            d.clock.sleep(ms(10));
        }
        assert!(halted, "the stop halted the machine without the session");
        // Tried again with a growing wait.
        d.clock.sleep(Duration::from_secs(8));
        let tries: Vec<Duration> = d.wires.attempts.lock().unwrap()[first..]
            .iter()
            .map(|t| t.saturating_duration_since(cut_at))
            .collect();
        assert!(tries.len() >= 3, "{tries:?}");
        let gaps: Vec<Duration> = tries.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(
            gaps.windows(2).all(|g| g[1] >= g[0]),
            "the waits grow: {tries:?}"
        );
        assert!(tries[0] >= ms(500) && tries[0] < ms(700), "{tries:?}");
        d.wires.session_cut.store(false, Ordering::SeqCst);
        let s = d.until("back", Duration::from_secs(10), |s| s.link == "Up");
        assert!(!s.stale);
        let s = d.until("halted state", Duration::from_secs(2), |s| s.halted);
        assert_eq!(s.notice, "");
    });
}

/// The stop's own connection cannot be made: the line says so while the
/// session is up; two taps then say the stop was NOT sent, and nothing
/// is sent once the connection is back.
#[test]
fn a_stop_without_its_connection_says_not_sent() {
    let mut rig = Rig::up(14);
    rig.wires.stop_cut.store(true, Ordering::SeqCst);
    rig.run(|d| {
        let s = d.until("connected", Duration::from_secs(10), |s| s.link == "Up");
        assert_eq!(
            s.notice,
            "The emergency stop has no connection to ks-printer."
        );
        d.stop_twice();
        let s = d.until("not sent", Duration::from_secs(1), |s| {
            s.notice.contains("Couldn't send")
        });
        assert_eq!(
            s.notice,
            "Couldn't send emergency stop: printer NOT stopped."
        );
        assert!(s.notice_detail.contains("no connection"), "{s:#?}");
        // The × under the stop takes no touch right after: the line that
        // says the stop failed stays.
        d.touch(780.0, 82.0);
        d.clock.sleep(ms(200));
        assert!(
            d.seen().notice.contains("Couldn't send"),
            "closed by a near miss"
        );
        d.wires.stop_cut.store(false, Ordering::SeqCst);
        d.clock.sleep(Duration::from_secs(3));
        assert_eq!(d.summary(), Summary::Idle, "nothing sent later");
        d.until("the guard ends", Duration::from_secs(2), |s| !s.guard);
        // Still said until closed (the × at the line's right end).
        let s = d.seen();
        assert!(s.notice.contains("Couldn't send"));
        d.touch(780.0, 82.0);
        d.until("closed", Duration::from_secs(1), |s| s.notice.is_empty());
    });
}

/// Before the daemon ever answers, the screen says it waits for it.
#[test]
fn waiting_for_ks_printer() {
    let mut rig = Rig::up(15);
    rig.wires.session_cut.store(true, Ordering::SeqCst);
    rig.run(|d| {
        d.clock.sleep(ms(200));
        let s = d.until("waiting", Duration::from_secs(2), |s| {
            s.state == "Waiting for ks-printer"
        });
        assert_eq!(s.link, "Waiting");
        assert_eq!(s.notice, "");
        d.wires.session_cut.store(false, Ordering::SeqCst);
        d.until("connected", Duration::from_secs(10), |s| s.link == "Up");
    });
}

/// A lost session is taken as busy: the session never says the machine
/// went idle because its connection broke (a heater on before the loss
/// stays busy; an idle machine becomes busy while lost), and a state
/// from the daemon says what it is again. Replayed through the touch
/// thread's logic with the usual dimming (the review's E5): a print left
/// alone for 2 h, then the session lost for 2 h more, never turns the
/// screen off.
#[test]
fn a_lost_session_is_taken_as_busy() {
    use kiseki_gui::dim::{DimTimes, Dimmer, Light};
    use kiseki_gui::touch::{Out, ToTouch};
    let mut rig = Rig::up(16);
    rig.run(|d| {
        let touches = Touches::new(&d.clock);
        let inbox = Inbox::new(&d.clock);
        let requests = Requests::new(&d.clock);
        let cut = Arc::new(AtomicBool::new(false));
        let h = d.local.handle().clone();
        let c2 = cut.clone();
        let connect: session::Connect = Box::new(move || {
            if c2.load(Ordering::SeqCst) {
                return Err(Fail::no_daemon("connection refused"));
            }
            Ok(Some(Box::new(Cuttable {
                t: Local::with_hello(h.client()),
                cut: c2.clone(),
                send_cut: Arc::default(),
                on_read: Arc::default(),
            }) as Box<dyn Transport>))
        });
        let s = Session::new(
            &d.clock,
            connect,
            inbox,
            Some(touches.clone()),
            requests.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let j = d.clock.spawn("session-2", move || s.run()).unwrap();
        let log: Arc<Mutex<Vec<bool>>> = Arc::default();
        let until = |want: &[bool], what: &str| {
            for _ in 0..200 {
                for e in touches.drain() {
                    if let ToTouch::Busy(b) = e {
                        log.lock().unwrap().push(b);
                    }
                }
                if log.lock().unwrap().as_slice() == want {
                    return;
                }
                d.clock.sleep(ms(50));
            }
            panic!("{what}: {:?}", log.lock().unwrap());
        };
        until(&[false], "idle");
        let gcode = |line: &str| {
            let id = d.local.send(Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: line.into(),
            }));
            assert!(d.local.wait(Some(id), Duration::from_secs(5)).is_some());
        };
        // A heater target: busy. Lost: still busy, never idle.
        gcode("M104 S60");
        until(&[false, true], "a heater target");
        cut.store(true, Ordering::SeqCst);
        d.clock.sleep(Duration::from_secs(3));
        until(&[false, true], "lost while busy");
        // What the session said while lost (nothing: still busy).
        let while_lost: Vec<bool> = log.lock().unwrap()[2..].to_vec();
        cut.store(false, Ordering::SeqCst);
        d.clock.sleep(Duration::from_secs(9));
        // Idle again, then lost: taken as busy.
        gcode("M104 S0");
        until(&[false, true, false], "idle again");
        cut.store(true, Ordering::SeqCst);
        until(&[false, true, false, true], "lost while idle");
        cut.store(false, Ordering::SeqCst);
        until(&[false, true, false, true, false], "back, idle");
        requests.quit();
        j.join().unwrap();

        // E5: what the session says, through the touch thread's logic.
        let t = d.clock.now();
        let line = StopLine::new(
            Box::new(|| -> Res<Option<Box<dyn Transport + Send>>> { Err(Fail::no_daemon("no")) }),
            t,
        );
        let mut c = TouchCore::new(line, Some(Dimmer::new(DimTimes::default(), t)));
        let mut lights = Vec::new();
        let mut at = t;
        fn two_hours(c: &mut TouchCore, at: &mut Instant, lights: &mut Vec<Out>) {
            for _ in 0..720 {
                *at += Duration::from_secs(10);
                lights.extend(
                    c.step(None, *at)
                        .into_iter()
                        .filter(|o| matches!(o, Out::Light(_))),
                );
            }
        }
        // A print left alone for 2 h (busy), then the session lost for
        // 2 h, with what the session said meanwhile.
        c.step(Some(ToTouch::Busy(true)), t);
        two_hours(&mut c, &mut at, &mut lights);
        for b in while_lost {
            lights.extend(c.step(Some(ToTouch::Busy(b)), at));
        }
        two_hours(&mut c, &mut at, &mut lights);
        assert_eq!(lights, vec![Out::Light(Light::Dim)], "dimmed, never off");
    });
}

/// The number pad on Heat: a value above the heater's limit is refused on
/// the display with the limit, and nothing is sent; a value in range is
/// set by ks-printer and shown once its state says so; after it the
/// entry is empty, so a second tap on Set sends nothing. A preset sends
/// at once. All heaters off asks first: an answer before 500 ms is not
/// taken, one after is.
#[test]
fn heat_sets_a_target_through_the_pad_and_turns_all_off_on_a_question() {
    let mut rig = Rig::up(21);
    rig.run(|d| {
        d.connected();
        d.ui(|app| {
            app.set_screen(3);
            app.global::<ui::Pad>().invoke_open_heater("hotend".into());
        });
        d.until("the limit", Duration::from_secs(2), |s| {
            s.pad_note == "max 260°"
        });
        // Set and the presets take no touch for 500 ms after the pad
        // appears.
        d.clock.sleep(ms(600));
        d.keys(&[3, 0, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        let s = d.seen();
        assert_eq!(s.pad_note, "300°: above max 260°", "{s:#?}");
        d.clock.sleep(ms(500));
        assert_eq!(d.target("hotend"), 0.0, "refused on the display: not sent");
        // 200: set, shown from the daemon's state.
        d.ui(|app| {
            for _ in 0..3 {
                app.global::<ui::Pad>().invoke_back();
            }
        });
        d.keys(&[2, 0, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        d.until("shown", Duration::from_secs(5), |s| {
            s.targets.first().is_some_and(|t| t == "200")
        });
        assert_eq!(d.target("hotend"), 200.0);
        let text = Arc::new(Mutex::new(String::new()));
        let t2 = text.clone();
        d.ui(move |app| {
            *t2.lock().unwrap() = app.global::<ui::Pad>().get_text().to_string();
            // A second Set: the entry is empty, nothing to send.
            app.global::<ui::Pad>().invoke_set();
        });
        assert_eq!(*text.lock().unwrap(), "");
        d.clock.sleep(ms(300));
        assert_eq!(d.target("hotend"), 200.0);
        // The bed's first preset (PLA, 60) sends at once, from 500 ms
        // after the pad changed to the bed: not before.
        d.ui(|app| {
            app.global::<ui::Pad>().invoke_open_heater("bed".into());
            app.global::<ui::Pad>().invoke_preset(0);
        });
        d.clock.sleep(ms(300));
        assert_eq!(d.target("bed"), 0.0, "a preset right after the pad opened");
        d.clock.sleep(ms(300));
        d.ui(|app| app.global::<ui::Pad>().invoke_preset(0));
        d.until_doc("the bed preset", Duration::from_secs(5), |doc| {
            doc.heaters
                .iter()
                .any(|h| h.name == "bed" && h.target == 60.0)
        });
        // All heaters off: asked; an early answer is not taken.
        d.ui(|app| {
            let a = app.global::<ui::Ask>();
            a.invoke_arm("all-off".into());
            a.invoke_yes("all-off".into());
        });
        let s = d.seen();
        assert_eq!(
            s.ask, "all-off",
            "an answer before 500 ms is not taken: {s:#?}"
        );
        assert!(!s.ask_ready);
        d.clock.sleep(ms(300));
        assert_eq!(d.target("hotend"), 200.0);
        d.until("ready", Duration::from_secs(1), |s| s.ask_ready);
        d.ui(|app| app.global::<ui::Ask>().invoke_yes("all-off".into()));
        d.until_doc("all off", Duration::from_secs(5), |doc| {
            doc.heaters.iter().all(|h| h.target == 0.0)
        });
        d.until("the question closed", Duration::from_secs(1), |s| {
            s.ask.is_empty()
        });
    });
}

/// Move: a jog before homing is refused by ks-printer (sent from a stale
/// screen, as the button is disabled there) and the refusal is shown;
/// Home all homes; each jog tap moves once by the step; motors off
/// clears the homing.
#[test]
fn move_homes_jogs_once_per_tap_and_shows_refusals() {
    let mut rig = Rig::up(22);
    rig.run(|d| {
        d.connected();
        d.ui(|app| app.set_screen(2));
        let doc = d.doc();
        assert!(!doc.machine.as_ref().unwrap().homed[0]);
        let s = d.seen();
        assert_eq!(s.notice, "", "{s:#?}");
        // X+ 10 mm while not homed: the screen disables it; the callback
        // is what a press would call.
        d.ui(|app| app.global::<ui::Actions>().invoke_jog(0, 1, 2));
        let s = d.until("refused", Duration::from_secs(5), |s| !s.notice.is_empty());
        assert_eq!(s.notice, "Jog X +10: not done.", "{s:#?}");
        assert!(!s.notice_detail.is_empty(), "{s:#?}");
        // Home all.
        d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
        d.until_doc("homed", Duration::from_secs(60), |doc| {
            doc.machine.as_ref().is_some_and(|m| m.homed == [true; 3])
        });
        d.until("idle again", Duration::from_secs(10), |s| !s.busy_motion);
        let x0 = d.doc().machine.unwrap().position[0].unwrap();
        // One tap of X+ at 10 mm: one move of 10 mm.
        d.ui(|app| app.global::<ui::Actions>().invoke_jog(0, 1, 2));
        d.until("sent", Duration::from_secs(1), |s| s.busy_motion);
        // Taps while it is in flight are not taken.
        d.ui(|app| {
            for _ in 0..3 {
                app.global::<ui::Actions>().invoke_jog(0, 1, 2);
            }
        });
        d.until("answered", Duration::from_secs(30), |s| !s.busy_motion);
        d.clock.sleep(Duration::from_secs(3));
        let x1 = d.doc().machine.unwrap().position[0].unwrap();
        assert!(
            (x1 - x0 - 10.0).abs() < 0.01,
            "one move of 10 mm: {x0} -> {x1}"
        );
        // Motors off.
        d.ui(|app| app.global::<ui::Actions>().invoke_motors_off());
        d.until_doc("motors off", Duration::from_secs(5), |doc| {
            doc.machine.as_ref().is_some_and(|m| m.homed == [false; 3])
        });
    });
}

/// Home's live tune as shown: Z offset, speed, flow, fan.
type Tune = (String, String, String, String);

/// A G-code file the simulated Ender 3 prints for a long while.
fn long_job(d: &Driver, dir: &Path) {
    let mut g = String::from("G28\nG90\n");
    for i in 0..400 {
        let x = if i % 2 == 0 { 20 } else { 200 };
        g.push_str(&format!("G1 X{x} Y{x} Z5 F600\n"));
    }
    let path = dir.join("long.gcode");
    std::fs::write(&path, g).unwrap();
    let id = d.local.start_job_path(&path);
    assert!(d.local.wait(Some(id), Duration::from_secs(5)).is_some());
    d.until("printing", Duration::from_secs(60), |s| {
        s.state.starts_with("Printing")
    });
}

/// The live tune while printing: Z offset, speed, flow and the part fan
/// set through ks-printer and shown from what it serves; then Cancel
/// asks, the stop withdraws the question, and a confirmed Cancel ends
/// the job.
#[test]
fn live_tune_and_cancel_with_a_question_while_printing() {
    let mut rig = Rig::up(23);
    let dir = rig.scratch.0.clone();
    rig.run(move |d| {
        d.connected();
        long_job(&d, &dir);
        let read = |d: &Driver| {
            let out = Arc::new(Mutex::new((
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            )));
            let o2 = out.clone();
            d.ui(move |app| {
                let p = app.global::<ui::Printer>();
                *o2.lock().unwrap() = (
                    p.get_z_offset().to_string(),
                    p.get_speed().to_string(),
                    p.get_flow().to_string(),
                    p.get_fan().to_string(),
                );
            });
            out.lock().unwrap().clone()
        };
        let until = |what: &str, f: &dyn Fn(&Tune) -> bool| {
            for _ in 0..400 {
                let v = read(&d);
                if f(&v) {
                    return;
                }
                d.clock.sleep(ms(50));
            }
            panic!("{what}: {:?} {:#?}", read(&d), d.seen());
        };
        until("served", &|v| v.1 == "100%" && v.2 == "100%" && v.3 == "0%");
        // Z offset +0.01 twice (one step in flight at a time).
        d.ui(|app| app.global::<ui::Actions>().invoke_z_adjust(1));
        d.until_doc("z +0.01", Duration::from_secs(5), |doc| {
            (doc.gcode_offset.z - 0.01).abs() < 1e-6
        });
        d.clock.sleep(ms(200));
        d.ui(|app| app.global::<ui::Actions>().invoke_z_adjust(1));
        d.until_doc("z +0.02", Duration::from_secs(5), |doc| {
            (doc.gcode_offset.z - 0.02).abs() < 1e-6
        });
        until("z shown", &|v| v.0 == "0.020");
        // Speed 110 % on the pad; flow +1 on its stepper; fan 50 %.
        d.ui(|app| app.global::<ui::Pad>().invoke_open_tune(0));
        d.clock.sleep(ms(600));
        d.keys(&[1, 1, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        until("speed", &|v| v.1 == "110%");
        d.ui(|app| app.global::<ui::Actions>().invoke_tune(1, 1));
        until("flow", &|v| v.2 == "101%");
        d.ui(|app| app.global::<ui::Pad>().invoke_open_tune(2));
        d.clock.sleep(ms(600));
        d.keys(&[5, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        // Up to 20 s: in the simulator, fan.set's answer came 11.5 s
        // after it was sent during these 18 s moves.
        until("fan", &|v| v.3 == "50%");
        // A factor out of range: refused on the display.
        d.ui(|app| app.global::<ui::Pad>().invoke_open_tune(0));
        d.clock.sleep(ms(600));
        d.keys(&[2, 0, 0, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        let s = d.seen();
        assert_eq!(s.pad_note, "2000%: above max 1000%", "{s:#?}");
        d.ui(|app| app.global::<ui::Pad>().invoke_close());
        // Cancel asks; the stop (sent) withdraws the question.
        d.ui(|app| app.global::<ui::Ask>().invoke_arm("cancel".into()));
        d.until("asked", Duration::from_secs(1), |s| s.ask == "cancel");
        d.clock.sleep(ms(600));
        // One tap on the stop arms it; the question stays.
        d.touch(726.0, 32.0);
        let s = d.until("armed", Duration::from_secs(1), |s| s.armed);
        assert_eq!(s.ask, "cancel", "{s:#?}");
        // The stop disarms after 3 s untouched; the question is withdrawn
        // after 10 s from asking.
        d.until("withdrawn", Duration::from_secs(11), |s| s.ask.is_empty());
        assert!(d.seen().state.starts_with("Printing"));
        // Asked again and answered: cancelled.
        d.ui(|app| app.global::<ui::Ask>().invoke_arm("cancel".into()));
        d.until("ready", Duration::from_secs(1), |s| s.ask_ready);
        d.ui(|app| app.global::<ui::Ask>().invoke_yes("cancel".into()));
        d.until_doc("cancelled", Duration::from_secs(30), |doc| {
            doc.job.as_ref().is_none_or(|j| j.state != "running")
        });
    });
}

/// A question is withdrawn when the stop is sent, by the stop alone:
/// Recover asked while halted, then two taps on the stop. The machine
/// stays halted with the same reason (its state gives no cause to
/// withdraw), and the question is gone; a tap where its answer was then
/// does nothing.
#[test]
fn the_stop_withdraws_an_open_question() {
    let mut rig = Rig::up(24);
    rig.run(move |d| {
        d.connected();
        d.stop_twice();
        let before = d.until("halted", Duration::from_secs(2), |s| s.halted);
        d.until("the guard ends", Duration::from_secs(4), |s| !s.guard);
        d.touch(720.0, 100.0);
        d.until("asked", Duration::from_secs(1), |s| s.ask == "recover");
        d.until("ready", Duration::from_secs(1), |s| s.ask_ready);
        d.stop_twice();
        let s = d.until("withdrawn", Duration::from_secs(1), |s| s.ask.is_empty());
        assert!(s.halted, "{s:#?}");
        assert_eq!(s.halt_title, before.halt_title, "the same halt");
        assert_eq!(d.summary(), Summary::Faulted);
        d.until("the guard ends", Duration::from_secs(4), |s| !s.guard);
        d.touch(RECOVER_YES.0, RECOVER_YES.1);
        d.clock.sleep(ms(1000));
        assert_eq!(d.summary(), Summary::Faulted, "no question: nothing sent");
    });
}

/// Recover asks first: the banner's Recover sends nothing; a tap
/// that misses the stop and lands on the question's answer while the
/// guard is on does not answer it; after the guard the answer recovers.
#[test]
fn recover_sends_nothing_until_answered_and_a_near_miss_cannot_answer() {
    let mut rig = Rig::up(25);
    rig.run(|d| {
        d.connected();
        d.stop_twice();
        d.until("halted", Duration::from_secs(2), |s| s.halted);
        d.until("the guard ends", Duration::from_secs(3), |s| !s.guard);
        // Recover: asks, sends nothing.
        d.touch(720.0, 100.0);
        d.until("asked", Duration::from_secs(1), |s| s.ask == "recover");
        d.until("ready", Duration::from_secs(1), |s| s.ask_ready);
        d.clock.sleep(ms(500));
        assert_eq!(d.summary(), Summary::Faulted, "asking sends nothing");
        // A tap on the stop (arms it, the guard starts), then a near miss
        // on the answer.
        d.touch(726.0, 32.0);
        d.until("armed", Duration::from_secs(1), |s| s.armed && s.guard);
        d.touch(RECOVER_YES.0, RECOVER_YES.1);
        let s = d.until("disarmed", Duration::from_secs(1), |s| !s.armed);
        assert_eq!(s.ask, "recover", "the question stays: {s:#?}");
        d.clock.sleep(ms(500));
        assert_eq!(
            d.summary(),
            Summary::Faulted,
            "the near miss did not answer"
        );
        // After the guard, the answer recovers.
        d.until("the guard ends", Duration::from_secs(3), |s| !s.guard);
        d.touch(RECOVER_YES.0, RECOVER_YES.1);
        d.until("recovered", Duration::from_secs(10), |s| !s.halted);
        assert_ne!(d.summary(), Summary::Faulted);
    });
}

/// Two "to be sure" taps on Recover, 0.6 s apart, after the guard: the
/// first asks, the second lands on Keep, which takes Recover's whole
/// place: the machine stays halted. Across Recover's width.
#[test]
fn two_taps_on_recover_leave_the_machine_halted() {
    let mut rig = Rig::up(34);
    rig.run(|d| {
        d.connected();
        d.stop_twice();
        d.until("halted", Duration::from_secs(2), |s| s.halted);
        d.until("the guard ends", Duration::from_secs(4), |s| !s.guard);
        // Recover: 638..788 x 74..126 at 800 x 480.
        for (x, y) in [
            (640.0, 100.0),
            (660.0, 80.0),
            (675.0, 120.0),
            (786.0, 100.0),
        ] {
            d.touch(x, y);
            let s = d.until("asked", Duration::from_secs(1), |s| s.ask == "recover");
            assert!(!s.ask_ready);
            d.clock.sleep(ms(600));
            d.touch(x, y);
            d.clock.sleep(ms(1500));
            assert_eq!(d.summary(), Summary::Faulted, "({x}, {y}): recovered");
            let s = d.seen();
            assert_eq!(s.ask, "", "({x}, {y}): Keep withdrew it: {s:#?}");
        }
    });
}

/// Two taps on All heaters off, 0.6 s apart: the first asks, the second
/// lands on Keep, which takes the button's whole place: the bed stays on.
/// Across the button's width.
#[test]
fn two_taps_on_all_heaters_off_leave_the_bed_on() {
    let mut rig = Rig::up(35);
    rig.run(|d| {
        d.connected();
        d.ui(|app| app.set_screen(3));
        let id = d
            .local
            .send(Call::HeaterSetTarget(kiseki_api::HeaterSetTargetParams {
                heater: "bed".into(),
                target: 50.0,
            }));
        assert!(d.local.wait(Some(id), Duration::from_secs(5)).is_some());
        d.until("bed shown", Duration::from_secs(3), |s| {
            s.targets.iter().any(|t| t == "50")
        });
        // The button: 92..468 x 412..464 at 800 x 480.
        for x in [94.0, 200.0, 280.0, 380.0, 466.0] {
            d.touch(x, 438.0);
            d.until("asked", Duration::from_secs(1), |s| s.ask == "all-off");
            d.clock.sleep(ms(600));
            d.touch(x, 438.0);
            d.clock.sleep(ms(1500));
            assert_eq!(d.target("bed"), 50.0, "x {x}: turned off");
            assert_eq!(d.seen().ask, "", "x {x}: Keep withdrew it");
        }
    });
}

/// A send that fails (the socket has no room to write; reads still
/// work) is refused with the rest of its batch: both targets of Preheat
/// are said not sent, the connection is made again, every slot is free,
/// and a target set afterwards on the pad is sent.
#[test]
fn a_failed_send_refuses_its_whole_batch_and_frees_the_slot() {
    let mut rig = Rig::up(31);
    rig.run(|d| {
        d.connected();
        d.wires.send_cut.store(true, Ordering::SeqCst);
        d.ui(|app| app.global::<ui::Actions>().invoke_preheat(0));
        d.until("lost", Duration::from_secs(2), |s| s.link != "Up");
        let s = d.until("back", Duration::from_secs(10), |s| s.link == "Up");
        assert_eq!(
            s.notice, "hotend target 215°, bed target 60°: not done.",
            "{s:#?}"
        );
        assert!(s.notice_detail.starts_with("not sent ("), "{s:#?}");
        assert_eq!(s.busy, [false; 7], "{s:#?}");
        assert_eq!(d.target("hotend"), 0.0);
        d.ui(|app| {
            app.set_screen(3);
            app.global::<ui::Pad>().invoke_open_heater("hotend".into());
        });
        d.clock.sleep(ms(600));
        d.keys(&[5, 0]);
        d.ui(|app| app.global::<ui::Pad>().invoke_set());
        d.until_doc("the target after", Duration::from_secs(5), |doc| {
            doc.heaters
                .iter()
                .any(|h| h.name == "hotend" && h.target == 50.0)
        });
    });
}

/// An answer that arrives while the session takes a new pace of the
/// objects (the backlight dims, then lights) frees its slot: a Z offset
/// step asked in the same turn as each change, then another.
#[test]
fn an_answer_during_a_new_pace_frees_its_slot() {
    let mut rig = Rig::up(32);
    rig.run(|d| {
        d.connected();
        let mut z = 0.0;
        for dim in [true, false] {
            let flag = d.wires.dimmed.clone();
            d.ui(move |app| {
                flag.store(dim, Ordering::SeqCst);
                app.global::<ui::Actions>().invoke_z_adjust(1);
            });
            z += 0.01;
            d.until_doc("the step", Duration::from_secs(5), |doc| {
                (doc.gcode_offset.z - z).abs() < 1e-6
            });
            d.until("the slot free", Duration::from_secs(3), |s| !s.busy[2]);
            d.ui(|app| app.global::<ui::Actions>().invoke_z_adjust(1));
            z += 0.01;
            d.until_doc("another step", Duration::from_secs(5), |doc| {
                (doc.gcode_offset.z - z).abs() < 1e-6
            });
            d.until("the slot free again", Duration::from_secs(3), |s| {
                !s.busy[2]
            });
        }
    });
}

/// The connection lost with a request sent and not answered (Home all
/// running): the line says it may have been done, the slot is free, and
/// once the connection is back the line is still there and the same
/// slot sends again.
#[test]
fn a_request_lost_before_its_answer_is_said_and_frees_its_slot() {
    let mut rig = Rig::up(36);
    rig.run(|d| {
        d.connected();
        d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
        d.until("sent", Duration::from_secs(1), |s| s.busy_motion);
        d.clock.sleep(ms(200));
        d.wires.session_cut.store(true, Ordering::SeqCst);
        let s = d.until("lost", Duration::from_secs(2), |s| s.link == "Lost");
        assert_eq!(s.notice, "Home all: not done.", "{s:#?}");
        assert!(
            s.notice_detail.contains("lost before the answer")
                && s.notice_detail.contains("it may have been done"),
            "{s:#?}"
        );
        assert_eq!(s.busy, [false; 7], "{s:#?}");
        d.wires.session_cut.store(false, Ordering::SeqCst);
        let s = d.until("back", Duration::from_secs(10), |s| s.link == "Up");
        assert_eq!(s.notice, "Home all: not done.", "still said: {s:#?}");
        d.until_doc("homed", Duration::from_secs(60), |doc| {
            doc.machine.as_ref().is_some_and(|m| m.homed == [true; 3])
        });
        d.ui(|app| app.global::<ui::Actions>().invoke_motors_off());
        d.until_doc("motors off", Duration::from_secs(5), |doc| {
            doc.machine.as_ref().is_some_and(|m| m.homed == [false; 3])
        });
    });
}

/// Whatever happens to the requests in flight (a send failing, the
/// connection lost and made again, the backlight dimming and lighting,
/// answers and refusals), no slot stays busy: after seeded random runs of
/// them, once the connection is back and quiet, every slot is free and
/// a request of each kind used is sent and done.
#[test]
fn no_slot_stays_busy_whatever_happens() {
    let mut rig = Rig::up(37);
    rig.run(|d| {
        d.connected();
        for seed in [1_u64, 2, 3] {
            let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut next = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let mut log = Vec::new();
            for _ in 0..40 {
                let op = next(8);
                log.push(op);
                match op {
                    0 => {
                        let dir = if next(2) == 0 { 1 } else { -1 };
                        d.ui(move |app| app.global::<ui::Actions>().invoke_z_adjust(dir));
                    }
                    1 => {
                        let i = next(3) as i32;
                        d.ui(move |app| app.global::<ui::Actions>().invoke_preheat(i));
                    }
                    // Refused by the daemon: not homed.
                    2 => d.ui(|app| app.global::<ui::Actions>().invoke_jog(2, 1, 0)),
                    3 => d.wires.send_cut.store(true, Ordering::SeqCst),
                    4 => {
                        d.wires.session_cut.store(true, Ordering::SeqCst);
                        d.clock.sleep(ms(100 + 100 * next(10)));
                        d.wires.session_cut.store(false, Ordering::SeqCst);
                    }
                    5 => {
                        let flag = d.wires.dimmed.clone();
                        let dim = next(2) == 0;
                        d.ui(move |app| {
                            flag.store(dim, Ordering::SeqCst);
                            app.global::<ui::Actions>().invoke_z_adjust(1);
                        });
                    }
                    6 => {
                        let dir = if next(2) == 0 { 1 } else { -1 };
                        d.ui(move |app| app.global::<ui::Actions>().invoke_tune(2, dir));
                    }
                    _ => d.clock.sleep(ms(50 * next(8))),
                }
            }
            d.wires.send_cut.store(false, Ordering::SeqCst);
            d.wires.session_cut.store(false, Ordering::SeqCst);
            d.wires.dimmed.store(false, Ordering::SeqCst);
            d.until("back", Duration::from_secs(20), |s| s.link == "Up");
            let s = d.until("quiet", Duration::from_secs(5), |s| s.busy == [false; 7]);
            assert_eq!(s.busy, [false; 7], "seed {seed}: {log:?}");
            // Each slot used sends again.
            let z = d.doc().gcode_offset.z;
            d.ui(|app| app.global::<ui::Actions>().invoke_z_adjust(1));
            d.until_doc("z", Duration::from_secs(5), |doc| {
                (doc.gcode_offset.z - z - 0.01).abs() < 1e-6
            });
            d.ui(|app| app.global::<ui::Actions>().invoke_preheat(1));
            d.until_doc("preheat", Duration::from_secs(5), |doc| {
                doc.heaters
                    .iter()
                    .any(|h| h.name == "bed" && h.target == 80.0)
            });
            d.until("quiet again", Duration::from_secs(5), |s| {
                s.busy == [false; 7]
            });
            d.ui(|app| app.global::<ui::Actions>().invoke_preheat(0));
            d.until_doc("preheat back", Duration::from_secs(5), |doc| {
                doc.heaters
                    .iter()
                    .any(|h| h.name == "bed" && h.target == 60.0)
            });
            d.until("quiet at the end", Duration::from_secs(5), |s| {
                s.busy == [false; 7]
            });
        }
    });
}

/// The rows of Files' list and More's macro list on the medium layout,
/// and the buttons under the file and machine panels.
fn file_row(i: usize) -> (f32, f32) {
    (250.0, 139.0 + 54.0 * i as f32)
}
fn macro_row(i: usize) -> (f32, f32) {
    (300.0, 220.0 + 54.0 * i as f32)
}
const PRINT: (f32, f32) = (562.0, 431.0);
const DELETE: (f32, f32) = (708.0, 431.0);
const RECONNECT: (f32, f32) = (276.0, 431.0);
const RELOAD: (f32, f32) = (622.0, 431.0);
/// The answer of a question on the file or machine panel.
const ANSWER: (f32, f32) = (715.0, 367.0);

/// Files on the simulated Ender 3: Print a file opens the list the
/// daemon serves; a file is chosen by a tap; Print asks, an early answer
/// is not taken, a file added meanwhile withdraws the question, and the
/// answer prints exactly that file; Delete asks and deletes it.
#[test]
fn files_print_and_delete() {
    let mut rig = Rig::with(
        11,
        "",
        &[("a.gcode", "G4 P1000\n"), ("b.gcode", "G4 P4000\n")],
        kiseki_gui::defaults::Choices::default(),
    );
    let dir = rig.scratch.0.clone();
    rig.run(move |d| {
        d.connected();
        d.touch(214.0, 426.0);
        let s = d.until("the files listed", Duration::from_secs(5), |s| {
            s.screen == 1 && s.files.len() == 2
        });
        assert_eq!(s.files, vec!["a.gcode", "b.gcode"]);
        d.touch(file_row(1).0, file_row(1).1);
        d.until("b chosen", Duration::from_secs(2), |s| {
            s.chosen == "b.gcode"
        });
        d.touch(PRINT.0, PRINT.1);
        d.until("print asked", Duration::from_secs(2), |s| s.ask == "print");
        // An answer before 500 ms is not taken.
        d.touch(ANSWER.0, ANSWER.1);
        assert_eq!(d.seen().ask, "print");
        assert!(d.doc().job.is_none());
        // A file added and listed: the question goes.
        std::fs::write(dir.join("c.gcode"), "G4 P1\n").unwrap();
        d.local.call(Call::FilesList).unwrap();
        d.until("withdrawn by the new list", Duration::from_secs(3), |s| {
            s.ask.is_empty() && s.files.len() == 3
        });
        assert_eq!(d.seen().chosen, "b.gcode", "still chosen");
        d.touch(PRINT.0, PRINT.1);
        d.until("asked again", Duration::from_secs(2), |s| s.ask == "print");
        d.clock.sleep(ms(600));
        d.touch(ANSWER.0, ANSWER.1);
        d.until_doc("b printing", Duration::from_secs(5), |doc| {
            doc.job.as_ref().is_some_and(|j| j.name == "b.gcode")
        });
        d.until_doc("the job done", Duration::from_secs(30), |doc| {
            doc.summary == Summary::Idle
        });
        // Delete a.gcode.
        d.until("print free", Duration::from_secs(5), |s| !s.busy[5]);
        d.touch(file_row(0).0, file_row(0).1);
        d.until("a chosen", Duration::from_secs(2), |s| {
            s.chosen == "a.gcode"
        });
        d.touch(DELETE.0, DELETE.1);
        d.until("delete asked", Duration::from_secs(2), |s| {
            s.ask == "delete"
        });
        d.clock.sleep(ms(600));
        d.touch(ANSWER.0, ANSWER.1);
        let s = d.until("a gone", Duration::from_secs(5), |s| {
            s.files == ["b.gcode", "c.gcode"]
        });
        assert_eq!(s.chosen, "", "no longer chosen");
        assert!(!dir.join("a.gcode").exists());
        assert!(dir.join("b.gcode").exists());
        assert_eq!(s.notice, "", "{s:?}");
    });
}

/// More on the simulated Ender 3 with two macros and the settings'
/// choices (a macro button on Home, Reconnect without a question): the
/// macro list from the daemon, a macro that needs a parameter not run, a
/// drag over the list running nothing, a tap running the other; the
/// Home button running it again; Reload config asked, answered and
/// refused (this daemon has no file to read again) with the daemon's
/// reason; Reconnect sent at once; the events listed.
#[test]
fn more_macros_machine_and_events() {
    let mut choices = kiseki_gui::defaults::Choices {
        home_macros: vec![kiseki_gui::defaults::HomeMacro {
            name: "GUI_FAN".into(),
            label: "Fan on".into(),
            ask: false,
        }],
        ..Default::default()
    };
    choices.confirm.reconnect = false;
    let more = r#"
gcode-macro "GUI_FAN" {
    description "The part fan on"
    gcode "M106 S255"
}
gcode-macro "GUI_NEEDS" {
    param "N" type="number"
    gcode "M117 {N}"
}
"#;
    let mut rig = Rig::with(12, more, &[], choices);
    rig.run(move |d| {
        d.connected();
        let fan = |d: &Driver| d.doc().fans.first().map_or(0.0, |f| f.duty);
        assert_eq!(fan(&d), 0.0);
        // More: the rail's last entry.
        d.touch(37.0, 445.0);
        let s = d.until("the macros", Duration::from_secs(5), |s| {
            s.screen == 5 && s.macros.len() == 2
        });
        assert_eq!(s.macros, vec!["GUI_FAN", "GUI_NEEDS"]);
        d.clock.sleep(ms(600));
        d.touch(macro_row(1).0, macro_row(1).1);
        d.clock.sleep(ms(500));
        assert_eq!(fan(&d), 0.0);
        assert!(!d.seen().busy_more[1], "GUI_NEEDS sent nothing");
        // A drag from the first row down over the second.
        let (x, y) = macro_row(0);
        d.touches.input(Input::Press { x, y });
        for i in 1..=6 {
            d.clock.sleep(ms(20));
            d.touches.input(Input::Move {
                x,
                y: y + 10.0 * i as f32,
            });
        }
        d.touches.input(Input::Release { x, y: y + 60.0 });
        d.clock.sleep(ms(500));
        assert_eq!(fan(&d), 0.0, "a drag ran a macro");
        d.touch(x, y);
        d.until_doc("the fan on", Duration::from_secs(5), |doc| {
            doc.fans.first().is_some_and(|f| f.duty > 0.99)
        });
        d.until("the macro answered", Duration::from_secs(5), |s| {
            !s.busy_more[1]
        });
        // The fan off again; Home's button runs the macro.
        d.local
            .call(Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: "M107".into(),
            }))
            .unwrap();
        d.until_doc("the fan off", Duration::from_secs(5), |doc| {
            doc.fans.first().is_some_and(|f| f.duty == 0.0)
        });
        d.touch(37.0, 100.0);
        d.until("home", Duration::from_secs(2), |s| s.screen == 0);
        // Home's buttons take nothing for 500 ms after it appeared.
        d.clock.sleep(ms(600));
        d.ui(|app| app.global::<ui::Lists>().invoke_home_macro(0));
        d.until_doc("the fan on from Home", Duration::from_secs(5), |doc| {
            doc.fans.first().is_some_and(|f| f.duty > 0.99)
        });
        // The machine page: Reload asks; Reconnect does not (settings).
        d.touch(37.0, 445.0);
        d.until("more", Duration::from_secs(2), |s| s.screen == 5);
        d.touch(338.0, 96.0);
        d.until("machine page", Duration::from_secs(2), |s| s.page == 2);
        d.until("the macro free", Duration::from_secs(5), |s| {
            !s.busy_more[1]
        });
        d.touch(RELOAD.0, RELOAD.1);
        d.until("reload asked", Duration::from_secs(2), |s| {
            s.ask == "reload"
        });
        d.clock.sleep(ms(600));
        d.touch(ANSWER.0, ANSWER.1);
        d.until("reload answered", Duration::from_secs(30), |s| {
            !s.busy_more[2] && s.ask.is_empty()
        });
        d.until_doc("idle after the reload", Duration::from_secs(30), |doc| {
            doc.summary == Summary::Idle
        });
        // This daemon was given its config, not a file to read again:
        // the refusal is shown with its reason.
        let s = d.seen();
        assert_eq!(s.notice, "Reload the config: not done.", "{s:?}");
        assert!(s.notice_detail.contains("no config file"), "{s:?}");
        d.touch(RECONNECT.0, RECONNECT.1);
        assert_eq!(d.seen().ask, "", "Reconnect does not ask (settings)");
        d.until("reconnect answered", Duration::from_secs(30), |s| {
            !s.busy_more[2]
        });
        d.until_doc("idle after the reconnect", Duration::from_secs(30), |doc| {
            doc.summary == Summary::Idle
        });
        let s = d.seen();
        assert!(!s.notice.starts_with("Reconnect"), "{s:?}");
        // The events page lists the daemon's events.
        // (The refusal's line, 36 px, sits above the page: the tabs are
        // lower while it shows.)
        d.touch(509.0, if s.notice.is_empty() { 96.0 } else { 132.0 });
        d.until("events page", Duration::from_secs(5), |s| s.page == 3);
        d.until("events", Duration::from_secs(5), |s| {
            s.page == 3 && s.events > 0
        });
    });
}

/// Halted by the stop, Reconnect asks whatever `confirm reconnect=`
/// says, and its question says it may clear the halt but not a STOP's:
/// answered, the daemon reconnects and stays halted (the stop's halt is
/// latched).
#[test]
fn reconnect_while_halted_asks_and_a_stop_stays_halted() {
    let mut choices = kiseki_gui::defaults::Choices::default();
    choices.confirm.reconnect = false;
    let mut rig = Rig::with(13, "", &[], choices);
    rig.run(move |d| {
        d.connected();
        d.touch(726.0, 32.0);
        d.until("armed", Duration::from_secs(1), |s| s.armed);
        d.touch(700.0, 20.0);
        d.until("halted", Duration::from_secs(2), |s| s.halted);
        assert_eq!(d.summary(), Summary::Faulted);
        d.ui(|app| app.global::<ui::Ask>().invoke_arm("reconnect".into()));
        let s = d.until("asked", Duration::from_secs(1), |s| s.ask == "reconnect");
        assert_eq!(d.summary(), Summary::Faulted, "asking sends nothing: {s:?}");
        let text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let t2 = text.clone();
        d.ui(move |app| {
            *t2.lock().unwrap() = app.global::<ui::Ask>().get_text().to_string();
        });
        assert!(
            text.lock()
                .unwrap()
                .contains("may clear the halt (not a STOP's)"),
            "{text:?}"
        );
        d.clock.sleep(ms(600));
        d.ui(|app| app.global::<ui::Ask>().invoke_yes("reconnect".into()));
        d.until("reconnect answered", Duration::from_secs(30), |s| {
            !s.busy_more[2] && s.ask.is_empty()
        });
        d.clock.sleep(ms(1000));
        assert_eq!(
            d.summary(),
            Summary::Faulted,
            "a STOP's halt stays after a reconnect"
        );
    });
}

/// Calibrate's eddy step, running line and why the probing starts are
/// disabled, as the screens show them.
fn cal(d: &Driver) -> (i32, String, String) {
    d.get(|app| {
        let c = app.global::<ui::Calib>();
        (
            c.get_step(),
            c.get_running().to_string(),
            c.get_why_probe().to_string(),
        )
    })
}

/// Ask `key` from its button and answer it 0.6 s later, as two taps do.
fn ask_and_answer(d: &Driver, key: &'static str) {
    d.clock.sleep(ms(600));
    d.ui(move |app| app.global::<ui::Ask>().invoke_arm(key.into()));
    assert_eq!(d.get(|a| a.global::<ui::Ask>().get_key().to_string()), key);
    d.clock.sleep(ms(600));
    d.ui(move |app| app.global::<ui::Ask>().invoke_yes(key.into()));
}

/// Tap a heater step's button `i` (0 left, 1 right) and wait out the
/// new step.
fn heat_go(d: &Driver, i: i32) {
    d.clock.sleep(ms(600));
    d.ui(move |app| app.global::<ui::Calib>().invoke_go(i));
    d.clock.sleep(ms(600));
}

/// The eddy probe's guided session from the panel on the simulated
/// Ender 3, each step as the daemon's state says it, then a bed mesh
/// measured and shown, then a heater fit started and aborted (the
/// heater off, the machine not halted).
#[test]
fn calibrate_the_eddy_probe_measure_a_mesh_and_abort_a_fit() {
    // The config in the temporary directory, so the calibration is
    // saved beside it, not beside the fixture in the repository.
    let mut rig = Rig::with(
        31,
        "// the eddy calibration is saved beside this file\n",
        &[],
        kiseki_gui::defaults::Choices::default(),
    );
    rig.run(|d| {
        d.connected();
        d.ui(|app| app.set_screen(4));
        d.clock.sleep(ms(700));
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(2);
            c.invoke_opened();
        });
        let step = |d: &Driver, n: i32| {
            let end = d.clock.now() + Duration::from_secs(300);
            while cal(d).0 != n {
                assert!(d.clock.now() < end, "step {n}: {:?}", cal(d));
                d.clock.sleep(ms(100));
            }
        };
        step(&d, 1);
        ask_and_answer(&d, "eddy-home");
        step(&d, 2);
        let doc = d.doc();
        assert!(doc.machine.as_ref().unwrap().homed[0..2] == [true, true]);
        ask_and_answer(&d, "eddy-start");
        step(&d, 3);
        assert!(d.doc().eddy.unwrap().session.is_some());
        // Lower the nozzle with the Z keys until the paper drags.
        d.clock.sleep(ms(600));
        for (key, mm) in [(0, 1.0), (1, 0.1), (2, 0.01)] {
            while d.height() > mm * 1.2 {
                let h = d.height();
                d.ui(move |app| app.global::<ui::Calib>().invoke_z(key));
                let end = d.clock.now() + Duration::from_secs(30);
                while d.height() > h - mm * 0.5 || d.get(|a| a.global::<ui::Calib>().get_moving()) {
                    assert!(
                        d.clock.now() < end,
                        "a Z key did not move: {} {:?} {:?} {:?}",
                        d.height(),
                        cal(&d),
                        d.seen().notice_detail,
                        d.get(|a| {
                            let c = a.global::<ui::Calib>();
                            (c.get_why_eddy().to_string(), c.get_ready(), c.get_moving())
                        })
                    );
                    d.clock.sleep(ms(50));
                }
            }
        }
        assert!(d.height() < 0.03, "{}", d.height());
        ask_and_answer(&d, "eddy-accept");
        step(&d, 5);
        let e = d.doc().eddy.unwrap();
        assert!(e.last_result.as_ref().unwrap().ok, "{e:?}");
        let fixture = root().join("configs/printers/ender3-skr-mini-test-fixture.saved-data.kdl");
        assert!(!fixture.exists(), "saved beside the repository's fixture");
        ask_and_answer(&d, "eddy-home-z");
        step(&d, 6);
        assert!(d.doc().machine.unwrap().homed[2]);

        // The mesh.
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(0);
            c.invoke_opened();
        });
        ask_and_answer(&d, "mesh");
        d.until_doc("measuring", Duration::from_secs(30), |doc| {
            doc.queue.running.is_some()
        });
        let end = d.clock.now() + Duration::from_secs(30);
        while cal(&d).1 != "Measuring the bed mesh" {
            assert!(d.clock.now() < end, "{:?}", cal(&d));
            d.clock.sleep(ms(100));
        }
        assert!(cal(&d).2.contains("one at a time"));
        // Each point's line names the mesh once, after the label.
        let mut points = Vec::new();
        while d.doc().queue.running.is_some() {
            let (_, p, _, _) = cal_line(&d);
            if !p.is_empty() && points.last() != Some(&p) {
                points.push(p);
            }
            assert!(d.clock.now() < end + Duration::from_secs(600), "{points:?}");
            d.clock.sleep(ms(200));
        }
        assert!(
            points
                .iter()
                .any(|p| p.starts_with("point ") && p.contains('/')),
            "{points:?}"
        );
        assert!(
            points.iter().all(|p| !p.contains("bed-mesh")),
            "the operation's name again: {points:?}"
        );
        d.until_doc("measured", Duration::from_secs(600), |doc| {
            doc.queue.running.is_none()
        });
        // The page's line: the mesh's range (not a part of the report).
        let end = d.clock.now() + Duration::from_secs(5);
        while !cal_line(&d).3.starts_with("Range ") {
            assert!(d.clock.now() < end, "{:?}", cal_line(&d));
            d.clock.sleep(ms(100));
        }
        let end = d.clock.now() + Duration::from_secs(10);
        while d.get(|a| a.global::<ui::Calib>().get_cols()) == 0 {
            assert!(d.clock.now() < end, "no grid");
            d.clock.sleep(ms(100));
        }
        let (cols, rows, n) = d.get(|a| {
            let c = a.global::<ui::Calib>();
            (
                c.get_cols(),
                c.get_rows(),
                slint::Model::row_count(&c.get_cells()),
            )
        });
        assert_eq!((cols * rows) as usize, n);
        let end = d.clock.now() + Duration::from_secs(5);
        while !cal(&d).1.is_empty() {
            assert!(d.clock.now() < end, "still shown running: {:?}", cal(&d));
            d.clock.sleep(ms(100));
        }

        // A heater fit, aborted: the heater off, no halt.
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(4);
            c.invoke_opened();
        });
        heat_go(&d, 1);
        ask_and_answer(&d, "fit");
        let end = d.clock.now() + Duration::from_secs(30);
        while cal(&d).1 != "Calibrating a heater" {
            assert!(d.clock.now() < end, "{:?}", cal(&d));
            d.clock.sleep(ms(100));
        }
        assert_eq!(
            d.get(|a| a.global::<ui::Calib>().get_abort_text().to_string()),
            "Abort"
        );
        d.ui(|app| app.global::<ui::Calib>().invoke_abort());
        d.until_doc("aborted", Duration::from_secs(30), |doc| {
            doc.queue.running.is_none()
        });
        let doc = d.doc();
        assert_eq!(doc.summary, Summary::Idle, "an aborted fit does not halt");
        assert_eq!(d.target("hotend"), 0.0);
        let s = d.until("said", Duration::from_secs(5), |s| !s.notice.is_empty());
        assert!(s.notice.starts_with("Calibrate hotend at 215°"), "{s:#?}");
        let end = d.clock.now() + Duration::from_secs(5);
        while !cal(&d).1.is_empty() {
            assert!(d.clock.now() < end, "still shown running: {:?}", cal(&d));
            d.clock.sleep(ms(100));
        }
    });
}

/// The stepped page's title and full text.
fn step_page(d: &Driver) -> (String, String) {
    d.get(|a| {
        let c = a.global::<ui::Calib>();
        (c.get_head().to_string(), c.get_body().to_string())
    })
}

/// Wait until the stepped page says what `f` wants.
fn until_step(d: &Driver, what: &str, max: u64, f: impl Fn(&str, &str) -> bool) {
    let end = d.clock.now() + Duration::from_secs(max);
    loop {
        let (head, body) = step_page(d);
        if f(&head, &body) {
            return;
        }
        assert!(
            d.clock.now() < end,
            "{what}: {head:?} {body:?} {:?} {:?}",
            cal(d),
            d.seen().notice_detail
        );
        d.clock.sleep(ms(100));
    }
}

/// A PID calibration of the hotend from the panel, step by step: its
/// result saved and in use, then the aggressive gains, saved and in use
/// instead of the standard ones.
#[test]
fn a_pid_calibration_is_saved_and_its_aggressive_gains_are_used() {
    let mut rig = Rig::up(47);
    let saved = rig.scratch.config().with_extension("saved-data.kdl");
    rig.run(move |d| {
        d.connected();
        d.ui(|app| app.set_screen(4));
        d.clock.sleep(ms(700));
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(4);
            c.invoke_opened();
        });
        d.clock.sleep(ms(600));
        assert_eq!(step_page(&d).0, "Step 1 of 4: Heater");
        d.ui(|app| app.global::<ui::Calib>().invoke_method(1));
        heat_go(&d, 1);
        assert_eq!(step_page(&d).0, "Step 2 of 4: Hotend");
        ask_and_answer(&d, "fit");
        until_step(&d, "running", 30, |h, _| h == "Step 3 of 4: Hotend");
        until_step(&d, "the result", 1800, |h, b| {
            h == "Step 4 of 4: Hotend"
                && b.starts_with("Saved and in use.")
                && b.contains("Standard gains: P ")
        });
        assert_eq!(d.target("hotend"), 0.0, "it ends with the heater off");
        let standard = std::fs::read_to_string(&saved).unwrap();
        assert!(standard.contains("control \"pid\""), "{standard}");
        let control = |d: &Driver| {
            let doc = d.doc();
            let h = doc.heaters.iter().find(|h| h.name == "hotend").unwrap();
            h.control.clone()
        };
        assert_eq!(control(&d).as_deref(), Some("pid"));

        ask_and_answer(&d, "gains");
        until_step(&d, "the aggressive gains", 30, |_, b| {
            b.starts_with("Saved and in use.") && b.contains("Aggressive gains: P ")
        });
        let aggressive = std::fs::read_to_string(&saved).unwrap();
        assert!(aggressive.contains("control \"pid\""), "{aggressive}");
        assert_ne!(aggressive, standard, "the other gains are saved");
        assert_eq!(control(&d).as_deref(), Some("pid"));
        assert_eq!(d.summary(), Summary::Idle);
    });
}

/// The load cell's page from the first reading to the last homing: each
/// step offers the next, and the measured delay is saved and in use.
#[test]
fn the_load_cell_is_read_homed_and_its_delay_measured() {
    let mut rig = Rig::on(53, LOAD_CELL);
    let saved = rig.scratch.config().with_extension("saved-data.kdl");
    rig.run(move |d| {
        d.connected();
        d.ui(|app| app.set_screen(4));
        d.clock.sleep(ms(700));
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(5);
            c.invoke_opened();
        });
        d.clock.sleep(ms(600));
        assert_eq!(step_page(&d).0, "Step 1 of 4: Reading");
        // Nothing moves: no question.
        heat_go(&d, 0);
        until_step(&d, "a reading", 60, |h, b| {
            h == "Step 2 of 4: Home" && b.contains("spread") && b.contains("Next: home all")
        });
        ask_and_answer(&d, "home-all");
        until_step(&d, "homed", 300, |h, _| h == "Step 3 of 4: Delay");
        assert_eq!(d.doc().machine.unwrap().homed, [true; 3]);
        d.until_doc("idle", Duration::from_secs(30), |doc| {
            doc.queue.running.is_none()
        });
        ask_and_answer(&d, "cell-delay");
        until_step(&d, "the delay", 600, |h, b| {
            h == "Step 4 of 4: Home Z again" && b.contains("saved to") && b.contains("in force")
        });
        d.until_doc("Z no longer homed", Duration::from_secs(5), |doc| {
            doc.queue.running.is_none()
                && doc.machine.as_ref().unwrap().homed == [true, true, false]
        });
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains("load-cell"), "{text}");
        ask_and_answer(&d, "home-z");
        until_step(&d, "done", 300, |h, _| h == "Load cell: done");
        assert_eq!(d.summary(), Summary::Idle);
    });
}

/// The nozzle really rests on the simulated bed: the daemon refuses to
/// home, once; the page, and Home on another screen, then lead to the
/// lift, and only after it Z homes.
#[test]
fn a_nozzle_resting_on_the_bed_is_lifted_before_z_homes() {
    let mut rig = Rig::on(54, LOAD_CELL);
    rig.run(move |d| {
        d.connected();
        d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
        d.until_doc("homed", Duration::from_secs(300), |doc| {
            doc.queue.running.is_none() && doc.machine.as_ref().unwrap().homed == [true; 3]
        });
        // Down to the bed, then 0.3 mm into it.
        for call in [
            Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: "G1 Z0 F300".into(),
            }),
            Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: "FORCE_MOVE Z=-0.3".into(),
            }),
        ] {
            d.local.call_within(call, Duration::from_secs(60)).unwrap();
        }
        let deepest = |d: &Driver, reset: bool| {
            let sim = d.sim.lock().unwrap();
            let cell = sim.as_ref().unwrap().load_cells()[0].clone();
            let mut c = cell.lock().unwrap();
            if reset {
                c.max_penetration = 0.0;
            }
            c.max_penetration
        };
        d.clock.sleep(ms(500));
        deepest(&d, true);
        d.clock.sleep(ms(500));
        let rests = deepest(&d, false);
        assert!(rests > 0.2, "in the bed: {rests}");
        d.ui(|app| app.set_screen(4));
        d.clock.sleep(ms(700));
        d.ui(|app| {
            let c = app.global::<ui::Calib>();
            c.set_page(5);
            c.invoke_opened();
        });
        heat_go(&d, 0);
        until_step(&d, "a reading", 60, |h, _| h == "Step 2 of 4: Home");
        ask_and_answer(&d, "home-z");
        until_step(&d, "the refusal", 60, |h, b| {
            h == "Lift Z first" && b.contains("may rest on the bed")
        });
        // The daemon would not refuse again: Home elsewhere sends nothing.
        d.ui(|app| app.set_screen(0));
        d.clock.sleep(ms(700));
        d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
        d.clock.sleep(Duration::from_secs(3));
        assert_eq!(d.get(|a| a.get_screen()), 4);
        assert_eq!(step_page(&d).0, "Lift Z first");
        assert!(!d.doc().machine.unwrap().homed[2]);
        assert!(deepest(&d, false) <= rests + 0.002, "pressed further");
        ask_and_answer(&d, "lift-z");
        until_step(&d, "lifted", 30, |h, _| h == "Step 2 of 4: Home");
        let gap = d.sim.lock().unwrap().as_ref().unwrap().bed_gap().unwrap();
        assert!((1.5..=2.0).contains(&gap), "2 mm up from the press: {gap}");
        let home = d.get(|a| a.global::<ui::Calib>().get_key().to_string());
        // (The refused homing left no axis homed.)
        assert_eq!(home, "home-all");
        ask_and_answer(&d, "home-all");
        until_step(&d, "homed", 300, |h, _| h == "Step 3 of 4: Delay");
        assert_eq!(d.doc().machine.unwrap().homed, [true; 3]);
        assert_eq!(d.summary(), Summary::Idle);
    });
}

/// A heater fit started elsewhere (another client) is shown with its
/// Abort; it stays shown across a lost and re-made session, and Abort
/// on the panel ends it without a halt.
#[test]
fn a_fit_started_elsewhere_is_shown_across_a_reconnect_and_aborted() {
    let mut rig = Rig::up(32);
    let other = rig.local();
    rig.run(move |d| {
        d.connected();
        d.ui(|app| app.set_screen(4));
        let clock = d.clock.clone();
        let fit = clock
            .spawn("other client", move || {
                other.call_within(
                    Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
                        heater: "hotend".into(),
                        target: 200.0,
                        fan: None,
                        method: kiseki_api::HeaterCalibrateMethod::Model,
                    }),
                    Duration::from_secs(3600),
                )
            })
            .unwrap();
        let shown = |d: &Driver| {
            let end = d.clock.now() + Duration::from_secs(30);
            loop {
                let (_, running, why) = cal(d);
                if running == "Calibrating a heater" {
                    assert_eq!(why, "Calibrating a heater: one at a time.");
                    return;
                }
                assert!(d.clock.now() < end, "not shown: {:?}", cal(d));
                d.clock.sleep(ms(100));
            }
        };
        shown(&d);
        // The session lost and re-made: shown again from the new state.
        d.wires.session_cut.store(true, Ordering::SeqCst);
        d.until("lost", Duration::from_secs(1), |s| s.link == "Lost");
        d.wires.session_cut.store(false, Ordering::SeqCst);
        d.until("back", Duration::from_secs(10), |s| s.link == "Up");
        shown(&d);
        assert!(d.doc().queue.running.is_some(), "still fitting");
        d.ui(|app| app.global::<ui::Calib>().invoke_abort());
        let r = fit.join().unwrap();
        assert!(r.is_err(), "the fit ended by the abort: {r:?}");
        d.until_doc("ended", Duration::from_secs(30), |doc| {
            doc.queue.running.is_none()
        });
        assert_eq!(d.summary(), Summary::Idle, "an aborted fit does not halt");
        assert_eq!(d.target("hotend"), 0.0);
        let end = d.clock.now() + Duration::from_secs(5);
        while !cal(&d).1.is_empty() {
            assert!(d.clock.now() < end, "still shown running: {:?}", cal(&d));
            d.clock.sleep(ms(100));
        }
    });
}

/// A printer without Z levelling: the daemon's capabilities take the
/// Level Z page away, and a question about it is not opened (nothing is
/// sent for the daemon to refuse).
#[test]
fn level_z_without_z_levelling_is_not_offered() {
    let mut rig = Rig::up(33);
    rig.run(|d| {
        d.connected();
        d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
        d.until_doc("homed", Duration::from_secs(60), |doc| {
            doc.machine.as_ref().is_some_and(|m| m.homed == [true; 3])
        });
        d.ui(|app| {
            app.set_screen(4);
            app.global::<ui::Calib>().invoke_opened();
        });
        d.clock.sleep(ms(1500));
        let titles = d.get(|a| {
            a.global::<ui::Calib>()
                .get_titles()
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
        });
        assert!(!titles.iter().any(|t| t == "Level Z"), "{titles:?}");
        d.ui(|app| app.global::<ui::Ask>().invoke_arm("level".into()));
        d.clock.sleep(ms(600));
        assert_eq!(d.get(|a| a.global::<ui::Ask>().get_key().to_string()), "");
        assert!(d.get(|a| a.global::<ui::Notice>().get_text().is_empty()));
        assert_eq!(d.summary(), Summary::Idle);
    });
}

/// What the Calibrate screen shows: what runs, its progress line, Abort's
/// label, the page's outcome line.
fn cal_line(d: &Driver) -> (String, String, String, String) {
    d.get(|app| {
        let c = app.global::<ui::Calib>();
        (
            c.get_running().to_string(),
            c.get_progress().to_string(),
            if c.get_abortable() {
                c.get_abort_text().to_string()
            } else {
                String::new()
            },
            c.get_outcome().to_string(),
        )
    })
}

/// Every axis homed from Move's Home all.
fn home_all(d: &Driver) {
    d.ui(|app| app.global::<ui::Actions>().invoke_home(0));
    d.until_doc("homed", Duration::from_secs(120), |doc| {
        doc.machine.as_ref().is_some_and(|m| m.homed == [true; 3])
    });
}

/// Calibrate's page `p`, entered and opened.
fn cal_page(d: &Driver, p: i32) {
    d.ui(|app| app.set_screen(4));
    d.clock.sleep(ms(700));
    d.ui(move |app| {
        let c = app.global::<ui::Calib>();
        c.set_page(p);
        c.invoke_opened();
    });
}

/// Wait while the daemon runs a command (at most `max`), gathering what
/// the screen showed, each change once.
fn watch_run(d: &Driver, max: Duration) -> Vec<(String, String, String, String)> {
    d.until_doc("started", Duration::from_secs(30), |doc| {
        doc.queue.running.is_some()
    });
    let end = d.clock.now() + max;
    let mut seen: Vec<(String, String, String, String)> = Vec::new();
    while d.doc().queue.running.is_some() {
        let c = cal_line(d);
        if seen.last() != Some(&c) {
            seen.push(c);
        }
        assert!(d.clock.now() < end, "still running: {seen:#?}");
        d.clock.sleep(ms(200));
    }
    d.clock.sleep(ms(1000));
    seen
}

/// Level Z from the panel on the simulated Trident (a tilted bed): asked,
/// shown with its progress (each line naming Z levelling once) and
/// `Abort (halts)`; it ends levelled and Z homed, and the page's line is
/// the run's result line (`z-tilt: done after ...`), not a part of the
/// whole report.
#[test]
fn level_z_to_completion_on_the_trident() {
    let mut rig = Rig::on(41, TRIDENT);
    rig.run(|d| {
        d.connected();
        home_all(&d);
        cal_page(&d, 1);
        ask_and_answer(&d, "level");
        let seen = watch_run(&d, Duration::from_secs(600));
        eprintln!("{seen:#?}");
        assert!(
            seen.iter()
                .any(|(r, _, a, _)| r == "Levelling Z" && a == "Abort (halts)"),
            "{seen:#?}"
        );
        let lines: Vec<&String> = seen
            .iter()
            .map(|(_, p, _, _)| p)
            .filter(|p| !p.is_empty())
            .collect();
        assert!(!lines.is_empty(), "no progress shown: {seen:#?}");
        for l in &lines {
            assert!(
                !l.starts_with("z-tilt"),
                "the operation's name again: {l:?}"
            );
        }
        let (running, _, _, outcome) = cal_line(&d);
        assert_eq!(running, "");
        assert!(
            outcome.starts_with("z-tilt: done after "),
            "the result line: {outcome:?}"
        );
        assert!(!outcome.contains('\n'), "{outcome:?}");
        let doc = d.doc();
        assert_eq!(doc.summary, Summary::Idle);
        assert!(doc.machine.unwrap().homed[2], "Z homed again");
    });
}

/// The daemon's input shaper on axis X now: (type, frequency).
fn shaper_x(d: &Driver) -> (Option<String>, Option<f64>) {
    let v = d
        .local
        .call(Call::ObjectsGet(kiseki_api::objects::ObjectsGetParams {
            select: [("shaper".to_string(), None)].into(),
        }))
        .unwrap();
    let r: kiseki_api::objects::ObjectsGetResult = serde_json::from_value(v).unwrap();
    let s: kiseki_api::objects::ShaperObj =
        serde_json::from_value(r.objects["shaper"].clone()).unwrap();
    (s.x.kind, s.x.frequency)
}

/// The suggestion of the daemon's last X result: (type, frequency).
fn last_x(d: &Driver) -> (String, f64) {
    let last: kiseki_api::ResonanceLastResult =
        serde_json::from_value(d.local.call(Call::ResonanceLast).unwrap()).unwrap();
    let r = last.x.result.unwrap();
    let c = &r.candidates[r.suggested];
    (c.shaper.clone(), c.frequency)
}

/// Measure X from the panel on the simulated CoreXY with its
/// accelerometer: asked, shown with its progress and `Abort` (it does not
/// halt); the result is read again when the run ends and shown; Apply X
/// asks with exactly that shaper and frequency, and the daemon then has
/// exactly that in force.
#[test]
fn measure_and_apply_a_shaper_on_the_corexy() {
    let mut rig = Rig::on(44, COREXY_ACCEL);
    rig.run(|d| {
        d.connected();
        let _ = d.local.call(Call::MachineEnable);
        home_all(&d);
        cal_page(&d, 3);
        ask_and_answer(&d, "shaper-x");
        let seen = watch_run(&d, Duration::from_secs(900));
        assert!(
            seen.iter().any(|(r, p, a, _)| r == "Measuring resonances"
                && p.starts_with("X: ")
                && a == "Abort"),
            "{seen:#?}"
        );
        let (s, f) = last_x(&d);
        let shown = d.get(|a| a.global::<ui::Calib>().get_body().to_string());
        let want = format!("X: {} {f:.1} Hz", s.to_uppercase());
        assert!(shown.starts_with(&want), "{shown:?} / {want:?}");
        ask_and_answer(&d, "apply-x");
        d.clock.sleep(ms(1500));
        assert_eq!(
            shaper_x(&d),
            (Some(s), Some(f)),
            "what was shown is in force"
        );
    });
}

/// Apply is about the result shown, and sends exactly it. The panel
/// measures X; its session is cut; another client measures X again (a
/// narrower band, another result); the session comes back: the panel
/// reads the results again and shows the new one, and Apply sets that.
/// Then, with Apply X asked and answered, another client's measurement
/// ends between the answer and the apply (in the session's read before
/// the apply): nothing is applied, and the refusal says the result
/// changed.
#[test]
fn apply_sets_only_the_result_shown_across_another_clients_runs() {
    let mut rig = Rig::on(45, COREXY_ACCEL);
    let other = rig.local();
    let other2 = rig.local();
    rig.run(move |d| {
        d.connected();
        let _ = d.local.call(Call::MachineEnable);
        home_all(&d);
        cal_page(&d, 3);
        ask_and_answer(&d, "shaper-x");
        watch_run(&d, Duration::from_secs(900));
        let first = last_x(&d);
        // The session lost; another client measures X meanwhile.
        d.wires.session_cut.store(true, Ordering::SeqCst);
        d.until("lost", Duration::from_secs(2), |s| s.link == "Lost");
        let band = |lo: f64, hi: f64| {
            Call::ResonanceMeasure(kiseki_api::ResonanceParams {
                axis: "x".into(),
                f_min: Some(lo),
                f_max: Some(hi),
                max_accel: Some(3000.0),
                // Without the glide the panel's run had, so that it differs.
                glide_distance: Some(0.0),
                ..Default::default()
            })
        };
        other
            .call_within(band(20.0, 80.0), Duration::from_secs(900))
            .unwrap();
        let second = last_x(&d);
        assert_ne!(first, second, "the other run gives another result");
        d.wires.session_cut.store(false, Ordering::SeqCst);
        d.until("back", Duration::from_secs(20), |s| s.link == "Up");
        d.clock.sleep(ms(1500));
        let shown = d.get(|a| a.global::<ui::Calib>().get_body().to_string());
        assert!(
            shown.starts_with(&format!(
                "X: {} {:.1} Hz",
                second.0.to_uppercase(),
                second.1
            )),
            "read again on reconnect: {shown:?}"
        );
        ask_and_answer(&d, "apply-x");
        d.clock.sleep(ms(1500));
        assert_eq!(
            shaper_x(&d),
            (Some(second.0.clone()), Some(second.1)),
            "the result shown is the one applied: {:#?}",
            d.seen()
        );
        // A run of another client ends between the answer and the apply
        // (in the session's read before the apply): nothing is applied,
        // and the refusal says why.
        d.clock.sleep(ms(600));
        d.ui(|app| app.global::<ui::Ask>().invoke_arm("apply-x".into()));
        assert_eq!(d.seen().ask, "apply-x");
        d.clock.sleep(ms(600));
        let ran = Arc::new(AtomicBool::new(false));
        let ran2 = ran.clone();
        let hook: Box<dyn FnOnce() + Send> = Box::new(move || {
            other2
                .call_within(band(30.0, 90.0), Duration::from_secs(900))
                .unwrap();
            ran2.store(true, Ordering::SeqCst);
        });
        *d.wires.on_read.lock().unwrap() = Some(hook);
        d.ui(|app| app.global::<ui::Ask>().invoke_yes("apply-x".into()));
        d.until_doc("the other run", Duration::from_secs(900), |_| {
            ran.load(Ordering::SeqCst)
        });
        let seen = d.until("refused", Duration::from_secs(5), |s| {
            s.notice == "Apply X: not done."
        });
        assert!(
            seen.notice_detail.contains("changed since it was shown"),
            "{seen:#?}"
        );
        let third = last_x(&d);
        assert_ne!(third, second);
        assert_eq!(
            shaper_x(&d),
            (Some(second.0.clone()), Some(second.1)),
            "nothing applied"
        );
        // The panel shows the daemon's result now.
        d.clock.sleep(ms(1000));
        let shown = d.get(|a| a.global::<ui::Calib>().get_body().to_string());
        assert!(
            shown.starts_with(&format!("X: {} {:.1} Hz", third.0.to_uppercase(), third.1)),
            "{shown:?}"
        );
    });
}
