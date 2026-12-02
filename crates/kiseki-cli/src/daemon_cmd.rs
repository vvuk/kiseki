// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli --daemon [SOCK] COMMAND`: a client of a running
//! `kiseki-daemon` over its Unix socket (`docs/daemon-proposal.md`,
//! section 4; one JSON message per line, types in `kiseki-api`).
//!
//! ```text
//! kiseki-cli --daemon [SOCK] status            state summary, machine, heaters, job
//! kiseki-cli --daemon [SOCK] gcode LINE...     one console line (answered when its motion ended)
//! kiseki-cli --daemon [SOCK] home [x] [y] [z]  home (all axes without arguments)
//! kiseki-cli --daemon [SOCK] enable | disable | recover | reconnect
//! kiseki-cli --daemon [SOCK] files             the daemon's G-code directory
//! kiseki-cli --daemon [SOCK] upload LOCAL [NAME] [--http ADDR:PORT]
//!                                              put a file in that directory (PUT /api/files/NAME
//!                                              on the daemon's TCP port, default 127.0.0.1:8780)
//! kiseki-cli --daemon [SOCK] delete NAME       remove a file from it (not the running job's)
//! kiseki-cli --daemon [SOCK] print FILE [--no-wait]
//!                                              start a job from that directory and follow it
//! kiseki-cli --daemon [SOCK] pause | resume | cancel
//! kiseki-cli --daemon [SOCK] estop             emergency stop (never waits for the queue)
//! kiseki-cli --daemon [SOCK] reload            load the config file again (exit 1: it does not load)
//! kiseki-cli --daemon [SOCK] abort             ask the running console or typed command to end (estop is the reliable stop)
//! kiseki-cli --daemon [SOCK] clear-queue       drop the queued commands not yet started
//! kiseki-cli --daemon [SOCK] log [--after SEQ] [--limit N]
//!                                              the kept event log, oldest first
//! kiseki-cli --daemon [SOCK] eddy status | start | jog MM | accept | abort | reset-jog nozzle-clear
//!                                              eddy probe calibration held by the daemon
//!                                              (docs/eddy-probe.md "User procedure")
//! ```
//!
//! `eddy jog`, `eddy accept` and `eddy reset-jog` read the state for the
//! open session's id and jog count (and for a reset the budget it resets)
//! and send them with the request (the stale-jog rule,
//! `docs/eddy-calibration-daemon-proposal.md` section 4); they are never
//! retried: a `stale` or `busy` answer is printed and the user runs the
//! command again after looking at the reading.
//!
//! `SOCK` defaults to `$XDG_RUNTIME_DIR/kiseki.sock`. `print` follows the
//! job to its end (exit code 0 done, 1 failed, 2 cancelled, as
//! `--config ... print`); interrupting the client leaves the job running.

use kiseki_api::{
    AbortEffect, AbortResult, ApiError, Call, EddyAbortResult, EddyAcceptParams, EddyAcceptResult,
    EddyJogParams, EddyJogResult, EddyResetJogParams, EddyResetJogResult, EddyStartResult,
    EddyStatusResult, EstopResult, FilesDeleteParams, FilesDeleteResult, FilesResult,
    GcodeRunParams, HomeParams, JobStartParams, JobStartResult, JobStatus, LogGetParams, LogResult,
    Notification, OutputResult, QueueClearResult, ReloadOutcome, ReloadResult, ServerMessage,
    StateDoc, Topic, TopicsParams, UploadResult,
};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

const COMMANDS: [&str; 20] = [
    "status",
    "gcode",
    "home",
    "enable",
    "disable",
    "recover",
    "reconnect",
    "files",
    "print",
    "pause",
    "resume",
    "cancel",
    "estop",
    "reload",
    "abort",
    "clear-queue",
    "log",
    "upload",
    "delete",
    "eddy",
];

const USAGE: &str = "usage: kiseki-cli --daemon [SOCK] status | gcode LINE... | home [x] [y] [z] | \
enable | disable | recover | reconnect | files | upload LOCAL [NAME] [--http ADDR:PORT] | delete NAME | print FILE [--no-wait] | pause | resume | cancel | estop | \
reload | abort | clear-queue | log [--after SEQ] [--limit N] | \
eddy status|start|jog MM|accept|abort|reset-jog nozzle-clear";

