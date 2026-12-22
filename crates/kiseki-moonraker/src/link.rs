// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one connection to the daemon: a Unix socket, one JSON message per
//! line, requests multiplexed by their id.
//!
//! * One reader thread owns the connection: it connects, brings the
//!   subscriptions up, reads every message and either answers a waiting
//!   request or turns a notification into what the shim's clients see. It
//!   reconnects for as long as the shim runs.
//! * A request is answered either by waiting ([`Link::call`], what an HTTP
//!   request's own thread does) or by a callback
//!   ([`Link::call_async`], what a WebSocket client's thread does so that
//!   it is never held up: `gcode.run` is answered only when its motion has
//!   finished).
//! * While there is no connection every call is refused at once
//!   (`503`), the shim reports `klippy_state: "disconnected"` and sends
//!   `notify_klippy_disconnected`; `notify_klippy_ready` follows when the
//!   daemon is back.

use crate::jsonrpc::RpcError;
use crate::shim::Shim;
use kiseki_api::objects::{Mirror, ObjectsGetResult, ObjectsListResult, ObjectsSubscribeParams};
use kiseki_api::{
    ApiError, Call, ErrorCode, Hello, Notification, ServerMessage, Topic, TopicsParams,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long a waiting call gives the daemon before it gives up. A queued
/// method is answered when it has finished, and a homing or a bed mesh
/// takes minutes.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(600);
/// How long between attempts to connect.
pub const RECONNECT_WAIT: Duration = Duration::from_secs(1);
/// How long one write to the daemon may block before the connection
/// counts as gone. The lines are short and the daemon reads
/// continuously, so this only bites when it has stopped reading.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the reader looks at the shim's stop flag while idle.
const READ_POLL: Duration = Duration::from_millis(200);

/// What the shim knows about the daemon now.
#[derive(Debug, Clone, Default)]
pub struct DaemonState {
    /// A connection is up and its subscriptions are in place.
    pub ready: bool,
    /// The daemon's hello.
    pub hello: Option<Hello>,
}

impl DaemonState {
    /// The `klippy_state` a front end sees.
    pub fn klippy_state(&self, view: &crate::view::Objects) -> String {
        if !self.ready {
            return "disconnected".into();
        }
        view.get("webhooks")
            .and_then(|w| w.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("startup")
            .to_string()
    }
}

/// A call waiting for its answer.
#[derive(Default)]
struct Slot {
    answer: Mutex<Option<Result<Value, RpcError>>>,
    woken: Condvar,
}

enum Pending {
    Waiting(Arc<Slot>),
    Callback(Box<dyn FnOnce(Result<Value, RpcError>) + Send>),
}

/// The connection to the daemon.
pub struct Link {
    /// The socket to connect to.
    pub socket: PathBuf,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
    /// The write half, while a connection is up and ready.
    writer: Mutex<Option<UnixStream>>,
    state: Mutex<DaemonState>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("socket", &self.socket)
            .finish()
    }
}

/// The error a call gets while the daemon is away.
fn away() -> RpcError {
    RpcError::unavailable("the Kiseki daemon is not connected")
}

/// A daemon error as a JSON-RPC one (the codes a front end branches on).
pub fn from_api(e: &ApiError) -> RpcError {
    let code = match e.code {
        ErrorCode::NotFound | ErrorCode::Unavailable => 404,
        ErrorCode::Timeout => 504,
        ErrorCode::Unauthorized => 401,
        ErrorCode::TooLarge => 413,
        ErrorCode::Busy => 503,
        ErrorCode::Io | ErrorCode::Fault => 500,
        ErrorCode::Conflict => 409,
        ErrorCode::State | ErrorCode::Refused | ErrorCode::Cancelled => 400,
        ErrorCode::BadRequest | ErrorCode::UnknownMethod => 400,
        ErrorCode::Forbidden => 403,
    };
    RpcError::new(code, e.message.clone())
}

impl Link {
    /// A link that is not connected yet.
    pub fn new(socket: &Path) -> Link {
        Link {
            socket: socket.to_path_buf(),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            writer: Mutex::new(None),
            state: Mutex::new(DaemonState::default()),
        }
    }

    fn lock_pending(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the shim knows about the daemon.
    pub fn state(&self) -> DaemonState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Is a connection up and ready?
    pub fn ready(&self) -> bool {
        self.state().ready
    }

    /// A connection is up and subscribed: requests may go out.
    pub fn set_connection(&self, hello: Hello, writer: UnixStream) {
        *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.ready = true;
        s.hello = Some(hello);
    }

    /// The connection is gone.
    pub fn clear_connection(&self) {
        *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.ready = false;
    }

    /// Write one request; the id it was sent with. A write that fails
    /// (a timeout among them: [`WRITE_TIMEOUT`]) takes the connection
    /// down, so the next call is refused at once instead of waiting
    /// behind it and the reader thread reconnects.
    fn send(&self, call: &Call, id: u64) -> Result<(), RpcError> {
        let mut g = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let w = g.as_mut().ok_or_else(away)?;
        let mut line = serde_json::to_string(&call.request(id))
            .map_err(|e| RpcError::internal(format!("the request could not be built: {e}")))?;
        line.push('\n');
        match w.write_all(line.as_bytes()) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Shutting the socket down ends the reader's blocking
                // read too, so the connection is taken down once.
                if let Some(w) = g.as_ref() {
                    let _ = w.shutdown(std::net::Shutdown::Both);
                }
                *g = None;
                Err(RpcError::unavailable(format!(
                    "writing to the daemon failed: {e}"
                )))
            }
        }
    }

    /// Call the daemon and wait for the answer (at most [`CALL_TIMEOUT`]).
    pub fn call(&self, call: Call) -> Result<Value, RpcError> {
        let slot = Arc::new(Slot::default());
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.lock_pending()
            .insert(id, Pending::Waiting(slot.clone()));
        if let Err(e) = self.send(&call, id) {
            self.lock_pending().remove(&id);
            return Err(e);
        }
        let mut answer = slot.answer.lock().unwrap_or_else(|e| e.into_inner());
        let mut left = CALL_TIMEOUT;
        while answer.is_none() {
            let step = left.min(READ_POLL);
            let (next, timed_out) = slot
                .woken
                .wait_timeout(answer, step)
                .unwrap_or_else(|e| e.into_inner());
            answer = next;
            if answer.is_some() {
                break;
            }
            if timed_out.timed_out() {
                left = left.saturating_sub(step);
                if left.is_zero() {
                    self.lock_pending().remove(&id);
                    return Err(RpcError::unavailable(format!(
                        "{} was not answered within {} s",
                        call.method(),
                        CALL_TIMEOUT.as_secs()
                    )));
                }
            }
        }
        answer.take().unwrap_or_else(|| Err(away()))
    }

    /// Call the daemon and hand the answer to `done` when it comes, from
    /// the reader thread. The caller is not held up.
    pub fn call_async(
        &self,
        call: Call,
        done: impl FnOnce(Result<Value, RpcError>) + Send + 'static,
    ) {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.lock_pending()
            .insert(id, Pending::Callback(Box::new(done)));
        if let Err(e) = self.send(&call, id) {
            let taken = self.lock_pending().remove(&id);
            if let Some(Pending::Callback(f)) = taken {
                f(Err(e));
            }
        }
    }

    /// Answer a request (the reader thread).
    fn answer(&self, id: u64, result: Result<Value, RpcError>) {
        let taken = self.lock_pending().remove(&id);
        match taken {
            Some(Pending::Waiting(slot)) => {
                let mut g = slot.answer.lock().unwrap_or_else(|e| e.into_inner());
                *g = Some(result);
                slot.woken.notify_all();
            }
            Some(Pending::Callback(f)) => f(result),
            None => {}
        }
    }

    /// Fail everything still waiting: the connection is gone.
    fn fail_all(&self, e: &RpcError) {
        let taken: Vec<(u64, Pending)> = self.lock_pending().drain().collect();
        for (_, p) in taken {
            match p {
                Pending::Waiting(slot) => {
                    let mut g = slot.answer.lock().unwrap_or_else(|e| e.into_inner());
                    *g = Some(Err(e.clone()));
                    slot.woken.notify_all();
                }
                Pending::Callback(f) => f(Err(e.clone())),
            }
        }
    }
}

