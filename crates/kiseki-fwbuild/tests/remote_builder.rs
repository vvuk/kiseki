// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw build --use-remote-builder` on a printer package and `ks-fw
//! remote-builder` on a desktop package (K-884), both real `ks-fw`
//! processes talking over loopback; the desktop builds with a cargo
//! stand-in. Every wait has a deadline; the builder polls every 50 ms.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::pkg::*;
use kiseki_fwbuild::bundle::{self, Images, Request};
use kiseki_fwbuild::plan::Where;
use kiseki_fwbuild::{remote, saved};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const ENDER: &str = "configs/printers/ender3-skr-mini-eddy.kdl";
const NO_CARGO: &str = "/nonexistent/cargo-must-not-run";
const DESK_RELEASE: &str = "id       desk0001-00000000\ntarget   x86_64-unknown-linux-gnu\nbuilt    2026-12-15T08:00:00Z\nvendored no\n";
/// The longest any one step may take.
const WITHIN: Duration = Duration::from_secs(60);

/// `ks-fw` with the environment of `tests/remote.rs`'s `ks`.
fn command(exe: &Path, cwd: &Path, cargo: &Path, fake: &Path, v: &[&str]) -> Command {
    for d in ["by-id", "sys", "locks"] {
        std::fs::create_dir_all(fake.join(d)).unwrap();
    }
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(fake.join("locks"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut c = Command::new(exe);
    c.current_dir(cwd)
        .env("CARGO", cargo)
        .env("KISEKI_DATA", common::pkg::data_dir_for(exe))
        .env("NO_COLOR", "1")
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", cwd.join("no-xdg-config"))
        .env("KISEKI_LOCK_DIR", fake.join("locks"))
        .env("KISEKI_TEST_BY_ID_DIR", fake.join("by-id"))
        .env("KISEKI_TEST_SYS_DIR", fake.join("sys"))
        .stdin(Stdio::null())
        .args(v);
    c
}

fn run(
    exe: &Path,
    cwd: &Path,
    cargo: &Path,
    fake: &Path,
    v: &[&str],
) -> (Option<i32>, String, String) {
    let out = command(exe, cwd, cargo, fake, v).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A running `ks-fw` whose output is collected as it comes; killed when
/// dropped.
struct Proc {
    child: Child,
    out: Arc<kiseki_time::Monitor<String>>,
    err: Arc<kiseki_time::Monitor<String>>,
    readers: Vec<kiseki_time::Joiner<()>>,
}

impl Proc {
    fn spawn(mut c: Command) -> Proc {
        let mut child = c
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let clock = kiseki_time::Clock::real();
        let mut readers = Vec::new();
        let mut collect = |mut pipe: Box<dyn std::io::Read + Send>| {
            let m = Arc::new(kiseki_time::Monitor::new(&clock, String::new()));
            let m2 = m.clone();
            let j = clock
                .spawn("proc-output", move || {
                    let mut b = [0u8; 4096];
                    while let Ok(n) = pipe.read(&mut b) {
                        if n == 0 {
                            break;
                        }
                        m2.lock().push_str(&String::from_utf8_lossy(&b[..n]));
                        m2.notify_all();
                    }
                })
                .unwrap();
            readers.push(j);
            m
        };
        let out = collect(Box::new(child.stdout.take().unwrap()));
        let err = collect(Box::new(child.stderr.take().unwrap()));
        Proc {
            child,
            out,
            err,
            readers,
        }
    }

    fn text(&self) -> (String, String) {
        (self.out.lock().clone(), self.err.lock().clone())
    }

    /// Wait until standard output holds `want` `count` times; its text.
    fn wait_for(&self, want: &str, count: usize) -> String {
        self.wait_in(&self.out, want, count)
    }

    /// As [`Proc::wait_for`], for standard error: its reader is another
    /// thread, so a later line on standard output does not mean it is in.
    fn wait_for_err(&self, want: &str, count: usize) -> String {
        self.wait_in(&self.err, want, count)
    }

    fn wait_in(&self, text: &kiseki_time::Monitor<String>, want: &str, count: usize) -> String {
        let got = text.wait_timeout(WITHIN, |t| {
            (t.matches(want).count() >= count).then(|| t.clone())
        });
        got.unwrap_or_else(|| {
            let (o, e) = self.text();
            panic!("no `{want}` (x{count}) within {WITHIN:?}:\n{o}\n{e}")
        })
    }

    /// Wait for the process to end: its code and output.
    fn wait_exit(mut self) -> (Option<i32>, String, String) {
        let clock = kiseki_time::Clock::real();
        let step = Duration::from_millis(20);
        for _ in 0..(WITHIN.as_millis() / step.as_millis()) {
            if let Some(st) = self.child.try_wait().unwrap() {
                // The output readers end with the pipes.
                for j in self.readers.drain(..) {
                    j.join().unwrap();
                }
                let (o, e) = self.text();
                return (st.code(), o, e);
            }
            clock.sleep(step);
        }
        let (o, e) = self.text();
        panic!("still running after {WITHIN:?}:\n{o}\n{e}")
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The port of `Waiting for remote builder on A:PORT, B:PORT...`.
fn port_of(text: &str) -> u16 {
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("Waiting for remote builder on "))
        .unwrap_or_else(|| panic!("no waiting line:\n{text}"));
    let first = line.trim_end_matches("...").split(", ").next().unwrap();
    first.rsplit(':').next().unwrap().parse().unwrap()
}

/// A printer and a desktop package of one firmware source, the
/// desktop's cargo stand-in, and the printer's request staged for it.
struct Rig {
    printer: PathBuf,
    desk: PathBuf,
    pfake: PathBuf,
    dfake: PathBuf,
    cargo: PathBuf,
    /// Each device's name and image stem.
    staged: Vec<(String, String, PathBuf)>,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let printer = release_package(&format!("{name}-p"), Some(RELEASE));
        let desk = release_package(&format!("{name}-d"), Some(DESK_RELEASE));
        let (pfake, dfake) = (printer.join("fake"), desk.join("fake"));
        std::fs::create_dir_all(&pfake).unwrap();
        let cargo = fake_cargo(&dfake);
        let mut r = Rig {
            printer,
            desk,
            pfake,
            dfake,
            cargo,
            staged: Vec::new(),
        };
        let (code, text, err) = r.p(&["build-request", "--config", ENDER, "--out", "req.zip"]);
        assert_eq!(code, Some(0), "{text}\n{err}");
        std::fs::copy(r.printer.join("req.zip"), r.desk.join("req.zip")).unwrap();
        r.staged = r.stage(&r.desk.join("req.zip"));
        assert_eq!(r.staged.len(), 2);
        r
    }

    /// The desktop's stand-in builds of a request (as `tests/remote.rs`).
    fn stage(&self, zip: &Path) -> Vec<(String, String, PathBuf)> {
        let req = Request::parse(&bundle::read(zip).unwrap()).unwrap();
        let at = Where {
            repo: self.desk.clone(),
            cwd: self.desk.clone(),
            target_dir: Some(self.dfake.join("target")),
        };
        let source = kiseki_fwbuild::source::compute(&self.desk).unwrap().id;
        remote::plan_request(&req, &source, "desk", &at)
            .unwrap()
            .into_iter()
            .map(|dp| {
                let p = dp.plan;
                let image = firmware_elf(p.flash.app_start, 256, Some(p.build_hash));
                let b = p
                    .options_path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let elf = self.dfake.join(format!("{b}.elf"));
                std::fs::write(&elf, image).unwrap();
                std::fs::write(
                    self.dfake.join(format!("{b}.dest")),
                    p.elf.display().to_string(),
                )
                .unwrap();
                (dp.device, saved::file_stem(&p), elf)
            })
            .collect()
    }

    fn p(&self, v: &[&str]) -> (Option<i32>, String, String) {
        run(
            &self.printer.join("bin/ks-fw"),
            &self.printer,
            Path::new(NO_CARGO),
            &self.pfake,
            v,
        )
    }

    fn d(&self, v: &[&str]) -> (Option<i32>, String, String) {
        run(
            &self.desk.join("bin/ks-fw"),
            &self.desk,
            &self.cargo,
            &self.dfake,
            v,
        )
    }

    /// `build --use-remote-builder` on the printer, on `port` (0: any).
    fn listen(&self, port: u16) -> (Proc, u16) {
        let port_s = port.to_string();
        let p = Proc::spawn(command(
            &self.printer.join("bin/ks-fw"),
            &self.printer,
            Path::new(NO_CARGO),
            &self.pfake,
            &[
                "build",
                "--use-remote-builder",
                "--config",
                ENDER,
                "--listen-port",
                &port_s,
            ],
        ));
        let text = p.wait_for("Waiting for remote builder on ", 1);
        let bound = port_of(&text);
        if port != 0 {
            assert_eq!(bound, port);
        }
        (p, bound)
    }

    /// `remote-builder` on the desktop for `127.0.0.1:port`.
    fn builder(&self, port: u16) -> Proc {
        let target = format!("127.0.0.1:{port}");
        Proc::spawn(command(
            &self.desk.join("bin/ks-fw"),
            &self.desk,
            &self.cargo,
            &self.dfake,
            &[
                "remote-builder",
                "--printer",
                &target,
                "--poll-interval-ms",
                "50",
            ],
        ))
    }

    fn key(&self, stem: &str) -> String {
        let rel = saved::release(&self.printer).unwrap();
        std::fs::read_to_string(saved::dir(&self.printer, &rel).join(format!("{stem}.key")))
            .unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.printer);
        let _ = std::fs::remove_dir_all(&self.desk);
    }
}

/// The printer waits on a port it picks, the builder fetches, builds both devices
/// and uploads; the printer stores both with the builder's address as
/// their origin and exits 0. A second session on the same port is served
/// by the same builder; `flash` on the printer then uses the images with
/// no cargo.
#[test]
fn a_builder_serves_two_sessions_in_a_row() {
    let r = Rig::new("rb-two");
    let (first, port) = r.listen(0);
    let mut b = r.builder(port);
    let mut first = Some(first);
    for round in 1..=2 {
        let l = first.take().unwrap_or_else(|| {
            // Idle after the first session, before the printer is back.
            b.wait_for("waiting for http://127.0.0.1:", 1);
            r.listen(port).0
        });
        let (code, text, err) = l.wait_exit();
        assert_eq!(code, Some(0), "round {round}:\n{text}\n{err}");
        for want in [
            "request: 2 devices of ender3-skr-mini-eddy.kdl".to_string(),
            "ks-fw remote-builder --printer ".to_string(),
            "remote builder 127.0.0.1 fetched the build request".to_string(),
            "remote builder 127.0.0.1 is uploading the images (".to_string(),
            "stored 2 images from remote builder 127.0.0.1 in ".to_string(),
        ] {
            assert!(
                text.contains(&want),
                "round {round}: {want}:\n{text}\n{err}"
            );
        }
        for (_, stem, _) in &r.staged {
            assert!(text.contains(&format!("stored: {stem}\n")), "{text}");
            let key = r.key(stem);
            assert!(
                key.contains("\ninfo origin remote builder 127.0.0.1\n"),
                "{key}"
            );
        }
        let out = b.wait_for("done: http://127.0.0.1:", round);
        assert!(out.contains("request from http://127.0.0.1:"), "{out}");
    }
    assert!(b.running(), "the builder ended: {:?}", b.text());
    let (out, _) = b.text();
    // Idle again after each session.
    assert!(
        out.matches("waiting for http://127.0.0.1:").count() >= 1,
        "{out}"
    );
    drop(b);
    let (code, text, err) = r.p(&["flash", "--config", ENDER, "--dry-run"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert_eq!(
        text.matches("using saved image firmware-builds/").count(),
        2,
        "{text}"
    );
    assert!(text.contains("remote builder 127.0.0.1"), "{text}");
}

/// A builder of another firmware source refuses the request before cargo
/// and reports it: the printer prints the reason and exits 1, the builder
/// goes on. With the source fixed, a device whose build fails is reported
/// the same way (nothing uploaded).
#[test]
fn a_failed_build_is_reported_to_the_printer() {
    let r = Rig::new("rb-fail");
    std::fs::write(r.desk.join("fw/src.rs"), "// another firmware\n").unwrap();
    let (l, port) = r.listen(0);
    let mut b = r.builder(port);
    let (code, text, err) = l.wait_exit();
    assert_eq!(code, Some(1), "{text}\n{err}");
    let theirs = kiseki_fwbuild::source::compute(&r.printer).unwrap().id;
    for want in [
        "remote builder 127.0.0.1 could not build the request:".to_string(),
        format!("the request is for firmware source {theirs}"),
        "nothing was uploaded".to_string(),
    ] {
        assert!(err.contains(&want), "{want}:\n{text}\n{err}");
    }
    assert!(!r.dfake.join("log").exists(), "cargo was run");
    b.wait_for("reported the failure to http://127.0.0.1:", 1);
    assert!(b.running(), "{:?}", b.text());
    // The second device's image is missing: its build fails.
    std::fs::write(r.desk.join("fw/src.rs"), FW_SRC).unwrap();
    std::fs::remove_file(&r.staged[1].2).unwrap();
    let (l, _) = r.listen(port);
    let (code, text, err) = l.wait_exit();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("could not build the request:"), "{err}");
    assert!(err.contains(&r.staged[1].0), "{err}");
    assert!(err.contains("nothing was uploaded"), "{err}");
    assert!(!text.contains("stored:"), "{text}");
    b.wait_for("reported the failure to http://127.0.0.1:", 2);
    assert!(b.running(), "{:?}", b.text());
}

/// One HTTP exchange with the listener: status, headers text, body.
fn http(port: u16, head: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(WITHIN)).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let h = String::from_utf8_lossy(&out[..end]).into_owned();
    let code = h
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (code, h, out[end..].to_vec())
}

/// The listener with the daemon's paths: `ks-fw build --printer` is a
/// one-shot client of it; a wrong path, a wrong method and another
/// session's upload or failure report are refused and it goes on
/// waiting; an upload with a refused image answers `422` with the
/// per-image result and ends it with exit 1; a zip refused whole answers
/// `400` and ends it with exit 1.
#[test]
fn the_listener_answers_as_the_daemon_does() {
    let r = Rig::new("rb-shape");
    // `build --printer` against the listener.
    let (l, port) = r.listen(0);
    let url = format!("http://127.0.0.1:{port}");
    let (code, text, err) = r.d(&["build", "--printer", &url, "--out", "images.zip"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    for (_, stem, _) in &r.staged {
        assert!(text.contains(&format!("stored: {stem}\n")), "{text}");
    }
    let (code, text, err) = l.wait_exit();
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(
        text.contains("stored 2 images from remote builder 127.0.0.1"),
        "{text}"
    );
    // Refusals that leave the session open, then one refused image.
    let (l, port) = r.listen(0);
    let (code, head, zip) = http(
        port,
        "GET /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n",
        b"",
    );
    assert_eq!(code, 200);
    assert!(head.contains("Content-Type: application/zip"), "{head}");
    let session = head
        .lines()
        .find_map(|l| l.strip_prefix("Kiseki-Build-Session: "))
        .unwrap()
        .to_string();
    assert_eq!(session.len(), 16, "{head}");
    assert_eq!(
        Request::parse(&bundle::read_bytes(&zip).unwrap())
            .unwrap()
            .config,
        "ender3-skr-mini-eddy.kdl"
    );
    let (code, _, body) = http(port, "GET /api/other HTTP/1.1\r\nHost: x\r\n\r\n", b"");
    assert_eq!(code, 404, "{}", String::from_utf8_lossy(&body));
    let (code, _, body) = http(
        port,
        "POST /api/firmware/images HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
        b"",
    );
    assert_eq!(code, 400, "{}", String::from_utf8_lossy(&body));
    let (code, _, body) = http(
        port,
        "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nKiseki-Build-Session: 0000000000000000\r\nContent-Length: 3\r\n\r\n",
        b"abc",
    );
    assert_eq!(code, 409, "{}", String::from_utf8_lossy(&body));
    let (code, _, body) = http(
        port,
        "POST /api/firmware/failed HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\n\r\n",
        b"oops",
    );
    assert_eq!(code, 409, "{}", String::from_utf8_lossy(&body));
    let (code, _, body) = http(
        port,
        &format!(
            "POST /api/firmware/failed HTTP/1.1\r\nHost: x\r\nKiseki-Build-Session: {session}\r\n\r\n"
        ),
        b"",
    );
    assert_eq!(code, 400, "{}", String::from_utf8_lossy(&body));
    let (code, _, body) = http(
        port,
        &format!(
            "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            kiseki_api::MAX_FIRMWARE_UPLOAD + 1
        ),
        b"",
    );
    assert_eq!(code, 413, "{}", String::from_utf8_lossy(&body));
    let mut images = Images::parse(&bundle::read(&r.desk.join("images.zip")).unwrap()).unwrap();
    images.images[0].elf[100] ^= 1;
    let bad = images.to_zip().unwrap();
    let (code, _, body) = http(
        port,
        &format!(
            "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nKiseki-Build-Session: {session}\r\nContent-Length: {}\r\n\r\n",
            bad.len()
        ),
        &bad,
    );
    let body = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(code, 422, "{body}");
    let imp: kiseki_api::FirmwareImport = serde_json::from_str(&body).unwrap();
    assert_eq!((imp.stored.len(), imp.refused.len()), (1, 1), "{body}");
    assert_eq!(imp.refused[0].stem, images.images[0].stem);
    assert_eq!(imp.tool.exit, Some(1));
    let (code, text, err) = l.wait_exit();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        text.contains(&format!("refused: {}: ", images.images[0].stem)),
        "{text}"
    );
    for want in [
        "an upload for another build session was refused",
        "a failure report for another build session was refused",
        "was refused (at most 134217728 bytes)",
        "1 of 2 images from remote builder 127.0.0.1 refused (the others are stored)",
    ] {
        assert!(err.contains(want), "{want}:\n{err}");
    }
    // A zip refused whole: 400 with the tool error shape, exit 1.
    let (l, port) = r.listen(0);
    let (code, _, body) = http(
        port,
        "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n",
        b"hello",
    );
    let body = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(code, 400, "{body}");
    let e: kiseki_api::FirmwareToolError = serde_json::from_str(&body).unwrap();
    assert!(
        e.message.starts_with("ks-fw import refused the upload: "),
        "{body}"
    );
    let (code, text, err) = l.wait_exit();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("the images zip from remote builder 127.0.0.1 was refused"),
        "{err}"
    );
    assert!(err.contains("nothing was stored"), "{err}");
}

/// The refusals: a daemon's port (no build session) ends the builder;
/// the listener in a checkout, and the flags it does not take.
#[test]
fn the_refusals_of_both_commands() {
    let desk = release_package("rb-refuse", Some(DESK_RELEASE));
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    // A stand-in daemon: the request zip, no session header.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let srv = kiseki_time::Clock::real()
        .spawn("daemon-standin", move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(WITHIN)).unwrap();
            let mut b = [0u8; 4096];
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = c.read(&mut b).unwrap();
                assert!(n > 0);
                head.extend_from_slice(&b[..n]);
            }
            let body = b"PK";
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = c.write_all(body);
        })
        .unwrap();
    let target = format!("127.0.0.1:{port}");
    let (code, text, err) = run(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &[
            "remote-builder",
            "--printer",
            &target,
            "--poll-interval-ms",
            "50",
        ],
    );
    srv.join().unwrap();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("it is a printer daemon's port"), "{err}");
    assert!(err.contains("ks-fw build --printer"), "{err}");
    assert!(!dfake.join("log").exists(), "cargo was run");
    let d = |v: &[&str]| run(&desk.join("bin/ks-fw"), &desk, &cargo, &dfake, v);
    for (v, want) in [
        (
            &["remote-builder", "--printer", "https://zero"][..],
            "no TLS",
        ),
        (
            &["remote-builder", "--printer", "zero/x"][..],
            "port 8781 when left out",
        ),
        (
            &["build", "--use-remote-builder", "--out", "x.zip"][..],
            "--out is not taken",
        ),
        (
            &[
                "build",
                "--use-remote-builder",
                "--board",
                "btt-skr-mini-e3-v3.0",
            ][..],
            "takes a printer config",
        ),
        (
            &["build", "--use-remote-builder", "--printer", "http://zero"][..],
            "cannot be used with",
        ),
        (
            &["build", "--listen-port", "9000", "--config", ENDER][..],
            "--use-remote-builder",
        ),
    ] {
        let (code, text, err) = d(v);
        assert_eq!(code, Some(1), "{v:?}: {text}\n{err}");
        assert!(err.contains(want), "{v:?}: {want}:\n{err}");
    }
    let _ = std::fs::remove_dir_all(&desk);
    // A checkout's ks-fw keeps no saved images: refused before listening.
    let out = Command::new(env!("CARGO_BIN_EXE_ks-fw"))
        .current_dir(common::pkg::repo())
        .env("NO_COLOR", "1")
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", "/nonexistent/xdg")
        .args([
            "build",
            "--use-remote-builder",
            "--config",
            ENDER,
            "--listen-port",
            "0",
        ])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("runs from a checkout"), "{err}");
}