/// A connection to the daemon.
pub struct Conn {
    r: BufReader<UnixStream>,
    w: UnixStream,
    next: u64,
    /// The hello.
    pub hello: kiseki_api::Hello,
}

impl Conn {
    /// Connect and read the hello.
    pub fn open(path: &Path) -> Res<Conn> {
        let s = UnixStream::connect(path).map_err(|e| {
            format!(
                "{}: {e} (is kiseki-daemon running? its socket: --socket PATH)",
                path.display()
            )
        })?;
        let mut c = Conn {
            w: s.try_clone()?,
            r: BufReader::new(s),
            next: 1,
            hello: kiseki_api::Hello {
                kind: String::new(),
                api: 0,
                daemon: String::new(),
                printer: String::new(),
                instance: String::new(),
                methods: Vec::new(),
            },
        };
        match c.read()? {
            ServerMessage::Hello(h) => c.hello = h,
            other => return Err(format!("expected a hello, got {}", other.to_line()).into()),
        }
        if c.hello.api != kiseki_api::API_VERSION {
            return Err(format!(
                "the daemon speaks API version {}, this client {}",
                c.hello.api,
                kiseki_api::API_VERSION
            )
            .into());
        }
        Ok(c)
    }

    /// The next message.
    pub fn read(&mut self) -> Res<ServerMessage> {
        let mut l = String::new();
        if self.r.read_line(&mut l)? == 0 {
            return Err("the daemon closed the connection".into());
        }
        Ok(serde_json::from_str(&l).map_err(|e| format!("bad message from the daemon: {e}"))?)
    }

    /// Send a request and wait for its answer; notifications that arrive
    /// meanwhile go to `on_note`.
    pub fn call<T: serde::de::DeserializeOwned>(
        &mut self,
        call: &Call,
        mut on_note: impl FnMut(Notification),
    ) -> Res<T> {
        let id = self.next;
        self.next += 1;
        let mut line = serde_json::to_string(&call.request(id))?;
        line.push('\n');
        self.w.write_all(line.as_bytes())?;
        loop {
            match self.read()? {
                ServerMessage::Response(r) if r.id == Some(id) => {
                    let v = r.into_result().map_err(api_error)?;
                    return Ok(serde_json::from_value(v)?);
                }
                ServerMessage::Notification(n) => on_note(n),
                _ => {}
            }
        }
    }
}

fn api_error(e: ApiError) -> Box<dyn std::error::Error> {
    e.to_string().into()
}