/// Connect, bring the subscriptions up, read until the connection ends,
/// and start again: the shim's one daemon thread.
pub fn run(shim: Arc<Shim>) {
    while !shim.stopping() {
        match connect(&shim) {
            Ok(()) => {}
            Err(e) => {
                shim.note_link_problem(&e);
                shim.sleep(RECONNECT_WAIT);
            }
        }
    }
}

/// One connection, from the hello to the end.
fn connect(shim: &Arc<Shim>) -> Result<(), String> {
    let link = &shim.link;
    let stream =
        UnixStream::connect(&link.socket).map_err(|e| format!("{}: {e}", link.socket.display()))?;
    stream
        .set_read_timeout(Some(READ_POLL))
        .map_err(|e| e.to_string())?;
    // A daemon that stops reading must not hold the writer's mutex, and
    // with it every later call (the emergency stop among them): a write
    // that blocks this long is the connection being gone.
    stream
        .set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut boot = Boot {
        reader: &mut reader,
        writer: &writer,
        next: 10_000_000,
        shim,
    };
    let hello = boot.hello()?;
    if hello.api != kiseki_api::API_VERSION {
        return Err(format!(
            "the daemon speaks API version {}, this shim {}",
            hello.api,
            kiseki_api::API_VERSION
        ));
    }
    // The console and event topics replay what is kept; only what
    // happened after this moment is news for a front end.
    let now = boot
        .call(Call::StateGet)?
        .get("t_s")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    boot.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event, Topic::Console],
    }))?;
    let list: ObjectsListResult = boot.typed(Call::ObjectsList)?;
    let mut mirror = Mirror::new(&list);
    let snapshot: ObjectsGetResult =
        boot.typed(Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select: [("*".to_string(), None)].into_iter().collect(),
            min_interval_s: None,
        }))?;
    mirror.snapshot(snapshot);
    shim.daemon_up(
        hello,
        mirror,
        now,
        writer.try_clone().map_err(|e| e.to_string())?,
    );
    let outcome = read_loop(shim, &mut reader);
    shim.daemon_down();
    link.fail_all(&away());
    outcome
}

