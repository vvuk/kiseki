// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The screens' side of the other threads, on the loop's thread: the
//! session's and the stop's messages applied to the Slint model, the
//! screens' requests handed to the session, and where the stop is drawn
//! handed to the touch thread: once when the view is made (the place is
//! layout arithmetic of the window's size, known before any frame), and
//! again after any frame that moved it.
//!
//! What the line under the top bar says, most important first:
//! 1. the touch thread ended: the stop does not work (red, stays);
//! 2. a stop that was NOT sent, had no answer or was refused (red, with
//!    a close button; a later stop sent clears it);
//! 3. no touch input: the stop cannot be tapped (amber, until the
//!    device is back);
//! 4. a request the daemon refused (amber, closable);
//! 5. the stop's own connection down while the session is up (amber);
//! 6. the session's connection lost (amber).
//!
//! The guard next to the stop (from the touch thread) disables Recover
//! and the line's close button while it is on.
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiseki_api::Summary;
use slint::ComponentHandle as _;

use crate::model;
use crate::msg::{Link, Request, SessionUi, StopUi, UiMsg};
use crate::platform::Shell;
use crate::session::Requests;
use crate::taps::Area;
use crate::touch::Touches;
use crate::ui;

/// The text of a stop that was not sent (proposal section 8).
pub const NOT_SENT: &str = "Emergency stop NOT sent. The printer was NOT stopped.";
/// The text when the touch thread has ended.
pub const STOP_DEAD: &str = "The emergency stop on this screen is NOT working.";
/// The text while there is no touch input.
pub const NO_TOUCH: &str = "No touch input: the stop cannot be tapped.";

#[derive(Debug, Default)]
struct Lines {
    /// The stop's red line: (text, detail).
    stop: Option<(String, String)>,
    /// A refused request: (text, detail).
    refused: Option<(String, String)>,
    /// The stop's connection is down: why (`None`: up, or not known yet).
    line_down: Option<String>,
    /// The session's connection.
    link: Option<Link>,
    /// No touch input.
    no_touch: bool,
    /// The touch thread ended.
    ended: bool,
}

/// Applies the messages to the screens.
pub struct View {
    lines: Rc<RefCell<Lines>>,
    touches: Option<Arc<Touches>>,
    area: Area,
}

impl View {
    /// Connect the screens' callbacks: requests to `requests` (none: the
    /// fixture, nothing is sent), and the stop's place to `touches`.
    pub fn new(
        app: &ui::App,
        requests: Option<Arc<Requests>>,
        touches: Option<Arc<Touches>>,
    ) -> View {
        let lines = Rc::new(RefCell::new(Lines::default()));
        let a = app.global::<ui::Actions>();
        for (r, set) in [
            (Request::Recover, 0),
            (Request::Pause, 1),
            (Request::Resume, 2),
        ] {
            let q = requests.clone();
            let f = move || {
                if let Some(q) = &q {
                    q.ask(r);
                }
            };
            match set {
                0 => a.on_recover(f),
                1 => a.on_pause(f),
                _ => a.on_resume(f),
            }
        }
        let l = lines.clone();
        let weak = app.as_weak();
        app.global::<ui::Notice>().on_close(move || {
            {
                let mut l = l.borrow_mut();
                if l.stop.is_some() {
                    l.stop = None;
                } else {
                    l.refused = None;
                }
            }
            if let Some(app) = weak.upgrade() {
                show_lines(&app, &l.borrow());
            }
        });
        model::waiting(&app.global::<ui::Printer>(), None);
        let mut v = View {
            lines,
            touches,
            area: Area::default(),
        };
        // The stop's place before the first frame: a touch thread that
        // runs before the loop draws already knows it.
        v.publish_area(app);
        v
    }

    /// Hand the stop's place to the touch thread when it changed.
    fn publish_area(&mut self, app: &ui::App) {
        let a = Area {
            x: app.get_stop_x(),
            y: app.get_stop_y(),
            w: app.get_stop_w(),
            h: app.get_stop_h(),
        };
        if a != self.area {
            self.area = a;
            if let Some(t) = &self.touches {
                t.area(a);
            }
        }
    }

