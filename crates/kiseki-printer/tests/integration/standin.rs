// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A stand-in extension host: a real thread that speaks the host protocol
//! (`kiseki_api::ext`) over an in-memory connection, as a host process does
//! over its socket, with its commands as Rust closures. It takes no part in
//! the virtual world: the daemon's bridge holds time still while it works.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use kiseki_api::ext::{
    ExtHelloResult, ExtInvokeParams, ExtInvokeResult, SessionCallParams, SessionCallResult,
    SessionMove, ToHost,
};
use kiseki_api::{Ack, ApiError, Call, ErrorCode, HomeParams, Response};
use kiseki_printer::{DaemonHandle, HostIo, HostLimits, HostMessage};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The daemon's end of the connection.
struct Duplex {
    to_host: Mutex<Option<Sender<String>>>,
    from_host: Mutex<Receiver<HostMessage>>,
}

fn gone() -> std::io::Error {
    std::io::Error::other("connection closed")
}

impl HostIo for Duplex {
    fn send(&self, m: &HostMessage) -> std::io::Result<()> {
        let HostMessage::Text(line) = m else {
            return Err(std::io::Error::other("a binary message"));
        };
        let g = self.to_host.lock().unwrap();
        let tx = g.as_ref().ok_or_else(gone)?;
        tx.send(line.clone()).map_err(|_| gone())
    }
    fn recv(&self, wait: Duration) -> std::io::Result<Option<HostMessage>> {
        if self.to_host.lock().unwrap().is_none() {
            return Err(gone());
        }
        match self.from_host.lock().unwrap().recv_timeout(wait) {
            Ok(t) => Ok(Some(t)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }
    fn close(&self) {
        self.to_host.lock().unwrap().take();
    }
}

/// What the host's commands do, given the command and its parameters.
pub type Script = Box<dyn FnMut(&mut Host, &ExtInvokeParams) -> Result<Vec<String>, String> + Send>;

/// The host's side, as a script sees it.
pub struct Host {
    tx: Option<Sender<HostMessage>>,
    rx: Receiver<String>,
    seen: u64,
    next: u64,
    invokes: VecDeque<(u64, ExtInvokeParams)>,
    responses: Vec<Response>,
    /// The last tick or the hello, daemon time.
    pub now: f64,
    /// What `ext.hello` answered.
    pub hello: Option<ExtHelloResult>,
    /// The session of the command that runs.
    pub session: u64,
    /// The sessions cancelled, with the reason.
    pub cancelled: Vec<(u64, String)>,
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

/// Start a host for `plugin` on its own thread and attach it.
pub fn start(h: &DaemonHandle, plugin: &str, limits: HostLimits, script: Script) -> Running {
    start_with(
        h,
        json!({"id": 0, "method": "ext.hello", "params": {"plugin": plugin, "version": "1.2"}})
            .to_string(),
        limits,
        script,
    )
}

/// [`start`] with its first message as given.
pub fn start_with(
    h: &DaemonHandle,
    first: String,
    limits: HostLimits,
    mut script: Script,
) -> Running {
    let (to_host, rx) = channel();
    let (tx, from_host) = channel();
    let thread = std::thread::spawn(move || {
        let mut h = Host {
            tx: Some(tx),
            rx,
            seen: 0,
            next: 1,
            invokes: VecDeque::new(),
            responses: Vec::new(),
            now: 0.0,
            hello: None,
            session: 0,
            cancelled: Vec::new(),
            leave: false,
        };
        h.send(first);
        let Some(r) = h.response(0) else { return };
        let Ok(r) = r else { return };
        let hello: ExtHelloResult = serde_json::from_value(r).unwrap();
        h.now = hello.now;
        h.hello = Some(hello);
        while h.tx.is_some() {
            let Some((id, p)) = h.invokes.pop_front() else {
                if !h.read(None) {
                    return;
                }
                continue;
            };
            h.session = p.session;
            let r = match script(&mut h, &p) {
                Ok(output) => {
                    json!({"id": id, "result": serde_json::to_value(ExtInvokeResult { output }).unwrap()})
                }
                Err(e) => json!({"id": id, "error": ApiError::new(ErrorCode::Refused, e)}),
            };
            h.send(r.to_string());
            if h.leave {
                h.tx = None;
            }
        }
    });
    h.attach_host(
        Arc::new(Duplex {
            to_host: Mutex::new(Some(to_host)),
            from_host: Mutex::new(from_host),
        }),
        limits,
    )
    .unwrap();
    Running(thread)
}

impl Host {
    fn send(&mut self, t: String) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(HostMessage::Text(t));
        }
    }

    /// Read one message, yielding first if none is there; `false`: the
    /// daemon has closed.
    fn read(&mut self, until: Option<f64>) -> bool {
        let t = match self.rx.try_recv() {
            Ok(t) => t,
            Err(_) => {
                let y =
                    json!({"method": "ext.yield", "params": {"seen": self.seen, "until": until}});
                self.send(y.to_string());
                match self.rx.recv() {
                    Ok(t) => t,
                    Err(_) => return false,
                }
            }
        };
        self.seen += 1;
        match ToHost::parse(&t) {
            Some(ToHost::Invoke(id, p)) => self.invokes.push_back((id, p)),
            Some(ToHost::Cancel(p)) => self.cancelled.push((p.session, p.reason)),
            Some(ToHost::Tick(p)) => self.now = p.now,
            None => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v.get("method").is_none() && v.get("topic").is_none() {
                    self.responses.push(serde_json::from_value(v).unwrap());
                }
            }
        }
        true
    }

