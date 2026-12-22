// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A panic in a thread without a guard, recorded as `ks-printer`'s
//! panic hook records it (lock-free [`FailedThread`]), then the process's
//! exit path: the halt has finished before the exit would run. Its own
//! test binary: it installs a process-wide panic hook.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, GcodeRunParams, StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, FailedThread};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn a_panic_in_an_unguarded_thread_halts_before_the_exit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let dir = std::env::temp_dir().join(format!("kiseki-printer-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = kiseki_time::World::new(81);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 81,
        start: Some([100.0, 100.0, 10.0]),
        ..SimOptions::default()
    });
    let mut opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
    opts.latch_file = Some(dir.join("estop-latched"));
    let exits: Arc<Mutex<Vec<String>>> = Arc::default();
    let e = exits.clone();
    opts.on_fatal = Some(Arc::new(move |t: &str| e.lock().unwrap().push(t.into())));
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let h = daemon.handle();
    let c = h.client();
    let idle = |d: &StateDoc| d.summary == Summary::Idle;
    c.wait_state(Duration::from_secs(30), idle).unwrap();
    c.call(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }))
    .unwrap();
    let heater_on = || {
        let g = sim.lock().unwrap();
        g.as_ref().is_some_and(|s| {
            s.device(0)
                .thermal()
                .lock()
                .unwrap()
                .heater_on
                .iter()
                .any(|on| *on)
        })
    };
    let mut on = false;
    for _ in 0..40 {
        clock.sleep(Duration::from_millis(50));
        on |= heater_on();
    }
    assert!(on, "the heater never switched on");

    // The hook as `ks-printer` installs it.
    let failed: Arc<FailedThread> = Arc::default();
    let f = failed.clone();
    std::panic::set_hook(Box::new(move |_| {
        f.record(std::thread::current().name().unwrap_or("unnamed"));
    }));
    // An unguarded thread (outside the world: no clock use) fails.
    #[allow(clippy::disallowed_methods)]
    let t = std::thread::Builder::new()
        .name("signals".into())
        .spawn(|| panic!("injected"))
        .unwrap();
    // It never touches the clock and ends at once.
    #[allow(clippy::disallowed_methods)]
    let joined = t.join();
    assert!(joined.is_err());
    let _ = std::panic::take_hook();
    assert_eq!(failed.get(), Some("signals"));
    // The main loop's exit path.
    assert!(!h.failed());
    h.fatal("ks-printer process");
    // Where the process would exit: the halt is complete.
    assert!(h.halt_done());
    assert_eq!(
        *exits.lock().unwrap(),
        vec!["ks-printer process".to_string()]
    );
    for _ in 0..20 {
        assert!(!heater_on(), "heater on after the failure");
        clock.sleep(Duration::from_millis(100));
    }
    assert!(dir.join("estop-latched").exists());
    drop(c);
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The process's panic hook as `ks-printer` installs it, recording
/// into `failed`; the exit timer replaced by a count of its starts.
fn install_hook() -> (Arc<FailedThread>, Arc<AtomicU32>) {
    let failed: Arc<FailedThread> = Arc::default();
    let timers: Arc<AtomicU32> = Arc::default();
    let t = timers.clone();
    std::panic::set_hook(kiseki_printer::panic_hook(
        std::panic::take_hook(),
        failed.clone(),
        move || {
            t.fetch_add(1, Ordering::SeqCst);
        },
    ));
    (failed, timers)
}

/// The warn events of the daemon's log.
fn warnings(c: &kiseki_printer::LocalClient) -> Vec<String> {
    let mut out = Vec::new();
    let mut after = None;
    for _ in 0..100 {
        let v = c
            .call(Call::LogGet(kiseki_api::LogGetParams {
                after,
                limit: None,
            }))
            .unwrap();
        let r: kiseki_api::LogResult = serde_json::from_value(v).unwrap();
        after = r.events.last().map(|e| e.seq);
        out.extend(
            r.events
                .iter()
                .filter(|e| e.level == kiseki_api::Level::Warn)
                .map(|e| e.message.clone()),
        );
        if !r.more {
            break;
        }
    }
    out
}

