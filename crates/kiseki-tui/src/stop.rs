// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The emergency stop of `ks-tui` (docs/proposals/tui-proposal.md
//! section 4): Ctrl-\ pressed twice within [`StopKeys::WINDOW`] sends an
//! `estop` on a connection of its own ([`StopLine`]), from the input
//! thread, so nothing the main thread does (a command line blocked in an
//! upload, a hello that never comes, a frame being drawn) delays it.
//!
//! The rules, each with its test below:
//! - the first press arms and sends nothing;
//! - a press within the window of the previous press fires: one `estop`;
//!   every further press within the window of the one before fires
//!   again (each is its own request);
//! - any other key, a paste or a mouse click between two presses
//!   disarms; mouse motion, the wheel and a resize do not;
//! - the window passing disarms;
//! - a press while the line is down (not connected, or no hello yet), or
//!   whose write fails or times out, or while [`MAX_UNANSWERED`] stops
//!   wait for their answer, is NOT sent, and never later;
//! - nothing on this line blocks the input thread: the connect runs on a
//!   helper thread, the socket never waits (reads and writes);
//! - an answer is reported (halted, pending, or the daemon's error); no
//!   answer within [`NO_ANSWER`] is reported and nothing is resent.
//!
//! Both pieces are pure over the instant they are given: the caller owns
//! the clock (real, or virtual in the tests).

use crate::bg::Background;
use kiseki_api::{API_VERSION, Call, EstopResult, ServerMessage};
use kiseki_cli::client::{Res, SocketTransport, Transport};
use kiseki_time::Clock;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What a stop-key press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopStep {
    /// The first press of a chain: armed, nothing sent.
    Armed,
    /// A press within the window of the previous one: send an `estop`.
    Fire,
}

/// The double-press rule; pure, timed by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopKeys {
    window: Duration,
    last: Option<Instant>,
}

impl Default for StopKeys {
    fn default() -> Self {
        StopKeys::new()
    }
}

impl StopKeys {
    /// The window within which the next press fires (section 4.1).
    pub const WINDOW: Duration = Duration::from_millis(1500);

    /// Disarmed, with [`StopKeys::WINDOW`].
    pub fn new() -> StopKeys {
        StopKeys {
            window: Self::WINDOW,
            last: None,
        }
    }

    /// A stop-key press at `now`: [`StopStep::Fire`] iff the previous
    /// press is at most the window before; either way this press is the
    /// new start of the window.
    pub fn press(&mut self, now: Instant) -> StopStep {
        let fire = self
            .last
            .is_some_and(|l| now.saturating_duration_since(l) <= self.window);
        self.last = Some(now);
        if fire {
            StopStep::Fire
        } else {
            StopStep::Armed
        }
    }

    /// Anything that disarms (another key, a paste, a click).
    pub fn other(&mut self) {
        self.last = None;
    }

    /// A press now would fire.
    pub fn armed(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|l| now.saturating_duration_since(l) <= self.window)
    }

    /// The end of the window of the last press, while armed.
    pub fn armed_until(&self, now: Instant) -> Option<Instant> {
        self.last
            .filter(|_| self.armed(now))
            .map(|l| l + self.window)
    }
}

/// How long an `estop` may go unanswered before it is reported.
pub const NO_ANSWER: Duration = Duration::from_secs(2);

/// How often a line that is down tries again.
pub const RETRY: Duration = Duration::from_secs(1);

/// How long a connected line waits for the hello before it gives up on
/// that connection and tries a new one.
pub const HELLO_WAIT: Duration = Duration::from_secs(10);

/// How many `estop`s one connection may have unanswered (answers late
/// past [`NO_ANSWER`] count until they come). A press beyond them is NOT
/// sent: the daemon is not reading, the ones already written act when it
/// reads again, and more of them would only fill its socket. Four: a
/// held key (25 to 40 presses a second) on a daemon that answers within
/// about 100 ms never reaches it, and four stops waiting in a stopped
/// daemon's socket do nothing more than one.
pub const MAX_UNANSWERED: usize = 4;

/// What the stop did, for the main thread to show.
#[derive(Debug, Clone, PartialEq)]
pub enum StopNote {
    /// The first press: a second one before `until` stops.
    Armed {
        /// The end of the window.
        until: Instant,
    },
    /// The chain ended (another key, or the window passed).
    Disarmed,
    /// An `estop` was written to the stop line at `at`.
    Sent {
        /// When.
        at: Instant,
    },
    /// The daemon answered an `estop`.
    Answered(EstopResult),
    /// The daemon answered an `estop` with an error.
    Refused(String),
    /// An `estop` had no answer within [`NO_ANSWER`] (nothing is resent).
    NoAnswer {
        /// `false`: its connection is still up (or was closed by this
        /// side), so it is in the daemon's socket and acts if the daemon
        /// reads it later. `true`: the daemon's side closed or reset that
        /// connection before an answer, so it will not act later.
        lost: bool,
    },
    /// A press that would have stopped sent nothing: the line was down,
    /// the write failed, or [`MAX_UNANSWERED`] are unanswered. Never sent
    /// later.
    NotSent {
        /// Why.
        why: String,
    },
    /// The stop line is connected and has the hello.
    LineUp,
    /// The stop line is down: said when it was up, and once for each new
    /// reason while it does not come up (a connect refused or a missing
    /// socket is not said: the session's own line says it).
    LineDown(String),
}

