// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The session: one connection to the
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
//! never sent later. Every request has exactly one outcome
//! ([`SessionUi::Answered`] with its token): its answer, the daemon's
//! refusal, `not sent` when it (or an earlier request of its batch) could
//! not be written, or `it may have been done` when the connection was
//! lost before its answer. A change of the subscription's pace is sent
//! like a request, so answers that come meanwhile are not dropped. The emergency stop does not go through here: it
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

use crate::calib::LIFT_Z;
use crate::msg::{Axis, Extra, Homing, Link, PartFan, Request, SessionUi, UiMsg};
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
    /// Each request with its token.
    asked: VecDeque<(u64, Request)>,
    /// The next token.
    next: u64,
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
    /// there is no connection): its token, which its one
    /// [`SessionUi::Answered`] carries.
    pub fn ask(&self, r: Request) -> u64 {
        let t = {
            let mut q = self.0.lock();
            q.next += 1;
            let t = q.next;
            q.asked.push_back((t, r));
            t
        };
        self.0.notify_all();
        t
    }

    /// End the session's thread.
    pub fn quit(&self) {
        self.0.lock().quit = true;
        self.0.notify_all();
    }

    /// Take the requests asked and not yet sent, with their tokens (a
    /// test without a session reads what the screens asked for).
    pub fn drain(&self) -> Vec<(u64, Request)> {
        self.0.lock().asked.drain(..).collect()
    }

    fn take(&self) -> (Vec<(u64, Request)>, bool) {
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
    /// Set at the `lite` performance level.
    slow: Arc<AtomicBool>,
    /// The daemon has answered once since start-up.
    ever: bool,
    busy: Option<bool>,
}

