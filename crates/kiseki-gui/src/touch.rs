// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The touch thread (proposal sections 3 and 8). Every touch comes here
//! first, from the input device ([`crate::evdev_in`]) or the preview, in
//! a queue ([`Touches`]). The thread
//! - wakes the backlight and takes the wake-up touch ([`crate::dim`]);
//! - counts the stop's two taps ([`crate::taps`]) and sends the `estop`
//!   on a connection of its own (`StopLine`, shared with `ks-tui`),
//!   before it tells the screens anything;
//! - keeps the guard next to the stop ([`GUARD`]): the screens' controls
//!   that clear a halt or close the stop's red line take no touch while
//!   the stop is armed and for 2 s after a touch armed, fired or
//!   disarmed it (a slightly low further tap lands on them);
//! - disarms the stop when the touch device is lost, and says whether
//!   there is touch input at all;
//! - hands every other touch to the screens' loop.
//!
//! When the thread ends for any reason (a panic included) it tells the
//! screens ([`StopUi::Ended`]): the stop is then drawn as not working.
//!
//! Nothing here waits for the screens' thread or the session: the
//! screens get touches and messages through their inbox, which never
//! blocks, and the stop's connection never waits (its connect runs on a
//! helper thread and its socket is non-blocking). A screen thread that
//! is stuck, or a session that is stuck or lost, does not delay a stop.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kiseki_cli::client::{SocketTransport, Transport};
use kiseki_time::{Clock, Monitor};
use kiseki_tui::bg::Background;
use kiseki_tui::stop::{Connector, NO_ANSWER, StopLine, StopNote};

use crate::dim::{Dimmer, Light, LightReport};
use crate::msg::{StopUi, UiMsg};
use crate::platform::{Inbox, Input};
use crate::taps::{Area, StopTaps, Tap};

/// What the touch thread is handed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToTouch {
    /// A touch, in display pixels.
    Input(Input),
    /// Where the stop is drawn now.
    Area(Area),
    /// The machine is busy (a job running or paused, a heater with a
    /// target), or no longer is: the backlight does not go off while it
    /// is.
    Busy(bool),
    /// The touch device is there, or was lost (or none was found).
    Device(bool),
}

#[derive(Debug, Default)]
struct Queue {
    events: VecDeque<ToTouch>,
    quit: bool,
}

/// At most this many events wait for the touch thread (it takes them
/// at once; the bound only keeps a flood from growing without end).
pub const MAX_EVENTS: usize = 256;

/// The touch thread's queue.
#[derive(Debug)]
pub struct Touches(Monitor<Queue>);

impl Touches {
    /// An empty queue.
    pub fn new(clock: &Clock) -> Arc<Touches> {
        Arc::new(Touches(Monitor::new(clock, Queue::default())))
    }

    fn push(&self, e: ToTouch) {
        {
            let mut q = self.0.lock();
            if q.events.len() >= MAX_EVENTS {
                return;
            }
            q.events.push_back(e);
        }
        self.0.notify_all();
    }

    /// A touch.
    pub fn input(&self, i: Input) {
        self.push(ToTouch::Input(i));
    }

    /// Where the stop is drawn.
    pub fn area(&self, a: Area) {
        self.push(ToTouch::Area(a));
    }

    /// The machine is busy or not.
    pub fn busy(&self, b: bool) {
        self.push(ToTouch::Busy(b));
    }

    /// The touch device is there or not.
    pub fn device(&self, up: bool) {
        self.push(ToTouch::Device(up));
    }

    /// Take every event waiting, as the touch thread does (for tests that
    /// look at what was handed in).
    pub fn drain(&self) -> Vec<ToTouch> {
        self.0.lock().events.drain(..).collect()
    }

    /// End the thread.
    pub fn quit(&self) {
        self.0.lock().quit = true;
        self.0.notify_all();
    }
}

impl crate::platform::TouchIn for Touches {
    fn input(&self, i: Input) {
        Touches::input(self, i);
    }
}

/// What a step of the touch thread gives out, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// For the screens: a touch that is not the stop's.
    Forward(Input),
    /// For the screens: the stop.
    Stop(StopUi),
    /// The backlight.
    Light(Light),
}

/// How often the stop's connection is looked at while it is down, or
/// while a stop sent waits for its answer.
pub const LINE_BUSY: Duration = Duration::from_millis(100);
/// How often it is looked at while it is up and idle (to see it lost).
pub const LINE_IDLE: Duration = Duration::from_secs(1);
/// The guard next to the stop lasts this long after a touch that armed,
/// fired or disarmed it (and always while it is armed).
pub const GUARD: Duration = Duration::from_secs(2);

/// The touch thread's logic, pure over the instants it is given.
pub struct TouchCore {
    taps: StopTaps,
    dim: Option<Dimmer>,
    line: StopLine,
    /// When the last `estop` was written (the line is looked at often
    /// until its answer is due).
    last_sent: Option<Instant>,
    /// The backlight is dimmed or off (the session follows more slowly).
    dimmed: Arc<AtomicBool>,
    /// Whether the stop's connection was up when last said (`None`: not
    /// said yet).
    line_said: Option<bool>,
    /// Steps taken (a measure of the thread's wake-ups).
    steps: Arc<AtomicU64>,
    /// What the backlight's writer says (`None`: assume the writes work).
    report: Option<Arc<LightReport>>,
    /// The guard lasts until then (or while armed).
    guard_until: Option<Instant>,
    /// The guard as last said.
    guard_said: bool,
    /// Whether there was touch input when last said.
    device_said: Option<bool>,
}

impl TouchCore {
    /// With the stop's connection `line` and the dimming `dim` (`None`:
    /// no backlight to dim: never dims, never takes a touch).
    pub fn new(line: StopLine, dim: Option<Dimmer>) -> TouchCore {
        TouchCore {
            taps: StopTaps::new(),
            dim,
            line,
            last_sent: None,
            dimmed: Arc::new(AtomicBool::new(false)),
            line_said: None,
            steps: Arc::default(),
            report: None,
            guard_until: None,
            guard_said: false,
            device_said: None,
        }
    }

    /// Take the backlight writer's report: the wake touch is taken only
    /// while the backlight is known to be dark, and a failed write ends
    /// the dimming (the screen is then taken as always lit).
    pub fn with_light_report(mut self, r: Arc<LightReport>) -> TouchCore {
        self.report = Some(r);
        self
    }

    /// The guard next to the stop is on.
    pub fn guard(&self) -> bool {
        self.guard_said
    }

    /// Set while the backlight is dimmed or off.
    pub fn dimmed(&self) -> Arc<AtomicBool> {
        self.dimmed.clone()
    }