/// Opens a new connection for the stop line without blocking (the input
/// thread calls it): `Ok(None)` while an attempt still runs (it is called
/// again at the next tick), else the connection or why not. The real one
/// connects on a helper thread ([`crate::bg::Background`]): a `connect()`
/// to a daemon that does not accept blocks for good.
pub type Connector = Box<dyn FnMut() -> Res<Option<Box<dyn Transport + Send>>> + Send>;

/// The stop line's connector to the daemon's socket at `path`: each
/// connect runs on a helper thread, and the connection never waits
/// ([`SocketTransport::set_nonblocking`]): a read with nothing there
/// returns at once, and a write the daemon has no room for fails at once,
/// is NOT sent and takes the line down (that connection is closed).
pub fn socket_connector(clock: &Clock, path: PathBuf) -> Connector {
    let mut bg = Background::new(clock, "ks-tui-stop-connect", move || {
        let mut t = SocketTransport::connect(&path)?;
        t.set_nonblocking()?;
        Ok(t)
    });
    Box::new(move || Ok(bg.poll()?.map(|t| Box::new(t) as Box<dyn Transport + Send>)))
}

enum Link {
    /// No connection; the next attempt at that instant. `told`: a press
    /// then gives `why` (not only [`NO_LINK`]).
    Down {
        why: String,
        retry: Instant,
        told: bool,
    },
    /// An attempt to connect runs.
    Connecting,
    /// Connected, waiting for the hello since that instant.
    Hello {
        t: Box<dyn Transport + Send>,
        since: Instant,
    },
    /// Connected, hello seen: a stop can be sent.
    Up { t: Box<dyn Transport + Send> },
}

/// An `estop` written and not answered yet.
struct Sent {
    /// The connection it went on ([`StopLine::conn`]): request ids start
    /// at 1 again on every connection, so an answer is matched on both.
    conn: u64,
    id: u64,
    at: Instant,
    /// "No answer" was said for it.
    reported: bool,
    /// The daemon's side closed or reset its connection before an answer.
    lost: bool,
}

/// The connection the stop goes on: used for nothing but `estop`,
/// subscribed to nothing.
pub struct StopLine {
    connect: Connector,
    link: Link,
    /// The number of the current (or last) connection.
    conn: u64,
    /// `estop` requests written and not yet answered.
    sent: Vec<Sent>,
    /// The reason last said in a [`StopNote::LineDown`] since the line was
    /// last up (a reason is said once, not at every retry).
    said: Option<String>,
}

/// The reason given while the line has no connection.
pub const NO_LINK: &str = "no connection to the daemon";

impl StopLine {
    /// A line that connects with `connect`, first at the first
    /// [`StopLine::tick`].
    pub fn new(connect: Connector, now: Instant) -> StopLine {
        StopLine {
            connect,
            link: Link::Down {
                why: "not connected yet".into(),
                retry: now,
                told: false,
            },
            conn: 0,
            sent: Vec::new(),
            said: None,
        }
    }

    /// The line can send a stop now.
    pub fn up(&self) -> bool {
        matches!(self.link, Link::Up { .. })
    }

    /// The line goes down for `why` (said: a connect refused or a
    /// missing socket is `quiet`).
    fn down(&mut self, why: String, quiet: bool, now: Instant, notes: &mut Vec<StopNote>) {
        let was_up = self.up();
        self.link = Link::Down {
            why: why.clone(),
            retry: now + RETRY,
            told: !quiet,
        };
        if was_up || (!quiet && self.said.as_ref() != Some(&why)) {
            self.said = Some(why.clone());
            notes.push(StopNote::LineDown(why));
        }
    }

