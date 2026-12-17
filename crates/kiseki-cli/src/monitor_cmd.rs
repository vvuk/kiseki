// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks monitor`:
//! on a terminal, `ks-tui`'s Monitor tab (`ks-tui --tab monitor`, which
//! replaces this process: [`crate::tui::monitor_args`]); otherwise, or
//! with `--plain`, a one-line-per-second summary, and recording
//! (`--record FILE[.gz]`), all over the daemon's TCP port at
//! `/monitor/ws` (`ks-printer replay` serves the same path). `--token T`
//! (else `$KISEKI_TOKEN`, else the default password; a password is hashed
//! first; an empty value sends none) goes as `Authorization: Bearer`: the
//! daemon listens on every address by default and wants one (K-938).
//!
//! One thread reads the WebSocket, reconnecting every second while the
//! daemon is away, and sends [`Msg`]s on a channel; the plain loop
//! applies them to a [`History`] that keeps parsed snapshots. A real-time tool: it reads the system clock, sleeps and
//! spawns threads directly.
#![allow(clippy::disallowed_methods)]

use crate::client::{EXIT_OK, Fail, Res};
use kiseki_monitor::feed::{MonitorStatus, WS_PATH};
use kiseki_monitor::history::{History, MAX_LINE};
use kiseki_monitor::recording::Recorder;
use kiseki_telemetry::Record;
use std::io::IsTerminal;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;

/// Where the feed is: `HOST:PORT` and the request target (path and query).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `HOST:PORT`.
    pub addr: String,
    /// The path.
    pub path: String,
}

impl Target {
    /// `HOST:PORT`, or a `ws://` or `http://` URL (with a path: that path;
    /// without: [`WS_PATH`]). TLS is not spoken: `wss://`, `https://` are
    /// refused.
    pub fn parse(s: &str) -> Result<Target, String> {
        let rest = if let Some(r) = s
            .strip_prefix("ws://")
            .or_else(|| s.strip_prefix("http://"))
        {
            r
        } else if s.starts_with("wss://") || s.starts_with("https://") {
            return Err(format!(
                "{s}: the daemon speaks no TLS; use ws://HOST:PORT (a tunnel gives TLS)"
            ));
        } else {
            s
        };
        let (addr, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, WS_PATH),
        };
        // `user:secret@host`: refused, and not repeated (it would be shown
        // on the screen).
        if addr.contains('@') {
            return Err(
                "a user or password in the address is not taken: give HOST:PORT (the token goes \
                 in --token-file or KISEKI_TOKEN)"
                    .into(),
            );
        }
        if !addr.contains(':') || addr.starts_with(':') || addr.ends_with(':') {
            return Err(format!("{s}: not HOST:PORT"));
        }
        Ok(Target {
            addr: addr.into(),
            path: path.into(),
        })
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ws://{}{}", self.addr, self.path)
    }
}

/// What the reader tells the views.
// One message per record, consumed at once: no boxing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Msg {
    /// A record with its line as received.
    Record(Record, Arc<str>),
    /// Connection state for the status line.
    Status(String),
    /// The daemon's `monitor` record: a replay says it ended.
    Monitor(MonitorStatus),
}

/// Longest wait for a connection and for the handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Read timeout while connected (how often the reader looks at `stop`).
const READ_POLL: Duration = Duration::from_millis(250);

/// The wait before another attempt after a `401`: a refused credential
/// does not become right by itself, and every refusal takes a turn of the
/// daemon's login throttle (about one a second, shared by every client),
/// so a forgotten `ks monitor` must not keep it drained.
const AFTER_401: Duration = Duration::from_secs(30);

/// A failed connection attempt: what to show, and whether it was a `401`.
struct Failed {
    msg: String,
    unauthorized: bool,
}

impl From<String> for Failed {
    fn from(msg: String) -> Self {
        Failed {
            msg,
            unauthorized: false,
        }
    }
}

/// Why a connection attempt failed, for the status line; `token` is the
/// credential sent.
fn why(e: &tungstenite::Error, token: Option<&str>) -> String {
    match e {
        tungstenite::Error::Http(r) => match r.status().as_u16() {
            401 if token.is_some_and(kiseki_api::is_default_credential) => {
                format!("{} (--token, or KISEKI_TOKEN)", kiseki_api::DEFAULT_REFUSED)
            }
            401 => {
                "401: the daemon needs an API token or password (--token, or KISEKI_TOKEN)".into()
            }
            403 => "403: refused (Origin or token)".into(),
            404 => {
                "404: the daemon runs without telemetry (--no-telemetry), or this is not a daemon"
                    .into()
            }
            503 => "503: the feed is busy (8 clients) or has failed".into(),
            c => format!("HTTP {c}"),
        },
        e => e.to_string(),
    }
}

