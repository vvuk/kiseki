// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Extension hosts as processes: `extension exec="..."` of a plugin
//! (`docs/proposals/extensions-proposal.md` sections 5.2 and 5.4).
//!
//! Each such plugin has a **supervisor**, a thread of the daemon's clock
//! ([`supervise`]). It starts the process, runs the bridge to it
//! (`core_ext.rs`) itself, sees the process off when the bridge has ended,
//! and starts it again after a pause, or gives up. What it is asked to do
//! comes through [`Ctl`].
//!
//! The process has one end of a socket pair as its standard input
//! ([`SocketIo`]) and leads a process group, so that what it starts goes
//! with it. When the daemon goes, however it goes, the connection closes,
//! and that is a host's sign to exit.
//!
//! In a virtual world the waits for a process are real ones with the run
//! token held: they take no virtual time.

use super::*;
use kiseki_api::ext::{
    ExtRestartParams, FRAME_HEADER, FrameKind, HostState, HostStatus, frame_header,
    parse_frame_header,
};
use kiseki_config::plugin::{Extension, PluginConfig};
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::io::{Error, ErrorKind, PipeReader, Read, Result as IoResult, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Stdio};

/// A host that ends by itself this often within [`CRASH_WINDOW`] is not
/// started again.
pub const CRASH_LIMIT: usize = 5;
/// See [`CRASH_LIMIT`].
pub const CRASH_WINDOW: Duration = Duration::from_secs(600);
/// How long a host may take to exit once its connection is closed, and
/// again after SIGTERM; then SIGKILL. Real time.
const EXIT_GRACE: Duration = Duration::from_secs(1);
/// How long a killed process may take to go. Real time.
const KILL_MAX: Duration = Duration::from_secs(2);
/// How often a process is looked at while it is waited for.
const LOOK: Duration = Duration::from_millis(100);
/// Bytes of one line of a host's output; a longer one is cut in pieces.
const LINE_MAX: usize = 1024;
/// Lines of a host's output kept until the bridge takes them: more than
/// [`LOG_BURST`], so that the budget sees that there are too many.
const LINES_KEPT: usize = 150;
/// Entries that one host may make in the event log at once, printed lines
/// and `ext.log` together, and per second after that: slow enough that a
/// host that never stops leaves the other events in the log for minutes.
const LOG_BURST: f64 = 100.0;
const LOG_RATE: f64 = 1.0;
/// Once lines are dropped, none is logged until so many may be.
const LOG_AGAIN: f64 = 20.0;

// Real time on purpose: a process does not live on the daemon's clock.
#[allow(clippy::disallowed_methods)]
fn real_now() -> Instant {
    Instant::now()
}

fn gone() -> Error {
    Error::new(ErrorKind::BrokenPipe, "connection closed")
}

// ------------------------------------------------------------- connection

/// The connection to a host over a stream socket, frames as
/// `kiseki_api::ext` defines them.
pub struct SocketIo {
    stream: UnixStream,
    closed: AtomicBool,
    /// A send that takes longer fails (`None`: only [`HostIo::close`] ends
    /// it).
    send_max: Option<Duration>,
    partial: Mutex<Partial>,
    /// What the process prints, and its pid.
    process: Option<(Mutex<Output>, Pid)>,
}

/// The frame being read.
#[derive(Default)]
struct Partial {
    header: [u8; FRAME_HEADER],
    have: usize,
    body: Vec<u8>,
}