/// A request sent and not answered yet.
struct Pending {
    /// Its token.
    token: u64,
    /// The request.
    req: Request,
    /// What was sent is the read before an apply ([`Session::apply_check`]),
    /// not the request's own call.
    check: bool,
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
            slow: Arc::new(AtomicBool::new(false)),
            ever: false,
            busy: None,
        }
    }

    /// Follow the objects every second while `slow` is set (the `lite`
    /// performance level, [`crate::perf`]), as while dimmed.
    #[must_use]
    pub fn with_slow(mut self, slow: Arc<AtomicBool>) -> Session {
        self.slow = slow;
        self
    }

    fn post(&self, s: SessionUi) {
        self.ui.post(UiMsg::Session(s));
    }

    /// `rs` were not done: one line names them and says why, and each
    /// one's slot is free.
    fn refuse(&self, rs: &[(u64, Request)], why: &str) {
        if rs.is_empty() {
            return;
        }
        self.post(SessionUi::Refused {
            what: rs
                .iter()
                .map(|(_, r)| r.label())
                .collect::<Vec<_>>()
                .join(", "),
            why: why.into(),
        });
        for (token, r) in rs {
            self.post(SessionUi::Answered {
                slot: r.slot(),
                token: *token,
                ok: false,
            });
        }
    }

    /// The answer `v` to `req`: what it carries for the screens (the
    /// macros, the events), then its outcome.
    fn post_result(&self, req: &Request, v: serde_json::Value, token: u64) {
        let odd = |e: serde_json::Error| format!("an answer not understood: {e}");
        let parsed = match req {
            Request::ListMacros => serde_json::from_value::<kiseki_api::MacrosResult>(v)
                .map(|m| self.post(SessionUi::Macros(m.macros)))
                .map_err(odd),
            Request::ResonanceLast => serde_json::from_value::<kiseki_api::ResonanceLastResult>(v)
                .map(|r| self.post(SessionUi::Resonance(Box::new(r))))
                .map_err(odd),
            Request::HeaterFit { .. } => {
                serde_json::from_value::<kiseki_api::HeaterCalibrateResult>(v)
                    .map(|r| self.post(SessionUi::HeaterFit(Box::new(r))))
                    .map_err(odd)
            }
            Request::HeaterLast => serde_json::from_value::<kiseki_api::HeaterLastResult>(v)
                .map(|r| self.post(SessionUi::HeaterLast(Box::new(r))))
                .map_err(odd),
            Request::HeaterGains { .. } => {
                serde_json::from_value::<kiseki_api::HeaterApplyResult>(v)
                    .map(|r| self.post(SessionUi::HeaterApplied(Box::new(r))))
                    .map_err(odd)
            }
            Request::Calibrate { label, .. } => {
                serde_json::from_value::<kiseki_api::OutputResult>(v)
                    .map(|r| {
                        self.post(SessionUi::Output {
                            what: label.clone(),
                            lines: r.output,
                        })
                    })
                    .map_err(odd)
            }
            Request::Events(_) => serde_json::from_value::<kiseki_api::LogResult>(v)
                .map(|l| {
                    self.post(SessionUi::Events {
                        events: l.events,
                        more: l.more,
                    })
                })
                .map_err(odd),
            // What the abort did: nothing, or nothing it could, is said.
            Request::Abort => serde_json::from_value::<kiseki_api::AbortResult>(v)
                .map_err(odd)
                .and_then(|a| crate::calib::abort_outcome(&a)),
            Request::EddyEnd => serde_json::from_value::<kiseki_api::EddyAbortResult>(v)
                .map_err(odd)
                .and_then(|a| {
                    if a.was_open {
                        Ok(())
                    } else {
                        Err("no eddy probe session was open: nothing was done".into())
                    }
                }),
            // The daemon says what it set: said when it is not what was
            // shown (another run ended between the check and the apply).
            Request::ApplyShaper {
                axis,
                shaper,
                frequency,
            } => serde_json::from_value::<kiseki_api::ResonanceApplyResult>(v)
                .map(|a| {
                    if a.shaper.shaper != *shaper || a.shaper.frequency != *frequency {
                        self.post(SessionUi::Said {
                            text: format!(
                                "Apply {}: ks-printer set {} {:.1} Hz, not the {} {frequency:.1} Hz shown.",
                                axis.name(),
                                a.shaper.shaper.to_uppercase(),
                                a.shaper.frequency,
                                shaper.to_uppercase()
                            ),
                            detail: "The measurement changed meanwhile: look at it again.".into(),
                        });
                    }
                })
                .map_err(odd),
            Request::Home(Homing::All | Homing::Z) => {
                self.post(SessionUi::OffBed);
                Ok(())
            }
            Request::ForceZ(mm) | Request::Jog { axis: Axis::Z, mm } if *mm >= LIFT_Z => {
                self.post(SessionUi::OffBed);
                Ok(())
            }
            _ => Ok(()),
        };
        match parsed {
            Ok(()) => self.post(SessionUi::Answered {
                slot: req.slot(),
                token,
                ok: true,
            }),
            Err(e) => self.refuse(&[(token, req.clone())], &e),
        }
    }

    /// The check before an apply: the daemon's last result of the axis,
    /// read just now (`v`), must still suggest exactly the shaper shown.
    /// The panel is told the result read either way.
    fn apply_check(&self, req: &Request, v: serde_json::Value) -> Result<(), String> {
        let Request::ApplyShaper {
            axis,
            shaper,
            frequency,
        } = req
        else {
            return Ok(());
        };
        let last = serde_json::from_value::<kiseki_api::ResonanceLastResult>(v)
            .map_err(|e| format!("the measurement could not be read again: {e}"))?;
        let now = crate::calib::suggestion(&last, usize::from(*axis == crate::msg::Axis::Y));
        self.post(SessionUi::Resonance(Box::new(last)));
        crate::calib::still_shown(now, shaper, *frequency, axis.name())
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
        self.refuse(&asked, "no connection to ks-printer: not sent");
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
        if self.dimmed.load(Ordering::SeqCst) || self.slow.load(Ordering::SeqCst) {
            INTERVAL_DIMMED
        } else {
            INTERVAL
        }
    }

    fn subscription(interval: f64) -> Call {
        Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select: client::every_object(),
            min_interval_s: Some(interval),
        })
    }

    /// The first subscription, before any request is sent.
    fn subscribe(&self, c: &mut Conn, m: &mut Mirror, interval: f64) -> Res {
        let r: ObjectsGetResult = c.call(&Self::subscription(interval), |n| {
            if let Notification::Objects(d) = n {
                m.apply(&d);
            }
        })?;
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
        // The events: a long operation's progress (any client's).
        c.call::<serde_json::Value>(
            &Call::Subscribe(kiseki_api::TopicsParams {
                topics: vec![kiseki_api::Topic::Event],
            }),
            |n| {
                if let Notification::Objects(d) = n {
                    m.apply(&d);
                }
            },
        )?;
        self.ever = true;
        self.post(SessionUi::Link(Link::Up {
            printer: c.hello.printer.clone(),
        }));
        let mut said_bad: Option<String> = None;
        let mut extra: Option<Extra> = None;
        let mut show = |me: &mut Session, m: &Mirror| match m.model() {
            Ok(model) => {
                said_bad = None;
                let now_s = t_at.0 + me.clock.elapsed(t_at.1).as_secs_f64();
                let e = extra_of(&model);
                if extra.as_ref() != Some(&e) {
                    me.post(SessionUi::Extra(Box::new(e.clone())));
                    extra = Some(e);
                }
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
        let mut pending: HashMap<u64, Pending> = HashMap::new();
        let r = self.serve(c, &mut m, &mut interval, &mut pending, &mut show);
        // Asked and not answered when the connection went: the daemon
        // may or may not have done it; the slot is free again.
        if let Err(e) = &r {
            let mut lost: Vec<(u64, Request)> =
                pending.drain().map(|(_, x)| (x.token, x.req)).collect();
            lost.sort_by_key(|(t, _)| *t);
            self.refuse(
                &lost,
                &format!(
                    "the connection was lost before the answer ({}): it may have been done",
                    e.msg
                ),
            );
        }
        r
    }

    /// Send the screens' requests and route every answer until the
    /// connection fails (`Err`, with `pending` the requests sent and not
    /// answered) or the session is ended (`Ok`). Every request taken gets
    /// one outcome: its answer, a refusal, or (on `Err`) the caller's
    /// refusal of what is left in `pending`. A new pace of the objects
    /// (the backlight dimmed or lit) is a subscription sent like any
    /// request; its answer comes back through the same loop, so no other
    /// answer is passed over while it is waited for.
    fn serve(
        &mut self,
        c: &mut Conn,
        m: &mut Mirror,
        interval: &mut f64,
        pending: &mut HashMap<u64, Pending>,
        show: &mut impl FnMut(&mut Session, &Mirror),
    ) -> Res {
        // The subscriptions sent and not answered yet.
        let mut subs: Vec<u64> = Vec::new();
        loop {
            let (asked, quit) = self.requests.take();
            if quit {
                return Ok(());
            }
            let mut asked = asked.into_iter();
            while let Some((token, r)) = asked.next() {
                // An apply first reads the result again (`Pending::check`).
                let check = matches!(r, Request::ApplyShaper { .. });
                let call = if check { Call::ResonanceLast } else { r.call() };
                match c.send(&call) {
                    Ok(id) => {
                        pending.insert(
                            id,
                            Pending {
                                token,
                                req: r,
                                check,
                            },
                        );
                    }
                    Err(e) => {
                        // This one and the rest of the batch: not sent.
                        let rest: Vec<(u64, Request)> =
                            std::iter::once((token, r)).chain(asked).collect();
                        self.refuse(&rest, &format!("not sent ({})", e.msg));
                        return Err(e);
                    }
                }
            }
            let want = self.interval();
            if want != *interval {
                *interval = want;
                subs.push(c.send(&Self::subscription(want))?);
            }
            let mut changed = false;
            let mut notes = Vec::new();
            if let Some(r) = c.pump(&mut |n| notes.push(n))?
                && let Some(id) = r.id
            {
                if let Some(Pending { token, req, check }) = pending.remove(&id) {
                    match r.into_result() {
                        Ok(v) if check => match self.apply_check(&req, v) {
                            // Still what was shown: the apply itself.
                            Ok(()) => match c.send(&req.call()) {
                                Ok(id) => {
                                    pending.insert(
                                        id,
                                        Pending {
                                            token,
                                            req,
                                            check: false,
                                        },
                                    );
                                }
                                Err(e) => {
                                    self.refuse(&[(token, req)], &format!("not sent ({})", e.msg));
                                    return Err(e);
                                }
                            },
                            Err(why) => self.refuse(&[(token, req)], &why),
                        },
                        Ok(v) => self.post_result(&req, v, token),
                        // Nobody asked for it: not a refusal to report.
                        Err(e)
                            if req == Request::HeaterLast
                                && e.code == kiseki_api::ErrorCode::UnknownMethod =>
                        {
                            self.post(SessionUi::NoHeaterLast);
                            self.post(SessionUi::Answered {
                                slot: req.slot(),
                                token,
                                ok: false,
                            });
                        }
                        Err(e) => {
                            if e.nozzle_on_bed() {
                                self.post(SessionUi::NozzleOnBed);
                            }
                            self.refuse(&[(token, req)], &e.to_string());
                        }
                    }
                } else if let Some(i) = subs.iter().position(|s| *s == id) {
                    subs.remove(i);
                    let v = r
                        .into_result()
                        .map_err(|e| Fail::no_daemon(format!("objects.subscribe refused: {e}")))?;
                    m.snapshot(serde_json::from_value::<ObjectsGetResult>(v)?);
                    changed = true;
                }
            }
            for n in notes {
                match n {
                    Notification::Objects(d) => changed |= m.apply(&d),
                    Notification::Event(e) => {
                        if let Some(op) = e.progress {
                            self.post(SessionUi::Progress {
                                op,
                                line: e.message,
                            });
                        }
                    }
                    _ => {}
                }
            }
            if changed {
                show(self, m);
            }
        }
    }
}

/// What the screens need beyond the state document.
pub fn extra_of(model: &kiseki_api::objects::Model) -> Extra {
    use kiseki_api::objects::Object;
    let name = |id: &str, kind: &str| id.strip_prefix(kind).map(str::to_string);
    let mut limits = Vec::new();
    let mut fans = Vec::new();
    let mut th = None;
    let mut tool_heaters = Vec::new();
    for (id, o) in &model.objects {
        match o {
            Object::Heater(h) => {
                if let Some(n) = name(id, "heaters.") {
                    limits.push((n, h.max_target));
                }
            }
            Object::Fan(f) => fans.push((id.clone(), f.rule.clone())),
            Object::Toolhead(t) if id == "toolhead" => th = Some(t),
            Object::Toolhead(t) => {
                if let Some(h) = t.heater.as_deref().and_then(|h| name(h, "heaters.")) {
                    tool_heaters.push(h);
                }
            }
            _ => {}
        }
    }
    let part_fan = th
        .and_then(|t| t.part_fan.as_deref())
        .and_then(|id| fans.iter().find(|(f, _)| f == id))
        .and_then(|(id, rule)| {
            Some(PartFan {
                name: name(id, "fans.")?,
                rule: rule.clone(),
            })
        });
    let mut devices = Vec::new();
    let (mut files, mut daemon, mut config) = (None, None, None);
    let (mut mesh, mut shaper, mut capabilities) = (None, None, None);
    let mut load_cell = false;
    let mut eddy_last = None;
    for (id, o) in &model.objects {
        match o {
            Object::Device(d) => {
                if let Some(n) = name(id, "devices.") {
                    devices.push((n, d.board.clone(), d.link_failed.clone()));
                }
            }
            Object::Files(f) => files = f.files.clone(),
            Object::Daemon(d) => daemon = Some(d.version.clone()),
            Object::Config(c) => config = Some((c.file.clone(), c.ok)),
            Object::Mesh(x) => mesh = x.mesh.clone(),
            Object::Shaper(x) => shaper = Some(x.clone()),
            Object::Probe(x) if x.kind == "eddy" => eddy_last = x.last.clone(),
            Object::Probe(x) => load_cell |= x.kind == "load_cell",
            Object::Capabilities(x) => capabilities = Some(x.clone()),
            _ => {}
        }
    }
    Extra {
        mesh,
        load_cell,
        eddy_last,
        shaper,
        capabilities,
        files,
        daemon,
        config,
        devices,
        limits,
        factors: model.factors().map(|f| (f.speed, f.flow)),
        part_fan,
        hotend: th
            .and_then(|t| t.heater.as_deref())
            .and_then(|h| name(h, "heaters.")),
        tool_heaters,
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The hotend and the part fan come from the active toolhead's
    /// relations, whatever they are called: a toolhead `left` numbered 2
    /// whose heater is `melt` and part fan `blower`, beside a heater
    /// named `hotend` and a fan named `part` that are no toolhead's.
    #[test]
    fn the_hotend_and_the_part_fan_come_from_the_toolhead() {
        let cap = kiseki_tui::dump::capture_edit(
            kiseki_tui::dump::fixture_dir(),
            "dash-idle.json",
            |v| {
                let s = serde_json::to_string(&*v)
                    .unwrap()
                    .replace("\"heaters.hotend\"", "\"heaters.melt\"")
                    .replace("\"fans.part\"", "\"fans.blower\"")
                    .replace("\"toolheads.t0\"", "\"toolheads.t2\"");
                *v = serde_json::from_str(&s).unwrap();
                let o = &mut v["get"]["objects"];
                o["heaters.hotend"] = o["heaters.melt"].clone();
                o["fans.part"] = o["fans.blower"].clone();
                let list = v["list"]["objects"].as_array_mut().unwrap();
                list.push(serde_json::json!({"id": "heaters.hotend", "kind": "heater"}));
                list.push(serde_json::json!({"id": "fans.part", "kind": "fan"}));
            },
        )
        .unwrap();
        let e = extra_of(&cap.model);
        assert_eq!(e.hotend.as_deref(), Some("melt"));
        assert_eq!(e.tool_heaters, ["melt"]);
        assert_eq!(e.part_fan.map(|f| f.name).as_deref(), Some("blower"));
        assert_eq!(
            crate::model::heater_role("melt", e.hotend.as_deref()),
            crate::ui::HeaterRole::Hotend
        );
        assert_eq!(
            crate::model::heater_role("hotend", e.hotend.as_deref()),
            crate::ui::HeaterRole::Other
        );
    }

    /// The pace of the objects: every 250 ms, and once a second while the
    /// backlight is dimmed or while `lite` sets `slow`; back to 250 ms
    /// when the flag clears.
    #[test]
    fn slow_and_dimmed_follow_once_a_second() {
        let clock = kiseki_time::World::new(1);
        let (dimmed, slow) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let s = Session::new(
            &clock,
            Box::new(|| Ok(None)),
            crate::platform::Inbox::new(&clock),
            None,
            Requests::new(&clock),
            dimmed.clone(),
        )
        .with_slow(slow.clone());
        assert_eq!(s.interval(), INTERVAL);
        for flag in [&slow, &dimmed] {
            flag.store(true, Ordering::SeqCst);
            assert_eq!(s.interval(), INTERVAL_DIMMED);
            flag.store(false, Ordering::SeqCst);
            assert_eq!(s.interval(), INTERVAL);
        }
    }
}
