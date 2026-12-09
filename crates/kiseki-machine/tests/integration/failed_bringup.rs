// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-qung, review finding 1: a bring-up that fails after it has started
//! a device (clock exchange, fault clear) makes every started device safe
//! before it returns (halt, heaters off, motors released) and never sets
//! the config's host-loss timeout on any device unless the whole bring-up
//! passed. The boards persist across attempts ([`Reattach`]), as real
//! boards do while a daemon retries every 2 s. Virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;

use common::*;
use kiseki_config::PrinterConfig;
use kiseki_machine::sim::{Reattach, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{HOST_TIMEOUT_DEFAULT_MS, HostTimeout};
use std::time::{Duration, Instant};

const BASE: &str = "corexy-4z-ebb36.kdl";

/// The CoreXY printer with the toolhead on USB (both boards reattachable).
fn usb_tool(test: &str, main_extra: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim").join(BASE)).unwrap();
    let text = text
        .replace(
            r#"link "can" interface="can0" id="corexy-tool""#,
            r#"link "usb" id="corexy-tool""#,
        )
        .replace(
            r#"link "usb" id="corexy-main""#,
            &format!("{main_extra}\n    link \"usb\" id=\"corexy-main\""),
        );
    config_text(test, &text)
}

struct Rig {
    sim: SimPrinter,
    ports: Vec<Reattach>,
}

impl Rig {
    fn spawn(cfg: &PrinterConfig) -> Rig {
        let (sim, links) = SimPrinter::spawn(cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
        let ports = links
            .into_iter()
            .map(|l| Reattach::new(l).expect("a virtual link"))
            .collect();
        Rig { sim, ports }
    }
    fn links(&mut self) -> Vec<MachineLink> {
        self.ports.iter_mut().map(Reattach::link).collect()
    }
    fn main_enabled(&self) -> bool {
        self.sim.device(0).outputs().enabled.iter().any(|e| *e)
    }
    fn main_heating(&self) -> bool {
        self.sim
            .device(0)
            .thermal()
            .lock()
            .unwrap()
            .heater_on
            .iter()
            .any(|h| *h)
    }
    /// The host-loss timeout main has now (one counted request).
    fn main_timeout(&mut self) -> HostTimeout {
        let MachineLink::Virtual(l) = self.ports[0].link() else {
            unreachable!()
        };
        let mut c = kiseki_host::Client::new(l);
        c.identify().unwrap();
        c.host_timeout(None).unwrap()
    }
    /// A host that brought the printer up, enabled every motor, heated the
    /// bed and died (its links cut silently, its own cleanup never
    /// arrives). Returns when it died.
    fn dead_host(&mut self, cfg: &PrinterConfig) -> Instant {
        let m = Machine::start(cfg.clone(), self.links(), MachineOptions::default()).unwrap();
        m.enable().unwrap();
        m.set_temperature("bed", 100.0).unwrap();
        let clk = self.sim.clock().clone();
        clk.sleep(Duration::from_millis(500));
        assert!(self.main_enabled() && self.main_heating());
        for p in &self.ports {
            p.sever();
        }
        let died = clk.now();
        // Its drop (cleanup into the void) runs on the side.
        let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
        died
    }
}

#[derive(Debug, Default)]
struct Watch {
    attempts: u32,
    /// End of the first failed attempt, from the host's death.
    first_end: Option<Duration>,
    released: Option<Duration>,
    heater_off: Option<Duration>,
}

/// Retry `attempt` every 2 s for 60 s from `died`, watching main every
/// 10 ms; every attempt must fail with `want` (the root error).
fn retry(
    rig: &mut Rig,
    died: Instant,
    attempt: &mut dyn FnMut(Vec<MachineLink>) -> Result<Machine, MachineError>,
    want: &dyn Fn(&MachineError) -> bool,
) -> Watch {
    let clk = rig.sim.clock().clone();
    let mut w = Watch::default();
    let mut next = clk.now();
    while clk.elapsed(died) < Duration::from_secs(60) {
        if clk.now() >= next {
            let Err(e) = attempt(rig.links()) else {
                panic!("the bring-up passed");
            };
            assert!(want(e.root()), "{e}");
            assert!(
                !matches!(e, MachineError::BringUpCleanup { .. }),
                "cleanup failed: {e}"
            );
            w.attempts += 1;
            w.first_end.get_or_insert(clk.elapsed(died));
            // By the time the failed bring-up returns, main is safe.
            assert!(
                !rig.main_enabled(),
                "drivers enabled after attempt {}",
                w.attempts
            );
            assert!(
                !rig.main_heating(),
                "heater on after attempt {}",
                w.attempts
            );
            next += Duration::from_secs(2);
        }
        clk.sleep(Duration::from_millis(10));
        let at = clk.elapsed(died);
        if rig.main_enabled() {
            assert!(w.released.is_none(), "re-enabled at {at:?}");
        } else {
            w.released.get_or_insert(at);
        }
        if !rig.main_heating() {
            w.heater_off.get_or_insert(at);
        } else {
            assert!(w.heater_off.is_none(), "heater on again at {at:?}");
        }
    }
    println!("{w:?}");
    assert!(w.attempts >= 29, "{w:?}");
    w
}

fn locked_out_tool(e: &MachineError) -> bool {
    matches!(e, MachineError::LockedOut { device, .. } if device == "tool")
}

/// The toolhead is locked out (an injected tick overrun) while the
/// mainboard was left energised and heating by a dead host: every attempt
/// releases main and turns its heater off before it returns, the first
/// one long before main's own 5 s timeout, and main's host-loss timeout
/// stays the dead host's.
#[test]
fn a_locked_out_toolhead_does_not_keep_the_mainboard_energised() {
    let cfg = usb_tool("failed-bringup-lockout", "");
    let mut rig = Rig::spawn(&cfg);
    let died = rig.dead_host(&cfg);
    rig.sim.device(1).inject_tick_overrun();
    let w = retry(
        &mut rig,
        died,
        &mut |links| {
            Machine::connect_with(cfg.clone(), links, MachineOptions::default(), &mut |_| {})
        },
        &locked_out_tool,
    );
    let first = w.first_end.unwrap();
    // (`retry` checks main at each attempt's return; the watch samples
    // every 10 ms.)
    assert!(
        w.released.unwrap() <= first + Duration::from_millis(10),
        "{w:?}"
    );
    assert!(
        w.heater_off.unwrap() <= first + Duration::from_millis(10),
        "{w:?}"
    );
    assert!(first < Duration::from_millis(300), "{w:?}");
    assert_eq!(
        rig.main_timeout(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    rig.sim.stop();
}

/// The same with `host-loss-timeout "off"` in the config of the host that
/// retries: the failed bring-ups never set `Off` on the mainboard.
#[test]
fn a_failed_bring_up_never_sets_an_off_timeout() {
    let dead = usb_tool("failed-bringup-off-dead", "");
    let cfg = usb_tool("failed-bringup-off", "host-loss-timeout \"off\"");
    assert_eq!(
        cfg.devices[0].host_loss_timeout,
        kiseki_config::HostLossTimeout::Off
    );
    let mut rig = Rig::spawn(&dead);
    let died = rig.dead_host(&dead);
    rig.sim.device(1).inject_tick_overrun();
    retry(
        &mut rig,
        died,
        &mut |links| Machine::start(cfg.clone(), links, MachineOptions::default()),
        &locked_out_tool,
    );
    assert_eq!(
        rig.main_timeout(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    rig.sim.stop();
}

/// Another cause, after the machine exists (`Machine::start`'s driver
/// configuration): a TMC2209 on the mainboard that does not answer. The
/// machine is shut down before `start` returns; the timeout is set only
/// after the configuration, so stays the dead host's.
#[test]
fn a_silent_driver_does_not_keep_the_mainboard_energised() {
    let cfg = usb_tool("failed-bringup-tmc", "host-loss-timeout \"off\"");
    let dead = usb_tool("failed-bringup-tmc-dead", "");
    let mut rig = Rig::spawn(&dead);
    let died = rig.dead_host(&dead);
    // z-rear-right is main motor 4.
    rig.sim.device(0).tmc().lock().unwrap().chips[4].fault = kiseki_sim::TmcFault::NoReply;
    let w = retry(
        &mut rig,
        died,
        &mut |links| Machine::start(cfg.clone(), links, MachineOptions::default()),
        &|e| matches!(e, MachineError::DriverSetup { stepper, .. } if stepper == "z-rear-right"),
    );
    let first = w.first_end.unwrap();
    assert!(
        w.released.unwrap() <= first + Duration::from_millis(10),
        "{w:?}"
    );
    assert!(first < Duration::from_secs(1), "{w:?}");
    assert_eq!(
        rig.main_timeout(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    rig.sim.stop();
}

/// The cleanup itself fails (main stops answering after it was started):
/// the bring-up's own error comes back, with what the cleanup could not
/// do beside it, within the cleanup's 200 ms per silent device.
#[test]
fn a_failing_cleanup_keeps_the_original_error() {
    let cfg = usb_tool("failed-bringup-cleanup", "");
    let held = kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::Motor(0),
        code: kiseki_proto::FaultCode::QueueUnderrun,
        severity: kiseki_proto::Severity::StopMotion,
        tick: 0,
        detail: 3,
    };
    let mut so = sim_opts([150.0, 150.0, 10.0]);
    so.boot_fault = vec![vec![held]];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    sim.device(1).inject_tick_overrun();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let clk = sim.clock().clone();
    let mut fail_at = None;
    // Main's held fault is cleared in pass 2: main goes silent right then.
    let r = Machine::connect_with(cfg.clone(), links, MachineOptions::default(), &mut |f| {
        assert_eq!(f.device, "main");
        ports[0].sever();
        fail_at = Some(clk.now());
    });
    let took = clk.elapsed(fail_at.unwrap());
    let e = r.err().unwrap();
    println!("{e} ({took:?} after main went silent)");
    assert!(locked_out_tool(e.root()), "{e}");
    match &e {
        MachineError::BringUpCleanup { cleanup, .. } => {
            assert!(cleanup.contains("device `main`: halt"), "{cleanup}");
            assert!(!cleanup.contains("device `tool`"), "{cleanup}");
        }
        e => panic!("{e:?}"),
    }
    assert!(
        e.to_string().starts_with("device `tool` is locked out"),
        "{e}"
    );
    // The tool's lock-out answer, then main's halt (at most a 200 ms wait).
    assert!(took < Duration::from_millis(400), "{took:?}");
    sim.stop();
}

/// A panic in the middle of a bring-up (here in the caller's `on_fault`,
/// the daemon's latch writer; the daemon then exits 70): the devices the
/// bring-up had started are made safe as the stack unwinds, although no
/// machine exists yet. Main was left energised by a dead host (a raw
/// client); the toolhead holds an ordinary fault, cleared and reported in
/// its pass 2, after main was started.
#[test]
fn a_panic_during_bring_up_still_releases_the_started_devices() {
    let cfg = usb_tool("failed-bringup-panic", "");
    let held = kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::Motor(0),
        code: kiseki_proto::FaultCode::QueueUnderrun,
        severity: kiseki_proto::Severity::StopMotion,
        tick: 0,
        detail: 3,
    };
    let mut so = sim_opts([150.0, 150.0, 10.0]);
    so.boot_fault = vec![vec![], vec![held]];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    {
        let MachineLink::Virtual(l) = ports[0].link() else {
            unreachable!()
        };
        let mut c = kiseki_host::Client::new(l);
        let caps = c.identify().unwrap().caps;
        kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
            .unwrap();
        // Every motor a stepper uses (the image leaves the others inert).
        for m in (0..caps.motors).filter(|m| caps.unavailable_motors & (1 << m) == 0) {
            assert!(c.enable_motor(m, true).unwrap().enabled);
        }
        ports[0].sever();
        let on = sim.device(0).outputs().enabled;
        assert!((0..on.len()).all(|m| on[m] == (caps.unavailable_motors & (1 << m) == 0)));
    }
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Machine::connect_with(cfg.clone(), links, MachineOptions::default(), &mut |f| {
            assert_eq!(f.device, "tool");
            panic!("injected panic in on_fault");
        })
    }));
    assert!(r.is_err(), "the panic went through");
    assert!(
        !sim.device(0).outputs().enabled.iter().any(|e| *e),
        "main released as the bring-up unwound"
    );
    sim.stop();
}