fn connect(
    t: &Target,
    token: Option<&str>,
    query: &str,
) -> Result<tungstenite::WebSocket<TcpStream>, Failed> {
    use std::net::ToSocketAddrs;
    let mut last = "no address".to_string();
    let mut stream = None;
    for a in t.addr.to_socket_addrs().map_err(|e| e.to_string())? {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let s = stream.ok_or(last)?;
    let _ = s.set_nodelay(true);
    // The handshake reads under a longer limit than the poll.
    s.set_read_timeout(Some(CONNECT_TIMEOUT))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(CONNECT_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let mut req = format!("ws://{}{}{query}", t.addr, t.path)
        .into_client_request()
        .map_err(|e| e.to_string())?;
    if let Some(tok) = token {
        let v = format!("Bearer {tok}")
            .parse()
            .map_err(|_| "the token has characters a header cannot hold".to_string())?;
        req.headers_mut().insert("Authorization", v);
    }
    let (ws, _) = tungstenite::client(req, s).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(e) => Failed {
            msg: why(&e, token),
            unauthorized: matches!(&e, tungstenite::Error::Http(r) if r.status().as_u16() == 401),
        },
        tungstenite::HandshakeError::Interrupted(_) => "handshake timed out".to_string().into(),
    })?;
    ws.get_ref()
        .set_read_timeout(Some(READ_POLL))
        .map_err(|e| e.to_string())?;
    Ok(ws)
}