    fn stop(&mut self, app: &ui::App, s: StopUi) {
        let mut l = self.lines.borrow_mut();
        match s {
            StopUi::Armed(a) => app.global::<ui::Stop>().set_armed(a),
            StopUi::Guard(g) => app.global::<ui::Stop>().set_guard(g),
            StopUi::Touch(up) => l.no_touch = !up,
            StopUi::Ended => {
                l.ended = true;
                let st = app.global::<ui::Stop>();
                st.set_armed(false);
                st.set_unavailable(true);
            }
            StopUi::Line { up, why } => {
                l.line_down = if up {
                    None
                } else {
                    Some(why.unwrap_or_default())
                };
            }
            StopUi::Sent => l.stop = None,
            StopUi::NotSent { why } => l.stop = Some((NOT_SENT.into(), why)),
            StopUi::Answered(r) => {
                if !r.halted && !r.pending {
                    l.stop = Some((
                        "Emergency stop: ks-printer has no machine to halt.".into(),
                        "No device is connected.".into(),
                    ));
                }
            }
            StopUi::Refused(e) => {
                l.stop = Some(("Emergency stop refused by ks-printer.".into(), e));
            }
            StopUi::NoAnswer { lost } => {
                l.stop = Some(if lost {
                    (
                        "Emergency stop NOT received: the connection closed.".into(),
                        "The printer was NOT stopped.".into(),
                    )
                } else {
                    (
                        "Emergency stop sent, no answer from ks-printer.".into(),
                        "It acts when ks-printer reads it.".into(),
                    )
                });
            }
        }
    }

    fn session(&mut self, app: &ui::App, s: SessionUi) {
        let p = app.global::<ui::Printer>();
        let session = app.global::<ui::Session>();
        let ink = app.global::<ui::Ink>();
        match s {
            SessionUi::Link(link) => {
                match &link {
                    Link::Waiting { why } => {
                        session.set_link(ui::LinkState::Waiting);
                        model::waiting(&p, why.as_deref());
                        app.global::<ui::Halt>().set_shown(false);
                    }
                    Link::Up { .. } => {
                        session.set_link(ui::LinkState::Up);
                        ink.set_stale(false);
                    }
                    Link::Lost { .. } => {
                        session.set_link(ui::LinkState::Lost);
                        ink.set_stale(true);
                        model::lost(&p);
                    }
                }
                let mut l = self.lines.borrow_mut();
                // A refused request belongs to the connection it was on.
                if !matches!(link, Link::Up { .. }) {
                    l.refused = None;
                }
                l.link = Some(link);
            }
            SessionUi::State(doc) => {
                model::apply(&doc, &p);
                let h = app.global::<ui::Halt>();
                let halted = matches!(doc.summary, Summary::Faulted);
                h.set_shown(halted);
                if halted {
                    let reason = doc
                        .machine
                        .as_ref()
                        .and_then(|m| m.reason.clone())
                        .unwrap_or_default();
                    h.set_title(
                        if reason.is_empty() {
                            "Halted".to_string()
                        } else {
                            format!("Halted: {reason}")
                        }
                        .into(),
                    );
                    h.set_detail(
                        "Heaters and motors are off. Recover clears the halt; then home again."
                            .into(),
                    );
                }
            }
            SessionUi::Refused { what, why } => {
                self.lines.borrow_mut().refused = Some((format!("{what}: not done."), why));
            }
        }
    }
}

fn show_lines(app: &ui::App, l: &Lines) {
    let n = app.global::<ui::Notice>();
    let up = matches!(l.link, Some(Link::Up { .. }));
    let (kind, text, detail, closable) = if l.ended {
        (
            ui::NoticeKind::Fault,
            STOP_DEAD.to_string(),
            "Its touch handling ended. Stop the printer another way.".to_string(),
            false,
        )
    } else if let Some((t, d)) = &l.stop {
        (ui::NoticeKind::Fault, t.clone(), d.clone(), true)
    } else if l.no_touch {
        (
            ui::NoticeKind::Warn,
            NO_TOUCH.to_string(),
            "No touch screen found, or it was lost; looking for it.".to_string(),
            false,
        )
    } else if let Some((t, d)) = &l.refused {
        (ui::NoticeKind::Warn, t.clone(), d.clone(), true)
    } else if let (true, Some(why)) = (up, &l.line_down) {
        (
            ui::NoticeKind::Warn,
            "The emergency stop has no connection to ks-printer.".to_string(),
            why.clone(),
            false,
        )
    } else if let Some(Link::Lost { why }) = &l.link {
        (
            ui::NoticeKind::Warn,
            "No connection to ks-printer; trying again.".to_string(),
            why.clone(),
            false,
        )
    } else {
        (ui::NoticeKind::None, String::new(), String::new(), false)
    };
    n.set_kind(kind);
    n.set_text(text.into());
    n.set_detail(detail.into());
    n.set_closable(closable);
}

impl Shell for View {
    fn message(&mut self, app: &ui::App, m: UiMsg) {
        match m {
            UiMsg::Stop(s) => self.stop(app, s),
            UiMsg::Session(s) => self.session(app, s),
        }
        show_lines(app, &self.lines.borrow());
    }

    fn drawn(&mut self, app: &ui::App) {
        self.publish_area(app);
    }
}