/// The listener in this process with a stand-in import: a failure report
/// with the session ends it with the builder's message, and every request
/// after the end is answered `503`; an upload ends it with the import's
/// result, the origin naming the sender.
#[test]
fn the_listener_ends_its_session_once() {
    use kiseki_fwbuild::listen::{Event, Listener};
    let origins = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let o2 = origins.clone();
    let import = move |bytes: &[u8], origin: &str| {
        o2.lock().unwrap().push(origin.to_string());
        Ok(kiseki_api::FirmwareImport {
            stored: vec![String::from_utf8_lossy(bytes).into_owned()],
            refused: vec![],
            tool: kiseki_api::ToolRun {
                exit: Some(0),
                stderr: String::new(),
            },
        })
    };
    let l = Listener::start(
        "127.0.0.1:0",
        b"REQ".to_vec(),
        "00000000000000aa".into(),
        1024,
        Box::new(import),
    )
    .unwrap();
    let port = l.addr().port();
    let (code, head, body) = http(port, "GET /api/firmware/request HTTP/1.1\r\n\r\n", b"");
    assert_eq!((code, &body[..]), (200, &b"REQ"[..]));
    assert!(
        head.contains("Kiseki-Build-Session: 00000000000000aa\r\n"),
        "{head}"
    );
    assert!(matches!(l.next(), Some(Event::Fetched(_))));
    let (code, _, _) = http(
        port,
        "POST /api/firmware/failed HTTP/1.1\r\nKiseki-Build-Session: 00000000000000aa\r\nContent-Length: 9\r\n\r\n",
        b"it broke\n",
    );
    assert_eq!(code, 200);
    match l.next() {
        Some(Event::Failed(p, m)) => {
            assert_eq!(
                (p.ip().to_string().as_str(), m.as_str()),
                ("127.0.0.1", "it broke\n")
            );
        }
        e => panic!("{e:?}"),
    }
    for (head, body) in [
        ("GET /api/firmware/request HTTP/1.1\r\n\r\n", &b""[..]),
        (
            "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 3\r\n\r\n",
            &b"img"[..],
        ),
    ] {
        let (code, _, body) = http(port, head, body);
        assert_eq!(code, 503, "{}", String::from_utf8_lossy(&body));
    }
    assert!(origins.lock().unwrap().is_empty());
    // A second listener: the upload ends it.
    let l = Listener::start(
        "127.0.0.1:0",
        b"REQ".to_vec(),
        "00000000000000bb".into(),
        1024,
        Box::new(|b: &[u8], o: &str| {
            Ok(kiseki_api::FirmwareImport {
                stored: vec![format!("{} {o}", String::from_utf8_lossy(b))],
                refused: vec![],
                tool: kiseki_api::ToolRun {
                    exit: Some(0),
                    stderr: String::new(),
                },
            })
        }),
    )
    .unwrap();
    let (code, _, body) = http(
        l.addr().port(),
        "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 3\r\n\r\n",
        b"img",
    );
    assert_eq!(code, 200, "{}", String::from_utf8_lossy(&body));
    assert!(matches!(l.next(), Some(Event::Uploading(_, 3))));
    match l.next() {
        Some(Event::Imported(_, imp)) => {
            assert_eq!(imp.stored, ["img remote builder 127.0.0.1"]);
        }
        e => panic!("{e:?}"),
    }
}