/// The bootstrap exchange: requests answered before any client's are
/// accepted, so there is nothing else to route yet.
struct Boot<'a> {
    reader: &'a mut BufReader<UnixStream>,
    writer: &'a UnixStream,
    next: u64,
    shim: &'a Arc<Shim>,
}

impl Boot<'_> {
    /// The daemon's first message.
    fn hello(&mut self) -> Result<Hello, String> {
        for _ in 0..50 {
            match read_message(self.reader) {
                Ok(Some(ServerMessage::Hello(h))) => return Ok(h),
                Ok(Some(_)) => return Err("the daemon spoke before its hello".into()),
                Ok(None) => {
                    if self.shim.stopping() {
                        return Err("stopping".into());
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err("no hello from the daemon within 10 s".into())
    }

    fn call(&mut self, call: Call) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        let mut line = serde_json::to_string(&call.request(id)).map_err(|e| e.to_string())?;
        line.push('\n');
        let mut w = self.writer;
        w.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        loop {
            match read_message(self.reader)? {
                Some(ServerMessage::Response(r)) if r.id == Some(id) => {
                    return r
                        .into_result()
                        .map_err(|e| format!("{}: {e}", call.method()));
                }
                Some(_) | None => {
                    if self.shim.stopping() {
                        return Err("stopping".into());
                    }
                }
            }
        }
    }

    fn typed<T: serde::de::DeserializeOwned>(&mut self, call: Call) -> Result<T, String> {
        let name = call.method();
        let v = self.call(call)?;
        serde_json::from_value(v).map_err(|e| format!("{name}: {e}"))
    }
}

/// Read messages until the connection ends.
fn read_loop(shim: &Arc<Shim>, reader: &mut BufReader<UnixStream>) -> Result<(), String> {
    loop {
        if shim.stopping() {
            return Ok(());
        }
        match read_message(reader)? {
            None => {}
            Some(ServerMessage::Hello(_)) => {}
            Some(ServerMessage::Response(r)) => {
                let id = r.id;
                let result = r.into_result().map_err(|e| from_api(&e));
                if let Some(id) = id {
                    shim.link.answer(id, result);
                }
            }
            Some(ServerMessage::Notification(n)) => notification(shim, n),
        }
    }
}

/// One line from the daemon (`None`: nothing within the read timeout).
fn read_message(reader: &mut BufReader<UnixStream>) -> Result<Option<ServerMessage>, String> {
    let mut line = Vec::new();
    match reader.read_until(b'\n', &mut line) {
        Ok(0) => Err("the daemon closed the connection".into()),
        Ok(_) if line.ends_with(b"\n") => match serde_json::from_slice(&line) {
            Ok(m) => Ok(Some(m)),
            // A message this version of the shim does not understand is
            // not a reason to drop the connection.
            Err(_) => Ok(None),
        },
        // A partial line: the rest comes with the next read.
        Ok(_) => Ok(None),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.to_string()),
    }
}

/// What a notification from the daemon means to the shim's clients.
fn notification(shim: &Arc<Shim>, n: Notification) {
    match n {
        Notification::Objects(delta) => shim.objects_delta(&delta),
        Notification::Console(entry) => shim.console_entry(&entry),
        Notification::Event(event) => shim.event(&event),
        // The job object carries the same figures.
        Notification::Job(_) => {}
    }
}

/// The lowest and highest temperature seen per sensor, updated with a
/// look's temperatures.
pub fn track_extremes(extremes: &mut BTreeMap<String, (f64, f64)>, temperatures: &[(String, f64)]) {
    for (name, t) in temperatures {
        let e = extremes.entry(name.clone()).or_insert((*t, *t));
        e.0 = e.0.min(*t);
        e.1 = e.1.max(*t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_a_connection_is_refused_at_once() {
        let link = Link::new(Path::new("/nonexistent/kiseki.sock"));
        let e = link.call(Call::StateGet).unwrap_err();
        assert_eq!(e.code, 503, "{e}");
        assert!(!link.ready());
        let answered = Arc::new(Mutex::new(None));
        let a = answered.clone();
        link.call_async(Call::StateGet, move |r| {
            *a.lock().unwrap() = Some(r);
        });
        let got = answered.lock().unwrap().take().expect("answered at once");
        assert_eq!(got.unwrap_err().code, 503);
    }

    #[test]
    fn daemon_errors_keep_their_meaning() {
        let cases = [
            (ErrorCode::NotFound, 404),
            (ErrorCode::Unavailable, 404),
            (ErrorCode::Timeout, 504),
            (ErrorCode::Unauthorized, 401),
            (ErrorCode::TooLarge, 413),
            (ErrorCode::Busy, 503),
            (ErrorCode::Io, 500),
            (ErrorCode::Fault, 500),
            (ErrorCode::State, 400),
            (ErrorCode::Refused, 400),
        ];
        for (code, http) in cases {
            let e = from_api(&ApiError::new(code, "why"));
            assert_eq!(e.code, http, "{code:?}");
            assert_eq!(e.message, "why");
        }
    }

    #[test]
    fn extremes_follow_every_reading() {
        let mut e = BTreeMap::new();
        track_extremes(&mut e, &[("extruder".into(), 20.0)]);
        track_extremes(&mut e, &[("extruder".into(), 205.0)]);
        track_extremes(&mut e, &[("extruder".into(), 100.0)]);
        assert_eq!(e["extruder"], (20.0, 205.0));
    }

    #[test]
    fn the_klippy_state_is_disconnected_until_the_subscriptions_are_up() {
        let mut view = crate::view::Objects::new();
        view.insert(
            "webhooks".into(),
            serde_json::json!({"state": "ready", "state_message": ""}),
        );
        let mut s = DaemonState::default();
        assert_eq!(s.klippy_state(&view), "disconnected");
        s.ready = true;
        assert_eq!(s.klippy_state(&view), "ready");
        assert_eq!(s.klippy_state(&crate::view::Objects::new()), "startup");
    }
}
