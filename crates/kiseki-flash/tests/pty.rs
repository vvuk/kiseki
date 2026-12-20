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

const NEW: u64 = 0x015c_0944_0000_0001;
const OLD: u64 = 0x015c_0944_0000_0002;
/// The chip UID of the simulated boards, and what the fake probe reads.
const UID: [u8; 12] = *b"kiseki-uid-1";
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
    /// `read` prints [`UID`] as three words; `download` exits `download`;
    /// `reset` runs `on_reset` (shell).
    fn tool(&self, probes: &str, download: i32, on_reset: &str) {
        self.tool_with(
            probes,
            &uid_words(&UID),
            &format!("exit {download}"),
            on_reset,
        );
    }

    /// The fake probe-rs with `read`'s output and `download`'s shell.
    fn tool_with(&self, probes: &str, read: &str, download: &str, on_reset: &str) {
        self.tool_script(probes, read, download, "exit 0", on_reset);
    }

    /// The fake probe-rs with `run`'s shell too (`run`).
    fn tool_script(&self, probes: &str, read: &str, download: &str, run: &str, on_reset: &str) {
        let s = format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$1\" in\n\
             list) printf '%s' '{probes}' ;;\n\
             read) echo '{read}' ;;\n\
             download) echo 'fake probe-rs: Erasing ...'; {download} ;;\n\
             run) {run} ;;\n\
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

fn uid_words(uid: &[u8; 12]) -> String {
    uid.chunks(4)
        .map(|c| format!("{:08x}", u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
        .collect::<Vec<_>>()
        .join(" ")
}

fn board_sim(id: &str, hash: u64) -> PtySim {
    let resources = SimResources {
        board_hash: hash,
        ..Default::default()
    };
    spawn_pty(SimConfig {
        device_id: kiseki_proto::DeviceId::new(id).unwrap(),
        unique_id: UID.to_vec(),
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
        chip_suffix: false,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-skr-mini-e3-v3.0".into(),
        chip: "STM32G0B1RE".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/nonexistent/kiseki-fw-stm32"),
        build_hash: NEW,
        can_interface: None,
        can_bitrate: None,
        uart_baud: None,
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: 0x0800_2000,
        flash_end: 0x0808_0000,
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
    assert_eq!(r, "Device is ready as 'skr'");
    let l = b.tool_log();
    assert_eq!(
        l,
        "list\n\
         read --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive b32 0x1fff7590 3\n\
         download --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive --verify /nonexistent/kiseki-fw-stm32\n\
         reset --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive\n"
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
            .to_string()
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
            .to_string()
            .contains("did not come back as `skr` within 2 s"),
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
            .to_string()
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
        e.message
            .to_string()
            .contains("`probe-rs download` failed (exit 3)")
            && e.message.to_string().contains("partly written"),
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
    assert!(
        e.message
            .to_string()
            .contains("2 debug probes are attached"),
        "{e}"
    );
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
            .to_string()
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
    assert!(r.contains("ready as 'skr'"), "{r}");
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
    writeln!(&f, "pid 4242, ks-printer").unwrap();
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .starts_with("mcu is owned by ks-printer (pid 4242)")
            && e.message.to_string().contains("systemctl stop kiseki"),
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
        e.message.to_string().contains("does not answer Identify")
            && e.message.to_string().contains("--dead-board"),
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
        e.message.to_string().contains("state unknown")
            && e.message.to_string().contains("no terminal to ask"),
        "{e}"
    );
    assert!(b.tool_log().is_empty(), "{}", b.tool_log());
}

/// Review finding 1 on the system path: a probe wired to another chip
/// (its UID differs) is refused before anything is written.
#[test]
fn a_probe_on_another_board_is_refused_before_the_write() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("otherchip");
    let old = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    b.tool_with(ONE_PROBE, &uid_words(b"another-chip"), "exit 0", "true");
    let e = b.run(target("skr"), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("probe 1366:0101:000801 is NOT wired to mcu"),
        "{e}"
    );
    no_tool_write(&b);
    assert!(b.tool_log().contains("read --chip"));
}

/// Review "not checked": while probe-rs runs (the tool's own session is
/// closed), another Kiseki process opening the board by its node path or
/// its by-id path is refused by the identity lock the run holds: it sends
/// nothing, not even Identify.
#[test]
fn another_kiseki_process_cannot_open_the_board_while_the_probe_writes() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("window");
    let old = board_sim("skr", OLD);
    let new = board_sim("skr", NEW);
    b.plug("skr", &old.path);
    let started = b.dir.join("download-started");
    let done = b.dir.join("download-may-end");
    // download: say it started, then wait (bounded) for the test.
    b.tool_with(
        ONE_PROBE,
        &uid_words(&UID),
        &format!(
            "touch '{}'; i=0; while [ ! -e '{}' ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done; exit 0",
            started.display(),
            done.display()
        ),
        &b.reboot_into("skr", "skr", &new.path),
    );
    let by_id = b.by_id.join(link_name("skr"));
    let node = old.path.clone();
    let (lock_dir, ids, sys) = (owner::lock_dir(), b.by_id.clone(), b.dir.join("sys"));
    // Another process (this test binary, running `helper_open_board`):
    // locks held in this process are shared with this process's own
    // opens, so only a separate process shows what another Kiseki host
    // would get.
    let other = std::thread::spawn(move || {
        let mut n = 0;
        while !started.exists() {
            n += 1;
            assert!(n < 200, "download never started");
            std::thread::sleep(Duration::from_millis(25));
        }
        let open = |path: &str| {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "helper_open_board", "--ignored", "--nocapture"])
                .env("KISEKI_FLASH_TEST_OPEN", path)
                .env(owner::LOCK_DIR_ENV, &lock_dir)
                .env(owner::TEST_BY_ID_ENV, &ids)
                .env(owner::TEST_SYS_ENV, &sys)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        let r = (open(&node), open(by_id.to_str().unwrap()));
        std::fs::write(&done, "").unwrap();
        r
    });
    let r = b.run(target("skr"), req());
    let (by_node, by_link) = other.join().unwrap();
    assert!(r.is_ok(), "{r:?}");
    for (what, out) in [("node path", by_node), ("by-id path", by_link)] {
        assert!(
            out.contains("HELPER REFUSED") && out.contains("skr"),
            "{what}: {out}"
        );
    }
    // Nothing but the flash run's own requests reached the old board:
    // its only host was the run (Identify and the reads).
    assert!(!old.handle.outputs().enabled.iter().any(|e| *e));
}

/// Review finding 5 (4 in the brief): a timeout stops the tool's whole
/// process group, a child it started included, and reaps the tool.
#[test]
fn a_timeout_kills_the_whole_process_group() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("pgroup");
    let old = board_sim("skr", OLD);
    b.plug("skr", &old.path);
    let pidfile = b.dir.join("grandchild.pid");
    b.tool_with(
        ONE_PROBE,
        &uid_words(&UID),
        &format!("sleep 30 & echo $! > '{}'; wait; exit 0", pidfile.display()),
        "true",
    );
    let mut p = plan(target("skr"), req()).unwrap();
    p.timeouts.download = Duration::from_millis(800);
    p.timeouts.short_tool = Duration::from_secs(10);
    let e = flash(&p, &mut b.env()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("did not finish within"),
        "{e}"
    );
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The grandchild is gone (or a zombie of its new parent, never
    // running): bounded wait for init to reap it.
    let alive = |pid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| s.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
            .unwrap_or(false)
    };
    let mut n = 0;
    while alive(pid) {
        n += 1;
        assert!(
            n < 100,
            "the tool's child {pid} still runs after the timeout"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // No zombie child of this process is left: every child was reaped.
    let me = std::process::id().to_string();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        if let Ok(st) = std::fs::read_to_string(e.path().join("stat"))
            && let Some((_, r)) = st.rsplit_once(") ")
        {
            let f: Vec<&str> = r.split(' ').collect();
            assert!(
                !(f.first() == Some(&"Z") && f.get(1) == Some(&me.as_str())),
                "zombie child {:?}",
                e.file_name()
            );
        }
    }
}

/// Delta review finding 4, the firmware side: a board (fw-core in the
/// simulator) whose UID bytes are the shared vector's reports its hash as
/// `uid_hash`, read here through the flash step's own session.
#[test]
fn uid_vector_through_the_firmware_report() {
    use kiseki_flash::Env as _;
    use kiseki_proto::identity::uid_vector::{BYTES, HASH};
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let b = Bench::new("uidvec");
    let sim = spawn_pty(SimConfig {
        device_id: kiseki_proto::DeviceId::new("skr").unwrap(),
        unique_id: BYTES.to_vec(),
        ..Default::default()
    })
    .unwrap();
    let mut s = b.env().open(&sim.path).unwrap();
    s.identify().unwrap();
    assert_eq!(s.read_state().unwrap().uid_hash, Some(HASH));
}

// ---- Interrupts (delta review finding 1) ----
//
// The flash runs in a separate process (this test binary, `helper_flash`)
// started by `setsid -c` on a pty: it leads its own session with the pty
// as its controlling terminal and is the foreground process group, as
// `ks-fw` is in a terminal (`cargo run` execs the tool on Unix).
// Ctrl-C is the byte 0x03 written to the pty master: the line discipline
// sends SIGINT to the foreground group, exactly as a terminal does. The
// fake `probe-rs` runs in its own group (`process_group(0)`), so only the
// tool's handler can stop it.

/// Where the interrupt tests hold the fake probe-rs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// `flash`: `probe-rs download`.
    FlashDownload,
    /// `run`: its `probe-rs download`.
    RunDownload,
    /// `run`: `probe-rs run` (the log).
    RunRun,
}

struct Interrupted {
    b: Bench,
    _old: PtySim,
    _new: PtySim,
    node: String,
    fake_pid_file: PathBuf,
    started: PathBuf,
    done: PathBuf,
    tool: std::process::Child,
    master: serialport::TTYPort,
    out: std::sync::Arc<Mutex<String>>,
    reader: Option<std::thread::JoinHandle<serialport::TTYPort>>,
}

fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
        .unwrap_or(false)
}