/// Read the feed on a thread until `stop`: reconnects every second while
/// the daemon is away. With `rec`, the hello and events before the
/// backlog's end and every record after it are written. A reconnect writes
/// a hello that differs from the last one and the backlog's events not
/// written yet (the ones from the gap; the last [`SEEN_EVENTS`] event
/// lines are remembered, so an event older than that which the backlog
/// still holds can be written twice); its snapshots repeat what is
/// recorded and are dropped.
pub fn spawn_reader(
    target: Target,
    token: Option<String>,
    query: String,
    tx: Sender<Msg>,
    rec: Option<Recorder>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("monitor-reader".into())
        .spawn(move || {
            let mut said: Option<String> = None;
            let mut first = true;
            let mut last_hello = String::new();
            let mut seen = SeenEvents::default();
            while !stop.load(Ordering::Relaxed) {
                let mut ws = match connect(&target, token.as_deref(), &query) {
                    Ok(w) => w,
                    Err(e) => {
                        let m = format!("waiting for {target} ({})", e.msg);
                        if said.as_deref() != Some(&m) {
                            let _ = tx.send(Msg::Status(m.clone()));
                            said = Some(m);
                        }
                        let wait = if e.unauthorized {
                            AFTER_401
                        } else {
                            Duration::from_secs(1)
                        };
                        let until = std::time::Instant::now() + wait;
                        while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < until {
                            std::thread::sleep(READ_POLL);
                        }
                        continue;
                    }
                };
                said = None;
                let _ = tx.send(Msg::Status(format!("connected to {target}")));
                let mut in_backlog = true;
                while !stop.load(Ordering::Relaxed) {
                    let t = match ws.read() {
                        Ok(Message::Text(t)) => t,
                        Ok(Message::Close(_)) => break,
                        Ok(_) => continue,
                        Err(tungstenite::Error::Io(e))
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    };
                    if t.len() > MAX_LINE {
                        let _ = tx.send(Msg::Status("line too long from the daemon".into()));
                        break;
                    }
                    let l: &str = t.as_str();
                    if l.contains("\"type\":\"monitor\"")
                        && let Ok(m) = serde_json::from_str::<MonitorStatus>(l)
                    {
                        if tx.send(Msg::Monitor(m)).is_err() {
                            return;
                        }
                        continue;
                    }
                    let Ok(r) = Record::from_line(l) else {
                        continue;
                    };
                    if let Some(w) = &rec {
                        let keep = match &r {
                            Record::Hello(_) => {
                                let new = l != last_hello;
                                last_hello = l.to_string();
                                new
                            }
                            Record::BacklogEnd => false,
                            // On a reconnect the backlog repeats what is
                            // recorded, except the events from the gap.
                            Record::Event(_) => seen.is_new(l),
                            _ => first || !in_backlog,
                        };
                        if keep {
                            w.line(l);
                        }
                    }
                    if matches!(r, Record::BacklogEnd) {
                        in_backlog = false;
                    }
                    if tx.send(Msg::Record(r, l.into())).is_err() {
                        return;
                    }
                }
                first = false;
                if let Some(w) = &rec {
                    w.flush();
                }
                let _ = tx.send(Msg::Status(format!("disconnected from {target}")));
                if !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        })
}

/// Event lines recorded so far kept in memory.
const SEEN_EVENTS: usize = 4096;

/// The last [`SEEN_EVENTS`] event lines written to a recording.
#[derive(Default)]
struct SeenEvents {
    order: std::collections::VecDeque<String>,
    set: std::collections::HashSet<String>,
}

impl SeenEvents {
    /// Whether `line` is not recorded yet; remembers it.
    fn is_new(&mut self, line: &str) -> bool {
        if !self.set.insert(line.to_string()) {
            return false;
        }
        self.order.push_back(line.to_string());
        if self.order.len() > SEEN_EVENTS
            && let Some(old) = self.order.pop_front()
        {
            self.set.remove(&old);
        }
        true
    }
}

/// Apply one message to the app.
fn apply(m: Msg, app: &mut App, target: &Target) {
    match m {
        Msg::Record(r, line) => {
            if let Record::Snap(s) = r {
                app.hist.push_snap(Arc::new(s), line);
            } else {
                app.hist.push(r, line);
            }
        }
        Msg::Status(s) => app.status = s,
        Msg::Monitor(m) => {
            if m.mode == "replay" && m.ended {
                app.ended = true;
                app.status = format!("connected to {target} (replay ended)");
            } else if m.mode == "replay" {
                app.status = format!("connected to {target} ({})", m.status);
            }
        }
    }
}

/// What the plain loop knows of the stream.
#[derive(Default)]
pub struct App {
    /// The stream so far.
    pub hist: History,
    /// Connection / replay status.
    pub status: String,
    /// A replay ended.
    pub ended: bool,
}

/// `ks monitor ...`: the exit code. On a terminal, without `--plain` or
/// `--record`, `ks-tui --tab monitor` replaces this process (`sock`:
/// `ks`'s `--socket`, passed on).
pub fn main(sock: Option<&std::path::Path>, o: &crate::cli::MonitorArgs) -> Res<u8> {
    let url = Target::parse(&o.url).map_err(Fail::usage)?;
    let tty = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    if !o.plain && o.record.is_none() && tty {
        // `ks-tui` also opens a session (its top bar and the stop): on
        // `--socket`, else the default socket. Without one, or without a
        // `ks-tui` of this version, the plain summary, with one line why.
        let why = match fallback_why(sock, kiseki_api::default_socket().is_some()) {
            Some(why) => why,
            None => {
                crate::tui::launch(&crate::tui::monitor_args(sock, &o.url, o.token.as_deref())).msg
            }
        };
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "ks monitor: {}; the plain summary follows (--plain)",
            kiseki_api::text::escape_controls(&why)
        );
    }
    // A password is hashed; a token passes unchanged.
    let token = kiseki_api::credential_or_default_from_env(o.token.as_deref());
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        // A second `monitor` in one process (tests) keeps the first handler.
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    let rec = match &o.record {
        Some(p) => {
            Some(Recorder::create(p).map_err(|e| Fail::from(format!("{}: {e}", p.display())))?)
        }
        None => None,
    };
    // A recording holds the live stream: no backlog snapshots (the hello
    // and the events still come).
    let query = if rec.is_some() { "?cap=0" } else { "" };
    let (tx, rx) = channel();
    let reader = spawn_reader(
        url.clone(),
        token,
        query.into(),
        tx,
        rec.clone(),
        stop.clone(),
    )?;
    let r = plain(&rx, &url, &stop);
    stop.store(true, Ordering::Relaxed);
    drop(rx);
    let _ = reader.join();
    if let Some(w) = rec {
        w.flush();
    }
    r.map(|()| EXIT_OK)
}

