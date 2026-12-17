// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machine's idle timeout through the G-code layer, in virtual time
//! (user decisions 2026-12-16): a job, running or paused, is never idle;
//! a G-code temperature wait is a command; the clock starts when the
//! last command has finished; a polled `M105` keeps nothing awake.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 fixture with `idle-timeout` set to `secs`.
fn up(secs: u64, seed: u64) -> (Machine, SimPrinter) {
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    cfg.machine.idle_timeout = Some(Duration::from_secs(secs));
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn target(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

/// A job paused far longer than the timeout keeps its motors and
/// heaters; the job's end starts the clock, which then releases the
/// motors it left enabled.
#[test]
fn a_running_or_paused_job_is_never_idle() {
    let (m, sim) = up(2, 21);
    let text: String = generate(&TestPrint {
        layers: 2,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
    .lines()
    .filter(|l| *l != "M84")
    .map(|l| format!("{l}\n"))
    .collect();
    let j = Job::from_text(
        "idle.gcode",
        text,
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let mut asked = false;
    let mut paused_checks = 0;
    let r = j.run(&m, |s: &JobStatus| {
        assert!(
            m.status().idle_released_at.is_none(),
            "released during the job ({})",
            s.state
        );
        if !asked && s.state == JobState::Running && s.done.layer == Some(2) {
            asked = true;
            h.pause();
        }
        if s.state == JobState::Paused {
            paused_checks += 1;
            assert!(s.queue.idle);
            assert!(m.status().idle_release_in.is_none());
            assert_eq!(m.state(), State::Ready);
            assert!(s.heaters.iter().all(|h| h.target > 0.0), "{:?}", s.heaters);
            if s.paused >= Duration::from_secs(10) {
                h.resume();
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(paused_checks > 50, "{paused_checks}");
    assert!(r.status.elapsed > Duration::from_secs(10));
    // The job left the motors enabled: released 2 s after its end.
    let ended = m.clock().now();
    assert_eq!(m.state(), State::Ready);
    m.clock().sleep(Duration::from_millis(1_900));
    assert_eq!(m.state(), State::Ready);
    m.clock().sleep(Duration::from_millis(200));
    assert_eq!(m.state(), State::Configured);
    let at = m.status().idle_released_at.unwrap();
    assert!(at >= ended + Duration::from_secs(2));
    down(m, sim);
}

/// `M109` waits far longer than the timeout: no release while it waits;
/// the clock starts at its end, with the heater held at its target.
#[test]
fn an_m109_wait_is_a_command() {
    let (m, sim) = up(3, 22);
    let mut it = Interpreter::default();
    let t0 = m.clock().now();
    it.run_line(&m, "M109 S205", 1).unwrap();
    let heated = m.clock().now();
    assert!(heated - t0 > Duration::from_secs(10), "{:?}", heated - t0);
    assert!(m.status().idle_released_at.is_none());
    assert_eq!(m.state(), State::Ready);
    // Polled reads keep nothing awake.
    for n in 0..40 {
        it.run_line(&m, "M105", 2 + n).unwrap();
        it.run_line(&m, "M114", 2 + n).unwrap();
        m.clock().sleep(Duration::from_millis(100));
    }
    assert_eq!(target(&m, "hotend"), 0.0, "released while polled");
    assert_eq!(m.state(), State::Configured);
    let at = m.status().idle_released_at.unwrap();
    assert!(
        at >= heated + Duration::from_secs(3)
            && at <= heated + Duration::from_secs(3) + Duration::from_millis(60),
        "{:?}",
        at - heated
    );
    down(m, sim);
}
