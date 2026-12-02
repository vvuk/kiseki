// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End to end on the system environment: the real serial path, ownership
//! locks, by-id lookup and subprocess handling, with a fake `probe-rs` on a
//! test PATH and simulated boards on ptys. The fake tool "reboots" the
//! board by moving the by-id link from the old image's pty to the new
//! one's. Real time (ptys and a subprocess); every wait is bounded by the
//! plan's short test timeouts. No real board or probe is touched: the
//! by-id directory, sysfs root and lock directory are private.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use kiseki_flash::{ExitKind, LinkClass, Method, Request, SystemEnv, Target, flash, plan};
use kiseki_link::owner::{self, IdentityRoots};
use kiseki_sim::{PtySim, SimConfig, SimResources, spawn_pty};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const NEW: u64 = 0x0bad_cafe_0000_0001;
const OLD: u64 = 0x0bad_cafe_0000_0002;
const ONE_PROBE: &str =
    "The following debug probes were found:\n[0]: J-Link (J-Link) -- 1366:0101:000801 (J-Link)\n";

/// The identity roots are process-wide: one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

struct Bench {
    dir: PathBuf,
    by_id: PathBuf,
    log: PathBuf,
}

fn link_name(id: &str) -> String {
    format!("usb-Kiseki_Kiseki_device_{id}-if00")
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("kiseki-flash-pty-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let by_id = dir.join("by-id");
        std::fs::create_dir_all(&by_id).unwrap();
        std::fs::create_dir_all(dir.join("sys")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        owner::private_lock_dir_for_tests();
        owner::set_identity_roots(Some(IdentityRoots {
            sys: dir.join("sys"),
            by_id: by_id.clone(),
        }));
        let log = dir.join("tool.log");
        Bench { dir, by_id, log }
    }

    fn plug(&self, id: &str, path: &str) {
        std::os::unix::fs::symlink(path, self.by_id.join(link_name(id))).unwrap();
    }

    /// The fake probe-rs: logs its arguments; `list` prints `probes`;
    /// `download` exits `download`; `reset` runs `on_reset` (shell).
    fn tool(&self, probes: &str, download: i32, on_reset: &str) {
        let s = format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$1\" in\n\
             list) printf '%s' '{probes}' ;;\n\
             download) echo 'fake probe-rs: Erasing ...'; exit {download} ;;\n\
             reset) {on_reset} ;;\nesac\nexit 0\n",
            log = self.log.display()
        );
        let p = self.dir.join("bin/probe-rs");
        std::fs::write(&p, s).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The reset moves `from`'s link to `to_id` on `to_path`.
    fn reboot_into(&self, from: &str, to_id: &str, to_path: &str) -> String {
        format!(
            "rm -f '{}'; ln -s '{to_path}' '{}'",
            self.by_id.join(link_name(from)).display(),
            self.by_id.join(link_name(to_id)).display()
        )
    }

    fn tool_log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn env(&self) -> SystemEnv {
        let mut e = SystemEnv::new(kiseki_time::Clock::real());
        e.path = Some(format!("{}:/usr/bin:/bin", self.dir.join("bin").display()).into());
        e.interactive = Some(false);
        e
    }

    fn run(&self, t: Target, r: Request) -> Result<String, kiseki_flash::Failure> {
        let mut p = plan(t, r)?;
        p.timeouts.come_back = Duration::from_secs(2);
        p.timeouts.download = Duration::from_secs(10);
        p.timeouts.short_tool = Duration::from_secs(10);
        flash(&p, &mut self.env())
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        owner::set_identity_roots(None);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn board_sim(id: &str, hash: u64) -> PtySim {
    let resources = SimResources {
        board_hash: hash,
        ..Default::default()
    };
    spawn_pty(SimConfig {
        device_id: kiseki_proto::DeviceId::new(id).unwrap(),
        resources,
        ..Default::default()
    })
    .unwrap()
}

fn target(id: &str) -> Target {
    Target {
        device: Some("mcu".into()),
        id: Some(id.into()),
        previous_id: None,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-skr-mini-e3-v3.0".into(),
        chip: "STM32G0B1RE".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/nonexistent/kiseki-fw-stm32"),
        build_hash: NEW,
    }
}

fn req() -> Request {
    Request {
        method: Some(Method::ProbeRs),
        ..Default::default()
    }
}

fn no_tool_write(b: &Bench) {
    let l = b.tool_log();
    assert!(
        !l.contains("download") && !l.contains("reset"),
        "tool ran: {l}"
    );
}

#[test]
fn flashes_and_checks_the_new_image() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("ok");
    let old = board_sim("skr", OLD);
    let new = board_sim("skr", NEW);
    b.plug("skr", &old.path);
    b.tool(ONE_PROBE, 0, &b.reboot_into("skr", "skr", &new.path));
    let r = b.run(target("skr"), req()).unwrap();
    assert_eq!(
        r,
        format!(
            "flashed mcu: /nonexistent/kiseki-fw-stm32 build hash {NEW:#018x}, came back as skr"
        )
    );
    let l = b.tool_log();
    assert_eq!(
        l,
        "list\ndownload --verify --chip STM32G0B1RE /nonexistent/kiseki-fw-stm32\nreset --chip STM32G0B1RE\n"
    );
    // The locks were released at the end.
    assert!(owner::claim_all(&[owner::Claim::UsbId("skr".into())]).is_ok());
}

#[test]
fn comes_back_with_the_old_hash() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("oldhash");
    let old = board_sim("skr", OLD);
    let again = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    b.tool(ONE_PROBE, 0, &b.reboot_into("skr", "skr", &again.path));
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .contains(&format!("came back as `skr` with build hash {OLD:#018x}")),
        "{e}"
    );
}

