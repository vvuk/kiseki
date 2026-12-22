// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A stand-in extension host: a real thread that speaks the host protocol
//! through the client crate (`kiseki-ext`), as a host process does, with its
//! commands as Rust closures and ways to break the rules. It takes no part
//! in the virtual world: the daemon's bridge holds time still while it
//! works.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use kiseki_api::ext::{
    ExtHelloResult, ExtInvokeParams, FrameKind, SessionCallParams, SessionCallResult, SessionMove,
    frame_header,
};
use kiseki_api::{Ack, ApiError, Call, ErrorCode, HomeParams, Level};
use kiseki_ext::{Error, Pending, Printer};
use kiseki_printer::{DaemonHandle, HostLimits, SocketIo};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

/// What the host's commands do, given the command and its parameters.
pub type Script = Box<dyn FnMut(&mut Host, &ExtInvokeParams) -> Result<Vec<String>, String> + Send>;

/// The host's side, as a script sees it.
pub struct Host {
    p: Printer,
    /// The same connection, for what the client crate does not send.
    raw: UnixStream,
    dead: bool,
    /// The last tick or the hello, daemon time.
    pub now: f64,
    /// What `ext.hello` answered.
    pub hello: Option<ExtHelloResult>,
    /// The session of the command that runs.
    pub session: u64,
    /// Exit right behind the answer to this command.
    pub leave: bool,
}

/// A host's thread. [`Running::check`] once the daemon has shut down: a
/// failed assertion in a script otherwise only looks like a dead host.
#[must_use]
pub struct Running(std::thread::JoinHandle<()>);

impl Running {
    /// Wait for the thread to end; a panic of its script is the caller's.
    pub fn check(self) {
        if let Err(p) = self.0.join() {
            std::panic::resume_unwind(p);
        }
    }
}

fn attach(h: &DaemonHandle, limits: HostLimits) -> UnixStream {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let io = SocketIo::new(ours, Some(Duration::from_secs(5))).unwrap();
    h.attach_host(Arc::new(io), limits).unwrap();
    theirs
}

/// Start a host for `plugin` on its own thread and attach it.
pub fn start(h: &DaemonHandle, plugin: &str, limits: HostLimits, mut script: Script) -> Running {
    let stream = attach(h, limits);
    let plugin = plugin.to_string();
    Running(std::thread::spawn(move || {
        let raw = stream.try_clone().unwrap();
        // Refused: the daemon has closed.
        let Ok(p) = Printer::over(stream, &plugin, "1.2") else {
            return;
        };
        let hello = ExtHelloResult {
            now: p.last_now(),
            lockstep: p.lockstep(),
            options: p.options().clone(),
        };
        let mut h = Host {
            raw,
            dead: false,
            now: hello.now,
            hello: Some(hello),
            session: 0,
            leave: false,
            p,
        };
        while !h.dead {
            let Some(c) = h.p.next_command() else { return };
            h.session = c.session;
            let p = ExtInvokeParams {
                command: c.name.clone(),
                params: c.params.clone(),
                session: c.session,
            };
            let r = script(&mut h, &p).map_err(Error::Other);
            if !h.dead {
                h.p.finish(&c, r).unwrap();
            }
            h.dead |= h.leave;
        }
    }))
}

/// A host whose first and only message is `first`.
pub fn start_with(h: &DaemonHandle, first: &str, limits: HostLimits) -> Running {
    let mut stream = attach(h, limits);
    let first = first.to_string();
    Running(std::thread::spawn(move || {
        frame(&stream, FrameKind::Text, first.as_bytes());
        let _ = stream.read(&mut [0; 1]);
    }))
}

fn frame(mut s: &UnixStream, kind: FrameKind, bytes: &[u8]) {
    let header = frame_header(kind, bytes.len()).unwrap();
    // The daemon may close in the middle of it.
    let _ = s.write_all(&header).and_then(|()| s.write_all(bytes));
}

fn api(e: Error) -> ApiError {
    match e {
        Error::Api(e) => e,
        Error::Cancelled(why) => ApiError::new(ErrorCode::Cancelled, why),
        e => ApiError::new(ErrorCode::Io, e.to_string()),
    }
}