/// Why `ks monitor` on a terminal cannot start `ks-tui` before looking for
/// it: no session socket (`sock`: `ks`'s `--socket`; `default`: the
/// default socket can be named).
pub fn fallback_why(sock: Option<&std::path::Path>, default: bool) -> Option<String> {
    (sock.is_none() && !default).then(|| {
        "XDG_RUNTIME_DIR is not set, so ks-tui has no session socket: give ks --socket SOCK \
         for the full-screen view"
            .to_string()
    })
}

/// The summary line of the latest snapshot.
fn summary(app: &App) -> Option<String> {
    let s = app.hist.latest()?;
    let q: Vec<String> = s
        .devices
        .iter()
        .map(|d| {
            d.queued_s
                .map_or("-".into(), |q| format!("{:.0}ms", q * 1e3))
        })
        .collect();
    // Longest pass and longest link send over the last second (the
    // stream's interval maxima, 20 snapshots a second).
    let last = app.hist.window(s.t_s, 1.0);
    let pass = last
        .iter()
        .filter_map(|x| x.motion.pass_max_us)
        .fold(0.0, f64::max);
    let send = last
        .iter()
        .flat_map(|x| x.devices.iter())
        .filter_map(|d| d.link.send_max_us)
        .fold(0.0, f64::max);
    Some(format!(
        "t {:.1}s {} job {} speed {:.0} mm/s seg {:.0}/s queued [{}] pass {:.1}ms send {:.1}ms",
        s.t_s,
        s.state,
        s.job.as_ref().map_or("-".into(), |j| format!(
            "{} {:.1}%",
            j.state,
            j.progress.unwrap_or(0.0) * 100.0
        )),
        s.motion.speed_mm_s.unwrap_or(0.0),
        s.motion.segments_per_s.unwrap_or(0.0),
        q.join(" "),
        pass / 1e3,
        send / 1e3,
    ))
}