/// `--daemon [SOCK] COMMAND...` from the full argument list; the job's
/// exit code for `print`, else 0.
pub fn main(args: &[String], out: &mut dyn Write) -> Res<i32> {
    let i = args
        .iter()
        .position(|a| a == "--daemon")
        .ok_or("--daemon")?;
    let mut rest: Vec<&str> = args[..i]
        .iter()
        .chain(&args[i + 1..])
        .map(String::as_str)
        .collect();
    // The socket is optional: the word after --daemon is one unless it is
    // a command.
    let sock = match args.get(i + 1) {
        Some(a) if !COMMANDS.contains(&a.as_str()) => {
            rest.remove(i);
            PathBuf::from(a)
        }
        _ => kiseki_api::default_socket().ok_or(kiseki_api::NO_DEFAULT_SOCKET)?,
    };
    let (cmd, rest) = rest.split_first().ok_or(USAGE)?;
    if *cmd == "upload" {
        // Over the TCP port, not the socket.
        return upload(rest, out).map(|()| 0);
    }
    let mut c = Conn::open(&sock)?;
    let ignore = |_: Notification| {};
    let output = |out: &mut dyn Write, o: OutputResult| -> Res {
        for l in &o.output {
            writeln!(out, "{l}")?;
        }
        writeln!(out, "machine {}", o.machine)?;
        Ok(())
    };
    match *cmd {
        "status" => {
            let d: StateDoc = c.call(&Call::StateGet, ignore)?;
            write!(out, "{}", status_text(&c.hello.printer, &d))?;
        }
        "gcode" => {
            if rest.is_empty() {
                return Err("gcode LINE".into());
            }
            let line = rest.join(" ");
            let o = c.call(&Call::GcodeRun(GcodeRunParams { line }), ignore)?;
            output(out, o)?;
        }
        "home" => {
            let axes = rest.iter().map(|a| a.to_lowercase()).collect();
            let o = c.call(&Call::MachineHome(HomeParams { axes }), ignore)?;
            output(out, o)?;
        }
        "enable" => output(out, c.call(&Call::MachineEnable, ignore)?)?,
        "disable" => output(out, c.call(&Call::MachineDisable, ignore)?)?,
        "recover" => output(out, c.call(&Call::MachineRecover, ignore)?)?,
        // End the session (motors released, heaters off) and bring the
        // devices up again: after a lost link.
        "reconnect" => output(out, c.call(&Call::SessionReconnect, ignore)?)?,
        "files" => {
            let f: FilesResult = c.call(&Call::FilesList, ignore)?;
            writeln!(out, "{}", f.dir)?;
            for x in &f.files {
                writeln!(out, "  {:>10}  {}", x.size, x.name)?;
            }
        }
        "delete" => {
            let [name] = rest else {
                return Err(
                    "delete NAME (a file in the daemon's G-code directory: `files`)".into(),
                );
            };
            let r: FilesDeleteResult = c.call(
                &Call::FilesDelete(FilesDeleteParams {
                    name: (*name).into(),
                }),
                ignore,
            )?;
            writeln!(out, "deleted {}", r.name)?;
        }
        "print" => {
            let wait = !rest.contains(&"--no-wait");
            let file = rest
                .iter()
                .find(|a| !a.starts_with("--"))
                .ok_or("print FILE (a name in the daemon's G-code directory: `files`)")?;
            return print(&mut c, file, wait, out);
        }
        "pause" | "resume" | "cancel" => {
            let call = match *cmd {
                "pause" => Call::JobPause,
                "resume" => Call::JobResume,
                _ => Call::JobCancel,
            };
            let _: kiseki_api::Ack = c.call(&call, ignore)?;
            writeln!(out, "{cmd} requested")?;
        }
        "estop" => {
            let r: EstopResult = c.call(&Call::Estop, ignore)?;
            writeln!(
                out,
                "{}",
                match (r.halted, r.pending) {
                    (true, _) =>
                        "halted: heaters off, every device halted, motors kept enabled; `recover` when the cause is fixed",
                    (false, true) =>
                        "bring-up is running: the machine is halted as soon as it exists",
                    (false, false) => "nothing to halt (no machine)",
                }
            )?;
            if r.dropped > 0 {
                writeln!(out, "{} queued command(s) cancelled", r.dropped)?;
            }
        }
        "reload" => {
            let r: ReloadResult = c.call(&Call::ConfigReload, ignore)?;
            for e in &r.errors {
                writeln!(out, "{e}")?;
            }
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            if let Some(m) = &r.machine {
                writeln!(out, "machine {m}")?;
            }
            if r.outcome == ReloadOutcome::Invalid {
                return Ok(1);
            }
        }
        "abort" => {
            let r: AbortResult = c.call(&Call::MachineAbort, ignore)?;
            match (r.effect, r.running) {
                (AbortEffect::Signalled, Some(m)) => writeln!(
                    out,
                    "abort requested for {m} (it ends at its next check, a dwell does not; estop is the reliable stop)"
                )?,
                (AbortEffect::NotAbortable, Some(m)) => writeln!(
                    out,
                    "{m} is running and cannot be aborted; nothing was done (estop stops everything)"
                )?,
                _ => writeln!(out, "nothing was running")?,
            }
        }
        "clear-queue" => {
            let r: QueueClearResult = c.call(&Call::QueueClear, ignore)?;
            writeln!(out, "{} queued command(s) cancelled", r.dropped)?;
        }
        "log" => {
            let num = |flag: &str| -> Res<Option<u64>> {
                match rest.iter().position(|a| *a == flag) {
                    None => Ok(None),
                    Some(i) => Ok(Some(
                        rest.get(i + 1)
                            .ok_or(format!("{flag} N"))?
                            .parse()
                            .map_err(|e| format!("{flag}: {e}"))?,
                    )),
                }
            };
            let p = LogGetParams {
                after: num("--after")?,
                limit: num("--limit")?.map(|n| n.min(u64::from(u32::MAX)) as u32),
            };
            let r: LogResult = c.call(&Call::LogGet(p), ignore)?;
            for e in &r.events {
                writeln!(
                    out,
                    "{:>5} {:>10.3} {:<5} {}",
                    e.seq,
                    e.t_s,
                    format!("{:?}", e.level).to_lowercase(),
                    e.message
                )?;
            }
            if r.more
                && let Some(l) = r.events.last()
            {
                writeln!(out, "(more: --after {})", l.seq)?;
            }
        }
        "eddy" => eddy(&mut c, rest, out)?,
        other => return Err(format!("unknown command `{other}`\n{USAGE}").into()),
    }
    Ok(0)
}

