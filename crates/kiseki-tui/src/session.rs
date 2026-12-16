// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The reconnect loop (docs/proposals/tui-proposal.md section 10): open
//! the session connection; while it is up, the console runner drives the
//! app; when it is lost (or there is no daemon), the app stays up, says
//! so, and the connection is tried again every second. A line typed
//! while the session is down is answered "not connected: not sent" and
//! dropped; nothing typed then is sent later. The stop has its own line
//! in the input thread and does not depend on this one. Neither the
//! connect nor the hello wait blocks the main thread: keys, `q` and the
//! stop's notes keep working while a daemon does not accept or does not
//! say hello.

use crate::app::{App, AppFront};
use kiseki_api::ServerMessage;
use kiseki_cli::client::{
    Conn, EXIT_NO_DAEMON, EXIT_OK, EXIT_SIGNALLED, Fail, Res, TICK, Transport,
};
use kiseki_cli::console::{self, Front, Input, Kind};
use kiseki_time::Clock;
use ratatui::backend::Backend;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// How often a lost session connection is tried again.
pub const RETRY: Duration = Duration::from_secs(1);

/// How long a new connection may go without the daemon's hello.
pub const HELLO_WAIT: Duration = Duration::from_secs(10);

/// A connect that has not finished after this long is said (the attempt
/// goes on: a daemon that does not accept, stopped or wedged).
pub const CONNECT_SLOW: Duration = Duration::from_secs(10);

/// Opens the session's connection without blocking: `Ok(None)` while an
/// attempt still runs (asked again a tick later), else the connection or
/// why not. The real one connects on a helper thread
/// ([`crate::bg::Background`]).
pub type Connect<'a> = &'a mut dyn FnMut() -> Res<Option<Box<dyn Transport>>>;

/// Run the TUI until it is left: the exit code (0 left with `q`, `quit`
/// or Ctrl-D; 130 a signal, or the input thread gone). The main thread
/// never blocks on the daemon here: the connect and the hello are waited
/// for a tick at a time, the app taking keys and drawing the stop's notes
/// in between.
pub fn run<B: Backend + 'static>(app: Rc<RefCell<App<B>>>, connect: Connect<'_>) -> u8 {
    let clock = app.borrow().clock().clone();
    let mut front: Box<dyn Front> = Box::new(AppFront(app.clone()));
    loop {
        app.borrow_mut().connecting();
        app.borrow_mut().draw();
        match open(&app, &clock, connect) {
            Err(code) => return code,
            Ok(Ok(c)) => {
                app.borrow_mut().connected(&c.hello);
                let (f, r) = console::run_session(c, front, true);
                front = f;
                match r {
                    Ok(code) => return code,
                    Err(e) if e.code == EXIT_SIGNALLED => return EXIT_SIGNALLED,
                    Err(e) if e.code == EXIT_NO_DAEMON => app.borrow_mut().down(&e.msg),
                    // Anything else ends this session, not the TUI: the
                    // stop must stay on screen.
                    Err(e) => app.borrow_mut().down(&e.msg),
                }
            }
            Ok(Err(e)) => app.borrow_mut().down(&e.msg),
        }
        // Down: the app keeps drawing and taking keys until the next try.
        let next = clock.now() + RETRY;
        while clock.now() < next {
            if let Some(code) = idle(&app) {
                return code;
            }
            clock.sleep(TICK);
        }
    }
}

/// One turn of the app while no session runs: keys, the stop's notes, a
/// draw. `Some(code)`: leave.
fn idle<B: Backend>(app: &Rc<RefCell<App<B>>>) -> Option<u8> {
    let i = app.borrow_mut().poll_input();
    match i {
        Some(Input::Line(l)) => {
            let w = l.split_whitespace().next().unwrap_or("");
            if matches!(w, "quit" | "exit") {
                return Some(EXIT_OK);
            }
            if !w.is_empty() {
                app.borrow_mut()
                    .say(Kind::Error, None, &format!("not connected: not sent: {l}"));
            }
            None
        }
        Some(Input::Eof) => Some(EXIT_OK),
        Some(Input::Terminate) => Some(EXIT_SIGNALLED),
        // A panel's request while no session runs: never sent, then or
        // later (the app refuses it first; this is the backstop).
        Some(Input::Send { tag, .. }) => {
            app.borrow_mut()
                .answer(tag, Err("not connected: not sent".into()));
            None
        }
        Some(Input::Interrupt) | None => None,
    }
}

/// Open the session's connection: the connect polled, then the hello
/// waited for (up to [`HELLO_WAIT`]) a tick at a time, the app's turn
/// between ticks. `Err(code)`: the user left meanwhile.
fn open<B: Backend>(
    app: &Rc<RefCell<App<B>>>,
    clock: &Clock,
    connect: Connect<'_>,
) -> Result<Res<Conn>, u8> {
    let start = clock.now();
    let mut said = false;
    let mut t = loop {
        match connect() {
            Ok(Some(t)) => break t,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
        if !said && clock.elapsed(start) >= CONNECT_SLOW {
            said = true;
            app.borrow_mut()
                .down("the daemon does not accept the connection (still waiting for it)");
        }
        if let Some(code) = idle(app) {
            return Err(code);
        }
        clock.sleep(TICK);
    };
    let end = clock.now() + HELLO_WAIT;
    loop {
        match t.poll(TICK) {
            Ok(Some(h @ ServerMessage::Hello(_))) => {
                // `Conn::new` takes the hello from the front of the line
                // at once (and checks its API version).
                return Ok(Conn::new(Box::new(First { first: Some(h), t })));
            }
            Ok(Some(other)) => {
                return Ok(Err(Fail::no_daemon(format!(
                    "expected a hello, got {}",
                    other.to_line()
                ))));
            }
            Ok(None) if clock.now() >= end => {
                return Ok(Err(Fail::no_daemon(format!(
                    "no hello from the daemon within {} s",
                    HELLO_WAIT.as_secs()
                ))));
            }
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
        if let Some(code) = idle(app) {
            return Err(code);
        }
    }
}

/// A transport with one message put back in front.
struct First {
    first: Option<ServerMessage>,
    t: Box<dyn Transport>,
}

impl Transport for First {
    fn send(&mut self, call: &kiseki_api::Call) -> Res<u64> {
        self.t.send(call)
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>> {
        match self.first.take() {
            Some(m) => Ok(Some(m)),
            None => self.t.poll(wait),
        }
    }
    fn clock(&self) -> Clock {
        self.t.clock()
    }
}