    /// The count of steps taken so far (shared: read it while the
    /// thread runs).
    pub fn steps(&self) -> Arc<AtomicU64> {
        self.steps.clone()
    }

    /// The stop is armed.
    pub fn armed(&self) -> bool {
        self.taps.armed()
    }

    /// The backlight cannot be written: no dimming from now on, lit.
    fn check_light(&mut self) {
        if self.dim.is_some() && self.report.as_ref().is_some_and(|r| r.failed()) {
            self.dim = None;
            self.dimmed.store(false, Ordering::SeqCst);
        }
    }

    fn light(&mut self, l: Light, now: Instant, out: &mut Vec<Out>) {
        self.dimmed.store(l != Light::Full, Ordering::SeqCst);
        if l == Light::Off
            && let Some(t) = self.taps.disarm()
        {
            self.tap(t, now, out);
        }
        out.push(Out::Light(l));
    }

    fn tap(&mut self, t: Tap, now: Instant, out: &mut Vec<Out>) {
        match t {
            Tap::Forward(i) => out.push(Out::Forward(i)),
            Tap::Armed { .. } => out.push(Out::Stop(StopUi::Armed(true))),
            Tap::Fire { .. } => {
                // The stop first; the screens hear of it after.
                let n = self.line.send(now);
                if matches!(n, StopNote::Sent { .. }) {
                    self.last_sent = Some(now);
                }
                out.extend(note(n).map(Out::Stop));
                out.push(Out::Stop(StopUi::Armed(true)));
            }
            Tap::Disarmed => out.push(Out::Stop(StopUi::Armed(false))),
        }
    }

    /// Handle `ev` (if any) at `now`, then whatever the time passing
    /// does: the window, the dimming, the stop's connection.
    pub fn step(&mut self, ev: Option<ToTouch>, now: Instant) -> Vec<Out> {
        self.steps.fetch_add(1, Ordering::Relaxed);
        self.check_light();
        let mut out = Vec::new();
        match ev {
            Some(ToTouch::Input(i)) => {
                let mut taken = false;
                let dark = self.report.as_ref().is_none_or(|r| r.is_off());
                if let Some(d) = &mut self.dim {
                    let (t, l) = d.touch(i, now, dark);
                    taken = t;
                    if let Some(l) = l {
                        self.light(l, now, &mut out);
                    }
                }
                if !taken {
                    for t in self.taps.touch(i, now) {
                        // A touch that armed, fired or disarmed the stop
                        // holds the guard on.
                        if !matches!(t, Tap::Forward(_)) {
                            self.guard_until = Some(now + GUARD);
                        }
                        self.tap(t, now, &mut out);
                    }
                }
            }
            Some(ToTouch::Area(a)) => self.taps.set_area(a),
            Some(ToTouch::Busy(b)) => {
                if let Some(l) = self.dim.as_mut().and_then(|d| d.set_busy(b, now)) {
                    self.light(l, now, &mut out);
                }
            }
            Some(ToTouch::Device(up)) => {
                if !up && let Some(t) = self.taps.disarm() {
                    self.tap(t, now, &mut out);
                }
                if self.device_said != Some(up) {
                    self.device_said = Some(up);
                    out.push(Out::Stop(StopUi::Touch(up)));
                }
            }
            None => {}
        }
        if let Some(t) = self.taps.tick(now) {
            self.tap(t, now, &mut out);
        }
        if let Some(l) = self.dim.as_mut().and_then(|d| d.tick(now)) {
            self.light(l, now, &mut out);
        }
        for n in self.line.tick(now) {
            match n {
                StopNote::LineUp | StopNote::LineDown(_) => {
                    // Said below, on a change of up or down; a new
                    // reason while down is said too.
                    if let StopNote::LineDown(why) = n
                        && self.line_said == Some(false)
                    {
                        out.push(Out::Stop(StopUi::Line {
                            up: false,
                            why: Some(why),
                        }));
                    }
                }
                n => out.extend(note(n).map(Out::Stop)),
            }
        }
        // Up or down, said when it changes (and once at the start: a
        // connection never made is down, though the line itself says
        // nothing of a daemon that is not there).
        let up = self.line.up();
        if self.line_said != Some(up) {
            self.line_said = Some(up);
            out.push(Out::Stop(StopUi::Line {
                up,
                why: self.line.why_down().map(str::to_string),
            }));
        }
        // The guard: on while armed and until its time after the last
        // touch of the stop. It goes on only with a touch on the stop
        // (never forwarded), so it is said before any later touch is
        // forwarded; the screens' inbox keeps the two in that order
        // ([`crate::platform::Inbox`]).
        let guard = self.taps.armed() || self.guard_until.is_some_and(|g| now < g);
        if guard != self.guard_said {
            self.guard_said = guard;
            out.push(Out::Stop(StopUi::Guard(guard)));
        }
        out
    }

    /// When [`TouchCore::step`] must run next without an event.
    pub fn deadline(&self, now: Instant) -> Instant {
        let busy = !self.line.up()
            || self
                .last_sent
                .is_some_and(|s| now.saturating_duration_since(s) <= NO_ANSWER + LINE_IDLE);
        let mut d = now + if busy { LINE_BUSY } else { LINE_IDLE };
        for x in [
            self.taps.deadline(),
            self.dim.as_ref().and_then(Dimmer::deadline),
            // The guard's end, while it is still ahead (on while armed
            // past it: the window's end ends it).
            self.guard_until.filter(|g| self.guard_said && *g > now),
        ]
        .into_iter()
        .flatten()
        {
            d = d.min(x.max(now));
        }
        d
    }
}

/// The screens' side of a note of the stop's connection.
fn note(n: StopNote) -> Option<StopUi> {
    Some(match n {
        StopNote::Armed { .. } | StopNote::Disarmed => return None,
        StopNote::Sent { .. } => StopUi::Sent,
        StopNote::Answered(r) => StopUi::Answered(r),
        StopNote::Refused(e) => StopUi::Refused(e),
        StopNote::NoAnswer { lost } => StopUi::NoAnswer { lost },
        StopNote::NotSent { why } => StopUi::NotSent { why },
        StopNote::LineUp => StopUi::Line {
            up: true,
            why: None,
        },
        StopNote::LineDown(why) => StopUi::Line {
            up: false,
            why: Some(why),
        },
    })
}

/// Tells the screens that the touch thread ended, whichever way it ends
/// (a return, or a panic unwinding it).
struct Ended<'a>(&'a Inbox);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        self.0.post(UiMsg::Stop(StopUi::Ended));
    }
}

/// Sets the backlight without waiting (a write to sysfs runs on a thread
/// of its own).
pub trait LightOut: Send {
    /// Make the backlight `l`.
    fn set(&self, l: Light);
}

