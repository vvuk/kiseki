// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-printer` as the process of a device that is this host
//! (`kiseki-linux`): started, answering, deaf to the daemon's signals, gone
//! with its link. The device itself is tested in virtual time
//! (`crates/kiseki-linux/tests/device.rs`).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // a real process in real time

use kiseki_host::Client;
use kiseki_link::serial::SerialLink;
use kiseki_linux::{AccelSpec, Spec, start};
use kiseki_proto::{AccelKind, LinkKind};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn spec(name: &str) -> Spec {
    Spec {
        name: name.into(),
        build_hash: 0x1122_3344_5566_7788,
        accel: None,
        rt_priority: Some(10),
    }
}

fn program() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ks-printer"))
}

/// The processes started for device `name`.
fn processes(name: &str) -> Vec<i32> {
    let arg = format!("--name={name}");
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| {
            let dir: PathBuf = e.ok()?.path();
            let pid = dir.file_name()?.to_str()?.parse().ok()?;
            let cmd = std::fs::read(dir.join("cmdline")).ok()?;
            cmd.split(|b| *b == 0)
                .any(|a| a == arg.as_bytes())
                .then_some(pid)
        })
        .collect()
}

fn connect(name: &str) -> (Client<SerialLink>, i32) {
    let mut c = Client::new(start(program(), &spec(name), &Clock::real()).unwrap());
    let i = c.identify().unwrap();
    assert_eq!(
        (i.link, i.board_hash),
        (LinkKind::Virtual, spec("").build_hash)
    );
    let p = processes(name);
    assert_eq!(p.len(), 1, "{p:?}");
    (c, p[0])
}

/// Wait until no process of device `name` is left, zombies included.
fn gone(name: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while !processes(name).is_empty() {
        assert!(Instant::now() < end, "still there: {:?}", processes(name));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn it_answers_ignores_the_daemons_signals_and_ends_with_its_link() {
    use nix::sys::signal::{Signal, kill};
    let name = format!("signals-{}", std::process::id());
    let (mut c, pid) = connect(&name);
    for s in [
        Signal::SIGTERM,
        Signal::SIGINT,
        Signal::SIGHUP,
        Signal::SIGUSR1,
    ] {
        kill(nix::unistd::Pid::from_raw(pid), s).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        c.identify().unwrap();
    }
    drop(c);
    gone(&name);
}

#[test]
fn a_process_that_dies_is_an_error_of_its_link_at_once() {
    use nix::sys::signal::{Signal, kill};
    let name = format!("killed-{}", std::process::id());
    let (mut c, pid) = connect(&name);
    kill(nix::unistd::Pid::from_raw(pid), Signal::SIGKILL).unwrap();
    gone(&name);
    let t = Instant::now();
    assert!(c.identify().is_err());
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn a_sensor_node_that_is_not_there_is_named_before_anything_starts() {
    let name = format!("missing-{}", std::process::id());
    let s = Spec {
        accel: Some(AccelSpec {
            kind: AccelKind::Lis2dw12,
            spidev: "/dev/spidev250.9".into(),
        }),
        ..spec(&name)
    };
    let Err(e) = start(program(), &s, &Clock::real()) else {
        panic!("started");
    };
    assert!(e.contains("/dev/spidev250.9 does not exist"), "{e}");
    assert!(processes(&name).is_empty());
}

/// A file that is no spidev node is refused with its cause, too.
#[test]
fn a_file_that_is_no_spidev_node_is_named() {
    let s = Spec {
        accel: Some(AccelSpec {
            kind: AccelKind::Lis2dw12,
            spidev: "/dev/null".into(),
        }),
        ..spec("null")
    };
    let e = start(program(), &s, &Clock::real()).err().unwrap();
    assert!(e.starts_with("/dev/null: "), "{e}");
}

/// Run by hand, without a socket on its standard input, it says so.
#[test]
fn without_the_daemon_it_refuses() {
    let o = std::process::Command::new(program())
        .args(["linux-device", "--name=x", "--build-hash=1"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!o.status.success());
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(e.contains("ks-printer starts this command itself"), "{e}");
}

/// From the shipped config to a running process: the program, the hash the
/// config expects, and the node of the board file.
#[test]
fn a_config_starts_its_device() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cfg = kiseki_config::PrinterConfig::load(
        root.join("configs/printers/sovol-sv06-ace.kdl"),
        &kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    let i = cfg.devices.iter().position(|d| d.name == "host").unwrap();
    let mut host = cfg.devices.swap_remove(i);
    host.name = format!("config-{}", std::process::id());
    let name = host.name.clone();
    // Alone: nothing refers to the boards that are not here.
    cfg.devices = vec![host];
    cfg.steppers.clear();
    cfg.motor_groups.clear();
    cfg.load_cells.clear();
    cfg.spi_buses.clear();
    cfg.accelerometers.retain(|a| a.device == i);
    cfg.accelerometers[0].device = 0;
    let o = kiseki_machine::OpenOptions {
        process_program: Some(program().into()),
        ..Default::default()
    };
    // With its sensor: this computer has the node or is told which it lacks.
    if !Path::new("/dev/spidev1.0").exists() {
        let Err(e) = kiseki_machine::open_links_with(&cfg, &o) else {
            panic!("opened");
        };
        assert!(
            e.to_string().contains("/dev/spidev1.0 does not exist"),
            "{e}"
        );
    }
    cfg.accelerometers.clear();
    let e = kiseki_machine::open_links_with(&cfg, &Default::default());
    assert!(e.is_err_and(|e| e.to_string().contains("only ks-printer starts")));
    let (mut links, _) = kiseki_machine::open_links_with(&cfg, &o).unwrap();
    let Some(kiseki_machine::MachineLink::Serial(l)) = links.pop() else {
        panic!("one serial link");
    };
    let mut c = Client::new(l);
    assert_eq!(c.identify().unwrap().board_hash, cfg.expected_build(0).hash);
    drop(c);
    gone(&name);
}
