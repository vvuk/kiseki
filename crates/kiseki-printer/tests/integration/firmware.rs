// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware paths (K-788) on real sockets against a daemon whose config did not load, with
//! a stand-in `ks-fw` (a shell script that logs its arguments and copies
//! what it was given): the request zip, the upload's framing and limit
//! counted on the bytes received, one upload at a time, the staged file
//! removed on every outcome and at start, the token rule, the child's time
//! limit. The real `ks-fw` round trip is `kiseki-fwbuild`'s
//! `tests/remote.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets and a real child process on the real clock; the only sleeps
// are steps of capped waits.
#![allow(clippy::disallowed_methods)]

use kiseki_api::{ErrorCode, FirmwareImport, FirmwareToolError};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::auth::{self, Tokens};
use kiseki_printer::firmware::{self, Firmware, FirmwareOptions};
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A small limit, so the oversize cases send about a megabyte.
const LIMIT: u64 = 1 << 20;

/// A fresh directory for one test.
fn base(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-fw-api-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data/files")).unwrap();
    d
}

/// A `ks-fw` stand-in in `dir`: its arguments go to `dir/args.<verb>`
/// (one per line); `build-request` writes `PK-fake-request` to `--out`;
/// `import` copies the zip it is given to `dir/seen.zip`, then runs
/// `import_tail` (shell lines: what it prints and how it exits).
/// `build-request` waits while `dir/hold-request` exists. `dir/data.<verb>`
/// holds its `KISEKI_DATA` (`unset` when not set).
fn fake_tool(dir: &Path, import_tail: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join("ks-fw");
    std::fs::write(
        &p,
        format!(
            r#"#!/bin/sh
D='{d}'
printf '%s\n' "$@" > "$D/args.$1"
printf '%s\n' "${{KISEKI_DATA-unset}}" > "$D/data.$1"
case "$1" in
build-request)
    out=""; prev=""
    for a in "$@"; do [ "$prev" = "--out" ] && out="$a"; prev="$a"; done
    # While `$D/hold-request` exists, wait (at most 20 s).
    n=0; while [ -e "$D/hold-request" ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done
    printf 'PK-fake-request' > "$out"
    echo "wrote $out" ;;
import)
    cp "$2" "$D/seen.zip"
{import_tail}
    ;;
*) echo "fake ks-fw: $1?" >&2; exit 9 ;;
esac
"#,
            d = dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

struct Rig {
    base: PathBuf,
    daemon: Daemon,
    srv: Server,
    staging: PathBuf,
}

impl Rig {
    /// `tcp` with `tokens`; `import_tail` for the stand-in; `firmware`
    /// off to see the unavailable answer.
    fn new(
        tag: &str,
        tcp: &str,
        tokens: Option<Arc<Tokens>>,
        import_tail: &str,
        limit: Duration,
        firmware: bool,
    ) -> Rig {
        let b = base(tag);
        Self::on(b, tcp, tokens, import_tail, limit, firmware)
    }

    fn on(
        b: PathBuf,
        tcp: &str,
        tokens: Option<Arc<Tokens>>,
        import_tail: &str,
        limit: Duration,
        firmware: bool,
    ) -> Rig {
        let (source, _) = kiseki_printer::sim_source(SimOptions::default());
        let daemon = Daemon::spawn(
            &kiseki_time::Clock::real(),
            DaemonOptions::new(
                "broken",
                Err(vec!["broken.kdl:1:1: error: example".into()]),
                source,
                b.join("data/files"),
            ),
        )
        .unwrap();
        let tool = fake_tool(&b, import_tail);
        let mut o = FirmwareOptions::new(tool, b.join("printer.kdl"), b.join("data"));
        o.board_dirs = vec![b.join("boards")];
        o.max_upload = LIMIT;
        o.time_limit = limit;
        o.kiseki_data = Some(b.join("kiseki-data"));
        let (fw, _) = Firmware::new(o).unwrap();
        let staging = fw.staging().to_path_buf();
        let srv = server::start(
            &daemon.handle(),
            ServerOptions {
                tcp: Some(tcp.into()),
                tokens,
                firmware: firmware.then(|| Arc::new(fw)),
                ..ServerOptions::default()
            },
        )
        .unwrap();
        Rig {
            base: b,
            daemon,
            srv,
            staging,
        }
    }

    fn addr(&self) -> std::net::SocketAddr {
        let a = self.srv.tcp_addr().unwrap();
        // A wildcard bind is reached on loopback.
        std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), a.port())
    }

    /// One request written at once; status and body of the answer.
    fn http(&self, head: &str, body: &[u8]) -> (u16, String) {
        let mut s = TcpStream::connect(self.addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut all = head.as_bytes().to_vec();
        all.extend_from_slice(body);
        // A refused request may close before the body is all sent.
        let _ = s.write_all(&all);
        answer(&mut s)
    }

    fn put(&self, extra: &str, body: &[u8]) -> (u16, String) {
        self.http(
            &format!(
                "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n{extra}\r\n",
                body.len()
            ),
            body,
        )
    }

    fn staged(&self) -> Vec<String> {
        std::fs::read_dir(&self.staging)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn args(&self, verb: &str) -> Option<String> {
        std::fs::read_to_string(self.base.join(format!("args.{verb}"))).ok()
    }

    fn done(self) {
        self.srv.shutdown();
        self.daemon.shutdown();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Read an answer to its end: the status code (`0` when none arrived)
/// and the body.
fn answer(s: &mut TcpStream) -> (u16, String) {
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let text = text
        .strip_prefix("HTTP/1.1 100 Continue\r\n\r\n")
        .map_or(text.clone(), String::from);
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map_or("", |x| x.1).to_string();
    (code, body)
}

fn code_of(body: &str) -> ErrorCode {
    serde_json::from_str::<kiseki_api::ApiError>(body)
        .unwrap_or_else(|_| panic!("{body}"))
        .code
}

const STORED_ONE: &str = "    echo 'stored: a-main-0011'\n    exit 0";

/// The request zip comes from `ks-fw build-request` with the daemon's
/// config, board directories and a staged `--out` that is gone afterwards;
/// an upload goes to `ks-fw import` with the origin, the staged file is
/// removed on success and on a refused image, and the answer carries the
/// stored and refused stems and the run.
#[test]
fn request_and_upload_run_the_package_tool() {
    let rig = Rig::new(
        "basic",
        "127.0.0.1:0",
        None,
        "    echo 'stored: a-main-0011'\n    echo 'refused: b-eddy-0022: built from firmware source 1234, this tree is 5678'\n    echo 'one refused' >&2\n    exit 1",
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let mut s = TcpStream::connect(rig.addr()).unwrap();
    s.write_all(b"GET /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let raw = String::from_utf8_lossy(&raw);
    assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"), "{raw}");
    assert!(raw.contains("Content-Type: application/zip\r\n"), "{raw}");
    assert!(raw.ends_with("\r\n\r\nPK-fake-request"), "{raw}");
    let args: Vec<String> = rig
        .args("build-request")
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let b = rig.base.display().to_string();
    assert_eq!(
        args[..5],
        [
            "build-request".to_string(),
            "--config".into(),
            format!("{b}/printer.kdl"),
            "--board-dir".into(),
            format!("{b}/boards"),
        ]
    );
    assert_eq!(args[5], "--out");
    assert!(
        args[6].starts_with(&format!("{b}/data/firmware-upload/request-")),
        "{args:?}"
    );
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());

    // An upload with one image stored and one refused: 422.
    let zip = b"PK\x03\x04 an images zip".to_vec();
    let (code, body) = rig.put("Expect: 100-continue\r\n", &zip);
    assert_eq!(code, 422, "{body}");
    let imp: FirmwareImport = serde_json::from_str(&body).unwrap();
    assert_eq!(imp.stored, ["a-main-0011"]);
    assert_eq!(imp.refused.len(), 1);
    assert_eq!(imp.refused[0].stem, "b-eddy-0022");
    assert!(
        imp.refused[0]
            .reason
            .starts_with("built from firmware source")
    );
    assert_eq!(imp.tool.exit, Some(1));
    assert_eq!(imp.tool.stderr, "one refused\n");
    assert_eq!(std::fs::read(rig.base.join("seen.zip")).unwrap(), zip);
    let args = rig.args("import").unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(args[0], "import");
    assert!(args[1].starts_with(&format!("{b}/data/firmware-upload/images-")));
    assert_eq!(
        args[2..],
        ["--origin", "daemon without a token from 127.0.0.1"]
    );
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    // `ks-fw import` stores into the daemon's data directory (K-853).
    assert_eq!(
        std::fs::read_to_string(rig.base.join("data.import")).unwrap(),
        format!("{b}/kiseki-data\n")
    );
    // The other verbs and methods.
    let (code, body) = rig.http(
        "POST /api/firmware/images HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
        b"",
    );
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    let (code, body) = rig.http("PUT /api/firmware/request HTTP/1.1\r\n\r\n", b"");
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    // Another site's page.
    let (code, body) = rig.put("Origin: http://evil.example\r\n", &zip);
    assert_eq!((code, code_of(&body)), (403, ErrorCode::Refused));
    // No length.
    let (code, body) = rig.http("PUT /api/firmware/images HTTP/1.1\r\n\r\n", b"");
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    rig.done();
}

/// The limit is counted on the bytes received: a Content-Length over it
/// is refused unread; a chunked body is refused as soon as it passes it;
/// a Content-Length shorter than what is sent stages only what it
/// announced. Nothing is imported from a refused body and nothing stays
/// staged.
#[test]
fn the_upload_limit_counts_the_bytes_received() {
    let rig = Rig::new(
        "limit",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    // Announced over the limit.
    let (code, body) = rig.http(
        &format!(
            "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            LIMIT + 1
        ),
        b"",
    );
    assert_eq!((code, code_of(&body)), (413, ErrorCode::TooLarge));
    // Chunked, one byte over the limit in the last chunk sent (and no end
    // chunk: the refusal comes at the byte that passes the limit).
    let mut s = TcpStream::connect(rig.addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(b"PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let chunk = vec![b'z'; 64 * 1024];
    let mut sent = 0u64;
    while sent <= LIMIT {
        let n = (LIMIT + 1 - sent).min(chunk.len() as u64) as usize;
        s.write_all(format!("{n:x}\r\n").as_bytes()).unwrap();
        s.write_all(&chunk[..n]).unwrap();
        sent += n as u64;
        if sent <= LIMIT {
            s.write_all(b"\r\n").unwrap();
        }
    }
    let (code, body) = answer(&mut s);
    assert_eq!((code, code_of(&body)), (413, ErrorCode::TooLarge));
    assert!(rig.args("import").is_none(), "nothing was imported");
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    // Chunked within the limit: the data alone reaches ks-fw.
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"3\r\nPK!\r\n4;ext=1\r\n zip\r\n0\r\n\r\n",
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        std::fs::read(rig.base.join("seen.zip")).unwrap(),
        b"PK! zip"
    );
    // A Content-Length lower than what is sent: only what it announced is
    // staged; the rest is not read as body.
    let mut more = vec![b'y'; 100];
    more.extend_from_slice(&[b'x'; 1000]);
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 100\r\n\r\n",
        &more,
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        std::fs::read(rig.base.join("seen.zip")).unwrap(),
        vec![b'y'; 100]
    );
    // A Content-Length higher than what is sent: cut short, refused.
    let mut s = TcpStream::connect(rig.addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(b"PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 500\r\n\r\nPK")
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let (code, body) = answer(&mut s);
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    // Both framings at once, a malformed chunk.
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 4\r\n\r\n",
        b"PK!!",
    );
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"zz\r\nPK\r\n0\r\n\r\n",
    );
    assert_eq!((code, code_of(&body)), (400, ErrorCode::BadRequest));
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    rig.done();
}

/// One upload at a time: a second one while the first is still sending
/// answers 429, unread; the first then completes.
#[test]
fn a_second_upload_waits_its_turn() {
    let rig = Rig::new(
        "busy",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let mut first = TcpStream::connect(rig.addr()).unwrap();
    first
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    first
        .write_all(b"PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 21\r\n\r\nPK-first")
        .unwrap();
    // The first holds the slot once its staged file exists.
    let t = Instant::now();
    while rig.staged().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(10), "never staged");
        std::thread::sleep(Duration::from_millis(5));
    }
    let (code, body) = rig.put("", b"PK-second");
    assert_eq!((code, code_of(&body)), (429, ErrorCode::Busy));
    first.write_all(b"-and-the-rest").unwrap();
    let (code, body) = answer(&mut first);
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        std::fs::read(rig.base.join("seen.zip")).unwrap(),
        b"PK-first-and-the-rest"
    );
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    // The slot is free again.
    let (code, body) = rig.put("", b"PK-third");
    assert_eq!(code, 200, "{body}");
    rig.done();
}

/// A failed import, a child over its time limit and a daemon restart
/// leave nothing staged; the failure carries the exit status and the
/// standard error.
#[test]
fn nothing_stays_staged_on_failure_timeout_or_restart() {
    let rig = Rig::new(
        "fail",
        "127.0.0.1:0",
        None,
        "    echo 'not an images zip: its first entry is x' >&2\n    exit 1",
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let (code, body) = rig.put("", b"not a zip");
    assert_eq!(code, 400, "{body}");
    let e: FirmwareToolError = serde_json::from_str(&body).unwrap();
    assert_eq!(e.code, ErrorCode::BadRequest);
    assert!(
        e.message
            .ends_with("refused the upload: not an images zip: its first entry is x"),
        "{}",
        e.message
    );
    assert_eq!(e.tool.exit, Some(1));
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    rig.done();

    // Over the time limit: killed, 504.
    let rig = Rig::new(
        "slow",
        "127.0.0.1:0",
        None,
        "    echo started >&2\n    exec sleep 30",
        Duration::from_millis(500),
        true,
    );
    let t = Instant::now();
    let (code, body) = rig.put("", b"PK-slow");
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert_eq!(code, 504, "{body}");
    let e: FirmwareToolError = serde_json::from_str(&body).unwrap();
    assert_eq!(e.code, ErrorCode::Timeout);
    assert_eq!((e.tool.exit, e.tool.stderr.as_str()), (None, "started\n"));
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    // A restart: what an earlier run left is removed when the paths are
    // made again.
    let b = rig.base.clone();
    let staging = rig.staging.clone();
    rig.srv.shutdown();
    rig.daemon.shutdown();
    std::fs::write(staging.join("images-1-2-3.zip"), b"left").unwrap();
    std::fs::write(staging.join("request-1-2-3.zip"), b"left").unwrap();
    let o = FirmwareOptions::new(b.join("ks-fw"), b.join("printer.kdl"), b.join("data"));
    let (_, left) = Firmware::new(o).unwrap();
    assert_eq!(left, 2);
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&b);
}

/// The firmware paths take the token rule of every `/api/` path: a port
/// bound off loopback refuses them without a token (before any body is
/// read or ks-fw run) and takes a valid one, whose name goes into the
/// origin.
#[test]
fn the_token_rule_applies() {
    let b = base("token");
    let file = auth::token_file(&b.join("data"));
    let token = auth::add(&file, "desk").unwrap();
    let rig = Rig::on(
        b,
        "0.0.0.0:0",
        Some(Tokens::open(&file)),
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    assert!(rig.srv.token_required());
    let (code, body) = rig.http("GET /api/firmware/request HTTP/1.1\r\n\r\n", b"");
    assert_eq!((code, code_of(&body)), (401, ErrorCode::Unauthorized));
    let (code, body) = rig.put("", b"PK-no-token");
    assert_eq!((code, code_of(&body)), (401, ErrorCode::Unauthorized));
    let (code, body) = rig.put("Authorization: Bearer wrong\r\n", b"PK-wrong");
    assert_eq!((code, code_of(&body)), (401, ErrorCode::Unauthorized));
    assert!(rig.args("build-request").is_none() && rig.args("import").is_none());
    assert!(rig.staged().is_empty());
    let (code, body) = rig.http(
        &format!("GET /api/firmware/request HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n"),
        b"",
    );
    assert_eq!(code, 200, "{body}");
    let (code, body) = rig.put(&format!("Authorization: Bearer {token}\r\n"), b"PK-ok");
    assert_eq!(code, 200, "{body}");
    let args = rig.args("import").unwrap();
    assert!(
        args.ends_with("--origin\ndaemon token desk from 127.0.0.1\n"),
        "{args}"
    );
    rig.done();
}

/// A refused upload is read and dropped before the connection closes, so
/// the client can send all of it and then reads the answer. Closing at once
/// would reset the connection: the body is far more than the sockets
/// buffer, so writing it would fail, and the answer could be lost.
#[test]
fn a_refused_upload_ends_without_a_reset() {
    let b = base("refused");
    let file = auth::token_file(&b.join("data"));
    let token = auth::add(&file, "desk").unwrap();
    let rig = Rig::on(
        b,
        "0.0.0.0:0",
        Some(Tokens::open(&file)),
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    // The origin rule holds on a port without a token.
    let open = Rig::new(
        "refused-open",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let body = vec![0u8; 16 << 20];
    let good = format!("Authorization: Bearer {token}\r\n");
    let other_site = "Origin: http://evil.example\r\n";
    for (rig, request, extra, want) in [
        (&rig, "PUT /api/files/a.gcode", "", 401),
        (&rig, "PUT /api/firmware/images", "", 401),
        (&rig, "PUT /api/files/a.txt", good.as_str(), 400),
        (&open, "PUT /api/files/a.gcode", other_site, 403),
        (&rig, "PUT /api/firmware/images", good.as_str(), 413),
        (&open, "PUT /api/firmware/images", other_site, 403),
        (&rig, "POST /api/login", "", 413),
    ] {
        let mut s = TcpStream::connect(rig.addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let head = format!(
            "{request} HTTP/1.1\r\nContent-Length: {}\r\n{extra}\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(&body)
            .unwrap_or_else(|e| panic!("{request} ({want}): the body was not read: {e}"));
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out)
            .unwrap_or_else(|e| panic!("{request} ({want}): {e}"));
        assert!(
            out.starts_with(&format!("HTTP/1.1 {want} ")),
            "{request} ({want}): {out}"
        );
    }
    rig.done();
    open.done();
}

/// Outside a release package (no ks-fw found): 404 `unavailable`.
#[test]
fn without_a_package_the_paths_are_unavailable() {
    let rig = Rig::new(
        "none",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        false,
    );
    let (code, body) = rig.http("GET /api/firmware/request HTTP/1.1\r\n\r\n", b"");
    assert_eq!((code, code_of(&body)), (404, ErrorCode::Unavailable));
    let (code, body) = rig.put("", b"PK");
    assert_eq!((code, code_of(&body)), (404, ErrorCode::Unavailable));
    assert!(rig.args("import").is_none());
    rig.done();
}

/// Review finding 1 of K-788: one request at a time (GET and HEAD alike),
/// `429 busy` for the others; the slot is free again afterwards.
#[test]
fn a_second_request_waits_its_turn() {
    let rig = Rig::new(
        "reqbusy",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let hold = rig.base.join("hold-request");
    std::fs::write(&hold, b"").unwrap();
    let addr = rig.addr();
    let first = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(b"GET /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        answer(&mut s)
    });
    let t = Instant::now();
    while rig.args("build-request").is_none() {
        assert!(t.elapsed() < Duration::from_secs(10), "child never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    for method in ["GET", "HEAD"] {
        let (code, body) = rig.http(
            &format!("{method} /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n"),
            b"",
        );
        assert_eq!(code, 429, "{method}: {body}");
        if method == "GET" {
            assert_eq!(code_of(&body), ErrorCode::Busy);
        }
    }
    // An upload has its own slot and is not held up by the request.
    let (code, body) = rig.put("", b"PK-x");
    assert_eq!(code, 200, "{body}");
    std::fs::remove_file(&hold).unwrap();
    let (code, body) = first.join().unwrap();
    assert_eq!(code, 200, "{body}");
    let (code, _) = rig.http("GET /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n", b"");
    assert_eq!(code, 200, "the slot is free again");
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    rig.done();
}

/// Review finding 2 of K-788: the server's shutdown kills a running
/// `ks-fw` instead of waiting for it (here a 30 s child under a 60 s
/// limit); the staged file is gone afterwards.
#[test]
fn shutdown_does_not_wait_for_the_child() {
    let rig = Rig::new(
        "stopkill",
        "127.0.0.1:0",
        None,
        "    exec sleep 30",
        Duration::from_secs(60),
        true,
    );
    let addr = rig.addr();
    let up = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(b"PUT /api/firmware/images HTTP/1.1\r\nContent-Length: 4\r\n\r\nPK-x")
            .unwrap();
        answer(&mut s)
    });
    let t = Instant::now();
    while !rig.base.join("seen.zip").exists() {
        assert!(t.elapsed() < Duration::from_secs(10), "import never ran");
        std::thread::sleep(Duration::from_millis(5));
    }
    let staging = rig.staging.clone();
    let t = Instant::now();
    rig.srv.shutdown();
    assert!(
        t.elapsed() < Duration::from_secs(10),
        "shutdown took {:?}",
        t.elapsed()
    );
    let (code, _) = up.join().unwrap();
    assert!(code == 503 || code == 0, "{code}");
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
    rig.daemon.shutdown();
    let _ = std::fs::remove_dir_all(&rig.base);
}

/// Review finding 6 of K-788: a sign in a `Content-Length` or a chunk
/// size is refused (400), as is a non-number.
#[test]
fn a_signed_length_or_chunk_size_is_refused() {
    let rig = Rig::new(
        "sign",
        "127.0.0.1:0",
        None,
        STORED_ONE,
        firmware::TOOL_TIME_LIMIT,
        true,
    );
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nContent-Length: +4\r\n\r\n",
        b"PK-x",
    );
    assert_eq!(code, 400, "{body}");
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"+4\r\nPK-x\r\n0\r\n\r\n",
    );
    assert_eq!(code, 400, "{body}");
    let (code, body) = rig.http(
        "PUT /api/firmware/images HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"4\r\nPK-x\r\n0\r\n\r\n",
    );
    assert_eq!(code, 200, "{body}");
    assert!(rig.staged().is_empty(), "{:?}", rig.staged());
    rig.done();
}