    /// Reconnect while down (every [`RETRY`]), take the hello and the
    /// answers, report the `estop`s left unanswered for [`NO_ANSWER`].
    /// Never blocks: the connector does not, and reads wait zero.
    pub fn tick(&mut self, now: Instant) -> Vec<StopNote> {
        let mut notes = Vec::new();
        if let Link::Down { retry, .. } = &self.link
            && now >= *retry
        {
            self.link = Link::Connecting;
        }
        if let Link::Connecting = &self.link {
            match (self.connect)() {
                Ok(Some(t)) => {
                    self.conn += 1;
                    self.link = Link::Hello { t, since: now };
                }
                Ok(None) => {}
                // A daemon that is not there (refused, no socket) is
                // plain; anything else (the helper panicked, the socket
                // could not be set up) is said with its reason.
                Err(e) => {
                    let quiet = e.code == kiseki_cli::client::EXIT_NO_DAEMON;
                    self.down(e.msg, quiet, now, &mut notes);
                }
            }
        }
        // Read what is there (bounded: the line carries only the hello and
        // the answers to its own requests).
        for _ in 0..64 {
            let t = match &mut self.link {
                Link::Hello { t, .. } | Link::Up { t } => t,
                Link::Down { .. } | Link::Connecting => break,
            };
            match t.poll(Duration::ZERO) {
                Ok(None) => break,
                Ok(Some(ServerMessage::Hello(h))) => {
                    if h.api != API_VERSION {
                        let why = format!(
                            "the daemon speaks API version {}, this client {API_VERSION}",
                            h.api
                        );
                        self.down(why, false, now, &mut notes);
                        break;
                    }
                    if let Link::Hello { .. } = &self.link
                        && let Link::Hello { t, .. } = std::mem::replace(
                            &mut self.link,
                            Link::Down {
                                why: String::new(),
                                retry: now,
                                told: false,
                            },
                        )
                    {
                        self.link = Link::Up { t };
                        self.said = None;
                        notes.push(StopNote::LineUp);
                    }
                }
                Ok(Some(ServerMessage::Response(r))) => {
                    let conn = self.conn;
                    let Some(i) = self
                        .sent
                        .iter()
                        .position(|s| s.conn == conn && r.id == Some(s.id))
                    else {
                        continue;
                    };
                    // A late answer (after "no answer" was said) only
                    // frees its place.
                    if self.sent.remove(i).reported {
                        continue;
                    }
                    notes.push(match r.into_result() {
                        Ok(v) => match serde_json::from_value::<EstopResult>(v) {
                            Ok(e) => StopNote::Answered(e),
                            Err(e) => StopNote::Refused(format!("bad answer: {e}")),
                        },
                        Err(e) => StopNote::Refused(e.to_string()),
                    });
                }
                Ok(Some(ServerMessage::Notification(_))) => {}
                // The daemon's side closed or reset the connection: what it
                // had not read is gone, so this connection's unanswered
                // stops will not act later.
                Err(e) => {
                    let conn = self.conn;
                    for s in self.sent.iter_mut().filter(|s| s.conn == conn) {
                        s.lost = true;
                    }
                    self.down(e.msg, false, now, &mut notes);
                    break;
                }
            }
        }
        if let Link::Hello { since, .. } = &self.link
            && now.saturating_duration_since(*since) >= HELLO_WAIT
        {
            self.down(
                format!("no hello from the daemon within {} s", HELLO_WAIT.as_secs()),
                false,
                now,
                &mut notes,
            );
        }
        for s in &mut self.sent {
            if !s.reported && now.saturating_duration_since(s.at) >= NO_ANSWER {
                s.reported = true;
                notes.push(StopNote::NoAnswer { lost: s.lost });
            }
        }
        // An earlier connection's stops can no longer be answered: kept
        // only until their "no answer" is said.
        let conn = self.conn;
        self.sent.retain(|s| s.conn == conn || !s.reported);
        notes
    }

    /// Send one `estop` now: [`StopNote::Sent`], or [`StopNote::NotSent`]
    /// when the line is not up, [`MAX_UNANSWERED`] wait for their answer,
    /// or the write fails or would block (then the line is down and that
    /// connection closed; nothing is kept to send later).
    pub fn send(&mut self, now: Instant) -> StopNote {
        let why_not = match &self.link {
            Link::Up { .. } => None,
            Link::Down {
                why, told: true, ..
            } => Some(format!("{NO_LINK}: {why}")),
            Link::Down { .. } => Some(NO_LINK.to_string()),
            Link::Connecting | Link::Hello { .. } => self.why_down().map(str::to_string),
        };
        if let Some(why) = why_not {
            return StopNote::NotSent { why };
        }
        let conn = self.conn;
        if self.sent.iter().filter(|s| s.conn == conn).count() >= MAX_UNANSWERED {
            return StopNote::NotSent {
                why: format!(
                    "the daemon has not answered the {MAX_UNANSWERED} stops already sent \
                     (they act when it reads again)"
                ),
            };
        }
        let r = match &mut self.link {
            Link::Up { t } => t.send(&Call::Estop),
            _ => {
                return StopNote::NotSent {
                    why: NO_LINK.into(),
                };
            }
        };
        match r {
            Ok(id) => {
                self.sent.push(Sent {
                    conn,
                    id,
                    at: now,
                    reported: false,
                    lost: false,
                });
                StopNote::Sent { at: now }
            }
            Err(e) => {
                // The input thread says the line went down. This side
                // closes the connection: what the daemon has not read
                // stays in its socket (the stops already sent included).
                let mut ignore = Vec::new();
                self.down(e.msg.clone(), false, now, &mut ignore);
                StopNote::NotSent { why: e.msg }
            }
        }
    }