fn plain(rx: &Receiver<Msg>, target: &Target, stop: &AtomicBool) -> Res<()> {
    let mut app = App::default();
    let mut last = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(m) => {
                let status = matches!(m, Msg::Status(_));
                apply(m, &mut app, target);
                if status {
                    use std::io::Write as _;
                    let _ = writeln!(std::io::stderr(), "{}", app.status);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        // A replay served by `ks-printer replay` that is over.
        if app.ended {
            break;
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            if let Some(l) = summary(&app) {
                // A closed pipe ends the command, not a panic.
                use std::io::Write as _;
                if writeln!(std::io::stdout(), "{l}").is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kiseki_monitor::recording::read_recording;

    fn sample() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../kiseki-monitor/testdata/trident-sim-print.jsonl.gz")
    }

    #[test]
    fn targets_parse() {
        let t = Target::parse("127.0.0.1:8780").unwrap();
        assert_eq!(t.addr, "127.0.0.1:8780");
        assert_eq!(t.path, WS_PATH);
        let t = Target::parse("ws://host:1/monitor/ws").unwrap();
        assert_eq!(
            (t.addr.as_str(), t.path.as_str()),
            ("host:1", "/monitor/ws")
        );
        let t = Target::parse("http://host:1").unwrap();
        assert_eq!(t.to_string(), "ws://host:1/monitor/ws");
        for bad in ["host", "wss://h:1", "https://h:1/", ":80", "h:"] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
        // TUI stage 4 review note 14: a user and password in the address
        // are refused, and not repeated in the error.
        for bad in ["ws://user:s3cret@h:1", "user:s3cret@h:1/x"] {
            let e = Target::parse(bad).unwrap_err();
            assert!(!e.contains("s3cret") && e.contains("HOST:PORT"), "{e}");
        }
    }

    /// TUI stage 4 review finding 5: without a session socket, `ks
    /// monitor` on a terminal shows the plain summary and says why; with
    /// `--socket` or a default socket, it starts ks-tui.
    #[test]
    fn no_session_socket_falls_back_to_the_plain_summary() {
        let why = fallback_why(None, false).unwrap();
        assert!(
            why.contains("XDG_RUNTIME_DIR") && why.contains("--socket"),
            "{why}"
        );
        assert!(fallback_why(Some(std::path::Path::new("/run/k.sock")), false).is_none());
        assert!(fallback_why(None, true).is_none());
    }

    /// `ks monitor ARGS` as the console and the command line parse it.
    #[allow(clippy::panic)]
    fn parse(a: &[&str]) -> Result<crate::cli::MonitorArgs, clap::Error> {
        use clap::Parser as _;
        let words = std::iter::once("monitor").chain(a.iter().copied());
        match crate::cli::Line::try_parse_from(words).map(|l| l.cmd) {
            Ok(crate::cli::Cmd::Monitor(m)) => Ok(m),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e),
        }
    }

    #[test]
    fn arguments_are_checked() {
        let m = parse(&["--plain", "--record", "x.gz", "--url", "h:1"]).unwrap();
        assert!(m.plain && Target::parse(&m.url).is_ok());
        assert_eq!(
            parse(&[]).map(|m| m.url).ok().as_deref(),
            Some(kiseki_api::DEFAULT_ADDR)
        );
        for bad in [&["--record"][..], &["--bogus"]] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        // A malformed URL is a usage error of the command (exit 64).
        let m = parse(&["--url", "nope"]).unwrap();
        assert_eq!(
            main(None, &m).err().map(|f| f.code),
            Some(crate::client::EXIT_USAGE)
        );
    }

    /// `--plain --record` against `ks-printer replay`: the recording
    /// holds the hello, the events and the live records, and the command
    /// ends by itself when the replay does.
    #[test]
    fn plain_and_record_follow_a_replay_to_its_end() {
        let mut o = kiseki_printer::replay::ReplayOptions::new(sample());
        o.speed = 100.0;
        o.addr = "127.0.0.1:0".into();
        let r = kiseki_printer::replay::start(&o).unwrap();
        let dir = std::env::temp_dir().join(format!("kiseki-cli-mon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("rec.jsonl.gz");
        let addr = r.addr.to_string();
        let args = parse(&["--plain", "--url", &addr, "--record", out.to_str().unwrap()]).unwrap();
        // Bounded: a missed end fails here, not at nextest's time limit.
        let (done_tx, done) = channel();
        std::thread::spawn(move || done_tx.send(main(None, &args).map_err(|f| f.msg)));
        let code = done
            .recv_timeout(Duration::from_secs(30))
            .expect("the monitor did not see the replay end")
            .unwrap();
        assert_eq!(code, EXIT_OK);
        let got = read_recording(&out).unwrap();
        r.stop();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(got.first(), Some(Record::Hello(_))),
            "{:?}",
            got.first()
        );
        let snaps = got.iter().filter(|r| matches!(r, Record::Snap(_))).count();
        // Fast: the replay may be well under way when the client connects
        // (no backlog snapshots in a recording).
        assert!(snaps > 20, "{snaps} snapshots recorded");
        assert!(got.iter().any(|r| matches!(r, Record::Event(_))));
        assert_eq!(
            got.iter().filter(|r| matches!(r, Record::Hello(_))).count(),
            1
        );
    }

    /// Accepts the handshake only with the right bearer token. A struct
    /// rather than a closure: tungstenite's `ErrorResponse` is large, and
    /// the lint exempts trait implementations.
    struct Bearer;

    impl tungstenite::handshake::server::Callback for Bearer {
        fn on_request(
            self,
            req: &tungstenite::handshake::server::Request,
            r: tungstenite::handshake::server::Response,
        ) -> Result<
            tungstenite::handshake::server::Response,
            tungstenite::handshake::server::ErrorResponse,
        > {
            let ok = req
                .headers()
                .get("authorization")
                .is_some_and(|v| v == "Bearer sekrit");
            if ok {
                Ok(r)
            } else {
                Err(tungstenite::http::Response::builder()
                    .status(401)
                    .body(None)
                    .unwrap())
            }
        }
    }

    /// A one-connection-at-a-time WebSocket server that wants
    /// `Authorization: Bearer sekrit`.
    fn token_server() -> (String, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        let j = std::thread::spawn(move || {
            for s in l.incoming() {
                if d.load(Ordering::SeqCst) {
                    return;
                }
                let s = s.unwrap();
                if let Ok(mut ws) = tungstenite::accept_hdr(s, Bearer) {
                    let _ = ws.send(Message::text(Record::BacklogEnd.to_line()));
                    // Until the client leaves.
                    while ws.read().is_ok() {}
                }
            }
        });
        (addr, done, j)
    }

    #[test]
    fn the_token_goes_as_a_bearer_header_and_a_401_is_explained() {
        let (addr, done, j) = token_server();
        let target = Target::parse(&addr).unwrap();
        let wait = |rx: &Receiver<Msg>, f: &dyn Fn(&Msg) -> bool| {
            for _ in 0..40 {
                if let Ok(m) = rx.recv_timeout(Duration::from_millis(250))
                    && f(&m)
                {
                    return true;
                }
            }
            false
        };
        // Without a token: the status says why.
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let h = spawn_reader(target.clone(), None, String::new(), tx, None, stop.clone()).unwrap();
        assert!(wait(
            &rx,
            &|m| matches!(m, Msg::Status(s) if s.contains("401") && s.contains("--token"))
        ));
        stop.store(true, Ordering::SeqCst);
        h.join().unwrap();
        // With it: connected, and the server's record arrives.
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let h = spawn_reader(
            target,
            Some("sekrit".into()),
            String::new(),
            tx,
            None,
            stop.clone(),
        )
        .unwrap();
        assert!(wait(&rx, &|m| matches!(
            m,
            Msg::Record(Record::BacklogEnd, _)
        )));
        stop.store(true, Ordering::SeqCst);
        h.join().unwrap();
        done.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&addr);
        j.join().unwrap();
    }

    /// K-938: the default password refused (a daemon with its own) is said
    /// so, and is not retried every second: each refusal takes a turn of
    /// the daemon's login throttle.
    #[test]
    fn a_refused_default_password_is_explained_and_not_retried_at_once() {
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicUsize;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let tries = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (t, d) = (tries.clone(), done.clone());
        let j = std::thread::spawn(move || {
            for s in l.incoming() {
                if d.load(Ordering::SeqCst) {
                    return;
                }
                let mut s = s.unwrap();
                t.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let default = kiseki_api::password_credential(kiseki_api::DEFAULT_PASSWORD);
        let h = spawn_reader(
            Target::parse(&addr).unwrap(),
            Some(default),
            String::new(),
            tx,
            None,
            stop.clone(),
        )
        .unwrap();
        let mut said = None;
        for _ in 0..40 {
            if let Ok(Msg::Status(s)) = rx.recv_timeout(Duration::from_millis(250)) {
                said = Some(s);
                break;
            }
        }
        let said = said.expect("a status line");
        assert!(
            said.contains("401") && said.contains("default password") && said.contains("--token"),
            "{said}"
        );
        // A retry every second would have tried again by now.
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        stop.store(true, Ordering::SeqCst);
        h.join().unwrap();
        done.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&addr);
        j.join().unwrap();
    }

    /// `--record` over a disconnect: the second backlog repeats the first
    /// event and adds one from the gap; the file holds each once.
    #[test]
    fn a_reconnect_records_the_events_from_the_gap_once() {
        use kiseki_telemetry::{Event, Hello};
        let ev = |t: f64, m: &str| {
            Record::Event(Event {
                t_s: t,
                level: "fault".into(),
                source: "x".into(),
                message: m.into(),
            })
            .to_line()
        };
        let hello = Record::Hello(Hello::default()).to_line();
        let sessions: Vec<Vec<String>> = vec![
            vec![hello.clone(), ev(1.0, "a"), Record::BacklogEnd.to_line()],
            vec![
                hello,
                ev(1.0, "a"),
                ev(2.0, "gap"),
                Record::BacklogEnd.to_line(),
                ev(3.0, "live"),
            ],
        ];
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            for (i, lines) in sessions.iter().enumerate() {
                let (s, _) = l.accept().unwrap();
                let mut ws = tungstenite::accept(s).unwrap();
                for x in lines {
                    ws.send(Message::text(x.clone())).unwrap();
                }
                if i == 0 {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                } else {
                    while ws.read().is_ok() {}
                }
            }
        });
        let dir = std::env::temp_dir().join(format!("kiseki-cli-rc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("rec.jsonl");
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let h = spawn_reader(
            Target::parse(&addr).unwrap(),
            None,
            String::new(),
            tx,
            Some(Recorder::create(&out).unwrap()),
            stop.clone(),
        )
        .unwrap();
        let mut live = false;
        for _ in 0..80 {
            if let Ok(Msg::Record(Record::Event(e), _)) =
                rx.recv_timeout(Duration::from_millis(250))
                && e.message == "live"
            {
                live = true;
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
        h.join().unwrap();
        drop(server); // detached: it ends with the connection
        assert!(live, "the second session never delivered its live event");
        let got = read_recording(&out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let msgs: Vec<&str> = got
            .iter()
            .filter_map(|r| match r {
                Record::Event(e) => Some(e.message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(msgs, ["a", "gap", "live"], "{got:?}");
    }
}