/// One line per job status.
pub fn job_line(j: &JobStatus) -> String {
    let pct = j
        .progress
        .map_or("?".to_string(), |p| format!("{:.1}", p * 100.0));
    let mut s = format!(
        "{} {}: {pct} %, line {} of {}",
        j.name,
        j.state,
        j.line,
        j.total_lines.map_or("?".into(), |t| t.to_string()),
    );
    if let Some(l) = j.layer {
        s.push_str(&format!(", layer {l}"));
    }
    s.push_str(&format!(", {:.0} s elapsed", j.elapsed_s));
    if let Some(r) = j.remaining_s {
        s.push_str(&format!(", about {r:.0} s left"));
    }
    if let Some(w) = &j.waiting {
        s.push_str(&format!(", waiting for {w}"));
    }
    if let Some(r) = &j.reason {
        s.push_str(&format!(" ({r})"));
    }
    s
}

fn is_final(state: &str) -> bool {
    matches!(state, "done" | "cancelled" | "failed")
}

fn print(c: &mut Conn, file: &str, wait: bool, out: &mut dyn Write) -> Res<i32> {
    // Subscribed first, so that no status of a short job is missed.
    let mut seen: Vec<JobStatus> = Vec::new();
    if wait {
        let _: kiseki_api::TopicsResult = c.call(
            &Call::Subscribe(TopicsParams {
                topics: vec![Topic::Job],
            }),
            |_| {},
        )?;
    }
    let s: JobStartResult = c.call(&Call::JobStart(JobStartParams { file: file.into() }), |n| {
        if let Notification::Job(j) = n {
            seen.push(j);
        }
    })?;
    writeln!(
        out,
        "job {} started ({} lines)",
        s.file,
        s.total_lines.map_or("?".into(), |t| t.to_string())
    )?;
    if !wait {
        return Ok(0);
    }
    let (mut last_state, mut last_at) = (String::new(), f64::MIN);
    let mut pending = seen.into_iter();
    loop {
        let j = match pending.next() {
            Some(j) => j,
            None => match c.read()? {
                ServerMessage::Notification(Notification::Job(j)) => j,
                _ => continue,
            },
        };
        if j.state != last_state || j.elapsed_s >= last_at + 10.0 {
            last_state = j.state.clone();
            last_at = j.elapsed_s;
            writeln!(out, "{}", job_line(&j))?;
        }
        if is_final(&j.state) {
            return Ok(match j.state.as_str() {
                "done" => 0,
                "cancelled" => 2,
                _ => 1,
            });
        }
    }
}