    /// Why the line is down (`None`: up).
    pub fn why_down(&self) -> Option<&str> {
        match &self.link {
            Link::Down { why, .. } => Some(why),
            Link::Connecting => Some("no connection to the daemon yet (it has not accepted one)"),
            Link::Hello { .. } => Some("no hello from the daemon yet"),
            Link::Up { .. } => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kiseki_api::{Hello, Response};
    use kiseki_cli::client::Fail;
    use kiseki_time::Clock;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    fn t0() -> Instant {
        kiseki_time::World::new(1).now()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    // --- StopKeys ---------------------------------------------------------

    #[test]
    fn a_single_press_only_arms() {
        let t = t0();
        let mut k = StopKeys::new();
        assert_eq!(k.press(t), StopStep::Armed);
        assert!(k.armed(t));
        assert_eq!(k.armed_until(t), Some(t + StopKeys::WINDOW));
        // Long after: a press arms again, it does not fire.
        assert_eq!(k.press(t + ms(10_000)), StopStep::Armed);
    }

    #[test]
    fn a_second_press_within_the_window_fires() {
        let t = t0();
        let mut k = StopKeys::new();
        k.press(t);
        assert_eq!(k.press(t + ms(300)), StopStep::Fire);
    }

    /// The window's edge: 1.5 s exactly fires, 1.5 s + 1 ms arms again.
    #[test]
    fn the_window_edge() {
        let t = t0();
        let mut k = StopKeys::new();
        k.press(t);
        assert!(k.armed(t + ms(1500)));
        assert_eq!(k.press(t + ms(1500)), StopStep::Fire);
        let mut k = StopKeys::new();
        k.press(t);
        assert!(!k.armed(t + ms(1501)));
        assert_eq!(k.armed_until(t + ms(1501)), None);
        assert_eq!(k.press(t + ms(1501)), StopStep::Armed);
    }

    #[test]
    fn another_key_between_presses_disarms() {
        let t = t0();
        let mut k = StopKeys::new();
        k.press(t);
        k.other();
        assert!(!k.armed(t + ms(1)));
        assert_eq!(k.press(t + ms(200)), StopStep::Armed);
        assert_eq!(k.press(t + ms(400)), StopStep::Fire);
    }

    /// Each press after the first in a chain fires again, each measured
    /// from the one before (a held key's repeats fire too).
    #[test]
    fn every_further_press_in_a_chain_fires() {
        let t = t0();
        let mut k = StopKeys::new();
        assert_eq!(k.press(t), StopStep::Armed);
        assert_eq!(k.press(t + ms(1000)), StopStep::Fire);
        assert_eq!(k.press(t + ms(2000)), StopStep::Fire);
        assert_eq!(k.press(t + ms(3500)), StopStep::Fire);
        // Repeats every 33 ms.
        for i in 1..10 {
            assert_eq!(k.press(t + ms(3500 + 33 * i)), StopStep::Fire);
        }
    }

    // --- StopLine ---------------------------------------------------------

    /// A scripted transport: what it was sent, the messages it returns,
    /// whether a write fails.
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
            daemon: "0.1.0".into(),
            printer: "p".into(),
            instance: "i".into(),
            methods: vec![],
        })
    }