    /// Yield without a timer until the next message; `false`: the daemon
    /// has closed.
    pub fn wait(&mut self) -> bool {
        self.read(None)
    }

    fn response(&mut self, id: u64) -> Option<Result<Value, ApiError>> {
        loop {
            if let Some(i) = self.responses.iter().position(|r| r.id == Some(id)) {
                return Some(self.responses.remove(i).into_result());
            }
            if !self.read(None) {
                return None;
            }
        }
    }

    /// Send a request without waiting; its id.
    pub fn ask(&mut self, call: &Call) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(json!({"id": id, "method": call.method(), "params": call.params()}).to_string());
        id
    }

    /// The answer to [`Self::ask`].
    pub fn answer(&mut self, id: u64) -> Result<Value, ApiError> {
        self.response(id)
            .unwrap_or_else(|| Err(ApiError::new(ErrorCode::Io, "the daemon closed")))
    }

    /// A request and its answer.
    pub fn call(&mut self, call: Call) -> Result<Value, ApiError> {
        let id = self.ask(&call);
        self.answer(id)
    }

    /// One operation in the command's session.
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
        let until = self.now_exact() + s;
        while self.now < until && !self.is_cancelled() && self.tx.is_some() {
            if !self.read(Some(until)) {
                return;
            }
        }
    }

    /// The daemon's time now (a tick asked for at once).
    pub fn now_exact(&mut self) -> f64 {
        let t = self.now;
        while self.now <= t {
            if !self.read(Some(t)) {
                break;
            }
        }
        self.now
    }

    /// Whether the command's session was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.iter().any(|c| c.0 == self.session)
    }

    /// `ext.log`.
    pub fn log(&mut self, message: &str) {
        self.send(
            json!({"method": "ext.log", "params": {"level": "info", "message": message}})
                .to_string(),
        );
    }

    /// Raw text to the daemon.
    pub fn raw(&mut self, t: &str) {
        self.send(t.to_string());
    }

    /// A binary message to the daemon.
    pub fn binary(&mut self, b: Vec<u8>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(HostMessage::Binary(b));
        }
    }

    /// Exit without a word.
    pub fn die(&mut self) -> Result<Vec<String>, String> {
        self.tx = None;
        Err("dead".into())
    }

    /// Never yield again, until the daemon closes the connection.
    pub fn hang(&mut self) -> Result<Vec<String>, String> {
        while self.rx.recv().is_ok() {}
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