impl Host {
    /// Yield without a timer until the next message; `false`: the daemon
    /// has closed.
    pub fn wait(&mut self) -> bool {
        self.p.wait(None)
    }

    /// Send a request without waiting; its id.
    pub fn ask(&mut self, call: &Call) -> u64 {
        // The daemon may have gone: the answer says so.
        self.p.send(call).map_or(0, |p| p.0)
    }

    /// The answer to [`Self::ask`].
    pub fn answer(&mut self, id: u64) -> Result<Value, ApiError> {
        self.p.answer(Pending(id)).map_err(api)
    }

    /// A request and its answer.
    pub fn call(&mut self, call: Call) -> Result<Value, ApiError> {
        self.p.call(&call).map_err(api)
    }

    /// One operation in the command's session, sent also when the session
    /// has ended (the client crate would not).
    pub fn op(&mut self, p: SessionCallParams) -> Result<Vec<String>, ApiError> {
        let v = self.call(Call::SessionCall(SessionCallParams {
            session: self.session,
            ..p
        }))?;
        let r: SessionCallResult = serde_json::from_value(v).unwrap();
        Ok(r.output)
    }

    /// `session.call {gcode}`.
    pub fn gcode(&mut self, l: &str) -> Result<Vec<String>, ApiError> {
        self.op(gcode(l))
    }

    /// `session.call {move}` in X.
    pub fn x(&mut self, x: f64, feed: f64) -> Result<(), ApiError> {
        self.op(move_x(x, feed)).map(|_| ())
    }

    /// `session.call {idle}`.
    pub fn idle(&mut self) -> Result<(), ApiError> {
        self.op(idle()).map(|_| ())
    }

    /// Sleep on the daemon's clock; ends early when the session is cancelled.
    pub fn sleep(&mut self, s: f64) {
        let _ = self.p.sleep(Duration::from_secs_f64(s));
        self.now = self.p.last_now();
    }

    /// The daemon's time now (a tick asked for at once).
    pub fn now_exact(&mut self) -> f64 {
        let _ = self.p.now();
        self.now = self.p.last_now();
        self.now
    }

    /// Why the command's session was cancelled, if it was.
    pub fn cancelled(&self) -> Option<String> {
        self.p.cancelled().map(String::from)
    }

    /// Whether the command's session was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled().is_some()
    }

    /// `ext.log`.
    pub fn log(&mut self, message: &str) {
        let _ = self.p.log(Level::Info, message);
    }

    /// Raw text to the daemon.
    pub fn raw(&mut self, t: &str) {
        frame(&self.raw, FrameKind::Text, t.as_bytes());
    }

    /// A binary message to the daemon.
    pub fn binary(&mut self, b: Vec<u8>) {
        frame(&self.raw, FrameKind::Binary, &b);
    }

    /// Exit without a word.
    pub fn die(&mut self) -> Result<Vec<String>, String> {
        let _ = self.raw.shutdown(std::net::Shutdown::Both);
        self.dead = true;
        Err("dead".into())
    }

    /// Never yield again, until the daemon closes the connection.
    pub fn hang(&mut self) -> Result<Vec<String>, String> {
        while !self.p.is_closed() {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.die()
    }
}

/// `session.call {gcode}` (the session is filled in by the caller).
pub fn gcode(l: &str) -> SessionCallParams {
    SessionCallParams {
        gcode: Some(l.into()),
        ..Default::default()
    }
}

/// `session.call {move}` in X.
pub fn move_x(x: f64, feed: f64) -> SessionCallParams {
    SessionCallParams {
        move_to: Some(SessionMove {
            x: Some(x),
            feed,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// `session.call {idle}`.
pub fn idle() -> SessionCallParams {
    SessionCallParams {
        idle: Some(Ack {}),
        ..Default::default()
    }
}

/// `session.call {home}`.
pub fn home(axes: &[&str]) -> SessionCallParams {
    SessionCallParams {
        home: Some(HomeParams {
            axes: axes.iter().map(|a| (*a).to_string()).collect(),
        }),
        ..Default::default()
    }
}