#[test]
fn never_comes_back() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("gone");
    let old = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    b.tool(
        ONE_PROBE,
        0,
        &format!("rm -f '{}'", b.by_id.join(link_name("skr")).display()),
    );
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .contains("did not come back under id `skr` within 2 s"),
        "{e}"
    );
}

#[test]
fn comes_back_under_the_old_id() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("oldid");
    let old = board_sim("skr-old", OLD);
    let again = board_sim("skr-old", OLD);
    b.plug("skr-old", &old.path);
    b.tool(
        ONE_PROBE,
        0,
        &b.reboot_into("skr-old", "skr-old", &again.path),
    );
    let mut t = target("skr-new");
    t.previous_id = Some("skr-old".into());
    let e = b.run(t, req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .contains("still on USB under its old id `skr-old`"),
        "{e}"
    );
}

#[test]
fn the_tool_fails_midway() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("toolfail");
    let old = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    b.tool(ONE_PROBE, 3, "true");
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.contains("`probe-rs download` failed (exit 3)")
            && e.message.contains("partly written"),
        "{e}"
    );
    assert!(!b.tool_log().contains("reset"));
}

#[test]
fn two_probes_are_refused() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("twoprobes");
    let old = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    b.tool(
        &format!("{ONE_PROBE}[1]: STLink V2 -- 0483:3748:55FF (ST-LINK)\n"),
        0,
        "true",
    );
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.contains("2 debug probes are attached"), "{e}");
    no_tool_write(&b);
}

#[test]
fn energised_board_refused_then_forced() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("energised");
    let old = board_sim("skr", OLD);
    let new = board_sim("skr", NEW);
    b.plug("skr", &old.path);
    {
        // Another session enables X and goes away (the driver stays
        // enabled: no host-loss timeout was set).
        let l = kiseki_link::serial::SerialLink::open(&old.path).unwrap();
        let mut c = kiseki_host::Client::new(l);
        c.identify().unwrap();
        kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
            .unwrap();
        c.enable_motor(0, true).unwrap();
    }
    b.tool(ONE_PROBE, 0, &b.reboot_into("skr", "skr", &new.path));
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .contains("motor 0 is enabled and holding; resetting releases it"),
        "{e}"
    );
    assert!(!b.tool_log().contains("list"), "{}", b.tool_log());
    assert!(
        old.handle.outputs().enabled[0],
        "the refusal changed nothing on the board"
    );
    let r = b
        .run(
            target("skr"),
            Request {
                force_release: true,
                ..req()
            },
        )
        .unwrap();
    assert!(r.contains("came back as skr"), "{r}");
}

#[test]
fn owned_by_a_daemon_nothing_reaches_the_pty() {
    use std::io::{Read, Write};
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("owned");
    // A raw pty: whatever the tool sent would be readable on the master.
    let (master, slave) = serialport::TTYPort::pair().unwrap();
    let path = serialport::SerialPort::name(&slave).unwrap();
    b.plug("skr", &path);
    b.tool(ONE_PROBE, 0, "true");
    let lock = owner::lock_dir().join(owner::usb_id_lock_name("skr"));
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock)
        .unwrap();
    f.try_lock().unwrap();
    f.set_len(0).unwrap();
    writeln!(&f, "pid 4242, kiseki-daemon").unwrap();
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.starts_with(
            "device mcu is owned by kiseki-daemon (pid 4242). Stop it (systemctl stop kiseki-daemon"
        ),
        "{e}"
    );
    assert!(b.tool_log().is_empty());
    let mut m = master;
    serialport::SerialPort::set_timeout(&mut m, Duration::from_millis(50)).unwrap();
    let mut buf = [0u8; 64];
    assert!(
        !matches!(m.read(&mut buf), Ok(n) if n > 0),
        "bytes reached the board"
    );
    drop(f);
    drop(slave);
}

#[test]
fn silent_board_is_refused_non_interactive() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("silent");
    // Nobody answers on this pty: no Kiseki image.
    let (_master, slave) = serialport::TTYPort::pair().unwrap();
    let path = serialport::SerialPort::name(&slave).unwrap();
    b.plug("skr", &path);
    b.tool(ONE_PROBE, 0, "true");
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.contains("does not answer Identify") && e.message.contains("--dead-board"),
        "{e}"
    );
    let e = b
        .run(
            target("skr"),
            Request {
                dead_board: true,
                ..req()
            },
        )
        .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.contains("state is unknown") && e.message.contains("no terminal to ask"),
        "{e}"
    );
    assert!(b.tool_log().is_empty(), "{}", b.tool_log());
}
