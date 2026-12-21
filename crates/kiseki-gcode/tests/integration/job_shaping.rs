// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Print jobs with input shaping and pressure advance on (job runner,
//! simulator, virtual time): pause and resume, cancel, and a fault in the
//! middle of a print (`docs/host-architecture.md`, "Input shaping and
//! pressure advance", "Start, end, stops").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_gcode::job::{Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(shaped: bool) -> PrinterConfig {
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    if shaped {
        cfg.axes[0].input_shaper = Some(ShaperConfig {
            kind: ShaperKind::Zvd,
            frequency: 30.0,
            damping: 0.1,
        });
        cfg.axes[1].input_shaper = Some(ShaperConfig {
            kind: ShaperKind::Mzv,
            frequency: 45.0,
            damping: 0.1,
        });
        let e = cfg.extruder_mut().unwrap();
        e.pressure_advance = 0.05;
        e.pressure_advance_smooth_time = 0.03;
    }
    cfg
}

fn up(cfg: &PrinterConfig, seed: u64) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn program() -> String {
    generate(&TestPrint {
        layers: 3,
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
    .collect()
}

fn job(text: &str) -> Job {
    Job::from_text(
        "test.gcode",
        text.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(100),
            ..JobOptions::default()
        },
    )
}

fn motors(m: &Machine, sim: &SimPrinter) -> Vec<i64> {
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "device and host disagree");
    host
}

/// A shaped, advanced print paused twice: at each pause the queue is idle,
/// the device and the host agree and the toolhead is on the queued pose;
/// the finished job leaves every motor (and the interpreter's E) exactly
/// where the unshaped, unpaused job does. Then a cancel in the middle of
/// a print: Ready, device and host agree, and motion goes on from there.
#[test]
fn shaped_job_pause_resume_and_cancel() {
    // Unshaped, unpaused reference.
    let cfg = config(false);
    let (m, sim) = up(&cfg, 7);
    let plain = job(&program()).run(&m, |_| {});
    assert_eq!(plain.status.state, JobState::Done);
    let want = motors(&m, &sim);
    let _ = m.shutdown();
    sim.stop();

    // Shaped, paused twice.
    let cfg = config(true);
    let (m, sim) = up(&cfg, 7);
    assert!(m.shaping().active());
    let text = program();
    let n = text.lines().count();
    let j = job(&text);
    let h = j.handle();
    let (mut paused_seen, mut asked) = (0, 0);
    let mut t_pause: Option<Duration> = None;
    let r = j.run(&m, |s: &JobStatus| {
        if s.state == JobState::Running
            && ((asked == 0 && s.read.lines > n / 3) || (asked == 1 && s.read.lines > 2 * n / 3))
        {
            asked += 1;
            t_pause = None;
            h.pause();
        }
        if s.state == JobState::Paused {
            paused_seen += 1;
            // Held 3 s from when the pause took effect (the queue drained;
            // `paused` counts from the request).
            let t_pause = *t_pause.get_or_insert(s.paused);
            assert!(s.queue.idle, "{:?}", s.queue);
            assert_eq!(s.done, s.read);
            let p = m.position().toolhead;
            let q = m.queued_pose().unwrap();
            for i in 0..3 {
                assert!((p[i].unwrap() - q[i]).abs() < 0.01, "{p:?} {q:?}");
            }
            let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
            assert_eq!(sim.motor_steps(), host);
            if s.paused >= t_pause + Duration::from_secs(3) {
                h.resume();
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(asked, 2);
    assert!(paused_seen > 4, "{paused_seen}");
    assert_eq!(motors(&m, &sim), want, "shaped+paused vs unshaped");
    assert_eq!(r.interpreter.e, plain.interpreter.e);
    let _ = m.shutdown();
    sim.stop();

    // Shaped, cancelled mid-print: Ready, host = device, then more motion.
    let (m, sim) = up(&cfg, 9);
    let j = job(&text);
    let h = j.handle();
    let mut done = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !done && s.state == JobState::Running && s.read.lines > n / 2 {
            done = true;
            h.cancel();
        }
    });
    assert!(done, "the cancel must be asked for");
    assert_ne!(r.status.state, JobState::Done);
    assert_eq!(m.state(), State::Ready);
    motors(&m, &sim);
    let q = m.queued_pose().unwrap();
    m.queue_move([Some(q[0] + 5.0), None, None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    motors(&m, &sim);
    let _ = m.shutdown();
    sim.stop();
}

/// A thermistor short in the middle of a shaped, advanced print: the job
/// fails, the machine is Faulted, the heater is off and the motors stop
/// (the shaping tail is not played out after a fault).
#[test]
fn shaped_job_fault_mid_print() {
    let cfg = config(true);
    let (m, sim) = up(&cfg, 9);
    let text = program();
    let third = text.lines().count() / 2;
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let th = sim.device(hc.output.device).thermal();
    let j = job(&text);
    let mut shorted = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !shorted && s.read.lines > third {
            shorted = true;
            th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
                Some(ChannelFault::Short);
        }
    });
    assert!(shorted);
    assert!(matches!(r.status.state, JobState::Failed(_)));
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    m.clock().sleep(Duration::from_millis(500));
    assert!(!th.lock().unwrap().heater_on[usize::from(hc.output.index)]);
    // Motors stopped: positions do not change any more.
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(500));
    assert_eq!(a, sim.motor_steps(), "motors still moving after the fault");
    let _ = m.shutdown();
    sim.stop();
}
