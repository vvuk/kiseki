// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A panic in a thread without a guard, recorded as `kiseki-printer`'s
//! panic hook records it (lock-free [`FailedThread`]), then the process's
//! exit path: the halt has finished before the exit would run. Its own
//! test binary: it installs a process-wide panic hook.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, GcodeRunParams, StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, FailedThread};
use std::path::Path;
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

    // The hook as `kiseki-printer` installs it.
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
    h.fatal("kiseki-printer process");
    // Where the process would exit: the halt is complete.
    assert!(h.halt_done());
    assert_eq!(
        *exits.lock().unwrap(),
        vec!["kiseki-printer process".to_string()]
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

#[test]
fn failed_thread_keeps_the_first_name_without_a_lock() {
    let f = FailedThread::default();
    assert_eq!(f.get(), None);
    f.record("a");
    f.record("b");
    assert_eq!(f.get(), Some("a"));
}