impl SocketIo {
    /// The daemon's end of a connection. `send_max` is for a virtual world,
    /// where nothing else watches a send that blocks.
    pub fn new(stream: UnixStream, send_max: Option<Duration>) -> IoResult<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            closed: AtomicBool::new(false),
            send_max,
            partial: Mutex::default(),
            process: None,
        })
    }

    /// Read what is there of the next frame; `None`: not whole yet.
    fn read(&self) -> IoResult<Option<HostMessage>> {
        let mut p = lock(&self.partial);
        let p = &mut *p;
        let mut buf = [0; 16 * 1024];
        loop {
            // The header first: a size over the limit ends the host before
            // anything of the message is read.
            let want = if p.have < FRAME_HEADER {
                FRAME_HEADER - p.have
            } else {
                let (kind, len) = parse_frame_header(p.header)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidData, "not a frame"))?;
                if len > MAX_HOST_MESSAGE {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        format!("a message of {len} bytes (at most {MAX_HOST_MESSAGE})"),
                    ));
                }
                if p.body.len() == len {
                    p.have = 0;
                    let body = std::mem::take(&mut p.body);
                    return Ok(Some(match kind {
                        FrameKind::Binary => HostMessage::Binary(body),
                        FrameKind::Text => {
                            HostMessage::Text(String::from_utf8(body).map_err(|_| {
                                Error::new(ErrorKind::InvalidData, "a text that is not UTF-8")
                            })?)
                        }
                    }));
                }
                len - p.body.len()
            };
            let n = want.min(buf.len());
            match (&self.stream).read(&mut buf[..n]) {
                Ok(0) => return Err(gone()),
                Ok(n) if p.have < FRAME_HEADER => {
                    p.header[p.have..p.have + n].copy_from_slice(&buf[..n]);
                    p.have += n;
                }
                Ok(n) => p.body.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Wait until the socket is ready for `what`, the process prints or
    /// exits, or `max` is over.
    fn wait(&self, what: PollFlags, max: Duration) {
        let mut fds = vec![PollFd::new(self.stream.as_raw_fd(), what)];
        let mut max = max;
        if let Some((o, _)) = &self.process {
            max = max.min(LOOK);
            if let Some(p) = &lock(o).pipe {
                fds.push(PollFd::new(p.as_raw_fd(), PollFlags::POLLIN));
            }
        }
        // Rounded up: a wait of less than 1 ms does not spin.
        let ms = max.as_micros().div_ceil(1000).max(1);
        // An error (a signal) is a wait that ended early.
        let _ = poll(&mut fds, i32::try_from(ms).unwrap_or(i32::MAX));
        self.drain();
    }

    /// Take what the process has printed.
    fn drain(&self) {
        if let Some((o, _)) = &self.process {
            lock(o).read();
        }
    }
}

impl HostIo for SocketIo {
    fn exited(&self) -> bool {
        self.process.as_ref().is_some_and(|(_, pid)| exited(*pid))
    }

