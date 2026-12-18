// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-gui` end to end against an in-process `ks-printer` on the
//! simulated Ender 3, in virtual time: the screens' loop on the test's
//! thread (memory back end), the session thread, the touch thread with
//! the stop's own connection, both over in-process connections; a
//! scripted driver thread touches the screen and reads the screens'
//! state through tasks run on the loop's thread.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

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
/// is set.
struct Cuttable {
    t: Local,
    cut: Arc<AtomicBool>,
}

impl Transport for Cuttable {
    fn send(&mut self, call: &Call) -> Res<u64> {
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
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
    gui: Gui,
    inbox: Arc<Inbox>,
    touches: Arc<Touches>,
    wires: Wires,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn up(seed: u64) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-gui-e2e-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = root().join("configs/printers/ender3-skr-mini-test-fixture.kdl");
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(&path, &LoadOptions::default()).unwrap(),
        );
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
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
                }) as Box<dyn Transport + Send>))
            }),
            clock.now(),
        );
        let core = TouchCore::new(line, None);
        let dimmed = core.dimmed();
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        clock
            .spawn_daemon("touch", move || touch::run(&c, core, &t, &i, None))
            .unwrap();

        // The session.
        let h = daemon.handle().clone();
        let (cut, attempts, c2) = (
            wires.session_cut.clone(),
            wires.attempts.clone(),
            clock.clone(),
        );
        let connect: session::Connect = Box::new(move || {
            attempts.lock().unwrap().push(c2.now());
            if cut.load(Ordering::SeqCst) {
                return Err(Fail::no_daemon("connection refused"));
            }
            Ok(Some(Box::new(Cuttable {
                t: Local::with_hello(h.client()),
                cut: cut.clone(),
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
        gui.set_shell(Box::new(View::new(
            gui.app(),
            Some(requests),
            Some(touches.clone()),
        )));
        Rig {
            clock,
            daemon: Some(daemon),
            dir,
            gui,
            inbox,
            touches,
            wires,
        }
    }

    fn local(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    /// Run the screens' loop on this thread while `script` runs on a
    /// driver thread; the loop ends when the script does.
    fn run(&mut self, script: impl FnOnce(Driver) + Send + 'static) {
        let d = Driver {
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
}

struct Driver {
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
        // the top bar).
        d.touch(720.0, 100.0);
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
            s.notice.contains("NOT sent")
        });
        assert_eq!(
            s.notice,
            "Emergency stop NOT sent. The printer was NOT stopped."
        );
        assert!(s.notice_detail.contains("no connection"), "{s:#?}");
        // The × under the stop takes no touch right after: the line that
        // says the stop failed stays.
        d.touch(780.0, 82.0);
        d.clock.sleep(ms(200));
        assert!(
            d.seen().notice.contains("NOT sent"),
            "closed by a near miss"
        );
        d.wires.stop_cut.store(false, Ordering::SeqCst);
        d.clock.sleep(Duration::from_secs(3));
        assert_eq!(d.summary(), Summary::Idle, "nothing sent later");
        d.until("the guard ends", Duration::from_secs(2), |s| !s.guard);
        // Still said until closed (the × at the line's right end).
        let s = d.seen();
        assert!(s.notice.contains("NOT sent"));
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