/// A stand-in listener's next request: its head and body.
fn take(l: &std::net::TcpListener) -> (std::net::TcpStream, String, String) {
    let (mut c, _) = l.accept().unwrap();
    c.set_read_timeout(Some(WITHIN)).unwrap();
    let mut got = Vec::new();
    let mut b = [0u8; 4096];
    for _ in 0..1000 {
        if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&got[..i]).into_owned();
            let n: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .map_or(0, |v| v.parse().unwrap());
            if got.len() >= i + 4 + n {
                let body = String::from_utf8_lossy(&got[i + 4..]).into_owned();
                return (c, head, body);
            }
        }
        let k = c.read(&mut b).unwrap();
        assert!(k > 0, "the request was cut short");
        got.extend_from_slice(&b[..k]);
    }
    panic!("no whole request");
}

fn say(mut c: std::net::TcpStream, status: &str, extra: &str, body: &str) {
    let _ = write!(
        c,
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A failure report that gets no answer is sent again, the request not
/// built again; a report the printer answers `503` is given up with a
/// pointer to the printer.
#[test]
fn an_unanswered_failure_report_is_sent_again() {
    let desk = release_package("rb-retry", Some(DESK_RELEASE));
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let srv = kiseki_time::Clock::real()
        .spawn("listener-standin", move || {
            // Polls and reports of two sessions; every request zip is junk,
            // so each build fails at once.
            let mut reports = Vec::new();
            let mut session = "s1";
            for _ in 0..100 {
                let (c, head, body) = take(&l);
                if head.starts_with("GET ") {
                    let h = format!("Kiseki-Build-Session: {session}\r\n");
                    say(c, "200 OK", &h, "PK");
                    continue;
                }
                reports.push((head.contains(&format!("Session: {session}")), body));
                match reports.len() {
                    // No answer.
                    1 => drop(c),
                    2 => {
                        say(c, "200 OK", "", "{}");
                        session = "s2";
                    }
                    _ => {
                        say(c, "503 Service Unavailable", "", "");
                        return reports;
                    }
                }
            }
            panic!("no third report: {reports:?}");
        })
        .unwrap();
    let target = format!("127.0.0.1:{port}");
    let b = Proc::spawn(command(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &[
            "remote-builder",
            "--printer",
            &target,
            "--poll-interval-ms",
            "50",
        ],
    ));
    let reports = srv.join().unwrap();
    // The stand-in is gone: the builder is idle.
    let out = b.wait_for("waiting for http://127.0.0.1:", 1);
    let err = b.wait_for_err("ended this session", 1);
    assert!(reports.iter().all(|r| r.0), "{reports:?}");
    assert_eq!(reports[0].1, reports[1].1, "{reports:?}");
    assert_eq!(err.matches("the build failed: ").count(), 2, "{out}\n{err}");
    assert_eq!(out.matches("reported the failure to ").count(), 1, "{out}");
    assert!(err.contains("could not be reported"), "{err}");
    // Without the stand-in's own address: its port may contain 8780.
    let err = err.replace(&target, "TARGET");
    for wrong in ["daemon", "ssh -L", "8780"] {
        assert!(!err.contains(wrong), "{wrong}:\n{err}");
    }
    drop(b);
    let _ = std::fs::remove_dir_all(&desk);
}

/// An import that panics still ends the session.
#[test]
fn an_import_panic_ends_the_session() {
    use kiseki_fwbuild::listen::{Event, Listener};
    let l = Listener::start(
        "127.0.0.1:0",
        b"REQ".to_vec(),
        "s".into(),
        1024,
        Box::new(|_: &[u8], _: &str| panic!("boom")),
    )
    .unwrap();
    let (code, _, body) = http(
        l.addr().port(),
        "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 3\r\n\r\n",
        b"img",
    );
    assert_eq!(code, 500, "{}", String::from_utf8_lossy(&body));
    assert!(matches!(l.next(), Some(Event::Uploading(..))));
    // Without the guard nothing more comes and this waits for the test's
    // time limit.
    match l.next() {
        Some(Event::ImportPanicked(_, why)) => assert_eq!(why, "boom"),
        e => panic!("{e:?}"),
    }
}