impl Interrupted {
    /// A flash in its own session on a pty; returns once the fake
    /// `download` runs (it waits, bounded at 20 s, for `done`).
    fn start(name: &str) -> Self {
        Self::start_as(name, Phase::FlashDownload)
    }

    /// As [`Interrupted::start`], for `phase`: `flash`'s or `debug-run`'s
    /// download, or `debug-run`'s `probe-rs run` (which then records a SIGINT
    /// in `sigint` and ends with exit 0, as probe-rs does on Ctrl-C).
    fn start_as(name: &str, phase: Phase) -> Self {
        let b = Bench::new(name);
        let old = board_sim("skr", OLD);
        let new = board_sim("skr", NEW);
        b.plug("skr", &old.path);
        let started = b.dir.join("download-started");
        let done = b.dir.join("download-may-end");
        let fake_pid_file = b.dir.join("download.pid");
        let wait = format!(
            "echo $$ > '{}'; touch '{}'; i=0; while [ ! -e '{}' ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done; exit 0",
            fake_pid_file.display(),
            started.display(),
            done.display()
        );
        let sigint = b.dir.join("sigint");
        let (download, run) = match phase {
            Phase::RunRun => (
                "exit 0".to_string(),
                format!("trap \"touch '{}'; exit 0\" INT; {wait}", sigint.display()),
            ),
            _ => (wait, "exit 0".to_string()),
        };
        b.tool_script(
            ONE_PROBE,
            &uid_words(&UID),
            &download,
            &run,
            &b.reboot_into("skr", "skr", &new.path),
        );
        use serialport::SerialPort as _;
        let (master, slave) = serialport::TTYPort::pair().unwrap();
        let slave_path = slave.name().unwrap();
        // serialport leaves the pty raw; a terminal has ISIG on.
        let st = std::process::Command::new("stty")
            .args(["-F", &slave_path, "sane"])
            .status()
            .unwrap();
        assert!(st.success());
        let tty = || {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&slave_path)
                .unwrap()
        };
        let tool = std::process::Command::new("setsid")
            .arg("-c")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "helper_flash", "--ignored", "--nocapture"])
            .env("KISEKI_FLASH_TEST_FLASH_PATH", b.env().path.unwrap())
            .env(
                "KISEKI_FLASH_TEST_RUN",
                if phase == Phase::FlashDownload {
                    ""
                } else {
                    "1"
                },
            )
            .env(owner::LOCK_DIR_ENV, owner::lock_dir())
            .env(owner::TEST_BY_ID_ENV, &b.by_id)
            .env(owner::TEST_SYS_ENV, b.dir.join("sys"))
            .stdin(tty())
            .stdout(tty())
            .stderr(tty())
            .spawn()
            .unwrap();
        drop(slave);
        let out = std::sync::Arc::new(Mutex::new(String::new()));
        let mut rd = master.try_clone_native().unwrap();
        rd.set_timeout(Duration::from_millis(50)).unwrap();
        let o = out.clone();
        let reader = std::thread::spawn(move || {
            use std::io::Read;
            use std::os::fd::AsRawFd;
            let mut buf = [0u8; 512];
            let push = |b: &[u8]| o.lock().unwrap().push_str(&String::from_utf8_lossy(b));
            // Bounded by time (a loaded machine makes the test slow, not
            // the reader's iteration count); ends when the pty closes.
            let end = std::time::Instant::now() + Duration::from_secs(120);
            while std::time::Instant::now() < end {
                match rd.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => push(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => {
                        // serialport's read polls first and reports
                        // POLLIN|POLLHUP (the tool wrote its last line and
                        // exited) as an error without reading: the tail is
                        // still in the master's buffer. Drain it: with the
                        // slave hung up, read returns the bytes, then EIO,
                        // never blocks.
                        for _ in 0..1024 {
                            match nix::unistd::read(rd.as_raw_fd(), &mut buf) {
                                Ok(n) if n > 0 => push(&buf[..n]),
                                _ => break,
                            }
                        }
                        break;
                    }
                }
            }
            rd
        });
        let node = old.path.clone();
        let mut t = Interrupted {
            b,
            _old: old,
            _new: new,
            node,
            fake_pid_file,
            started,
            done,
            tool,
            master,
            out,
            reader: Some(reader),
        };
        let mut n = 0;
        while !t.started.exists() {
            n += 1;
            if n >= 400 {
                let _ = t.tool.kill();
                panic!("download never started: {}", t.output());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        t
    }

    fn output(&self) -> String {
        self.out.lock().unwrap().clone()
    }

    fn fake_pid(&self) -> i32 {
        std::fs::read_to_string(&self.fake_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn ctrl_c(&mut self) {
        use std::io::Write;
        self.master.write_all(&[0x03]).unwrap();
        self.master.flush().unwrap();
    }

    fn sigterm(&self) {
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(i32::try_from(self.tool.id()).unwrap()),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
    }

    /// What another Kiseki process gets opening the board's node now.
    fn other_open(&self) -> String {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "helper_open_board", "--ignored", "--nocapture"])
            .env("KISEKI_FLASH_TEST_OPEN", &self.node)
            .env(owner::LOCK_DIR_ENV, owner::lock_dir())
            .env(owner::TEST_BY_ID_ENV, &self.b.by_id)
            .env(owner::TEST_SYS_ENV, self.b.dir.join("sys"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// The board stays locked and the fake keeps writing for `ms`.
    fn held_for(&self, ms: u64) {
        let pid = self.fake_pid();
        for _ in 0..(ms / 250) {
            assert!(alive(pid), "the write was cut: {}", self.output());
            let o = self.other_open();
            assert!(o.contains("HELPER REFUSED"), "lock not held: {o}");
            assert!(
                self.tool.id() > 0 && alive(i32::try_from(self.tool.id()).unwrap()),
                "the tool ended while the write ran: {}",
                self.output()
            );
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Wait (bounded) for the tool to end; its exit code. While the fake
    /// lives, the board stays locked against another process.
    fn finish(mut self, within: Duration) -> (i32, String, String, Bench) {
        let pid = self.fake_pid();
        let t0 = std::time::Instant::now();
        let code = loop {
            if let Some(st) = self.tool.try_wait().unwrap() {
                break st.code().unwrap_or(-1);
            }
            if alive(pid) {
                let o = self.other_open();
                assert!(
                    o.contains("HELPER REFUSED") || !alive(pid),
                    "the board was free while probe-rs ran: {o}"
                );
            }
            if t0.elapsed() > within {
                let _ = self.tool.kill();
                let _ = self.tool.wait();
                panic!("the tool did not end within {within:?}: {}", self.output());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        // The fake tool and its children are gone: the tool reaped its
        // child before exiting (an orphan would be running, or a zombie
        // until init reaps it: bounded wait).
        let mut n = 0;
        while alive(pid) {
            n += 1;
            assert!(n < 50, "probe-rs ({pid}) left running");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.reader.take().unwrap().join();
        // The locks went with the tool: another process gets the board.
        let after = self.other_open();
        assert!(after.contains("HELPER OPENED"), "{after}");
        let out = self.output();
        (code, out, self.b.tool_log(), self.b)
    }
}

/// One Ctrl-C during `download`: the write is let finish, the lock held
/// throughout, then the tool stops before the reset, exit 1.
#[test]
fn ctrl_c_during_the_write_lets_it_finish_and_skips_the_reset() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let mut t = Interrupted::start("ctrlc1");
    t.ctrl_c();
    t.held_for(1000);
    assert!(
        t.output().contains("interrupt held until"),
        "{}",
        t.output()
    );
    std::fs::write(&t.done, "").unwrap();
    let (code, out, log, _b) = t.finish(Duration::from_secs(10));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("flash interrupted"), "{out}");
    assert!(
        out.contains("NOT reset") && out.contains("run the flash again"),
        "{out}"
    );
    assert!(log.contains("download") && !log.contains("reset"), "{log}");
}

/// A second Ctrl-C stops the write at once: the fake's group is killed
/// and reaped, the lock held until then, exit 1 with "interrupted".
#[test]
fn a_second_ctrl_c_stops_the_write_promptly() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let mut t = Interrupted::start("ctrlc2");
    t.ctrl_c();
    t.held_for(500);
    t.ctrl_c();
    // SIGTERM ends the fake shell at once; the bound covers the grace.
    let (code, out, log, _b) = t.finish(Duration::from_secs(5));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("interrupted: `probe-rs download"), "{out}");
    assert!(
        out.contains("flash interrupted") && out.contains("partly written"),
        "{out}"
    );
    assert!(!log.contains("reset"), "{log}");
}

/// The same for SIGTERM sent to the tool's pid (a service stop, `kill`):
/// the first is held during the write, the second stops it.
#[test]
fn sigterm_during_the_write_is_held_then_a_second_stops_it() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let t = Interrupted::start("term");
    t.sigterm();
    t.held_for(500);
    assert!(
        t.output().contains("SIGTERM: interrupt held"),
        "{}",
        t.output()
    );
    t.sigterm();
    let (code, out, log, _b) = t.finish(Duration::from_secs(5));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("interrupted: `probe-rs download"), "{out}");
    assert!(!log.contains("reset"), "{log}");
}

/// `run` (review finding 3): Ctrl-C during the write is `flash`'s (held,
/// the write let finish, nothing more: no `probe-rs run`), exit 1.
#[test]
fn run_ctrl_c_during_the_write_is_held_as_flash() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let mut t = Interrupted::start_as("runw", Phase::RunDownload);
    t.ctrl_c();
    t.held_for(500);
    assert!(
        t.output().contains("interrupt held until"),
        "{}",
        t.output()
    );
    std::fs::write(&t.done, "").unwrap();
    let (code, out, log, _b) = t.finish(Duration::from_secs(10));
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("flash interrupted") && out.contains("NOT reset"),
        "{out}"
    );
    assert!(
        log.contains("download") && !log.contains("run --chip") && !log.contains("reset"),
        "{log}"
    );
}

