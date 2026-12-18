// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The session (proposal sections 3.1 and 3.2): one connection to the
//! daemon through `kiseki_cli` (`Conn`, the transports, the object
//! mirror), on a thread of its own. It follows every object with
//! `objects.subscribe` (every 0.25 s at most, every 1 s while the
//! backlight is dimmed) and hands the state, as a state document built
//! from the mirror, to the screens. It sends the screens' requests.
//!
//! A lost connection is tried again after 0.5 s, then after twice as
//! long each time up to 8 s; the screens say `Disconnected` meanwhile,
//! and the machine is taken as busy (the backlight does not go off)
//! until a state from the daemon says otherwise.
//! A request made while there is no connection is refused at once and
//! never sent later. The emergency stop does not go through here: it
//! has its own connection on the touch thread.
#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kiseki_api::objects::{Mirror, ObjectsGetResult, ObjectsListResult, ObjectsSubscribeParams};
use kiseki_api::{Call, Notification, StateDoc, Summary};
use kiseki_cli::client::{self, Conn, Fail, Res, SocketTransport, TICK, Transport};
use kiseki_time::{Clock, Monitor};
use kiseki_tui::bg::Background;

use crate::msg::{Link, Request, SessionUi, UiMsg};
use crate::platform::Inbox;
use crate::touch::Touches;

/// The first wait before trying again.
pub const RETRY_FIRST: Duration = Duration::from_millis(500);
/// The longest wait before trying again.
pub const RETRY_MAX: Duration = Duration::from_secs(8);
/// The objects' pace while the screen is lit.
pub const INTERVAL: f64 = 0.25;
/// The objects' pace while it is dimmed or off.
pub const INTERVAL_DIMMED: f64 = 1.0;

/// Opens a connection without blocking: `Ok(None)` while an attempt
/// still runs (asked again a tick later), else the connection or why
/// not.
pub type Connect = Box<dyn FnMut() -> Res<Option<Box<dyn Transport>>> + Send>;

/// The session's connector to the socket at `path` (the connect runs on
/// a helper thread: a daemon that does not accept never blocks the
/// session's thread for good).
pub fn socket_connect(clock: &Clock, path: PathBuf) -> Connect {
    let mut bg = Background::new(clock, "ks-gui-connect", move || {
        SocketTransport::connect(&path)
    });
    Box::new(move || Ok(bg.poll()?.map(|t| Box::new(t) as Box<dyn Transport>)))
}

#[derive(Debug, Default)]
struct Queue {
    asked: VecDeque<Request>,
    quit: bool,
}

/// The screens' requests for the session.
#[derive(Debug)]
pub struct Requests(Monitor<Queue>);

impl Requests {
    /// An empty queue.
    pub fn new(clock: &Clock) -> Arc<Requests> {
        Arc::new(Requests(Monitor::new(clock, Queue::default())))
    }

    /// Ask for `r` (sent at the session's next turn, or refused when
    /// there is no connection).
    pub fn ask(&self, r: Request) {
        self.0.lock().asked.push_back(r);
        self.0.notify_all();
    }

    /// End the session's thread.
    pub fn quit(&self) {
        self.0.lock().quit = true;
        self.0.notify_all();
    }

    fn take(&self) -> (Vec<Request>, bool) {
        let mut q = self.0.lock();
        (q.asked.drain(..).collect(), q.quit)
    }

    /// Wait up to `d` for a request or the end; `true`: ended.
    fn wait(&self, d: Duration) -> bool {
        self.0
            .wait_timeout(d, |q| (q.quit || !q.asked.is_empty()).then_some(()))
            .is_some()
            && self.0.lock().quit
    }
}

/// Where the session reports.
pub struct Session {
    clock: Clock,
    connect: Connect,
    ui: Arc<Inbox>,
    touches: Option<Arc<Touches>>,
    requests: Arc<Requests>,
    dimmed: Arc<AtomicBool>,
    /// The daemon has answered once since start-up.
    ever: bool,
    busy: Option<bool>,
}

/// How a session ended.
enum End {
    /// [`Requests::quit`].
    Quit,
    /// The connection failed; `up`: it had come up first.
    Lost { why: String, up: bool },
}

impl Session {
    /// A session that connects with `connect` and reports to `ui` (and
    /// to `touches`, whether the machine is busy: [`is_busy`]). `dimmed`
    /// is the touch thread's: set while the backlight is dimmed or off.
    pub fn new(
        clock: &Clock,
        connect: Connect,
        ui: Arc<Inbox>,
        touches: Option<Arc<Touches>>,
        requests: Arc<Requests>,
        dimmed: Arc<AtomicBool>,
    ) -> Session {
        Session {
            clock: clock.clone(),
            connect,
            ui,
            touches,
            requests,
            dimmed,
            ever: false,
            busy: None,
        }
    }

    fn post(&self, s: SessionUi) {
        self.ui.post(UiMsg::Session(s));
    }

    fn refuse(&self, r: Request, why: &str) {
        self.post(SessionUi::Refused {
            what: r.label().into(),
            why: why.into(),
        });
    }

    fn busy(&mut self, b: bool) {
        if self.busy != Some(b) {
            self.busy = Some(b);
            if let Some(t) = &self.touches {
                t.busy(b);
            }
        }
    }

    /// Requests made while there is no connection: refused, never sent.
    /// `true`: ended.
    fn refuse_waiting(&self) -> bool {
        let (asked, quit) = self.requests.take();
        for r in asked {
            self.refuse(r, "no connection to ks-printer: not sent");
        }
        quit
    }