/// The stop's connector to the daemon's socket at `path`: each connect
/// runs on a helper thread and the connection never waits (as `ks-tui`'s).
pub fn socket_connector(clock: &Clock, path: PathBuf) -> Connector {
    let mut bg = Background::new(clock, "ks-gui-stop-connect", move || {
        let mut t = SocketTransport::connect(&path)?;
        t.set_nonblocking()?;
        Ok(t)
    });
    Box::new(move || Ok(bg.poll()?.map(|t| Box::new(t) as Box<dyn Transport + Send>)))
}

/// Run the touch thread until [`Touches::quit`]: take each event, step,
/// and hand the results on (touches and the stop's messages to `ui`, the
/// light to `light`). However it ends, a panic included, the screens
/// hear [`StopUi::Ended`].
pub fn run(
    clock: &Clock,
    mut core: TouchCore,
    touches: &Touches,
    ui: &Inbox,
    light: Option<&dyn LightOut>,
) {
    let _ended = Ended(ui);
    loop {
        let deadline = core.deadline(clock.now());
        let got = touches.0.wait_until(Some(deadline), |q| {
            if q.quit {
                return Some(None);
            }
            (!q.events.is_empty()).then(|| Some(std::mem::take(&mut q.events)))
        });
        let events = match got {
            Some(None) => return,
            Some(Some(e)) => e,
            None => VecDeque::new(),
        };
        let mut outs = Vec::new();
        if events.is_empty() {
            outs.extend(core.step(None, clock.now()));
        }
        for e in events {
            outs.extend(core.step(Some(e), clock.now()));
        }
        for o in outs {
            match o {
                Out::Forward(i) => ui.input(i),
                Out::Stop(s) => ui.post(UiMsg::Stop(s)),
                Out::Light(l) => {
                    if let Some(b) = light {
                        b.set(l);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dim::DimTimes;
    use kiseki_api::{API_VERSION, Call, Hello, ServerMessage};
    use kiseki_cli::client::{Fail, Res};
    use std::sync::Mutex;

    const STOP: Area = Area {
        x: 660.0,
        y: 6.0,
        w: 132.0,
        h: 52.0,
    };
    const ON: Input = Input::Press { x: 700.0, y: 30.0 };
    const ON_UP: Input = Input::Release { x: 700.0, y: 30.0 };
    const OFF: Input = Input::Press { x: 100.0, y: 300.0 };
    const OFF_UP: Input = Input::Release { x: 100.0, y: 300.0 };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A scripted connection: what was written, whether it fails.
    #[derive(Default)]
    struct Wire {
        sent: Vec<Call>,
        incoming: VecDeque<ServerMessage>,
        write_fails: bool,
        read_fails: bool,
    }

    struct Fake(Arc<Mutex<Wire>>);

    impl Transport for Fake {
        fn send(&mut self, call: &Call) -> Res<u64> {
            let mut w = self.0.lock().unwrap();
            if w.write_fails {
                return Err(Fail::no_daemon("broken pipe"));
            }
            w.sent.push(call.clone());
            Ok(w.sent.len() as u64)
        }
        fn poll(&mut self, _wait: Duration) -> Res<Option<ServerMessage>> {
            let mut w = self.0.lock().unwrap();
            if w.read_fails {
                return Err(Fail::no_daemon("closed"));
            }
            Ok(w.incoming.pop_front())
        }
        fn clock(&self) -> Clock {
            Clock::real()
        }
    }

    fn hello() -> ServerMessage {
        ServerMessage::Hello(Hello {
            kind: "hello".into(),
            api: API_VERSION,
            daemon: "0".into(),
            printer: "p".into(),
            instance: "i".into(),
            methods: vec![],
        })
    }

    struct Rig {
        reachable: Arc<Mutex<bool>>,
        wires: Arc<Mutex<Vec<Arc<Mutex<Wire>>>>>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                reachable: Arc::new(Mutex::new(true)),
                wires: Arc::default(),
            }
        }
        fn core(&self, now: Instant, dim: Option<Dimmer>) -> TouchCore {
            let (r, w) = (self.reachable.clone(), self.wires.clone());
            let line = StopLine::new(
                Box::new(move || {
                    if !*r.lock().unwrap() {
                        return Err(Fail::no_daemon("connection refused"));
                    }
                    let wire = Arc::new(Mutex::new(Wire::default()));
                    wire.lock().unwrap().incoming.push_back(hello());
                    w.lock().unwrap().push(wire.clone());
                    Ok(Some(Box::new(Fake(wire)) as Box<dyn Transport + Send>))
                }),
                now,
            );
            let mut c = TouchCore::new(line, dim);
            c.step(Some(ToTouch::Area(STOP)), now);
            c
        }
        fn wire(&self) -> Arc<Mutex<Wire>> {
            self.wires.lock().unwrap().last().unwrap().clone()
        }
        fn estops(&self) -> usize {
            self.wires
                .lock()
                .unwrap()
                .iter()
                .map(|w| w.lock().unwrap().sent.len())
                .sum()
        }
    }

    fn tap(c: &mut TouchCore, at: Instant) -> Vec<Out> {
        let mut v = c.step(Some(ToTouch::Input(ON)), at);
        v.extend(c.step(Some(ToTouch::Input(ON_UP)), at + ms(60)));
        v
    }

    fn t0() -> Instant {
        kiseki_time::World::new(1).now()
    }

    #[test]
    fn two_taps_send_one_estop_and_touches_elsewhere_are_forwarded() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        let first = tap(&mut c, t + ms(10));
        assert_eq!(
            first,
            vec![
                Out::Stop(StopUi::Armed(true)),
                Out::Stop(StopUi::Guard(true))
            ]
        );
        assert_eq!(rig.estops(), 0);
        let second = tap(&mut c, t + ms(500));
        assert_eq!(
            second,
            vec![Out::Stop(StopUi::Sent), Out::Stop(StopUi::Armed(true))]
        );
        assert_eq!(rig.wire().lock().unwrap().sent, vec![Call::Estop]);
        // Elsewhere: disarms and is forwarded.
        assert_eq!(
            c.step(Some(ToTouch::Input(OFF)), t + ms(700)),
            vec![Out::Stop(StopUi::Armed(false)), Out::Forward(OFF)]
        );
        assert_eq!(
            c.step(Some(ToTouch::Input(OFF_UP)), t + ms(750)),
            vec![Out::Forward(OFF_UP)]
        );
    }

    #[test]
    fn the_window_passing_disarms_and_the_deadline_says_when() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        let armed_at = t + ms(60);
        // The line is up and idle: looked at every second, before the window
        // ends.
        assert_eq!(c.deadline(armed_at), armed_at + LINE_IDLE.min(ARMED));
        assert_eq!(c.step(None, armed_at + ms(2999)), vec![]);
        assert_eq!(
            c.step(None, armed_at + ms(3000)),
            vec![
                Out::Stop(StopUi::Armed(false)),
                Out::Stop(StopUi::Guard(false))
            ]
        );
        assert_eq!(rig.estops(), 0);
    }
    const ARMED: Duration = crate::taps::ARMED_FOR;

    /// Repeated second taps: one `estop` each, never two for one tap; past
    /// the cap of unanswered stops they are NOT sent (and said so).
    #[test]
    fn repeated_taps_send_one_each_up_to_the_cap() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        let mut sent = 0;
        let mut not_sent = 0;
        for i in 1..=6 {
            for o in tap(&mut c, t + ms(200 * i)) {
                match o {
                    Out::Stop(StopUi::Sent) => sent += 1,
                    Out::Stop(StopUi::NotSent { .. }) => not_sent += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(sent, kiseki_tui::stop::MAX_UNANSWERED);
        assert_eq!(not_sent, 6 - kiseki_tui::stop::MAX_UNANSWERED);
        assert_eq!(rig.estops(), kiseki_tui::stop::MAX_UNANSWERED);
    }

    /// The stop's connection is lost while armed: the second tap sends
    /// nothing, says so, and nothing is sent once it is back.
    #[test]
    fn the_connection_lost_mid_arm_sends_nothing_ever() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        rig.wire().lock().unwrap().read_fails = true;
        *rig.reachable.lock().unwrap() = false;
        let down = c.step(None, t + ms(100));
        assert_eq!(
            down,
            vec![Out::Stop(StopUi::Line {
                up: false,
                why: Some("closed".into())
            })]
        );
        let v = tap(&mut c, t + ms(200));
        assert!(
            matches!(&v[..], [Out::Stop(StopUi::NotSent { why }), Out::Stop(StopUi::Armed(true))] if why.contains("no connection")),
            "{v:?}"
        );
        *rig.reachable.lock().unwrap() = true;
        for i in 0..40 {
            c.step(None, t + ms(300 + 100 * i));
        }
        assert_eq!(rig.estops(), 0);
    }

    /// The stop's connection cannot be made at all: the taps arm as
    /// usual and the second says NOT sent, with why.
    #[test]
    fn no_stop_connection_at_all() {
        let t = t0();
        let rig = Rig::new();
        *rig.reachable.lock().unwrap() = false;
        let mut c = rig.core(t, None);
        assert_eq!(c.deadline(t), t + LINE_BUSY);
        assert_eq!(
            tap(&mut c, t),
            vec![
                Out::Stop(StopUi::Armed(true)),
                Out::Stop(StopUi::Guard(true))
            ]
        );
        let v = tap(&mut c, t + ms(300));
        assert!(
            matches!(&v[0], Out::Stop(StopUi::NotSent { why }) if why == kiseki_tui::stop::NO_LINK),
            "{v:?}"
        );
    }

    /// Backlight off: the first finger only wakes it; it never arms or
    /// sends, even on the stop, and is not forwarded. Dimmed: the touch
    /// acts.
    #[test]
    fn a_wake_touch_never_arms_or_sends() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, Some(Dimmer::new(DimTimes::default(), t)));
        assert_eq!(c.deadline(t + ms(1)), t + ms(1) + LINE_IDLE);
        c.step(None, t + ms(5));
        let dim = c.step(None, t + Duration::from_secs(120));
        assert_eq!(dim, vec![Out::Light(Light::Dim)]);
        assert!(c.dimmed().load(Ordering::SeqCst));
        let off = c.step(None, t + Duration::from_secs(1800));
        assert_eq!(off, vec![Out::Light(Light::Off)]);
        let at = t + Duration::from_secs(2000);
        // Two taps on the stop while off: the first wakes only, the
        // second arms.
        let v = tap(&mut c, at);
        assert_eq!(v, vec![Out::Light(Light::Full)]);
        assert!(!c.armed());
        let v = tap(&mut c, at + ms(300));
        assert_eq!(
            v,
            vec![
                Out::Stop(StopUi::Armed(true)),
                Out::Stop(StopUi::Guard(true))
            ]
        );
        assert_eq!(rig.estops(), 0);
        // Dimmed: the first touch acts (on the stop: it fires).
        c.step(None, at + Duration::from_secs(200));
        let v = tap(&mut c, at + Duration::from_secs(201));
        assert_eq!(v[0], Out::Light(Light::Full));
        assert!(v.contains(&Out::Stop(StopUi::Armed(true))));
        let v = tap(&mut c, at + Duration::from_secs(202));
        assert!(v.contains(&Out::Stop(StopUi::Sent)), "{v:?}");
        // A wake touch elsewhere is not forwarded.
        c.step(None, at + Duration::from_secs(5000));
        let v = c.step(Some(ToTouch::Input(OFF)), at + Duration::from_secs(5001));
        assert_eq!(v, vec![Out::Light(Light::Full)]);
        let v = c.step(Some(ToTouch::Input(OFF_UP)), at + Duration::from_secs(5001));
        assert_eq!(v, vec![]);
    }

    /// The thread itself, in virtual time: two taps from another thread
    /// send the stop while the screens' loop is not running at all (its
    /// inbox fills, nothing is taken from it).
    #[test]
    fn the_thread_sends_without_the_screens() {
        let clock = kiseki_time::World::new(3);
        let rig = Rig::new();
        let core = rig.core(clock.now(), None);
        let touches = Touches::new(&clock);
        let inbox = crate::platform::Inbox::new(&clock);
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        let j = clock
            .spawn("touch", move || run(&c, core, &t, &i, None))
            .unwrap();
        clock.sleep(ms(200));
        for _ in 0..2 {
            touches.input(ON);
            clock.sleep(ms(50));
            touches.input(ON_UP);
            clock.sleep(ms(300));
        }
        assert_eq!(rig.estops(), 1);
        touches.quit();
        j.join().unwrap();
    }

    fn ignore_line(v: Vec<Out>) -> Vec<Out> {
        v.into_iter()
            .filter(|o| !matches!(o, Out::Stop(StopUi::Line { .. })))
            .collect()
    }

    /// A finger down on the stop while armed and held still until the
    /// backlight goes off, half an hour later: the lift sends nothing and
    /// does not arm. (With these times the window ends long before the
    /// backlight goes off; that off itself disarms is
    /// [`every_disarm_cause_disarms`].)
    #[test]
    fn a_held_press_never_fires_after_the_light_goes_off() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, Some(Dimmer::new(DimTimes::default(), t)));
        tap(&mut c, t + ms(10));
        c.step(Some(ToTouch::Input(ON)), t + ms(500));
        let mut log = Vec::new();
        for s in 1..=1900 {
            log.extend(c.step(None, t + Duration::from_secs(s)));
        }
        assert!(log.contains(&Out::Light(Light::Off)));
        assert!(log.contains(&Out::Stop(StopUi::Armed(false))));
        let v = c.step(Some(ToTouch::Input(ON_UP)), t + Duration::from_secs(1900));
        assert!(
            !v.iter()
                .any(|o| matches!(o, Out::Stop(StopUi::Sent | StopUi::Armed(true)))),
            "{v:?}"
        );
        assert!(!c.armed());
        assert_eq!(rig.estops(), 0);
    }

    /// The same through the machine going idle half an hour later (a job
    /// ending turns the backlight straight off).
    #[test]
    fn a_held_press_never_fires_after_the_job_ends() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, Some(Dimmer::new(DimTimes::default(), t)));
        c.step(Some(ToTouch::Busy(true)), t);
        tap(&mut c, t + ms(10));
        c.step(Some(ToTouch::Input(ON)), t + ms(500));
        for s in 1..2000 {
            c.step(None, t + Duration::from_secs(s));
        }
        let v = c.step(Some(ToTouch::Busy(false)), t + Duration::from_secs(2000));
        assert!(v.contains(&Out::Light(Light::Off)), "{v:?}");
        assert!(!c.armed());
        c.step(Some(ToTouch::Input(ON_UP)), t + Duration::from_secs(2001));
        assert_eq!(rig.estops(), 0);
    }

    /// The review's X2: a finger that went down armed and is held for an
    /// hour: the stop disarms 3 s after the arming tap, and the lift
    /// sends nothing.
    #[test]
    fn a_press_held_for_an_hour_disarms_at_three_seconds() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        let armed_at = t + ms(60);
        c.step(Some(ToTouch::Input(ON)), t + ms(2900));
        assert_eq!(c.deadline(t + ms(2900)), armed_at + ARMED);
        let mut disarmed = None;
        for k in 0..=36_000_u64 {
            let now = t + ms(k * 100);
            if c.step(None, now).contains(&Out::Stop(StopUi::Armed(false))) {
                disarmed.get_or_insert(now);
            }
        }
        assert_eq!(disarmed, Some(t + ms(3100)), "at the first look after 3 s");
        c.step(Some(ToTouch::Input(ON_UP)), t + Duration::from_secs(3600));
        assert_eq!(rig.estops(), 0);
        assert!(!c.armed());
    }

    /// The touch device lost while armed with a finger down: the reader
    /// lifts the finger outside the display, then says the device is
    /// gone; the stop disarms, the screens hear there is no touch input,
    /// nothing is sent. Back: said again.
    #[test]
    fn losing_the_touch_device_disarms() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        assert_eq!(
            c.step(Some(ToTouch::Device(true)), t),
            vec![Out::Stop(StopUi::Touch(true))]
        );
        tap(&mut c, t);
        c.step(Some(ToTouch::Input(ON)), t + ms(500));
        let lift = Input::Release {
            x: crate::evdev_in::OUTSIDE,
            y: crate::evdev_in::OUTSIDE,
        };
        assert_eq!(c.step(Some(ToTouch::Input(lift)), t + ms(600)), vec![]);
        assert!(c.armed(), "a lift outside neither fires nor disarms");
        assert_eq!(
            c.step(Some(ToTouch::Device(false)), t + ms(700)),
            vec![
                Out::Stop(StopUi::Armed(false)),
                Out::Stop(StopUi::Touch(false))
            ]
        );
        assert!(!c.armed());
        // Lost with the finger still taken as down (no lift came): its
        // lift, if one ever comes, does nothing.
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        c.step(Some(ToTouch::Input(ON)), t + ms(500));
        c.step(Some(ToTouch::Device(false)), t + ms(600));
        let v = c.step(Some(ToTouch::Input(ON_UP)), t + ms(700));
        assert!(
            !v.iter()
                .any(|o| matches!(o, Out::Stop(StopUi::Sent | StopUi::Armed(true))))
        );
        assert_eq!(
            c.step(Some(ToTouch::Device(true)), t + ms(800)),
            vec![Out::Stop(StopUi::Touch(true))]
        );
        assert_eq!(rig.estops(), 0);
    }

    /// The guard: on while armed and for [`GUARD`] after the last touch
    /// that armed, fired or disarmed the stop; said before any later
    /// touch is forwarded; the deadline wakes the thread to end it.
    #[test]
    fn the_guard_follows_the_stops_touches() {
        let t = t0();
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        assert!(!c.guard());
        let v = tap(&mut c, t);
        assert!(v.contains(&Out::Stop(StopUi::Guard(true))));
        // A touch elsewhere 1 s later disarms; the guard stays 2 s from
        // it (the touch itself is forwarded with the guard on).
        let v = ignore_line(c.step(Some(ToTouch::Input(OFF)), t + ms(1000)));
        assert_eq!(v, vec![Out::Stop(StopUi::Armed(false)), Out::Forward(OFF)]);
        assert!(c.guard());
        c.step(Some(ToTouch::Input(OFF_UP)), t + ms(1050));
        assert_eq!(c.deadline(t + ms(2500)), t + ms(3000), "the guard's end");
        assert_eq!(ignore_line(c.step(None, t + ms(2999))), vec![]);
        assert_eq!(
            ignore_line(c.step(None, t + ms(3000))),
            vec![Out::Stop(StopUi::Guard(false))]
        );
        // A fire: on until the window ends (3 s from the fire, longer
        // than the guard's 2 s).
        tap(&mut c, t + ms(5000));
        tap(&mut c, t + ms(5500));
        let fired = t + ms(5560);
        assert!(c.guard());
        assert_eq!(
            c.deadline(fired + ms(2500)),
            fired + ms(2600),
            "no spin while armed"
        );
        assert!(
            !c.step(None, fired + ms(2500))
                .contains(&Out::Stop(StopUi::Guard(false)))
        );
        assert_eq!(
            ignore_line(c.step(None, fired + ARMED)),
            vec![
                Out::Stop(StopUi::Armed(false)),
                Out::Stop(StopUi::Guard(false))
            ]
        );
        // A stop NOT sent holds the guard as well.
        *rig.reachable.lock().unwrap() = false;
        rig.wire().lock().unwrap().read_fails = true;
        c.step(None, t + ms(20_000));
        tap(&mut c, t + ms(20_100));
        let v = tap(&mut c, t + ms(20_200));
        assert!(matches!(v[0], Out::Stop(StopUi::NotSent { .. })), "{v:?}");
        assert!(c.guard());
    }

    /// Each cause of a disarm, one at a time, 1 s after the arming tap
    /// (well inside the 3 s window, so the cause and not the window does
    /// the work), with a finger already down on the stop: the cause
    /// disarms at once, and the lift sends nothing. The window itself
    /// is a cause too, with the finger held across its end. A second
    /// finger (the reader's lift outside) and the stop's connection lost
    /// do not disarm; they send nothing either.
    #[test]
    fn every_disarm_cause_disarms() {
        let t = t0();
        let quick = DimTimes {
            dim_after: Some(ms(400)),
            off_after: Some(ms(800)),
            off_while_busy: false,
        };
        let outside = Input::Release {
            x: crate::evdev_in::OUTSIDE,
            y: crate::evdev_in::OUTSIDE,
        };
        type Cause = fn(&mut TouchCore, &Rig, Instant) -> Vec<Out>;
        let causes: [(&str, Option<DimTimes>, bool, Cause); 5] = [
            ("the backlight off", Some(quick), false, |c, _, at| {
                let mut v = Vec::new();
                for k in 0..10 {
                    v.extend(c.step(None, at - ms(500) + ms(100 * k)));
                }
                assert!(v.contains(&Out::Light(Light::Off)), "{v:?}");
                v
            }),
            ("the job ending", Some(quick), true, |c, _, at| {
                c.step(Some(ToTouch::Busy(false)), at)
            }),
            ("the touch device lost", None, false, |c, _, at| {
                c.step(Some(ToTouch::Device(false)), at)
            }),
            ("a touch elsewhere", None, false, |c, _, at| {
                c.step(Some(ToTouch::Input(OFF)), at)
            }),
            ("the window passing", None, false, |c, _, at| {
                // The finger stays down across the window's end (armed
                // at the tap's lift, 60 ms in).
                let armed_at = at - ms(1000);
                let mut v = c.step(None, armed_at + ARMED - ms(1));
                assert!(c.armed());
                v.extend(c.step(None, armed_at + ARMED));
                v
            }),
        ];
        for (name, dim, busy, cause) in causes {
            let rig = Rig::new();
            let mut c = rig.core(t, dim.map(|d| Dimmer::new(d, t)));
            if busy {
                c.step(Some(ToTouch::Busy(true)), t);
            }
            tap(&mut c, t);
            assert!(c.armed(), "{name}");
            // A finger down on the stop, armed.
            c.step(Some(ToTouch::Input(ON)), t + ms(200));
            let v = cause(&mut c, &rig, t + ms(1060));
            assert!(
                v.contains(&Out::Stop(StopUi::Armed(false))),
                "{name} did not disarm: {v:?}"
            );
            assert!(!c.armed(), "{name}");
            let lift_at = if name == "the window passing" {
                t + ms(3200)
            } else {
                t + ms(1500)
            };
            let v = c.step(Some(ToTouch::Input(ON_UP)), lift_at);
            assert!(
                !v.iter()
                    .any(|o| matches!(o, Out::Stop(StopUi::Sent | StopUi::NotSent { .. }))),
                "{name}: {v:?}"
            );
            assert_eq!(rig.estops(), 0, "{name}");
        }

        // A second finger: the reader lifts the gesture outside; no
        // stop, and the stop stays armed (a real tap on it still fires).
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        c.step(Some(ToTouch::Input(ON)), t + ms(200));
        let v = c.step(Some(ToTouch::Input(outside)), t + ms(1060));
        assert!(
            v.iter().all(|o| !matches!(o, Out::Stop(StopUi::Sent))),
            "{v:?}"
        );
        let v = c.step(Some(ToTouch::Input(ON_UP)), t + ms(1500));
        assert!(
            v.iter().all(|o| !matches!(o, Out::Stop(StopUi::Sent))),
            "{v:?}"
        );
        assert_eq!(rig.estops(), 0);

        // The stop's connection lost while armed: the second tap is NOT
        // sent, and nothing is sent once the connection is back.
        let rig = Rig::new();
        let mut c = rig.core(t, None);
        tap(&mut c, t);
        c.step(Some(ToTouch::Input(ON)), t + ms(200));
        rig.wire().lock().unwrap().read_fails = true;
        *rig.reachable.lock().unwrap() = false;
        c.step(None, t + ms(1060));
        let v = c.step(Some(ToTouch::Input(ON_UP)), t + ms(1500));
        assert!(
            v.iter()
                .any(|o| matches!(o, Out::Stop(StopUi::NotSent { .. }))),
            "{v:?}"
        );
        *rig.reachable.lock().unwrap() = true;
        for i in 0..40 {
            c.step(None, t + ms(1600 + 100 * i));
        }
        assert_eq!(rig.estops(), 0);
    }

    /// Exhaustive over short sequences through the whole touch thread's
    /// logic, every cause of a disarm included: the window passing, a
    /// touch elsewhere, the backlight going off (by time, or the machine
    /// becoming idle), the touch device lost. Steps of 0, 1 and 2.5 s, so
    /// fingers are held across all of them; each sequence runs once from
    /// a disarmed stop and once from one just armed (the screens told).
    /// Whatever happens, a stop is
    /// sent only at a lift on the stop whose press went down while the
    /// stop was shown armed, with no disarm shown between, and within 3 s
    /// of the last arming the screens were told of; and each of those
    /// causes, met while the stop is shown armed, disarms it in the same
    /// step.
    #[test]
    fn exhaustive_every_disarm_cause() {
        let t = t0();
        let evs = [
            ToTouch::Input(ON),
            ToTouch::Input(ON_UP),
            ToTouch::Input(OFF),
            ToTouch::Input(OFF_UP),
            ToTouch::Busy(true),
            ToTouch::Busy(false),
            ToTouch::Device(false),
            ToTouch::Device(true),
        ];
        let steps = [0u64, 1000, 2500];
        let n = evs.len() * steps.len();
        let len = 4;
        let times = DimTimes {
            dim_after: Some(Duration::from_secs(1)),
            off_after: Some(Duration::from_secs(2)),
            off_while_busy: false,
        };
        let mut sent_total = 0;
        for mut code in 0..2 * n.pow(len) {
            let pre_armed = code % 2 == 1;
            code /= 2;
            let rig = Rig::new();
            let mut c = rig.core(t, Some(Dimmer::new(times, t)));
            let mut now = t;
            let mut shown = false;
            let mut last_armed: Option<Instant> = None;
            if pre_armed {
                tap(&mut c, t);
                now = t + ms(60);
                shown = true;
                last_armed = Some(now);
            }
            // The finger down on the stop went down shown armed, and no
            // disarm was shown since.
            let mut good_press = false;
            // The backlight was last told off (a press then only wakes
            // it).
            let mut dark = false;
            let mut seq = Vec::new();
            for _ in 0..len {
                let k = code % n;
                code /= n;
                now += ms(steps[k / evs.len()]);
                let ev = evs[k % evs.len()];
                seq.push((steps[k / evs.len()], ev));
                let shown_before = shown;
                let dark_before = dark;
                let armed_before = last_armed;
                let v = c.step(Some(ev), now);
                let mut disarm_before_send = false;
                let mut sent = 0;
                for o in &v {
                    match o {
                        Out::Stop(StopUi::Armed(true)) => {
                            shown = true;
                            last_armed = Some(now);
                        }
                        Out::Stop(StopUi::Armed(false)) => {
                            shown = false;
                            disarm_before_send |= sent == 0;
                        }
                        Out::Stop(StopUi::Sent | StopUi::NotSent { .. }) => sent += 1,
                        _ => {}
                    }
                }
                assert!(sent <= 1, "{v:?}");
                // Each cause of a disarm, met while the stop was shown
                // armed, disarms it in that very step.
                if shown_before {
                    let cause = if ev == ToTouch::Device(false) {
                        Some("the touch device lost")
                    } else if v.contains(&Out::Light(Light::Off)) {
                        Some("the backlight off")
                    } else if ev == ToTouch::Input(OFF) && !dark_before {
                        Some("a touch elsewhere")
                    } else if armed_before.is_some_and(|a| now >= a + ARMED) {
                        Some("the window passed")
                    } else {
                        None
                    };
                    if let Some(cause) = cause {
                        assert!(
                            v.contains(&Out::Stop(StopUi::Armed(false))),
                            "{cause} did not disarm: {v:?} {pre_armed} {seq:?}"
                        );
                    }
                }
                if sent == 1 {
                    sent_total += 1;
                    assert_eq!(ev, ToTouch::Input(ON_UP), "{v:?}");
                    assert!(
                        good_press,
                        "a stop from a press not shown armed: {v:?} {pre_armed} {seq:?}"
                    );
                    assert!(!disarm_before_send, "{v:?}");
                    assert!(shown_before);
                }
                for o in &v {
                    if let Out::Light(l) = o {
                        dark = *l == Light::Off;
                    }
                }
                if v.contains(&Out::Stop(StopUi::Armed(false))) {
                    good_press = false;
                }
                match ev {
                    ToTouch::Input(Input::Press { .. }) => {
                        // (A wake touch is never shown armed: the
                        // backlight going off disarmed.)
                        good_press = ev == ToTouch::Input(ON) && shown_before && shown;
                    }
                    ToTouch::Input(Input::Release { .. }) => good_press = false,
                    _ => {}
                }
                if sent == 1 {
                    // Within the window of the arming shown before it.
                    assert!(armed_before.is_some_and(|a| now < a + ARMED), "{v:?}");
                }
            }
        }
        assert!(sent_total > 1000, "{sent_total}");
    }

    /// A backlight whose writes fail: the dimming ends at the next step
    /// and no touch is ever taken as a wake touch; one whose write of off
    /// has not been made (or did not work) is not dark either.
    #[test]
    fn a_backlight_that_cannot_be_written_never_takes_a_touch() {
        let t = t0();
        let rig = Rig::new();
        let report = Arc::new(LightReport::default());
        let mut c = rig
            .core(t, Some(Dimmer::new(DimTimes::default(), t)))
            .with_light_report(report.clone());
        let off = c.step(None, t + Duration::from_secs(1800));
        assert!(off.contains(&Out::Light(Light::Off)), "{off:?}");
        // Off asked, never confirmed dark: the first tap acts (arms).
        let v = tap(&mut c, t + Duration::from_secs(1801));
        assert!(v.contains(&Out::Stop(StopUi::Armed(true))), "{v:?}");
        // Confirmed dark: a wake touch is taken.
        let mut c = rig
            .core(t, Some(Dimmer::new(DimTimes::default(), t)))
            .with_light_report(report.clone());
        c.step(None, t + Duration::from_secs(1800));
        report.set_off(true);
        let v = tap(&mut c, t + Duration::from_secs(1801));
        assert_eq!(v, vec![Out::Light(Light::Full)]);
        // A write failed: no dimming any more, lit, every touch acts.
        report.set_failed();
        let v = c.step(None, t + Duration::from_secs(5000));
        assert!(!v.iter().any(|o| matches!(o, Out::Light(_))), "{v:?}");
        assert!(!c.dimmed().load(Ordering::SeqCst));
        let v = tap(&mut c, t + Duration::from_secs(5001));
        assert!(v.contains(&Out::Stop(StopUi::Armed(true))), "{v:?}");
        assert_eq!(
            c.deadline(t + Duration::from_secs(5002)),
            t + Duration::from_secs(5002) + LINE_IDLE
        );
    }

    /// The touch thread panics: the screens hear that it ended (the stop
    /// is then drawn as not working), even though it unwound.
    #[test]
    fn a_panic_on_the_touch_thread_tells_the_screens() {
        let clock = Clock::real();
        let line = StopLine::new(
            Box::new(|| -> Res<Option<Box<dyn Transport + Send>>> {
                panic!("a fault in the stop's connection")
            }),
            clock.now(),
        );
        let core = TouchCore::new(line, None);
        let touches = Touches::new(&clock);
        let inbox = crate::platform::Inbox::new(&clock);
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        touches.input(ON);
        let j = clock
            .spawn("touch", move || run(&c, core, &t, &i, None))
            .unwrap();
        assert!(j.join().is_err(), "it panicked");
        assert_eq!(
            inbox.pending_msgs().last(),
            Some(&UiMsg::Stop(StopUi::Ended))
        );
    }

    /// The `estop` is written before the screens' inbox hears anything of
    /// the tap that sent it.
    #[test]
    fn the_estop_goes_out_before_the_screens_hear_of_it() {
        let clock = kiseki_time::World::new(4);
        let inbox = crate::platform::Inbox::new(&clock);
        let seen: Arc<Mutex<Vec<usize>>> = Arc::default();
        let (i2, s2) = (inbox.clone(), seen.clone());
        struct Watch(
            Arc<crate::platform::Inbox>,
            Arc<Mutex<Vec<usize>>>,
            VecDeque<ServerMessage>,
        );
        impl Transport for Watch {
            fn send(&mut self, _call: &Call) -> Res<u64> {
                self.1.lock().unwrap().push(self.0.pending_msgs().len());
                Ok(1)
            }
            fn poll(&mut self, _wait: Duration) -> Res<Option<ServerMessage>> {
                Ok(self.2.pop_front())
            }
            fn clock(&self) -> Clock {
                Clock::real()
            }
        }
        let line = StopLine::new(
            Box::new(move || {
                Ok(Some(
                    Box::new(Watch(i2.clone(), s2.clone(), VecDeque::from([hello()])))
                        as Box<dyn Transport + Send>,
                ))
            }),
            clock.now(),
        );
        let mut core = TouchCore::new(line, None);
        core.step(Some(ToTouch::Area(STOP)), clock.now());
        let touches = Touches::new(&clock);
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        let j = clock
            .spawn("touch", move || run(&c, core, &t, &i, None))
            .unwrap();
        clock.sleep(ms(300));
        touches.input(ON);
        touches.input(ON_UP);
        clock.sleep(ms(300));
        let before = inbox.pending_msgs().len();
        touches.input(ON);
        touches.input(ON_UP);
        clock.sleep(ms(300));
        assert_eq!(*seen.lock().unwrap(), vec![before]);
        assert!(inbox.pending_msgs().len() > before);
        touches.quit();
        j.join().unwrap();
    }

    /// The stop's connection up (the hello read), from the touch
    /// thread's start.
    const UP_BOUND: Duration = Duration::from_secs(2);
    /// From the second tap's lift to the `estop` read by the daemon.
    const STOP_BOUND: Duration = Duration::from_millis(500);

    /// Real time: polls `done` every `every` until it holds, and returns
    /// the time waited; panics naming `what`, the time waited and the
    /// bound once `bound` has passed. Each poll sleeps at least `every`,
    /// so the iteration cap (`bound / every` plus two) is never reached
    /// before the deadline; it only bounds the loop if the clock stalls.
    fn wait_for(
        clock: &Clock,
        what: &str,
        bound: Duration,
        every: Duration,
        mut done: impl FnMut() -> bool,
    ) -> Duration {
        let start = clock.now();
        let cap = bound.as_nanos() / every.as_nanos().max(1) + 2;
        let mut polls = 0u128;
        loop {
            let waited = clock.now().saturating_duration_since(start);
            if done() {
                return waited;
            }
            assert!(
                waited < bound && polls < cap,
                "{what}: not within {waited:?} ({polls} polls), bound {bound:?}"
            );
            clock.sleep(every);
            polls += 1;
        }
    }

    /// A wait that runs out says which wait, how long and the bound.
    #[test]
    #[should_panic(expected = "the thing: not within")]
    fn a_wait_past_its_bound_names_itself() {
        wait_for(&Clock::real(), "the thing", ms(5), ms(1), || false);
    }

    /// The bound is named in the message too.
    #[test]
    #[should_panic(expected = "bound 5ms")]
    fn a_wait_past_its_bound_names_the_bound() {
        wait_for(&Clock::real(), "the thing", ms(5), ms(1), || false);
    }

    /// A wait returns once the condition holds, after the polls before.
    #[test]
    fn a_wait_returns_once_the_condition_holds() {
        let mut polls = 0;
        let waited = wait_for(
            &Clock::real(),
            "the thing",
            Duration::from_secs(5),
            ms(2),
            || {
                polls += 1;
                polls == 3
            },
        );
        assert_eq!(polls, 3);
        assert!(waited >= ms(4), "waited {waited:?}");
    }

    /// Latency on a real socket, real time: from the second tap's lift
    /// handed to the touch thread to the `estop` line read by a daemon
    /// on a Unix socket. Nothing takes the screens' inbox meanwhile (no
    /// screens' loop runs at all). Each wait has its own deadline
    /// ([`wait_for`]); one run. Real time: in the serial step
    /// (`.config/nextest.toml`).
    #[test]
    fn stop_latency_over_a_real_socket() {
        use std::io::{BufRead as _, Write as _};
        let clock = Clock::real();
        let dir = std::env::temp_dir().join(format!("ks-gui-lat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("k.sock");
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let got: Arc<Mutex<Option<Instant>>> = Arc::default();
        let g2 = got.clone();
        let c2 = clock.clone();
        clock
            .spawn_daemon("fake-daemon", move || {
                let (mut s, _) = l.accept().unwrap();
                s.write_all((hello().to_line() + "\n").as_bytes()).unwrap();
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                // Answers each estop and holds the connection (bounded
                // by the test's end: a daemon thread).
                while r.read_line(&mut line).unwrap_or(0) > 0 {
                    if line.contains("\"estop\"") {
                        g2.lock().unwrap().get_or_insert(c2.now());
                        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                        let a = serde_json::json!({
                            "id": v["id"],
                            "result": {"halted": true, "pending": false, "dropped": 0}
                        });
                        s.write_all((a.to_string() + "\n").as_bytes()).unwrap();
                    }
                    line.clear();
                }
            })
            .unwrap();
        let mut core = TouchCore::new(
            StopLine::new(socket_connector(&clock, path), clock.now()),
            None,
        );
        core.step(Some(ToTouch::Area(STOP)), clock.now());
        let touches = Touches::new(&clock);
        let inbox = crate::platform::Inbox::new(&clock);
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        let steps = core.steps();
        let j = clock
            .spawn("touch", move || run(&c, core, &t, &i, None))
            .unwrap();
        // Up: the hello read, within UP_BOUND of the touch thread's start.
        let waited = wait_for(&clock, "the stop's connection up", UP_BOUND, ms(10), || {
            inbox
                .pending_msgs()
                .iter()
                .any(|m| matches!(m, UiMsg::Stop(StopUi::Line { up: true, .. })))
        });
        eprintln!("connection up after {waited:?}");
        touches.input(ON);
        touches.input(ON_UP);
        clock.sleep(ms(100));
        touches.input(ON);
        let at = clock.now();
        touches.input(ON_UP);
        // The estop read by the daemon, within STOP_BOUND of the lift.
        wait_for(
            &clock,
            "the estop read by the daemon",
            STOP_BOUND,
            ms(1),
            || got.lock().unwrap().is_some(),
        );
        let took = got
            .lock()
            .unwrap()
            .map(|t| t.saturating_duration_since(at))
            .unwrap_or(Duration::MAX);
        // Idle wake-ups of the touch thread with its connection up.
        clock.sleep(ms(3500));
        let s0 = steps.load(Ordering::Relaxed);
        clock.sleep(Duration::from_secs(2));
        let idle = steps.load(Ordering::Relaxed) - s0;
        eprintln!("stop latency: {took:?}; touch thread idle steps in 2 s: {idle}");
        // Loose bound: the figure is printed; the bound only catches a
        // stop that waits for something (a loaded machine stays far
        // inside it). 0.5 s and not 1 s: a stop that waits for the touch
        // thread's once-a-second idle wake would pass a 1 s bound most
        // of the time.
        assert!(
            took < STOP_BOUND,
            "stop latency: the estop was read {took:?} after the lift, bound {STOP_BOUND:?}"
        );
        assert!(
            idle <= 3,
            "touch thread idle steps in 2 s with the connection up: {idle}, bound 3"
        );
        touches.quit();
        j.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