/// `run`: Ctrl-C while `probe-rs run` streams the log reaches probe-rs as
/// SIGINT (its own way out), and the run ends normally, exit 0.
#[test]
fn run_ctrl_c_during_the_log_is_passed_on_and_ends_normally() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let mut t = Interrupted::start_as("runr", Phase::RunRun);
    let sigint = t.b.dir.join("sigint");
    t.ctrl_c();
    let (code, out, log, b) = t.finish(Duration::from_secs(5));
    assert_eq!(code, 0, "{out}");
    assert!(
        b.dir.join("sigint").exists() || sigint.exists(),
        "probe-rs got no SIGINT: {out}"
    );
    assert!(
        out.contains("passed on to `probe-rs run` as SIGINT"),
        "{out}"
    );
    assert!(
        out.contains(
            "HELPER FLASHED: Stopped: the image is written and verified; mcu may be left halted"
        ),
        "{out}"
    );
    assert!(
        log.contains("run --chip") && log.contains("--preverify"),
        "{log}"
    );
}

/// Run by the interrupt tests in their own session; does nothing on its own.
#[test]
#[ignore]
fn helper_flash() {
    let Some(path) = std::env::var_os("KISEKI_FLASH_TEST_FLASH_PATH") else {
        return;
    };
    let r = if std::env::var_os("KISEKI_FLASH_TEST_RUN").is_some_and(|v| !v.is_empty()) {
        Request {
            run: true,
            ..Default::default()
        }
    } else {
        req()
    };
    let mut p = plan(target("skr"), r).unwrap();
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.download = Duration::from_secs(30);
    p.timeouts.short_tool = Duration::from_secs(10);
    let mut env = SystemEnv::new(kiseki_time::Clock::real());
    env.path = Some(path);
    env.interactive = Some(false);
    match flash(&p, &mut env) {
        Ok(l) => {
            println!("HELPER FLASHED: {l}");
            std::process::exit(0)
        }
        Err(f) => {
            println!("HELPER FAILED: {}", f.message);
            std::process::exit(f.kind as i32)
        }
    }
}