/// The `status` text.
pub fn status_text(printer: &str, d: &StateDoc) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "printer {printer}: {}", d.summary);
    if !d.config.ok {
        for e in &d.config.errors {
            let _ = writeln!(s, "  config: {e}");
        }
    }
    if let Some(e) = &d.last_error {
        let _ = writeln!(s, "  last error: {e}");
    }
    if let Some(m) = &d.machine {
        let _ = write!(s, "machine {}", m.state);
        if let Some(r) = &m.reason {
            let _ = write!(s, " ({r})");
        }
        if let Some(t) = m.release_in_s {
            let _ = write!(s, "; motors released in {t:.0} s");
        }
        let _ = writeln!(s);
        let axis = |i: usize| match m.position[i] {
            Some(v) => format!("{v:.3}"),
            None => "not homed".into(),
        };
        let _ = writeln!(s, "position X {} Y {} Z {}", axis(0), axis(1), axis(2));
        for dev in &m.devices {
            match &dev.link_failed {
                None => {
                    let _ = writeln!(s, "device {} ({}): connected", dev.name, dev.board);
                }
                Some(e) => {
                    let _ = writeln!(
                        s,
                        "device {} ({}): link lost ({e}); `reconnect` once it is back",
                        dev.name, dev.board
                    );
                }
            }
        }
    }
    for h in &d.heaters {
        let t = h.temp.map_or("?".into(), |t| format!("{t:.1}"));
        let _ = writeln!(s, "heater {}: {t} / {:.0} °C", h.name, h.target);
    }
    for f in &d.fans {
        let _ = writeln!(s, "fan {}: {:.0} %", f.name, f.duty * 100.0);
    }
    if let Some(j) = &d.job {
        let _ = writeln!(s, "job {}", job_line(j));
    }
    if let Some(j) = &d.last_job {
        let _ = writeln!(s, "last job {}", job_line(&j.status));
    }
    if d.queue.running.is_some() || d.queue.pending > 0 {
        let _ = writeln!(
            s,
            "queue: running {}, {} waiting",
            d.queue.running.as_deref().unwrap_or("nothing"),
            d.queue.pending
        );
    }
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kiseki_daemon::server::{self, ServerOptions};
    use kiseki_daemon::{Daemon, DaemonOptions};

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_string()).collect()
    }

    /// Against a daemon whose config did not load (the API is up, there
    /// is no machine): the client connects, prints the state and reports
    /// refusals as errors.
    #[test]
    fn client_talks_to_a_daemon() {
        let (source, _) = kiseki_daemon::sim_source(kiseki_machine::sim::SimOptions::default());
        let daemon = Daemon::spawn(
            &kiseki_time::Clock::real(),
            DaemonOptions::new(
                "broken",
                Err(vec!["broken.kdl:1:1: error: example".into()]),
                source,
                std::env::temp_dir().join("kiseki-cli-test-no-such-dir"),
            ),
        )
        .unwrap();
        let path =
            std::env::temp_dir().join(format!("kiseki-cli-test-{}.sock", std::process::id()));
        let srv = server::start(
            &daemon.handle(),
            ServerOptions {
                unix: Some(path.clone()),
                ..ServerOptions::default()
            },
        )
        .unwrap();
        let sock = path.to_str().unwrap();
        let run = |a: &[&str]| {
            let mut out = Vec::new();
            let r = main(&args(a), &mut out).map_err(|e| e.to_string());
            (r, String::from_utf8(out).unwrap())
        };
        let (r, out) = run(&["--daemon", sock, "status"]);
        assert_eq!(r, Ok(0));
        assert!(out.starts_with("printer broken: config-error\n"), "{out}");
        assert!(
            out.contains("config: broken.kdl:1:1: error: example"),
            "{out}"
        );
        let (r, out) = run(&["--daemon", sock, "files"]);
        assert_eq!(r, Ok(0), "{out}");
        let (r, _) = run(&["--daemon", sock, "gcode", "G28", "X"]);
        assert_eq!(r.unwrap_err(), "state: gcode.run: not while config-error");
        let (r, _) = run(&["--daemon", sock, "print", "a.gcode"]);
        assert!(r.unwrap_err().starts_with("state: job.start"));
        let (r, _) = run(&["--daemon", sock, "pause"]);
        assert!(r.unwrap_err().starts_with("state: job.pause: no job"));
        let (r, out) = run(&["--daemon", sock, "estop"]);
        assert_eq!(r, Ok(0));
        assert!(out.starts_with("nothing to halt"), "{out}");
        let (r, _) = run(&["--daemon", sock, "dance"]);
        assert!(r.unwrap_err().starts_with("unknown command `dance`"));
        drop(srv);
        let (r, _) = run(&["--daemon", sock, "status"]);
        assert!(r.unwrap_err().contains("is kiseki-daemon running?"));
        daemon.shutdown();
    }

    #[test]
    fn job_lines() {
        let j = JobStatus {
            name: "a.gcode".into(),
            state: "running".into(),
            reason: None,
            line: 10,
            read_line: 20,
            total_lines: Some(100),
            bytes: 1,
            total_bytes: Some(10),
            layer: Some(2),
            progress: Some(0.1),
            z_mm: Some(0.4),
            elapsed_s: 30.0,
            paused_s: 0.0,
            remaining_s: Some(270.0),
            waiting: Some("hotend".into()),
        };
        assert_eq!(
            job_line(&j),
            "a.gcode running: 10.0 %, line 10 of 100, layer 2, 30 s elapsed, about 270 s left, waiting for hotend"
        );
        assert!(is_final("failed") && !is_final("paused"));
    }
}