    /// Run until [`Requests::quit`].
    pub fn run(mut self) {
        let mut wait = RETRY_FIRST;
        self.post(SessionUi::Link(Link::Waiting { why: None }));
        loop {
            match self.once() {
                End::Quit => return,
                End::Lost { why, up } => {
                    // A lost session is no sign of an idle machine (the
                    // daemon may print on with its socket stuck): taken
                    // as busy until a state says otherwise, so the
                    // backlight never goes off meanwhile. Before the
                    // first connection nothing is known: left as it is.
                    if self.ever {
                        self.busy(true);
                    }
                    if up {
                        wait = RETRY_FIRST;
                    }
                    self.post(SessionUi::Link(if self.ever {
                        Link::Lost { why }
                    } else {
                        Link::Waiting { why: Some(why) }
                    }));
                }
            }
            let end = self.clock.now() + wait;
            while self.clock.now() < end {
                if self.refuse_waiting() {
                    return;
                }
                let left = end.saturating_duration_since(self.clock.now());
                if self.requests.wait(left) {
                    return;
                }
            }
            if self.refuse_waiting() {
                return;
            }
            wait = (wait * 2).min(RETRY_MAX);
        }
    }

    /// One connection, from the connect to its loss.
    fn once(&mut self) -> End {
        let t = loop {
            match (self.connect)() {
                Ok(Some(t)) => break t,
                Ok(None) => {}
                Err(e) => return lost(e, false),
            }
            if self.refuse_waiting() {
                return End::Quit;
            }
            if self.requests.wait(TICK) && self.requests.0.lock().quit {
                return End::Quit;
            }
        };
        // The hello (up to 10 s): this thread only.
        let mut c = match Conn::new(t) {
            Ok(c) => c,
            Err(e) => return lost(e, false),
        };
        match self.follow(&mut c) {
            Ok(()) => End::Quit,
            Err(e) => lost(e, true),
        }
    }

    fn interval(&self) -> f64 {
        if self.dimmed.load(Ordering::SeqCst) {
            INTERVAL_DIMMED
        } else {
            INTERVAL
        }
    }

    fn subscribe(&self, c: &mut Conn, m: &mut Mirror, interval: f64) -> Res {
        let r: ObjectsGetResult = c.call(
            &Call::ObjectsSubscribe(ObjectsSubscribeParams {
                select: client::every_object(),
                min_interval_s: Some(interval),
            }),
            |n| {
                if let Notification::Objects(d) = n {
                    m.apply(&d);
                }
            },
        )?;
        m.snapshot(r);
        Ok(())
    }

    /// Follow the objects and send the requests until the connection
    /// fails (`Err`) or the session is ended (`Ok`).
    fn follow(&mut self, c: &mut Conn) -> Res {
        let state: StateDoc = c.call(&Call::StateGet, |_| {})?;
        let t_at: (f64, Instant) = (state.t_s, self.clock.now());
        let list: ObjectsListResult = c.call(&Call::ObjectsList, |_| {})?;
        let mut m = Mirror::new(&list);
        let mut interval = self.interval();
        self.subscribe(c, &mut m, interval)?;
        self.ever = true;
        self.post(SessionUi::Link(Link::Up {
            printer: c.hello.printer.clone(),
        }));
        let mut said_bad: Option<String> = None;
        let mut show = |me: &mut Session, m: &Mirror| match m.model() {
            Ok(model) => {
                said_bad = None;
                let now_s = t_at.0 + me.clock.elapsed(t_at.1).as_secs_f64();
                let doc = model.state_doc(now_s);
                me.busy(is_busy(&doc));
                me.post(SessionUi::State(Box::new(doc)));
            }
            Err(e) => {
                // Said once; the screens keep the last good state.
                if said_bad.as_ref() != Some(&e) {
                    me.post(SessionUi::Refused {
                        what: "The state".into(),
                        why: e.clone(),
                    });
                    said_bad = Some(e);
                }
            }
        };
        show(self, &m);
        let mut pending: HashMap<u64, Request> = HashMap::new();
        loop {
            let (asked, quit) = self.requests.take();
            if quit {
                return Ok(());
            }
            for r in asked {
                match c.send(&r.call()) {
                    Ok(id) => {
                        pending.insert(id, r);
                    }
                    Err(e) => {
                        self.refuse(r, &e.msg);
                        return Err(e);
                    }
                }
            }
            let want = self.interval();
            if want != interval {
                interval = want;
                self.subscribe(c, &mut m, interval)?;
                show(self, &m);
            }
            let mut changed = false;
            let mut notes = Vec::new();
            if let Some(r) = c.pump(&mut |n| notes.push(n))?
                && let Some(id) = r.id
                && let Some(req) = pending.remove(&id)
                && let Err(e) = r.into_result()
            {
                self.refuse(req, &e.to_string());
            }
            for n in notes {
                if let Notification::Objects(d) = n {
                    changed |= m.apply(&d);
                }
            }
            if changed {
                show(self, &m);
            }
        }
    }
}

/// The machine is busy: a job running or paused, or a heater with a
/// target (a preheat, a bed left on). The backlight does not go off
/// while it is, so the stop stays one tap from armed.
pub fn is_busy(doc: &StateDoc) -> bool {
    matches!(doc.summary, Summary::Printing | Summary::Paused)
        || doc.heaters.iter().any(|h| h.target > 0.0)
}

fn lost(e: Fail, up: bool) -> End {
    End::Lost { why: e.msg, up }
}