/// Run by `another_kiseki_process_cannot_open_the_board_while_the_probe_writes`
/// in a child process; does nothing on its own.
#[test]
#[ignore]
fn helper_open_board() {
    let Some(path) = std::env::var_os("KISEKI_FLASH_TEST_OPEN") else {
        return;
    };
    match kiseki_link::serial::SerialLink::open(path.to_str().unwrap()) {
        Ok(_) => println!("HELPER OPENED"),
        Err(e) => println!("HELPER REFUSED: {e}"),
    }
}

/// After a hangup (the terminal closed: writes fail with EIO) the tool's
/// output lines must not panic: the run ends with its own exit code, not
/// 101 (flash2 review finding 5). Shown with a closed pipe (EPIPE), which
/// makes `println!` panic the same way and, unlike a pty here, cannot be
/// kept open by a descriptor the child inherited.
#[test]
fn output_after_a_hangup_does_not_panic() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-hup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let go = dir.join("go");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "helper_say_after_hangup",
            "--ignored",
            "--nocapture",
        ])
        .env("KISEKI_FLASH_TEST_HUP_GO", &go)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Once the helper runs (the test harness has printed its lines), the
    // reader goes away: every later write fails.
    let ready = dir.join("go.ready");
    let mut n = 0;
    while !ready.exists() {
        n += 1;
        assert!(n < 1500, "the helper never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(child.stdout.take());
    drop(child.stderr.take());
    std::fs::write(&go, "").unwrap();
    let t0 = std::time::Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st.code();
        }
        if t0.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the helper did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(3), "a write after the reader went away panicked");
}

/// Run by `output_after_a_hangup_does_not_panic`; does nothing on its own.
#[test]
#[ignore]
fn helper_say_after_hangup() {
    let Some(go) = std::env::var_os("KISEKI_FLASH_TEST_HUP_GO") else {
        return;
    };
    let go = std::path::PathBuf::from(go);
    std::fs::write(go.with_extension("ready"), "").unwrap();
    for _ in 0..1500 {
        if go.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut env = SystemEnv::new(kiseki_time::Clock::real());
    for i in 0..3 {
        kiseki_term::Term::line(&mut env, &format!("line {i} after the hangup"));
    }
    std::process::exit(3);
}
