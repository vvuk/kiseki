// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A slicer's connection test, upload and print start (`GET /api/version`,
//! `POST /api/files/local`) without a token, on a port that needs one for
//! everything else. The daemon prints on the simulated Ender 3 in virtual
//! time; the slicer is a real-time thread on a real socket.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets.
#![allow(clippy::disallowed_methods)]

use kiseki_api::{Call, GcodeRunParams, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::auth::{self, Tokens};
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Travel only: some seconds of virtual time.
const PRINT: &str = "G28\nG90\nG1 X60 Y60 Z5 F6000\nG1 X80 Y80 F6000\nG4 P20000\n";

struct Rig {
    clock: kiseki_time::Clock,
    daemon: Daemon,
    server: Server,
    addr: SocketAddr,
    c: LocalClient,
    dir: PathBuf,
}

impl Rig {
    fn up(tag: &str) -> Rig {
        let dir =
            std::env::temp_dir().join(format!("kiseki-octoprint-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("files")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        let clock = kiseki_time::World::new(7);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("fixture", Ok(cfg), source, dir.join("files"));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let c = daemon.handle().client();
        c.wait_state(Duration::from_secs(30), |s| s.summary == Summary::Idle)
            .expect("idle");
        let file = auth::token_file(&dir);
        auth::add(&file, "t").unwrap();
        // A port as on the network: a token, and every origin.
        let server = server::start(
            &daemon.handle(),
            ServerOptions {
                tcp: Some("0.0.0.0:0".into()),
                tokens: Some(Tokens::open(&file)),
                ..ServerOptions::default()
            },
        )
        .unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], server.tcp_addr().unwrap().port()));
        Rig {
            clock,
            daemon,
            server,
            addr,
            c,
            dir,
        }
    }

    /// One request from a thread of its own, virtual time running
    /// meanwhile: the status and the JSON body.
    fn http(&self, request: String) -> (u16, Value) {
        let addr = self.addr;
        let t = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            s.write_all(request.as_bytes()).unwrap();
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out);
            String::from_utf8_lossy(&out).into_owned()
        });
        let end = Instant::now() + Duration::from_secs(60);
        while !t.is_finished() {
            assert!(Instant::now() < end, "no answer within 60 s");
            self.clock.sleep(Duration::from_millis(5));
        }
        let text = t.join().unwrap();
        let text = text
            .strip_prefix("HTTP/1.1 100 Continue\r\n\r\n")
            .unwrap_or(&text);
        let code = text.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = text.split_once("\r\n\r\n").map_or("", |x| x.1);
        (code, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    /// An upload with the form fields in the order a slicer sends them.
    fn upload(&self, name: &str, print: &str, path: &str, headers: &str) -> (u16, Value) {
        let field = |k: &str, v: &str| {
            format!("--XX\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
        };
        let body = format!(
            "{}{}--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n{PRINT}\r\n--XX--\r\n",
            field("print", print),
            field("path", path),
        );
        self.http(format!(
            "POST /api/files/local HTTP/1.1\r\nHost: x\r\nX-Api-Key: anything\r\n{headers}\
             Content-Type: multipart/form-data; boundary=XX\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    fn files(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.join("files"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn down(self) {
        self.server.shutdown();
        drop(self.c);
        self.daemon.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_slicer_tests_uploads_and_prints_without_a_token() {
    let r = Rig::up("print");
    let (code, v) = r.http("GET /api/version HTTP/1.1\r\nHost: x\r\n\r\n".into());
    assert_eq!(code, 200);
    assert!(v["text"].as_str().unwrap().starts_with("OctoPrint"), "{v}");
    assert!(v["api"].is_string() && v["server"].is_string(), "{v}");
    // Nothing else opened: the native upload and the socket need the token.
    for request in [
        "PUT /api/files/a.gcode HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
        "GET /api/files/a.gcode HTTP/1.1\r\nHost: x\r\n\r\n",
        "GET /api/ws HTTP/1.1\r\nHost: x\r\n\r\n",
    ] {
        assert_eq!(r.http(request.into()).0, 401, "{request}");
    }

    // Upload only, as libcurl sends a large body.
    let (code, v) = r.upload("a;b part.gcode", "false", "", "Expect: 100-continue\r\n");
    assert_eq!(code, 201, "{v}");
    assert_eq!(v["files"]["local"]["name"], "a;b part.gcode");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("files/a;b part.gcode")).unwrap(),
        PRINT
    );
    assert_eq!(r.c.state().unwrap().summary, Summary::Idle);

    // Upload and print.
    let (code, v) = r.upload("cube.gcode", "true", "", "");
    assert_eq!(code, 201, "{v}");
    let d =
        r.c.wait_state(Duration::from_secs(30), |s| s.summary == Summary::Printing)
            .expect("printing");
    assert_eq!(d.job.unwrap().name, "cube.gcode");

    // While it prints: its file is refused, another is kept but not started.
    let (code, v) = r.upload("cube.gcode", "false", "", "");
    assert_eq!(code, 409, "{v}");
    let (code, v) = r.upload("next.gcode", "true", "", "");
    assert_eq!(code, 409, "{v}");
    let message = v["message"].as_str().unwrap();
    assert!(
        message.starts_with("next.gcode is uploaded but not started: "),
        "{message}"
    );
    assert_eq!(r.files(), ["a;b part.gcode", "cube.gcode", "next.gcode"]);
    r.down();
}

#[test]
fn what_a_slicers_upload_refuses() {
    let r = Rig::up("refuse");
    // A page of another site, though this port allows every origin elsewhere.
    for origin in ["http://evil.example", "null"] {
        let (code, v) = r.upload("x.gcode", "true", "", &format!("Origin: {origin}\r\n"));
        assert_eq!(code, 403, "{v}");
    }
    let (code, v) = r.upload("x.gcode", "true", "some/folder", "");
    assert_eq!(code, 400, "{v}");
    for name in ["../x.gcode", ".x.gcode", "x.txt", ""] {
        let (code, v) = r.upload(name, "true", "", "");
        assert_eq!(code, 400, "{name}: {v}");
    }
    // No file; a body cut short; not a form; no length; another method.
    for (head, body) in [
        (
            "POST /api/files/local HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XX\r\nContent-Length: 6\r\n",
            "--XX--",
        ),
        (
            "POST /api/files/local HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XX\r\nContent-Length: 79\r\n",
            "--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x.gcode\"\r\n\r\nG28\nG1",
        ),
        (
            "POST /api/files/local HTTP/1.1\r\nContent-Type: text/plain\r\nContent-Length: 3\r\n",
            "G28",
        ),
        (
            "POST /api/files/local HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XX\r\n",
            "",
        ),
        (
            "POST /api/files/local HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XX\r\nContent-Length: 5062\r\n",
            &format!(
                "--XX\r\nContent-Disposition: form-data; name=\"print\"\r\n\r\n{}\r\n--XX--",
                "x".repeat(5000)
            ),
        ),
        ("GET /api/files/local HTTP/1.1\r\n", ""),
    ] {
        let (code, v) = r.http(format!("{head}\r\n{body}"));
        assert_eq!(code, 400, "{head}{body}: {v}");
    }
    assert!(r.files().is_empty(), "{:?}", r.files());
    assert_eq!(r.c.state().unwrap().summary, Summary::Idle);
    r.down();
}

#[test]
fn a_start_that_waits_too_long_is_withdrawn() {
    let r = Rig::up("busy");
    let run = |line: &str| {
        Call::GcodeRun(GcodeRunParams {
            line: line.to_string(),
        })
    };
    r.c.call(run("G28")).unwrap();
    // An hour of virtual time: longer than the slicer waits.
    let _busy = r.c.send(run("G4 P3600000"));
    r.clock.sleep(Duration::from_millis(200));
    let (code, v) = r.upload("cube.gcode", "true", "", "");
    assert_eq!(code, 504, "{v}");
    assert_eq!(
        v["message"],
        "cube.gcode is uploaded but not started: job.start: the printer is busy with another command"
    );
    let d = r.c.state().unwrap();
    assert_eq!(d.queue.pending, 0, "{:?}", d.queue);
    assert_eq!(r.files(), ["cube.gcode"]);
    // Nothing is left of it: the file may be replaced.
    let (code, v) = r.upload("cube.gcode", "false", "", "");
    assert_eq!(code, 201, "{v}");
    r.down();
}

/// Clients without a token that send a byte now and then: a head is given
/// up within the head wait, and bodies hold a few places, never all.
#[test]
fn slow_uploads_leave_places_for_others() {
    let r = Rig::up("slow");
    let hold = |head: &str| -> Vec<TcpStream> {
        (0..server::MAX_CONNECTIONS)
            .map(|_| {
                let mut s = TcpStream::connect(r.addr).unwrap();
                let _ = s.write_all(head.as_bytes());
                s
            })
            .collect()
    };
    // Past the head wait (2 s) and the drain after a refusal (2 s).
    let trickle = |v: &mut Vec<TcpStream>| {
        for _ in 0..11 {
            for s in v.iter_mut() {
                let _ = s.write_all(b"a");
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    };
    let auth = || r.http("GET /api/auth HTTP/1.1\r\nHost: x\r\n\r\n".into()).0;
    let mut v = hold("POST /api/files/local HTTP/1.1\r\nX-A: ");
    trickle(&mut v);
    assert_eq!(auth(), 200, "heads");
    drop(v);
    let mut v = hold(
        "POST /api/files/local HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XX\r\n\
         Content-Length: 200000000\r\n\r\n--XX\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"t.gcode\"\r\n\r\n",
    );
    trickle(&mut v);
    assert_eq!(auth(), 200, "bodies");
    assert_eq!(r.files().len(), 4, "temporaries: {:?}", r.files());
    let (code, v2) = r.upload("x.gcode", "false", "", "");
    assert_eq!((code, &v2["code"]), (409, &Value::from("busy")), "{v2}");
    drop(v);
    r.down();
}