    /// A line whose connector succeeds while `reachable` holds, each
    /// connection a fresh wire (the latest is returned by `wire()`).
    struct Rig {
        reachable: Arc<Mutex<bool>>,
        wires: Arc<Mutex<Vec<Arc<Mutex<Wire>>>>>,
        hello: Arc<Mutex<bool>>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                reachable: Arc::new(Mutex::new(true)),
                wires: Arc::new(Mutex::new(Vec::new())),
                hello: Arc::new(Mutex::new(true)),
            }
        }
        fn line(&self, now: Instant) -> StopLine {
            let (r, w, h) = (
                self.reachable.clone(),
                self.wires.clone(),
                self.hello.clone(),
            );
            StopLine::new(
                Box::new(move || {
                    if !*r.lock().unwrap() {
                        return Err(Fail::no_daemon("connection refused"));
                    }
                    let wire = Arc::new(Mutex::new(Wire::default()));
                    if *h.lock().unwrap() {
                        wire.lock().unwrap().incoming.push_back(hello());
                    }
                    w.lock().unwrap().push(wire.clone());
                    Ok(Some(Box::new(Fake(wire)) as Box<dyn Transport + Send>))
                }),
                now,
            )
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

    #[test]
    fn the_line_comes_up_with_the_hello_and_sends_one_estop() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        assert!(!l.up());
        assert_eq!(l.tick(t), vec![StopNote::LineUp]);
        assert!(l.up());
        assert_eq!(l.send(t + ms(10)), StopNote::Sent { at: t + ms(10) });
        assert_eq!(rig.wire().lock().unwrap().sent, vec![Call::Estop]);
        // The answer.
        rig.wire()
            .lock()
            .unwrap()
            .incoming
            .push_back(ServerMessage::Response(Response {
                id: Some(1),
                result: Some(serde_json::json!({"halted": true, "pending": false, "dropped": 0})),
                error: None,
                seq: None,
            }));
        assert_eq!(
            l.tick(t + ms(60)),
            vec![StopNote::Answered(EstopResult {
                halted: true,
                pending: false,
                dropped: 0
            })]
        );
        // Answered: no "no answer" later.
        assert_eq!(l.tick(t + ms(5000)), vec![]);
    }

    /// A press while the line is down sends nothing, and nothing goes once
    /// it is back.
    #[test]
    fn a_stop_while_the_line_is_down_is_not_sent_ever() {
        let t = t0();
        let rig = Rig::new();
        *rig.reachable.lock().unwrap() = false;
        let mut l = rig.line(t);
        assert_eq!(
            l.tick(t),
            vec![],
            "down from the start: said once, by the caller's initial state"
        );
        assert!(!l.up());
        assert_eq!(
            l.send(t + ms(100)),
            StopNote::NotSent {
                why: NO_LINK.into()
            }
        );
        // Retried every second; once up, the earlier press stays unsent.
        *rig.reachable.lock().unwrap() = true;
        assert_eq!(l.tick(t + ms(500)), vec![], "not yet the retry time");
        assert_eq!(l.tick(t + ms(1000)), vec![StopNote::LineUp]);
        for i in 0..50 {
            l.tick(t + ms(1000 + 100 * i));
        }
        assert_eq!(rig.estops(), 0);
    }

    /// Connected without a hello is down: NOT sent.
    #[test]
    fn no_hello_yet_is_down() {
        let t = t0();
        let rig = Rig::new();
        *rig.hello.lock().unwrap() = false;
        let mut l = rig.line(t);
        assert_eq!(l.tick(t), vec![]);
        assert!(!l.up());
        assert_eq!(l.why_down(), Some("no hello from the daemon yet"));
        assert!(matches!(l.send(t + ms(10)), StopNote::NotSent { .. }));
        assert_eq!(rig.estops(), 0);
        // The hello never comes: dropped after 10 s and tried again.
        assert_eq!(
            l.tick(t + HELLO_WAIT),
            vec![StopNote::LineDown(
                "no hello from the daemon within 10 s".into()
            )]
        );
        *rig.hello.lock().unwrap() = true;
        assert_eq!(l.tick(t + HELLO_WAIT + RETRY), vec![StopNote::LineUp]);
        assert_eq!(rig.estops(), 0);
    }

    #[test]
    fn a_failed_write_is_not_sent_and_the_line_goes_down() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        rig.wire().lock().unwrap().write_fails = true;
        assert_eq!(
            l.send(t + ms(5)),
            StopNote::NotSent {
                why: "broken pipe".into()
            }
        );
        assert!(!l.up());
        assert_eq!(rig.estops(), 0);
    }

    /// Delta review D1: a failed write closes the connection, but a stop
    /// already sent on it still gets its "no answer" at its 2 s (this side
    /// closed it: what the daemon has not read stays in its socket).
    #[test]
    fn a_failed_write_keeps_the_no_answer_of_the_stops_already_sent() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        assert_eq!(l.send(t), StopNote::Sent { at: t });
        rig.wire().lock().unwrap().write_fails = true;
        assert!(matches!(l.send(t + ms(100)), StopNote::NotSent { .. }));
        assert!(!l.up());
        *rig.reachable.lock().unwrap() = false;
        assert_eq!(l.tick(t + ms(1999)), vec![]);
        assert_eq!(
            l.tick(t + ms(2000)),
            vec![StopNote::NoAnswer { lost: false }]
        );
        assert_eq!(l.tick(t + ms(5000)), vec![]);
    }

    /// Delta review finding 1: the daemon's side resets the connection
    /// after a stop was sent and before its answer: the stop's "no answer"
    /// says the connection is gone (it will not act later); on a
    /// connection still up it says it may act later.
    #[test]
    fn a_stop_whose_connection_the_daemon_lost_is_said_lost() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        assert_eq!(l.send(t), StopNote::Sent { at: t });
        rig.wire().lock().unwrap().read_fails = true;
        assert_eq!(
            l.tick(t + ms(500)),
            vec![StopNote::LineDown("closed".into())]
        );
        *rig.reachable.lock().unwrap() = false;
        assert_eq!(
            l.tick(t + ms(2000)),
            vec![StopNote::NoAnswer { lost: true }]
        );
        // Up, unanswered: not lost.
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        l.send(t);
        assert_eq!(
            l.tick(t + ms(2000)),
            vec![StopNote::NoAnswer { lost: false }]
        );
    }

    /// Delta review finding 3: a reason other than a daemon that is not
    /// there (an API version that does not match, a connect helper that
    /// failed) is said once, not at every retry, and a press gives it.
    #[test]
    fn a_line_that_cannot_come_up_says_why_once() {
        let t = t0();
        // The daemon speaks another API version.
        let rig = Rig::new();
        *rig.hello.lock().unwrap() = false;
        let mut l = rig.line(t);
        let mut notes = Vec::new();
        // Ticks every 250 ms; the last one leaves the line down.
        for i in 0..49 {
            if i > 0 {
                let ServerMessage::Hello(mut h) = hello() else {
                    panic!("a hello")
                };
                h.api = API_VERSION + 1;
                rig.wire()
                    .lock()
                    .unwrap()
                    .incoming
                    .push_back(ServerMessage::Hello(h));
            }
            notes.extend(l.tick(t + ms(250 * i)));
        }
        assert!(rig.wires.lock().unwrap().len() > 5, "retried");
        let why = format!(
            "the daemon speaks API version {}, this client {API_VERSION}",
            API_VERSION + 1
        );
        assert_eq!(notes, vec![StopNote::LineDown(why.clone())]);
        assert_eq!(
            l.send(t + ms(12_600)),
            StopNote::NotSent {
                why: format!("{NO_LINK}: {why}")
            }
        );
        // A connect that fails for another reason than "no daemon".
        let mut l = StopLine::new(
            Box::new(|| {
                Err(Fail::failed(
                    "ks-tui-stop-connect: the attempt ended without a result",
                ))
            }),
            t,
        );
        let mut notes = Vec::new();
        for i in 0..20 {
            notes.extend(l.tick(t + ms(250 * i)));
        }
        assert_eq!(
            notes,
            vec![StopNote::LineDown(
                "ks-tui-stop-connect: the attempt ended without a result".into()
            )]
        );
        let n = l.send(t + ms(5000));
        assert!(
            matches!(&n, StopNote::NotSent { why } if why.ends_with("ended without a result")),
            "{n:?}"
        );
    }

    #[test]
    fn a_lost_line_says_so_and_reconnects() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        rig.wire().lock().unwrap().read_fails = true;
        assert_eq!(
            l.tick(t + ms(25)),
            vec![StopNote::LineDown("closed".into())]
        );
        assert!(matches!(l.send(t + ms(30)), StopNote::NotSent { .. }));
        assert_eq!(l.tick(t + ms(25) + RETRY), vec![StopNote::LineUp]);
    }

    #[test]
    fn no_answer_in_2_s_is_reported_once_and_nothing_is_resent() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        l.send(t);
        assert_eq!(l.tick(t + ms(1999)), vec![]);
        assert_eq!(
            l.tick(t + ms(2000)),
            vec![StopNote::NoAnswer { lost: false }]
        );
        assert_eq!(l.tick(t + ms(9000)), vec![]);
        assert_eq!(rig.estops(), 1);
        // A late answer to it is ignored.
        rig.wire()
            .lock()
            .unwrap()
            .incoming
            .push_back(ServerMessage::Response(Response {
                id: Some(1),
                result: Some(serde_json::json!({"halted": true, "pending": false, "dropped": 0})),
                error: None,
                seq: None,
            }));
        assert_eq!(l.tick(t + ms(9100)), vec![]);
    }

    #[test]
    fn an_error_answer_is_reported() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        l.send(t);
        rig.wire()
            .lock()
            .unwrap()
            .incoming
            .push_back(ServerMessage::Response(Response {
                id: Some(1),
                result: None,
                error: Some(kiseki_api::ApiError {
                    code: kiseki_api::ErrorCode::Refused,
                    message: "boom".into(),
                    summary: None,
                    data: None,
                }),
                seq: None,
            }));
        let n = l.tick(t + ms(50));
        assert!(
            matches!(&n[..], [StopNote::Refused(m)] if m.contains("boom")),
            "{n:?}"
        );
    }

    /// Every fire is its own request.
    #[test]
    fn each_send_is_its_own_estop() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        l.send(t);
        l.send(t + ms(100));
        l.send(t + ms(200));
        assert_eq!(rig.estops(), 3);
    }
    fn halted_answer(id: u64) -> ServerMessage {
        ServerMessage::Response(Response {
            id: Some(id),
            result: Some(serde_json::json!({"halted": true, "pending": false, "dropped": 0})),
            error: None,
            seq: None,
        })
    }

    /// Review finding 2 (rv-1): ids start at 1 again on every connection.
    /// An answer on a new connection is not matched to the old one's
    /// entry: the old stop is "no answer" at its 2 s, the new answered
    /// one never is.
    #[test]
    fn an_answer_on_a_new_connection_is_not_matched_to_the_old_one() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        assert_eq!(l.send(t), StopNote::Sent { at: t }); // id 1 on wire A
        rig.wire().lock().unwrap().read_fails = true; // A lost before its answer
        l.tick(t + ms(100));
        assert!(!l.up());
        assert_eq!(l.tick(t + ms(1100)), vec![StopNote::LineUp]); // wire B
        assert_eq!(l.send(t + ms(1200)), StopNote::Sent { at: t + ms(1200) }); // id 1 on B
        rig.wire()
            .lock()
            .unwrap()
            .incoming
            .push_back(halted_answer(1));
        let a = l.tick(t + ms(1250));
        assert!(matches!(a[..], [StopNote::Answered(_)]), "{a:?}");
        let at_2 = l.tick(t + ms(2000));
        let at_32 = l.tick(t + ms(3200));
        assert_eq!(
            (at_2, at_32),
            (vec![StopNote::NoAnswer { lost: true }], vec![]),
            "(notes at 2.0 s, notes at 3.2 s)"
        );
    }

    /// Review finding 1: at most [`MAX_UNANSWERED`] stops wait for their
    /// answer on one connection; a press beyond them is NOT sent (and
    /// never later). An answer, late ones too, frees a place.
    #[test]
    fn unanswered_stops_are_capped() {
        let t = t0();
        let rig = Rig::new();
        let mut l = rig.line(t);
        l.tick(t);
        for i in 0..MAX_UNANSWERED as u64 {
            assert_eq!(l.send(t + ms(i)), StopNote::Sent { at: t + ms(i) });
        }
        let n = l.send(t + ms(10));
        assert!(
            matches!(&n, StopNote::NotSent { why } if why.contains("has not answered the 4 stops")),
            "{n:?}"
        );
        assert_eq!(rig.estops(), MAX_UNANSWERED);
        // Past "no answer", they still hold their places.
        assert_eq!(l.tick(t + ms(2100)).len(), MAX_UNANSWERED);
        assert!(matches!(l.send(t + ms(2200)), StopNote::NotSent { .. }));
        // A late answer frees one (and is not reported: "no answer" was).
        rig.wire()
            .lock()
            .unwrap()
            .incoming
            .push_back(halted_answer(2));
        assert_eq!(l.tick(t + ms(3000)), vec![]);
        assert_eq!(l.send(t + ms(3100)), StopNote::Sent { at: t + ms(3100) });
        assert!(matches!(l.send(t + ms(3200)), StopNote::NotSent { .. }));
        assert_eq!(rig.estops(), MAX_UNANSWERED + 1);
        // A new connection starts with no stop waiting.
        rig.wire().lock().unwrap().read_fails = true;
        l.tick(t + ms(3300));
        l.tick(t + ms(4300));
        assert!(l.up());
        assert_eq!(l.send(t + ms(4400)), StopNote::Sent { at: t + ms(4400) });
    }

    /// Review finding 1: a connect that does not finish (a daemon that
    /// never accepts) leaves the line down without blocking; a press then
    /// is NOT sent, with why; once the connect ends the line comes up.
    #[test]
    fn a_connect_that_does_not_finish_never_blocks_and_sends_nothing() {
        let t = t0();
        let done = Arc::new(Mutex::new(false));
        let calls = Arc::new(Mutex::new(0));
        let (d2, c2) = (done.clone(), calls.clone());
        let wire = Arc::new(Mutex::new(Wire::default()));
        wire.lock().unwrap().incoming.push_back(hello());
        let w2 = wire.clone();
        let mut l = StopLine::new(
            Box::new(move || {
                *c2.lock().unwrap() += 1;
                if *d2.lock().unwrap() {
                    Ok(Some(Box::new(Fake(w2.clone())) as Box<dyn Transport + Send>))
                } else {
                    Ok(None)
                }
            }),
            t,
        );
        for i in 0..100 {
            assert_eq!(l.tick(t + ms(25 * i)), vec![]);
        }
        assert!(!l.up());
        let n = l.send(t + ms(2500));
        assert!(
            matches!(&n, StopNote::NotSent { why } if why.contains("has not accepted")),
            "{n:?}"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            100,
            "polled every tick, never restarted"
        );
        *done.lock().unwrap() = true;
        assert_eq!(l.tick(t + ms(2600)), vec![StopNote::LineUp]);
        assert!(
            wire.lock().unwrap().sent.is_empty(),
            "the earlier press stays unsent"
        );
    }
    // --- Real sockets: a daemon that does not read -------------------------

    fn sock_path(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ks-tui-stop-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("k.sock")
    }

    /// A "daemon" on `path` that accepts one connection, says hello, and
    /// never reads (as one stopped with SIGSTOP right after its hello).
    /// It holds the connection until `stop` is set (at most 20 s).
    fn silent_daemon(clock: &Clock, path: &std::path::Path, stop: Arc<AtomicBool>) {
        use std::io::Write as _;
        let l = std::os::unix::net::UnixListener::bind(path).unwrap();
        let c = clock.clone();
        clock
            .spawn_daemon("silent-daemon", move || {
                let (mut s, _) = l.accept().unwrap();
                s.write_all((hello().to_line() + "\n").as_bytes()).unwrap();
                for _ in 0..2000 {
                    if stop.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    c.sleep(ms(10));
                }
            })
            .unwrap();
    }

    use std::sync::atomic::AtomicBool;

    /// Review finding 1: on the stop line's socket (non-blocking), a write
    /// to a daemon that does not read fails at once once its buffer is full
    /// instead of blocking for good (a few hundred writes; the cap keeps
    /// the stop line far from that, this is the bound behind it), and a
    /// poll returns at once.
    #[test]
    fn a_write_to_a_daemon_that_does_not_read_fails_at_once() {
        let clock = Clock::real();
        let path = sock_path("write");
        let stop = Arc::new(AtomicBool::new(false));
        silent_daemon(&clock, &path, stop.clone());
        let mut t = SocketTransport::connect(&path).unwrap();
        t.set_nonblocking().unwrap();
        let mut failed = None;
        for i in 0..100_000 {
            let t0 = clock.now();
            let r = t.send(&Call::Estop);
            let took = clock.elapsed(t0);
            assert!(took < ms(100), "write {i} blocked {took:?}");
            if let Err(e) = r {
                failed = Some((i, e));
                break;
            }
        }
        let t0 = clock.now();
        for _ in 0..100 {
            let _ = t.poll(ms(50));
        }
        assert!(clock.elapsed(t0) < ms(100), "polls waited");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let Some((i, e)) = failed else {
            panic!("the socket never filled")
        };
        assert!(e.msg.contains("not reading"), "{e:?}");
        assert!(i > MAX_UNANSWERED, "{i}");
    }

    /// Delta review D2: the transport the stop line's own connector gives
    /// never waits: against a daemon that reads nothing, writes go on
    /// past what fits in the socket and fail at once (a blocking socket
    /// would wait for good there), and a poll returns at once. Bounded: the
    /// writes run on a helper thread, given at most 10 s.
    #[test]
    fn the_stop_lines_connector_gives_a_socket_that_never_waits() {
        let clock = Clock::real();
        let path = sock_path("connector");
        let stop = Arc::new(AtomicBool::new(false));
        silent_daemon(&clock, &path, stop.clone());
        let mut connect = socket_connector(&clock, path);
        let mut t = None;
        for _ in 0..400 {
            if let Some(c) = connect().unwrap() {
                t = Some(c);
                break;
            }
            clock.sleep(ms(5));
        }
        let mut t = t.expect("connected");
        let (tx, rx) = std::sync::mpsc::channel();
        let c = clock.clone();
        clock
            .spawn_daemon("writer", move || {
                let t0 = c.now();
                let mut r = None;
                for i in 0..100_000u32 {
                    if let Err(e) = t.send(&Call::Estop) {
                        r = Some((i, e.msg));
                        break;
                    }
                }
                let wrote = c.elapsed(t0);
                let t1 = c.now();
                let _ = t.poll(Duration::from_secs(1));
                let _ = tx.send((r, wrote, c.elapsed(t1)));
            })
            .unwrap();
        let mut got = None;
        for _ in 0..1000 {
            if let Ok(v) = rx.try_recv() {
                got = Some(v);
                break;
            }
            clock.sleep(ms(10));
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let (r, wrote, polled) = got.expect("the writes blocked (the socket waits)");
        let (i, msg) = r.expect("the socket never filled");
        assert!(msg.contains("not reading"), "{msg}");
        assert!(i > MAX_UNANSWERED as u32, "{i}");
        assert!(wrote < Duration::from_secs(5), "{wrote:?}");
        assert!(polled < ms(100), "a poll waited {polled:?}");
    }

    /// Review finding 1, as the input thread meets it: on the real
    /// connector, with a daemon that said hello and then reads nothing,
    /// every step of the input thread returns at once, keys still go
    /// through, the first presses are sent and the ones past the cap are
    /// NOT sent.
    #[test]
    fn the_input_thread_never_blocks_on_a_daemon_that_does_not_read() {
        use crate::input::{InEvent, InputCore, ToMain};
        use kiseki_cli::editor::Key;
        use kiseki_cli::term::TermEvent;
        let clock = Clock::real();
        let path = sock_path("input");
        let stop = Arc::new(AtomicBool::new(false));
        silent_daemon(&clock, &path, stop.clone());
        let mut core = InputCore::new(StopLine::new(socket_connector(&clock, path), clock.now()));
        let mut step = |ev: Option<InEvent>| {
            let t0 = clock.now();
            let out = core.step(ev, clock.now());
            assert!(clock.elapsed(t0) < ms(500), "a step blocked");
            out
        };
        let mut up = false;
        for _ in 0..200 {
            if step(None).contains(&ToMain::Stop(StopNote::LineUp)) {
                up = true;
                break;
            }
            clock.sleep(ms(5));
        }
        assert!(up, "the line did not come up");
        let mut sent = 0;
        let mut not_sent = 0;
        for _ in 0..50 {
            for m in step(Some(InEvent::StopKey)) {
                match m {
                    ToMain::Stop(StopNote::Sent { .. }) => sent += 1,
                    ToMain::Stop(StopNote::NotSent { .. }) => not_sent += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(sent, MAX_UNANSWERED);
        assert_eq!(not_sent, 49 - MAX_UNANSWERED);
        let k = step(Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('q'))))));
        assert!(
            k.iter()
                .any(|m| matches!(m, ToMain::Term(TermEvent::Key(Key::Char('q')), _))),
            "{k:?}"
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