/// Percent-encode a file name for the upload path (everything but the
/// unreserved characters).
fn encode_name(name: &str) -> String {
    let mut o = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `upload LOCAL [NAME] [--http ADDR:PORT]`: one `PUT /api/files/NAME`.
fn upload(rest: &[&str], out: &mut dyn Write) -> Res {
    use std::io::Read;
    let mut addr = kiseki_api::DEFAULT_ADDR.to_string();
    let mut pos = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if *a == "--http" {
            addr = it.next().ok_or("--http ADDR:PORT")?.to_string();
        } else {
            pos.push(*a);
        }
    }
    let (local, name) = match pos[..] {
        [l] => (
            Path::new(l),
            Path::new(l)
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("upload LOCAL: not a file name")?
                .to_string(),
        ),
        [l, n] => (Path::new(l), n.to_string()),
        _ => return Err("upload LOCAL [NAME] [--http ADDR:PORT]".into()),
    };
    let mut f = std::fs::File::open(local).map_err(|e| format!("{}: {e}", local.display()))?;
    let len = f.metadata()?.len();
    let mut s = std::net::TcpStream::connect(&addr).map_err(|e| {
        format!("{addr}: {e} (the daemon's TCP port: --listen of kiseki-daemon; --http here)")
    })?;
    write!(
        s,
        "PUT {}{} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        kiseki_api::FILES_PATH,
        encode_name(&name)
    )?;
    // A refusal can come before the body is all sent: read the answer
    // whatever the copy did.
    let sent = std::io::copy(&mut f, &mut s);
    let mut answer = Vec::new();
    let _ = s.read_to_end(&mut answer);
    let text = String::from_utf8_lossy(&answer);
    let body = text.split_once("\r\n\r\n").map_or("", |x| x.1);
    let ok = text
        .split_whitespace()
        .nth(1)
        .is_some_and(|c| c == "200" || c == "201");
    if ok {
        let u: UploadResult = serde_json::from_str(body)?;
        writeln!(
            out,
            "uploaded {} ({} bytes{})",
            u.name,
            u.size,
            if u.replaced { ", replaced" } else { "" }
        )?;
        return Ok(());
    }
    match serde_json::from_str::<ApiError>(body) {
        Ok(e) => Err(api_error(e)),
        Err(_) => match sent {
            Err(e) => Err(format!("upload: {e}").into()),
            Ok(_) => Err(format!(
                "upload: unexpected answer: {}",
                text.lines().next().unwrap_or("")
            )
            .into()),
        },
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;

    #[test]
    fn names_are_percent_encoded() {
        assert_eq!(encode_name("a b/c.gcode"), "a%20b%2Fc.gcode");
        assert_eq!(encode_name("Benchy_v2-x.gcode"), "Benchy_v2-x.gcode");
    }
}

/// The open calibration session's id and jog count from the state.
fn eddy_session(c: &mut Conn) -> Res<(u64, u32)> {
    let d: StateDoc = c.call(&Call::StateGet, |_| {})?;
    let e = d
        .eddy
        .ok_or("no eddy probe (or no machine): see `status`")?;
    let s = e.session.ok_or_else(|| {
        format!(
            "no calibration session is open{} (`eddy start`)",
            e.closed
                .map_or(String::new(), |c| format!("; the last one ended: {c}"))
        )
    })?;
    Ok((s.id, s.jogs))
}

/// `eddy ...`: one request each, never retried.
fn eddy(c: &mut Conn, rest: &[&str], out: &mut dyn Write) -> Res {
    let ignore = |_: Notification| {};
    match rest {
        ["status"] => {
            let r: EddyStatusResult = c.call(&Call::EddyStatus, ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            let b = r.eddy.budget;
            writeln!(
                out,
                "  jog since Z was homed: down {:.2} mm, up {:.2} mm (bound {} mm)",
                b.down, b.up, b.max_descent
            )?;
            match &r.eddy.session {
                Some(s) => writeln!(
                    out,
                    "  calibration session {} open ({} jogs, started by client {}, {})",
                    s.id, s.jogs, s.started_by, s.step
                )?,
                None => writeln!(out, "  no calibration session")?,
            }
            if let Some(why) = &r.eddy.closed {
                writeln!(out, "  last session ended: {why}")?;
            }
        }
        ["start"] => {
            let r: EddyStartResult = c.call(&Call::EddyStart, ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(
                out,
                "  Put a sheet of paper under the nozzle. Lower it with `eddy jog -<mm>` (at most 5 mm per jog), then smaller steps until the paper just drags; then `eddy accept` (or `eddy abort`)."
            )?;
            writeln!(
                out,
                "  WARNING: the jog moves blind (Z is unhomed): check the first jog goes up with `eddy jog 1`."
            )?;
        }
        ["jog", mm] => {
            let mm: f64 = mm
                .parse()
                .map_err(|_| format!("eddy jog MM: `{mm}` is not a number"))?;
            let (session, jogs) = eddy_session(c)?;
            let r: EddyJogResult =
                c.call(&Call::EddyJog(EddyJogParams { mm, session, jogs }), ignore)?;
            writeln!(out, "zjog {mm:+}: {}", r.reading.text)?;
            writeln!(
                out,
                "  jog since Z was homed: down {:.2} mm, up {:.2} mm (bound {} mm)",
                r.budget.down, r.budget.up, r.budget.max_descent
            )?;
        }
        ["accept"] => {
            let (session, jogs) = eddy_session(c)?;
            writeln!(
                out,
                "this position is Z = 0; up to the top, then sampling every height on the way down"
            )?;
            let r: EddyAcceptResult = c.call(
                &Call::EddyAccept(EddyAcceptParams { session, jogs }),
                ignore,
            )?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        ["abort"] => {
            let r: EddyAbortResult = c.call(&Call::EddyAbort, ignore)?;
            writeln!(
                out,
                "{}",
                if r.was_open {
                    "calibration session aborted; Z is not homed (the jog budget is kept)"
                } else {
                    "no calibration session was open"
                }
            )?;
        }
        ["reset-jog", confirm @ ..] => {
            let confirm = confirm.first().copied().unwrap_or("").to_string();
            // The view the reset is a statement about: the session (if
            // any) and the budget as the state shows them now.
            let d: StateDoc = c.call(&Call::StateGet, |_| {})?;
            let e = d
                .eddy
                .ok_or("no eddy probe (or no machine): see `status`")?;
            writeln!(
                out,
                "resetting the jog budget as read now: down {:.2} mm, up {:.2} mm{}",
                e.budget.down,
                e.budget.up,
                e.session.as_ref().map_or(String::new(), |s| format!(
                    " (session {}, {} jogs)",
                    s.id, s.jogs
                ))
            )?;
            let r: EddyResetJogResult = c.call(
                &Call::EddyResetJog(EddyResetJogParams {
                    confirm,
                    session: e.session.as_ref().map(|s| s.id),
                    jogs: e.session.as_ref().map(|s| s.jogs),
                    down: e.budget.down,
                    up: e.budget.up,
                }),
                ignore,
            )?;
            writeln!(
                out,
                "WARNING: manual jog budget reset (it had gone down {:.2} mm, up {:.2} mm). The jog moves blind: only with the nozzle visibly clear of the bed and of the top of the Z axis.",
                r.down, r.up
            )?;
        }
        _ => {
            return Err(
                "eddy status | start | jog MM | accept | abort | reset-jog nozzle-clear".into(),
            );
        }
    }
    Ok(())
}