/// A panic in the monitor's feed (decision 1 of 2026-12-11) during a
/// print: contained. The print completes, the machine never halts and no
/// thread is recorded as failed; the feed is off (its thread ended, so the
/// sampler dropped its sink) and both paths answer `503`; a warn event
/// says so.
fn a_feed_panic_is_contained(seed: u64, at: kiseki_printer::monitor::Inject) {
    use crate::monitor_feed::{Rig, get, until, until_v, wait, ws, ws_status};
    let (failed, timers) = install_hook();
    let (r, c) = Rig::up(seed, true, None);
    r.sleep(500);
    r.print(&c);
    wait(&c, 60, |d| d.summary == Summary::Printing);
    r.feed().inject_panic(at);
    if at == kiseki_printer::monitor::Inject::Client {
        // The client's loop panics before its handshake: no answer.
        assert!(ws(r.addr(), "", &[]).is_err());
    }
    // Printing goes on while the feed fails.
    until_v(&r, "the feed failed", || r.feed().failed().is_some());
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    let d = wait(&c, 600, |d| d.job.is_none());
    let last = d.last_job.as_ref().unwrap();
    assert_eq!(last.status.state, "done", "{:?}", last.output);
    let h = r.daemon.as_ref().unwrap().handle();
    assert!(!h.failed(), "the machine was halted");
    assert_eq!(failed.get(), None, "a contained panic was recorded");
    assert_eq!(
        timers.load(Ordering::SeqCst),
        0,
        "a contained panic started the exit timer"
    );
    assert!(!r.dir.join("estop-latched").exists());
    // The feed is off for good.
    until("the feed thread ended", || !r.feed().running());
    let m = r.feed().failed().unwrap();
    assert!(m.contains("injected"), "{m}");
    let (code, body) = get(r.addr(), "/monitor/history?from=0&to=0", "");
    assert_eq!(code, 503, "{body}");
    assert!(body.contains("restart the daemon"), "{body}");
    assert_eq!(ws_status(ws(r.addr(), "", &[])), 503);
    let w = warnings(&c);
    assert!(
        w.iter()
            .any(|m| m.contains("monitor failed") && m.contains("printing is not affected")),
        "{w:?}"
    );
    drop(c);
}

#[test]
fn a_panic_in_the_feed_thread_is_contained_and_the_print_completes() {
    a_feed_panic_is_contained(91, kiseki_printer::monitor::Inject::Thread);
}

#[test]
fn a_panic_in_a_feed_client_is_contained_and_the_print_completes() {
    a_feed_panic_is_contained(92, kiseki_printer::monitor::Inject::Client);
}

/// The sampler is not contained (it holds the machine lock): a panic in it
/// during a print is recorded by the same hook, and the exit path halts
/// the machine as for any thread.
#[test]
fn a_panic_in_the_sampler_still_halts() {
    use crate::monitor_feed::{Rig, until_v, wait};
    let (failed, timers) = install_hook();
    let (r, c) = Rig::up(93, true, None);
    c.call(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }))
    .unwrap();
    r.print(&c);
    wait(&c, 60, |d| d.summary == Summary::Printing);
    let h = r.daemon.as_ref().unwrap().handle();
    h.inject_panic("kiseki-telemetry");
    until_v(&r, "the sampler's panic recorded", || {
        failed.get().is_some()
    });
    assert_eq!(failed.get(), Some("kiseki-telemetry"));
    assert_eq!(
        timers.load(Ordering::SeqCst),
        1,
        "the exit timer not started"
    );
    // The process's watcher: halt, then exit.
    h.fatal("ks-printer process");
    assert!(h.halt_done());
    for _ in 0..20 {
        assert!(!r.heater_on(), "heater on after the failure");
        r.sleep(100);
    }
    assert!(r.dir.join("estop-latched").exists());
    drop(c);
}