    fn send(&self, m: &HostMessage) -> IoResult<()> {
        let (kind, bytes) = match m {
            HostMessage::Text(t) => (FrameKind::Text, t.as_bytes()),
            HostMessage::Binary(b) => (FrameKind::Binary, b.as_slice()),
        };
        let header = frame_header(kind, bytes.len()).ok_or(ErrorKind::InvalidInput)?;
        let mut frame = Vec::with_capacity(FRAME_HEADER + bytes.len());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(bytes);
        let (t0, mut done) = (real_now(), 0);
        while done < frame.len() {
            if self.closed.load(Ordering::SeqCst) {
                return Err(gone());
            }
            match (&self.stream).write(&frame[done..]) {
                Ok(n) => done += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    let left = match self.send_max {
                        Some(m) => m.saturating_sub(real_now() - t0),
                        None => LOOK,
                    };
                    if left.is_zero() {
                        return Err(Error::new(
                            ErrorKind::TimedOut,
                            "it does not read its messages",
                        ));
                    }
                    self.wait(PollFlags::POLLOUT, left);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn recv(&self, wait: Duration) -> IoResult<Option<HostMessage>> {
        let t0 = real_now();
        loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(gone());
            }
            // Looked at before the read: what it sent last is still read.
            // The connection alone does not tell, because a program that
            // the host started may hold it.
            let exited = self.exited();
            if let Some(m) = self.read()? {
                return Ok(Some(m));
            }
            if exited {
                return Err(gone());
            }
            let left = wait.saturating_sub(real_now() - t0);
            if left.is_zero() {
                return Ok(None);
            }
            self.wait(PollFlags::POLLIN, left);
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // Wakes whoever waits on it, here and in the host.
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    fn output(&self) -> Vec<String> {
        self.drain();
        self.process
            .as_ref()
            .map_or_else(Vec::new, |(o, _)| std::mem::take(&mut lock(o).lines))
    }
}

/// What a process prints on its standard output and error, as lines.
struct Output {
    /// `None` once every writer has gone.
    pipe: Option<PipeReader>,
    part: Vec<u8>,
    lines: Vec<String>,
}

impl Output {
    fn new(pipe: PipeReader) -> IoResult<Self> {
        fcntl(pipe.as_raw_fd(), FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        Ok(Self {
            pipe: Some(pipe),
            part: Vec::new(),
            lines: Vec::new(),
        })
    }

    fn read(&mut self) {
        let mut buf = [0; 4096];
        // Bounded: a process that prints without end does not hold up its
        // bridge.
        for _ in 0..64 {
            let Some(p) = self.pipe.as_mut() else { return };
            match p.read(&mut buf) {
                Ok(0) => {
                    self.pipe = None;
                    self.line();
                }
                Ok(n) => {
                    for b in &buf[..n] {
                        match b {
                            b'\n' => self.line(),
                            b => self.part.push(*b),
                        }
                        if self.part.len() >= LINE_MAX {
                            self.line();
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => self.pipe = None,
            }
        }
    }

    fn line(&mut self) {
        let line = std::mem::take(&mut self.part);
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if !line.is_empty() && self.lines.len() < LINES_KEPT {
            self.lines.push(line.to_string());
        }
    }
}

/// How much a host may still log.
pub(super) struct LogBudget {
    left: f64,
    at: Instant,
    dropping: bool,
}

impl LogBudget {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            left: LOG_BURST,
            at: now,
            dropping: false,
        }
    }

    /// The lines of `lines` that may be logged now.
    pub(super) fn pass(&mut self, now: Instant, lines: Vec<String>) -> Vec<String> {
        let more = now.saturating_duration_since(self.at).as_secs_f64() * LOG_RATE;
        self.left = (self.left + more).min(LOG_BURST);
        self.at = now;
        self.dropping &= self.left < LOG_AGAIN;
        let mut v = Vec::new();
        for l in lines {
            if self.dropping {
                break;
            }
            if self.left < 1.0 {
                self.dropping = true;
                v.push("(too much output: lines are dropped)".into());
                break;
            }
            self.left -= 1.0;
            v.push(l);
        }
        v
    }
}

// ---------------------------------------------------------------- process

/// Whether `pid` has exited. It stays a zombie, so its number, and that of
/// its group, are still its own.
#[cfg(target_os = "linux")]
fn exited(pid: Pid) -> bool {
    use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
    let flags = WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT | WaitPidFlag::WNOHANG;
    !matches!(
        waitid(Id::Pid(pid), flags),
        Ok(WaitStatus::StillAlive) | Err(nix::errno::Errno::EINTR)
    )
}

/// Not reached: [`start`] spawns nothing here.
#[cfg(not(target_os = "linux"))]
fn exited(_: Pid) -> bool {
    true
}

/// Start `plugin`'s program with a connection.
fn start(p: &PluginConfig, send_max: Option<Duration>) -> Result<(Child, SocketIo), String> {
    let exe = p.exec_path().ok_or("it has no program")?;
    let go = || -> IoResult<(Child, SocketIo)> {
        if !cfg!(target_os = "linux") {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "plugins run on Linux only",
            ));
        }
        let (ours, theirs) = UnixStream::pair()?;
        let (printed, stderr) = std::io::pipe()?;
        let mut io = SocketIo::new(ours, send_max)?;
        let output = Output::new(printed)?;
        // The command holds the host's ends: dropped here, so that they
        // close with the process.
        let child = std::process::Command::new(&exe)
            .current_dir(&p.dir)
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(stderr.try_clone()?)
            .stderr(stderr)
            .process_group(0)
            .spawn()?;
        // A pid fits (Linux: at most 2^22).
        let pid = Pid::from_raw(i32::try_from(child.id()).unwrap_or(i32::MAX));
        io.process = Some((Mutex::new(output), pid));
        Ok((child, io))
    };
    go().map_err(|e| format!("{} cannot be started: {e}", exe.display()))
}

/// See a host off whose connection is closed: it may exit by itself, then
/// SIGTERM, then SIGKILL (`at_once`: that alone). What it started goes with
/// it. Returns how it ended.
fn see_off(child: &mut Child, io: &SocketIo, at_once: bool) -> String {
    let Some((_, pid)) = &io.process else {
        return "no process".into();
    };
    let within = |max: Duration| {
        let t0 = real_now();
        while !exited(*pid) {
            if real_now() - t0 >= max {
                return false;
            }
            // Its output is taken meanwhile: a full pipe would hold it up.
            io.drain();
            #[allow(clippy::disallowed_methods)] // a real process
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    };
    if !at_once && !within(EXIT_GRACE) {
        let _ = killpg(*pid, Signal::SIGTERM);
        let _ = within(EXIT_GRACE);
    }
    // Before the process is reaped: until then the group is surely its own.
    let _ = killpg(*pid, Signal::SIGKILL);
    if !within(KILL_MAX) {
        return format!("process {pid} does not end after SIGKILL");
    }
    match child.wait() {
        Ok(st) => st.to_string(),
        Err(e) => format!("its exit status is not known: {e}"),
    }
}

// ------------------------------------------------------------- supervisor

/// What a supervisor is asked to do.
#[derive(Default)]
struct Ctl {
    /// End, and why.
    stop: Option<String>,
    /// Start again, with the crashes forgotten.
    restart: bool,
    /// The bridge that runs now.
    out: Option<Arc<Monitor<Out>>>,
}

/// A plugin's supervisor ([`Hosts::supervised`]).
pub(super) struct Supervised {
    config: PluginConfig,
    ctl: Arc<Monitor<Ctl>>,
    thread: Joiner<()>,
}

impl Supervised {
    /// Ask for it; the bridge, if one runs, ends for `why`.
    fn ask(&self, why: &str, what: impl FnOnce(&mut Ctl)) {
        let out = {
            let mut c = self.ctl.lock();
            what(&mut c);
            c.out.clone()
        };
        self.ctl.notify_all();
        if let Some(out) = out {
            close(&out, why);
        }
    }

    /// A restart was asked for and has not begun.
    pub(super) fn restarting(&self) -> bool {
        self.ctl.lock().restart
    }

    fn stop(&self, why: &str) {
        self.ask(why, |c| {
            c.stop.get_or_insert_with(|| why.into());
        });
    }
}

/// The supervisors for the plugins of a config: those of plugins that are
/// gone or changed end, new ones start, and one that has given up tries
/// again. Nothing without [`DaemonOptions::run_plugins`].
pub(in crate::core) fn supervise_all(s: &Arc<Shared>, plugins: &[PluginConfig]) {
    let Some(limits) = s.run_plugins else { return };
    let mut hosts = lock(&s.hosts);
    hosts.leaving.retain(|(_, j)| !j.is_finished());
    for (name, sup) in std::mem::take(&mut hosts.supervised) {
        if plugins.iter().any(|p| p.same(&sup.config)) {
            if status(s, &name) == Some(HostStatus::Failed) {
                sup.ask("", |c| c.restart = true);
            }
            hosts.supervised.insert(name, sup);
        } else {
            sup.stop("its config changed");
            hosts.leaving.push((name, sup.thread));
        }
    }
    if s.stopping.load(Ordering::SeqCst) {
        return;
    }
    for p in plugins {
        if p.manifest.extension.is_none() || hosts.supervised.contains_key(&p.name) {
            continue;
        }
        let ctl = Arc::new(Monitor::new(&s.clock, Ctl::default()));
        // The new host waits for the old one to be gone.
        let (before, others) = std::mem::take(&mut hosts.leaving)
            .into_iter()
            .partition::<Vec<_>, _>(|(n, _)| *n == p.name);
        hosts.leaving = others;
        let (sh, c, cfg) = (s.clone(), ctl.clone(), p.clone());
        let thread = s.clock.spawn("daemon-ext", move || {
            for (_, j) in before {
                let _ = j.join();
            }
            supervise(&sh, &cfg, &c, limits);
        });
        match thread {
            Ok(thread) => {
                let config = p.clone();
                let sup = Supervised {
                    config,
                    ctl,
                    thread,
                };
                hosts.supervised.insert(p.name.clone(), sup);
            }
            Err(e) => s.event(Level::Error, format!("plugin {}: not started: {e}", p.name)),
        }
    }
}

fn status(s: &Shared, plugin: &str) -> Option<HostStatus> {
    lock(&s.host_states).get(plugin).map(|h| h.state)
}

/// Change what the state says of a host.
pub(super) fn set_state(s: &Shared, plugin: &str, f: impl FnOnce(&mut HostState)) {
    if let Some(h) = lock(&s.host_states).get_mut(plugin) {
        f(h);
    }
    s.kick();
}

/// Keep `p`'s host running until told to stop.
fn supervise(s: &Arc<Shared>, p: &PluginConfig, ctl: &Monitor<Ctl>, limits: HostLimits) {
    // Also when a panic ends the thread.
    struct Over<'a>(&'a Shared, &'a str);
    impl Drop for Over<'_> {
        fn drop(&mut self) {
            lock(&self.0.host_states).remove(self.1);
            stage::forget(self.0, self.1);
            self.0.kick();
        }
    }
    let first = HostState {
        plugin: p.name.clone(),
        state: HostStatus::Starting,
        pid: None,
        restarts: 0,
        last_error: None,
    };
    lock(&s.host_states).insert(p.name.clone(), first);
    let _over = Over(s, &p.name);
    if let Some(Extension::Python(_)) = &p.manifest.extension {
        let why = "`extension python=` is not supported yet";
        s.event(
            Level::Warn,
            format!("plugin {}: not started: {why}", p.name),
        );
        set_state(s, &p.name, |h| {
            h.state = HostStatus::Failed;
            h.last_error = Some(why.into());
        });
        ctl.wait_until(None, |c| c.stop.is_some().then_some(()));
        return;
    }
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    loop {
        let out = Arc::new(Monitor::new(&s.clock, Out::default()));
        // Before the request is taken as done: a command waits for either.
        set_state(s, &p.name, |h| h.state = HostStatus::Starting);
        {
            let mut c = ctl.lock();
            if c.stop.is_some() {
                return;
            }
            c.restart = false;
            c.out = Some(out.clone());
        }
        // Before the extension runs, which may configure one at once.
        stage::load(s, p);
        let why = run_once(s, p, ctl, out, limits);
        let asked = {
            let c = ctl.lock();
            c.stop.is_some() || c.restart
        };
        let now = s.clock.now();
        let (state, pause) = if asked {
            crashes.clear();
            if !s.stopping.load(Ordering::SeqCst) {
                s.event(
                    Level::Info,
                    format!("plugin {}: its host ended: {why}", p.name),
                );
            }
            (HostStatus::Starting, Some(Duration::ZERO))
        } else {
            crashes.push_back(now);
            while crashes
                .pop_front_if(|t| now.saturating_duration_since(*t) >= CRASH_WINDOW)
                .is_some()
            {}
            let n = crashes.len();
            let (state, pause, next) = if n >= CRASH_LIMIT {
                let next = format!(
                    "given up after {n} times in {} min; `ext.restart` or a config reload starts it again",
                    CRASH_WINDOW.as_secs() / 60
                );
                (HostStatus::Failed, None, next)
            } else {
                let pause = 1_u64 << (n - 1);
                let next = format!("started again in {pause} s");
                (
                    HostStatus::Restarting,
                    Some(Duration::from_secs(pause)),
                    next,
                )
            };
            s.event(
                Level::Error,
                format!("plugin {}: its host ended: {why}; {next}", p.name),
            );
            (state, pause)
        };
        set_state(s, &p.name, |h| {
            h.state = state;
            h.pid = None;
            if !asked {
                h.last_error = Some(why);
            }
        });
        if pause != Some(Duration::ZERO) {
            let until = pause.map(|d| now + d);
            let r = ctl.wait_until(until, |c| {
                (c.stop.is_some() || c.restart).then_some(c.restart)
            });
            if r == Some(true) {
                crashes.clear();
            }
        }
        set_state(s, &p.name, |h| h.restarts += 1);
    }
}

/// One run of the process, from its start until it is gone; returns why it
/// ended.
fn run_once(
    s: &Arc<Shared>,
    p: &PluginConfig,
    ctl: &Monitor<Ctl>,
    out: Arc<Monitor<Out>>,
    limits: HostLimits,
) -> String {
    let send_max = s.clock.is_virtual().then_some(limits.in_session);
    let (mut child, io) = match start(p, send_max) {
        Ok(v) => v,
        Err(e) => {
            ctl.lock().out = None;
            ctl.notify_all();
            return e;
        }
    };
    set_state(s, &p.name, |h| h.pid = Some(child.id()));
    let io = Arc::new(io);
    let end = run_bridge(s, io.clone(), limits, out, Some(p.name.clone()));
    // The shutdown waits for this, not for the process to be gone.
    ctl.lock().out = None;
    ctl.notify_all();
    let status = see_off(&mut child, &io, end.hung);
    let mut budget = LogBudget::new(s.clock.now());
    log_output(s, &p.name, budget.pass(s.clock.now(), io.output()));
    format!("{}; {status}", end.why)
}

/// A host's output in the event log.
pub(super) fn log_output(s: &Shared, plugin: &str, lines: Vec<String>) {
    for l in lines {
        s.event(Level::Info, format!("plugin {plugin} prints: {l}"));
    }
}

/// `ext.restart`, on the intake.
pub(in crate::core) fn restart(s: &Shared, p: &ExtRestartParams) -> Result<Value, ApiError> {
    // Held throughout: no command starts on the host meanwhile.
    let hosts = lock(&s.hosts);
    let sup = hosts.supervised.get(&p.plugin).ok_or_else(|| {
        ApiError::new(
            ErrorCode::Refused,
            format!(
                "ext.restart: the config has no plugin `{}` whose program the daemon runs",
                p.plugin
            ),
        )
    })?;
    if let Some(a) = hosts.attached.get(&p.plugin)
        && owns(s, a.client)
    {
        return Err(ApiError::state(
            s.quick_summary(),
            format!(
                "ext.restart: plugin {} is running a command; end it first (machine.abort, in a job job.cancel)",
                p.plugin
            ),
        ));
    }
    sup.ask("a restart was asked for", |c| c.restart = true);
    s.event(Level::Info, format!("plugin {}: restart", p.plugin));
    to_value(&Ack {})
}

/// At shutdown, once nothing runs: every host is told to go, and its bridge
/// has ended when this returns.
pub(super) fn stop_supervised(s: &Shared) {
    let ctls: Vec<_> = {
        let hosts = lock(&s.hosts);
        let v = hosts.supervised.values();
        v.map(|sup| {
            sup.stop("the daemon is shutting down");
            sup.ctl.clone()
        })
        .collect()
    };
    for c in ctls {
        let _ = c.wait_timeout(SHUTDOWN_JOIN_MAX, |c| c.out.is_none().then_some(()));
    }
}

/// The processes of [`stop_supervised`] are gone when this returns: after
/// the machine is closed, because a host may take its time to go.
pub(in crate::core) fn join_supervised(s: &Shared) {
    let threads: Vec<Joiner<()>> = {
        let mut hosts = lock(&s.hosts);
        let gone = std::mem::take(&mut hosts.supervised);
        let leaving = std::mem::take(&mut hosts.leaving);
        let leaving = leaving.into_iter().map(|(_, j)| j);
        leaving
            .chain(gone.into_values().map(|sup| sup.thread))
            .collect()
    };
    for j in threads {
        let _ = join_within(&s.clock, j, 2 * EXIT_GRACE + KILL_MAX);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::disallowed_methods)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn pair(send_max: Option<Duration>) -> (Arc<SocketIo>, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        (Arc::new(SocketIo::new(ours, send_max).unwrap()), theirs)
    }

    fn text(t: &str) -> HostMessage {
        HostMessage::Text(t.into())
    }

    fn frame(kind: FrameKind, body: &[u8]) -> Vec<u8> {
        let mut v = frame_header(kind, body.len()).unwrap().to_vec();
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn frames_arrive_whole_however_they_were_sent() {
        let (io, mut host) = pair(None);
        let mut bytes = frame(FrameKind::Text, "{\"é\"}".as_bytes());
        bytes.extend(frame(FrameKind::Binary, &[7; 40_000]));
        bytes.extend(frame(FrameKind::Text, b""));
        let writer = std::thread::spawn(move || {
            for c in bytes
                .chunks(4099)
                .flat_map(|c| [&c[..3.min(c.len())], &c[3.min(c.len())..]])
            {
                host.write_all(c).unwrap();
            }
            host
        });
        assert_eq!(io.recv(LONG).unwrap(), Some(text("{\"é\"}")));
        assert_eq!(
            io.recv(LONG).unwrap(),
            Some(HostMessage::Binary(vec![7; 40_000]))
        );
        assert_eq!(io.recv(LONG).unwrap(), Some(text("")));
        let host = writer.join().unwrap();
        assert_eq!(io.recv(Duration::from_millis(5)).unwrap(), None);
        // Half a header is kept over a wait that ends.
        (&host).write_all(&[0, 2]).unwrap();
        assert_eq!(io.recv(Duration::from_millis(5)).unwrap(), None);
        (&host).write_all(&[0, 0, 0, b'h', b'i']).unwrap();
        assert_eq!(io.recv(LONG).unwrap(), Some(text("hi")));
        drop(host);
        assert!(io.recv(LONG).is_err());
    }

    /// Refused by its header: nothing of the message has been sent yet.
    #[test]
    fn a_message_too_large_is_refused_before_it_is_read() {
        for header in [
            frame_header(FrameKind::Text, MAX_HOST_MESSAGE + 1).unwrap(),
            *b"{\"id\"",
        ] {
            let (io, mut host) = pair(None);
            host.write_all(&header).unwrap();
            let e = io.recv(LONG).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidData, "{e}");
        }
        let (io, mut host) = pair(None);
        host.write_all(&frame(FrameKind::Text, &[0xff])).unwrap();
        assert!(lost(&io.recv(LONG).unwrap_err()).contains("not UTF-8"));
    }

    /// The host does not read: the send is freed by `close`, or by its own
    /// limit; a receive meanwhile works.
    #[test]
    fn a_blocked_send_ends() {
        let big = text(&"x".repeat(8 << 20));
        let (io, mut host) = pair(None);
        let (i, b) = (io.clone(), big.clone());
        let sender = std::thread::spawn(move || i.send(&b));
        host.write_all(&frame(FrameKind::Text, b"still here"))
            .unwrap();
        assert_eq!(io.recv(LONG).unwrap(), Some(text("still here")));
        assert!(!sender.is_finished());
        let t0 = Instant::now();
        io.close();
        assert!(sender.join().unwrap().is_err());
        assert!(io.recv(LONG).is_err());
        assert!(t0.elapsed() < Duration::from_secs(5));
        let (io, _host) = pair(Some(Duration::from_millis(50)));
        let e = io.send(&big).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn a_log_budget_fills_again() {
        let t0 = Instant::now();
        let mut b = LogBudget::new(t0);
        let lines = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        let v = b.pass(t0, lines(150));
        assert_eq!((v.len(), v[100].starts_with("(too much")), (101, true));
        // Said once, until enough may be logged again.
        assert_eq!(b.pass(t0 + Duration::from_secs(19), lines(3)).len(), 0);
        assert_eq!(b.pass(t0 + Duration::from_secs(20), lines(3)), lines(3));
    }
}