/// A feed client admitted just before the feed failed, whose handshake
/// ends after the failure (the window between `admit` and the hub's
/// registration): it is not registered, gets no backlog and is closed at
/// once, its place freed (it lingered with only pings before).
#[test]
fn a_client_admitted_before_the_failure_is_closed_at_once() {
    use crate::monitor_feed::{Rig, until_v, ws};
    use kiseki_httpd::tungstenite::Message;
    use kiseki_printer::monitor::{Inject, WS_PATH};
    let (failed, timers) = install_hook();
    let (r, c) = Rig::up(42, true, None);
    r.sleep(1000);
    let f = r.feed().clone();
    let permit = f.admit(WS_PATH).unwrap();
    f.inject_panic(Inject::Thread);
    until_v(&r, "the feed failed", || f.failed().is_some());
    // The admitted connection is served only now.
    #[allow(clippy::disallowed_methods)]
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap();
    let f2 = f.clone();
    #[allow(clippy::disallowed_methods)]
    let srv = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let _p = permit;
        f2.serve_websocket(s, &kiseki_httpd::Query("")).is_ok()
    });
    let mut w = ws(a, "", &[]).unwrap();
    let mut texts = 0;
    let closed = loop {
        match w.read() {
            Ok(Message::Text(_)) => texts += 1,
            Ok(Message::Close(_)) => break true,
            Ok(_) => {}
            // A read timeout (10 s) means the client lingered.
            Err(e) => {
                break !matches!(
                    e,
                    kiseki_httpd::tungstenite::Error::Io(ref io)
                        if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
                );
            }
        }
    };
    assert!(closed, "the late client was not closed");
    assert_eq!(texts, 0, "the late client got records");
    #[allow(clippy::disallowed_methods)]
    let served = srv.join().unwrap();
    assert!(served);
    assert_eq!(f.clients(), 0, "the late client kept its place");
    assert_eq!(failed.get(), None);
    assert_eq!(timers.load(Ordering::SeqCst), 0);
    drop(c);
}

#[test]
fn failed_thread_keeps_the_first_name_without_a_lock() {
    let f = FailedThread::default();
    assert_eq!(f.get(), None);
    f.record("a");
    f.record("b");
    assert_eq!(f.get(), Some("a"));
}

/// A panic of a motion stage on the motion thread, in a move: the hook of
/// `ks-printer` records nothing and starts no exit, the queue stops with
/// the reason and the machine moves on without the stage.
#[test]
fn a_panic_in_a_motion_stage_only_stops_the_queue() {
    use kiseki_machine::sim::SimPrinter;
    use kiseki_machine::{Machine, MachineError, MachineOptions, MotorOffset, OffsetBounds, State};
    use std::sync::atomic::AtomicBool;

    /// Panics once armed (after the checks of the install).
    struct Armed(Arc<AtomicBool>);
    impl MotorOffset for Armed {
        fn bounds(&self) -> OffsetBounds {
            OffsetBounds::new(1.0, 1000.0, &[])
        }
        fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
            assert!(!self.0.load(Ordering::SeqCst), "injected");
            out.fill(0.0);
        }
    }

    let (failed, timers) = install_hook();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = PrinterConfig::load(
        root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(cfg);
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(94)),
        start: Some([100.0, 100.0, 10.0]),
        ..SimOptions::default()
    };
    let (_sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let armed: Arc<AtomicBool> = Arc::default();
    m.motor_offset_install(0, Arc::new(Armed(armed.clone())), &[])
        .unwrap();
    armed.store(true, Ordering::SeqCst);
    let e = m
        .queue_move([Some(150.0), None, None], None, 60.0)
        .and_then(|()| m.wait_idle())
        .unwrap_err();
    assert!(matches!(e, MachineError::Stopped(_)), "{e:?}");
    assert!(e.to_string().contains("injected"), "{e}");
    assert_eq!(failed.get(), None, "a contained panic was recorded");
    assert_eq!(timers.load(Ordering::SeqCst), 0, "the exit timer started");
    assert_eq!(m.state(), State::Ready);
    m.queue_move([Some(120.0), None, None], None, 60.0).unwrap();
    m.wait_idle().unwrap();
}
