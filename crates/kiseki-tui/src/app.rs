// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The main thread's side of `ks-tui`: the [`App`] is the console
//! runner's front end ([`Front`]). It takes the terminal events and the
//! stop's notes from the input thread, keeps the [`Screen`] and draws it.

use crate::ask::{Answer, Target};
use crate::console_tab::log_height;
use crate::dashboard::{self, Press};
use crate::field::{FieldStep, FieldUse};
use crate::held::{Held, Pass, RUN};
use crate::input::ToMain;
use crate::mouse::{ChipSpot, Hit, Hits, LastClick, Mouse, MouseKind};
use crate::oper::OpEnd;
use crate::panel::{Effect, KeyId, PanelId, Plate, Req, UploadView};
use crate::panels::job_key;
use crate::rules;
use crate::shell::{self, NOTE_FOR, Note, Popup, Screen, Session, Tab, board_in};
use crate::stop::StopNote;
use crate::upload::{Port, Upload};
use kiseki_api::{Call, Event, Hello, StateDoc, text};
use kiseki_cli::console::{AnswerError, Front, Input, Kind};
use kiseki_cli::editor::{self, Action, ConsoleCompleter, Key};
use kiseki_cli::term::{self, TermEvent};
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::Backend;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// A second `machine.abort` goes out this long after the first while the
/// first is unanswered (it may have been lost); before that, one at a time
/// as every method. Once an abort of our operation is answered, none
/// further goes out for it ([`crate::oper::Op::abort_answered`]).
pub const ABORT_AGAIN: Duration = Duration::from_secs(1);

/// Where the main thread's events come from: the input thread's channel
/// (a script in tests).
pub trait Inbox {
    /// The next message, if one is there (never blocks).
    fn next(&mut self) -> Option<ToMain>;
}

impl Inbox for Receiver<ToMain> {
    fn next(&mut self) -> Option<ToMain> {
        match self.try_recv() {
            Ok(m) => Some(m),
            Err(TryRecvError::Empty) => None,
            // The input thread is gone (it says why first when it can).
            Err(TryRecvError::Disconnected) => Some(ToMain::Ended("it stopped".into())),
        }
    }
}

/// The running command that changes `heater.last`, and each heater's
/// control.
type HeatState = (Option<String>, Vec<(String, Option<String>)>);

/// The TUI's main-thread state over a ratatui back end.
pub struct App<B: Backend> {
    term: Terminal<B>,
    /// Terminal graphics ([`crate::gfx`]).
    pub gfx: crate::gfx::Gfx,
    /// Where images and queries are written (the terminal; tests: a
    /// buffer), after each frame.
    pub raw: Box<dyn std::io::Write>,
    /// Where pictures are written without blocking (the terminal opened
    /// again, non-blocking); `None`: through [`App::raw`].
    pub pic_out: Option<Box<dyn crate::gfx::PicOut>>,
    /// A picture was cut short: its string terminator is written before
    /// anything else.
    pic_cut: bool,
    /// The window's size in pixels, as the kernel has it (`None`: not
    /// told; tests: what they set).
    pub window_px: Box<dyn FnMut() -> Option<(u16, u16)>>,
    /// What is shown.
    pub screen: Screen,
    comp: ConsoleCompleter,
    inbox: Box<dyn Inbox>,
    sig: Option<Arc<AtomicBool>>,
    /// Set when a signal was taken: the process ends within
    /// [`EXIT_GRACE`] whatever the terminal does ([`exit_watch`]).
    leaving: Arc<AtomicBool>,
    hist: Option<PathBuf>,
    clock: Clock,
    /// The log view's height at the last draw.
    view_h: usize,
    /// The daemon's instance last connected to.
    instance: Option<String>,
    /// The session is up since then.
    up_since: Option<Instant>,
    /// Put the real terminal back on drop.
    real: bool,
    /// The input thread ended: why.
    ended: Option<String>,
    /// The last log line is this "stop not sent" line, said this many
    /// times (a repeat counts there instead of adding a line).
    not_sent: Option<(String, usize)>,
    /// The panels' requests waiting for their answer: tag -> (panel,
    /// what, method).
    pending: HashMap<u64, (PanelId, String, &'static str)>,
    /// The next request's tag.
    next_tag: u64,
    /// The last event of each key that moves or adjusts.
    held: Held,
    /// Enter's last event while its run goes on (`None`: another key came
    /// since) ([`App::key`], rule 1).
    enter_last: Option<Instant>,
    /// The mode (field, question, line) last opened, its opening key and
    /// when ([`App::key`], rule 2).
    guard: Option<Guard>,
    /// The machine was halted at the last check of the open field.
    was_halted: bool,
    /// Where uploads go.
    pub port: Port,
    /// The upload under way.
    upload: Option<Upload>,
    /// Uploads stopped with `x` whose thread has not ended yet: their end
    /// is said under their own name, never as another upload's.
    abandoned: Vec<Upload>,
    /// The session (by its start) `macros.list` was asked in.
    macros_asked: Option<Instant>,
    /// The session (by its start) `files.list` was asked in (`None`
    /// again after an upload: the list is read again).
    files_asked: Option<Instant>,
    /// The job key `job.objects` was asked for.
    plate_asked: Option<(String, u32)>,
    /// The session (by its start) `resonance.last` was asked in (`None`
    /// again when a resonance measurement ends: read again).
    res_asked: Option<Instant>,
    /// The session `heater.last` was asked in (`None`: due again).
    heat_seen: Option<Instant>,
    /// What `heater.last` was read for: the command running that changes
    /// it, and each heater's control.
    heat_state: Option<HeatState>,
    /// The daemon's running command as last seen beside an operation
    /// followed ([`App::check_op`]).
    op_method: Option<String>,
    /// When the last `machine.abort` was sent ([`ABORT_AGAIN`]).
    last_abort: Option<Instant>,
    /// The `machine.abort` requests sent for an operation (ours, or ours
    /// whose connection dropped), unanswered: tag -> the operation's id.
    abort_for: HashMap<u64, u64>,
    /// The run of the key (Ctrl-C or `x`) that aborted our operation
    /// ([`App::key`], rule 3).
    abort_run: Option<AbortRun>,
    /// Where the Monitor tab's feed is (`None`: no monitor configured).
    mon_cfg: Option<crate::feed::FeedConfig>,
    /// The feed's waits.
    pub feed_timing: crate::feed::Timing,
    /// How the feed connects (TCP; tests: in memory).
    pub feed_connector: crate::feed::Connector,
    /// The feed's thread, from the first time the Monitor tab is shown.
    feed: Option<crate::feed::Feed>,
    /// What each cell of the last drawn frame was (a click is resolved
    /// against it).
    hits: Hits,
    /// The STOP chip's cells, published after each draw for the input
    /// thread.
    chip: Arc<ChipSpot>,
    /// The last click (a double click zooms).
    last_click: LastClick,
}

/// Records taken from the feed per poll at most (the feed thread takes
/// at most [`crate::feed::MAX_RATE`] a second once its backlog is in).
pub const FEED_DRAIN: usize = 400;

impl<B: Backend> App<B> {
    /// Over a terminal and an inbox (tests: a `TestBackend`).
    pub fn with(term: Terminal<B>, inbox: Box<dyn Inbox>, screen: Screen, clock: Clock) -> App<B> {
        App {
            term,
            gfx: crate::gfx::Gfx::off("not started"),
            raw: Box::new(std::io::sink()),
            pic_out: None,
            pic_cut: false,
            window_px: Box::new(|| None),
            screen,
            comp: term::completer(),
            inbox,
            sig: None,
            leaving: Arc::new(AtomicBool::new(false)),
            hist: None,
            clock,
            view_h: 1,
            instance: None,
            up_since: None,
            real: false,
            ended: None,
            not_sent: None,
            pending: HashMap::new(),
            next_tag: 1,
            held: Held::default(),
            enter_last: None,
            guard: None,
            was_halted: false,
            // No address until the caller gives one (`ks-tui` its
            // `--http`): a test never uploads to a real daemon's port.
            port: Port {
                addr: String::new(),
                token: None,
            },
            upload: None,
            abandoned: Vec::new(),
            macros_asked: None,
            files_asked: None,
            plate_asked: None,
            res_asked: None,
            heat_seen: None,
            heat_state: None,
            op_method: None,
            last_abort: None,
            abort_for: HashMap::new(),
            abort_run: None,
            mon_cfg: None,
            feed_timing: crate::feed::Timing::default(),
            feed_connector: crate::feed::tcp(),
            feed: None,
            hits: Hits::default(),
            chip: ChipSpot::new(),
            last_click: LastClick::default(),
        }
    }

    /// The STOP chip's cells go to `spot` after each draw (the input
    /// thread's).
    pub fn share_chip(&mut self, spot: Arc<ChipSpot>) {
        self.chip = spot;
    }

    /// The targets of the last drawn frame.
    pub fn hits(&self) -> &Hits {
        &self.hits
    }

    /// Where the Monitor tab's feed is (`None`: no monitor configured).
    /// Its connection starts the first time the tab is shown.
    /// Set [`App::port`] first: a feed at another address than its own is
    /// said on the tab.
    pub fn set_monitor(&mut self, cfg: Option<crate::feed::FeedConfig>) {
        let mon = &mut self.screen.extra.mon;
        mon.url = cfg.as_ref().map(|c| c.target.to_string());
        mon.other_addr = cfg.as_ref().is_some_and(|c| {
            !self.port.addr.is_empty()
                && kiseki_cli::monitor_cmd::Target::parse(&self.port.addr)
                    .map_or(true, |t| t.addr != c.target.addr)
        });
        mon.cred = match cfg.as_ref().and_then(|c| c.credential.as_deref()) {
            None => crate::monitor::Cred::None,
            Some(c) if kiseki_api::is_default_credential(c) => crate::monitor::Cred::Default,
            Some(_) => crate::monitor::Cred::Given,
        };
        self.mon_cfg = cfg;
        self.feed = None;
    }

    /// Start the feed once the Monitor tab is shown; take what it gave.
    /// Never blocks: the feed's thread connects and reads.
    fn sync_feed(&mut self) {
        let now = self.clock.now();
        if self.feed.is_none()
            && self.screen.tab == Tab::Monitor
            && let Some(cfg) = self.mon_cfg.clone()
        {
            match crate::feed::spawn_with(
                &self.clock,
                cfg,
                self.feed_timing,
                self.feed_connector.clone(),
            ) {
                Ok(f) => self.feed = Some(f),
                Err(e) => {
                    self.screen.extra.mon.link = crate::feed::Link::Retrying {
                        why: format!("the monitor's thread did not start: {e}"),
                        next: now,
                    };
                    self.mon_cfg = None;
                }
            }
        }
        let Some(f) = &self.feed else { return };
        let mon = &mut self.screen.extra.mon;
        for _ in 0..FEED_DRAIN {
            let Some((r, l)) = f.next() else { break };
            mon.push(r, l, now);
        }
        mon.link = f.link();
        mon.status = f.status();
        mon.dropped = f.counters.dropped.load(Ordering::Relaxed);
        mon.garbage = f.counters.garbage.load(Ordering::Relaxed);
    }

    /// The feed thread's counters (`None`: not started).
    #[cfg(test)]
    pub(crate) fn feed_counters(&self) -> Option<Arc<crate::feed::Counters>> {
        self.feed.as_ref().map(|f| f.counters.clone())
    }

    /// The terminal (tests read its buffer).
    pub fn terminal(&self) -> &Terminal<B> {
        &self.term
    }

    /// The terminal (tests resize it).
    #[cfg(test)]
    pub(crate) fn terminal_mut(&mut self) -> &mut Terminal<B> {
        &mut self.term
    }

    /// The clock the app is timed on.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    fn width(&self) -> usize {
        self.term.size().map_or(80, |s| s.width as usize)
    }

    /// Start graphics as `mode` asks in the environment `facts`: the
    /// queries written now; their answers come as [`ToMain::Tty`].
    pub fn start_graphics(&mut self, mode: crate::settings::Graphics, facts: &crate::gfx::Facts) {
        let (g, ask) = crate::gfx::Gfx::start(mode, facts, self.clock.now());
        self.gfx = g;
        if let Some(q) = ask {
            let _ = self.raw.write_all(q);
            let _ = self.raw.flush();
        }
        if let crate::gfx::State::Cells(why) = &self.gfx.state
            && mode != crate::settings::Graphics::Off
        {
            let n = format!("graphics: cells ({why})");
            self.say(Kind::Info, None, &n);
        }
    }

    /// Draw now: the frame, then the images placed in it.
    pub fn draw(&mut self) {
        let now = self.clock.now();
        let size = self.term.size().ok().map(|s| (s.width, s.height));
        if self.pic_cut {
            // A picture was cut short: the terminal takes what follows as
            // its data until this.
            let _ = self.raw.write_all(crate::gfx::ST);
            let _ = self.raw.flush();
            self.pic_cut = false;
        }
        let px = (self.window_px)();
        self.gfx.window_px(px, size);
        if let Some(n) = self.gfx.tick(now, size) {
            self.say(Kind::Info, None, &n);
        }
        self.screen.gfx_on = self.gfx.caps().is_some();
        self.screen.pics.borrow_mut().clear();
        let s = &self.screen;
        let g = &mut self.gfx;
        let mut d = shell::Drawn::default();
        let mut placed = Vec::new();
        let _ = self.term.draw(|f| {
            d = shell::draw(f.buffer_mut(), s, now);
            if let Some(p) = d.cursor {
                f.set_cursor_position(p);
            }
            let wants = s.pics.take();
            placed = g.place(wants, &d.covers, d.room, now);
            skip_cells(f.buffer_mut(), &placed);
        });
        let steps = self.gfx.steps(&placed, size.unwrap_or((0, 0)));
        if steps.clear {
            // The set of images changed: none left behind, the frame whole.
            let _ = self.raw.write_all(&self.gfx.clear_bytes());
            let _ = self.raw.flush();
            let _ = self.term.clear();
            let _ = self.term.draw(|f| {
                let _ = shell::draw(f.buffer_mut(), s, now);
                if let Some(p) = d.cursor {
                    f.set_cursor_position(p);
                }
                s.pics.borrow_mut().clear();
                skip_cells(f.buffer_mut(), &placed);
            });
        }
        if !steps.write.is_empty() {
            let mut bytes = Vec::new();
            for &i in &steps.write {
                if let Some(p) = placed.get(i) {
                    bytes.extend(crate::gfx::image_bytes(p));
                }
            }
            let t0 = self.clock.now();
            let done = match &mut self.pic_out {
                // Without blocking: at most SLOW in all.
                Some(o) => {
                    crate::gfx::write_within(&mut **o, &bytes, &self.clock, t0 + crate::gfx::SLOW)
                }
                None => {
                    let _ = self.raw.write_all(&bytes);
                    let _ = self.raw.flush();
                    if self.clock.elapsed(t0) > crate::gfx::SLOW {
                        Err(bytes.len())
                    } else {
                        Ok(())
                    }
                }
            };
            if let Err(n) = done {
                // Cut inside a picture: ended before anything else.
                self.pic_cut = n > 0 && n < bytes.len();
                let why = format!(
                    "the terminal took more than {} ms to take the pictures: graphics off",
                    crate::gfx::SLOW.as_millis()
                );
                self.say(Kind::Error, None, &why);
                self.gfx.turn_off(why);
            }
        }
        self.view_h = d.log_rows.max(1);
        self.chip.set(d.hits.stop());
        self.hits = d.hits;
        let total = log_height(&self.screen.model, self.width());
        self.screen.model.scroll = self
            .screen
            .model
            .scroll
            .min(total.saturating_sub(self.view_h));
    }

    /// A line in the Console log.
    pub fn say(&mut self, kind: Kind, t_s: Option<f64>, text: &str) {
        let w = self.width();
        self.not_sent = None;
        self.screen.model.push(kind, t_s, text, w);
    }

    /// A "stop not sent" line: a repeat of the last log line counts there
    /// ("(x N)") instead of adding one per press (a key held at a daemon
    /// that does not read).
    fn say_not_sent(&mut self, t: String) {
        if let Some((last, n)) = &mut self.not_sent
            && *last == t
            && let Some(e) = self.screen.model.log.back_mut()
        {
            *n += 1;
            e.text = format!("{t} (x {n})");
            return;
        }
        self.say(Kind::Error, None, &t);
        self.not_sent = Some((t, 1));
    }

    /// The input thread ended (the TUI then leaves): why.
    pub fn input_ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }

    /// The session is up with this hello. The state shown stays marked
    /// stale until this session's first state document.
    pub fn connected(&mut self, h: &Hello) {
        if self.instance.as_ref().is_some_and(|i| *i != h.instance) {
            self.screen.extra.instance += 1;
            self.say(Kind::Info, None, "the daemon restarted");
        }
        if self.instance.is_some() {
            self.stale_field("the session was renewed");
        }
        self.instance = Some(h.instance.clone());
        self.screen.model.printer = h.printer.clone();
        self.screen.daemon = Some(h.daemon.clone());
        self.screen.session = Session::Up;
        self.screen.state_fresh = false;
        self.screen.state_bad = false;
        self.up_since = Some(self.clock.now());
        // Ours whose answer the drop took: this session's first state is
        // newer than the drop.
        if let Some(o) = self
            .screen
            .extra
            .op
            .as_mut()
            .filter(|o| o.running() && o.dropped)
        {
            o.renewed = true;
        }
        // Read again in this session (the config, the job may differ).
        self.macros_asked = None;
        self.files_asked = None;
        self.res_asked = None;
        self.heat_seen = None;
        self.plate_asked = None;
    }

    /// Tests: the session is up from now (no hello needed).
    #[cfg(test)]
    pub(crate) fn force_up(&mut self) {
        self.screen.session = Session::Up;
        self.up_since = Some(self.clock.now());
        // The fixtures carry what the reads would give.
        self.macros_asked = self.up_since;
        self.files_asked = self.up_since;
        self.res_asked = self.up_since;
        self.heat_seen = self.up_since;
        self.plate_asked = crate::panels2::plate_key(&self.screen.cx(self.clock.now()));
    }

    /// Tests: every request answered and every held key let go (a fresh
    /// start for the next press).
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        self.pending.clear();
        self.held.clear();
        self.enter_last = None;
        self.guard = None;
    }

    /// Tests: a bracketed paste of `t`.
    #[cfg(test)]
    pub(crate) fn paste_for_test(&mut self, t: &str) {
        self.paste(t);
    }

    /// Tests: `u` is the upload under way, sent as request `u.tag`.
    #[cfg(test)]
    pub(crate) fn upload_for_test(&mut self, u: Upload) {
        self.pending.insert(
            u.tag,
            (PanelId::Files, format!("upload {}", u.name), "upload"),
        );
        self.upload = Some(u);
        self.sync_upload();
    }

    /// Tests: the requests waiting for their answer, by method.
    #[cfg(test)]
    pub(crate) fn pending_methods(&self) -> Vec<&'static str> {
        self.pending.values().map(|p| p.2).collect()
    }

    /// Tests: the session came up at `at`.
    #[cfg(test)]
    pub(crate) fn up_since_for_test(&mut self, at: Instant) {
        self.up_since = Some(at);
    }

    /// Tests: the terminal's size.
    #[cfg(test)]
    pub(crate) fn resize_for_test(&mut self, w: u16, h: u16) {
        let _ = self.term.resize(ratatui::layout::Rect::new(0, 0, w, h));
    }

    /// Tests: the stop line says a stop was sent at `at`.
    #[cfg(test)]
    pub(crate) fn stop_sent(&mut self, at: Instant) {
        self.stop_note(StopNote::Sent { at }, Via::Keys);
    }

    /// Tests: `call` through the gate as `panel`'s key `origin` at `at`.
    #[cfg(test)]
    pub(crate) fn send_for_test(
        &mut self,
        panel: PanelId,
        origin: KeyId,
        call: Call,
        at: Instant,
    ) -> Result<Option<Input>, String> {
        self.send(panel, origin, Req::Call(call), "a test".into(), at)
    }

    /// The session was up at `at` (and still is).
    fn up_at(&self, at: Instant) -> bool {
        self.screen.session == Session::Up && self.up_since.is_some_and(|u| at >= u)
    }

    /// The session is down (lost, or no daemon); why.
    pub fn down(&mut self, why: &str) {
        if self.screen.session != Session::Down(why.to_string()) {
            let was_up = self.screen.session == Session::Up;
            self.say(
                Kind::Error,
                None,
                &if was_up {
                    format!("connection lost: {why}; reconnecting every second")
                } else {
                    format!("no connection: {why}; trying every second")
                },
            );
        }
        self.screen.session = Session::Down(why.to_string());
        self.up_since = None;
        self.screen.model.busy = None;
        self.withdraw("the connection to the daemon is gone");
        self.stale_field("the connection was lost");
        self.op_lost();
    }

    /// The session went while our long operation was unanswered: its
    /// answer cannot come now. It stays shown as possibly running ("connection
    /// lost during WHAT"); after a reconnect the state ends it, or shows
    /// it running ([`crate::oper::Op::drop_answer`]).
    fn op_lost(&mut self) {
        let seq = self.screen.objs.as_ref().map_or(0, |m| m.seq);
        if let Some(o) = self.screen.extra.op.as_mut() {
            o.drop_answer(seq);
        }
    }

    /// Trying to connect again.
    pub fn connecting(&mut self) {
        if self.screen.session == Session::Up {
            self.screen.session = Session::Connecting;
            self.up_since = None;
            self.withdraw("the connection to the daemon is gone");
            self.stale_field("the connection was lost");
            self.op_lost();
        }
    }

    /// The open field (if any) was typed for a state that is gone
    /// (`what` happened since): its Enter is refused until an edit.
    fn stale_field(&mut self, what: &str) {
        if let Some(f) = &mut self.screen.field {
            f.mark_stale(format!(
                "{what} since it was typed: edit the value to send it"
            ));
        }
    }

    /// A field that acts on the machine (a number, a macro's form) open
    /// when the machine halts is stale. Only the halt itself (the step
    /// into halted) marks it: a field opened while halted was typed for
    /// that state (the gate's enable rule refuses what is off then). The
    /// upload path and the search do not act on the machine (an upload
    /// is taken while halted, as on the web page).
    fn check_field(&mut self) {
        let halted = self
            .screen
            .live_doc()
            .is_some_and(crate::console_tab::halted);
        let into = halted && !self.was_halted;
        self.was_halted = halted;
        let machine = self
            .screen
            .field
            .as_ref()
            .is_some_and(|f| !matches!(f.what, FieldUse::Upload | FieldUse::Search));
        if into && machine {
            self.stale_field("the machine halted");
        }
    }

    /// Withdraw the open question (if any), saying why in the footer.
    fn withdraw(&mut self, why: &str) {
        if self.screen.question.take().is_some() {
            self.screen.flash = Some(format!("question withdrawn: {why}"));
        }
    }

    /// What the stop did. One outcome is shown at a time, the newest:
    /// a note (sent, answered, no answer) takes the place of an alarm (NOT
    /// sent, refused) and the other way round.
    /// `via`: the keys' chain or the chip's (their armed hints are their
    /// own; a stop's log line says which sent it).
    fn stop_note(&mut self, n: StopNote, via: Via) {
        let now = self.clock.now();
        let s = &mut self.screen.stop;
        let until = Some(now + NOTE_FOR);
        match n {
            StopNote::Armed { until } => {
                match via {
                    Via::Keys => s.armed_until = Some(until),
                    Via::Chip => s.chip_armed_until = Some(until),
                }
                s.note = None;
            }
            StopNote::Disarmed => match via {
                Via::Keys => s.armed_until = None,
                Via::Chip => s.chip_armed_until = None,
            },
            StopNote::Sent { at } => {
                // A sent stop withdraws every open question and makes the
                // open field stale.
                if self.screen.question.take().is_some() {
                    self.screen.flash = Some("question withdrawn: a stop was sent".into());
                }
                self.stale_field("a stop was sent");
                let s = &mut self.screen.stop;
                // The hint is for the first press; a further press in the
                // chain stops again, which the note says.
                s.armed_until = None;
                s.chip_armed_until = None;
                s.alarm = None;
                let stamp = shell::stamp(&self.screen, at);
                self.screen.stop.note = Some(Note {
                    text: format!("STOP sent {stamp}").trim_end().to_string(),
                    alarm: false,
                    until: None,
                });
                let how = match via {
                    Via::Chip => "STOP sent (the STOP chip clicked twice)",
                    Via::Keys => "STOP sent (Ctrl-\\ twice)",
                };
                self.say(Kind::Event(kiseki_api::Level::Error), None, how);
            }
            StopNote::Answered(r) => {
                let t = if r.halted {
                    "STOP sent: halted"
                } else if r.pending {
                    "STOP sent: halts when bring-up ends"
                } else {
                    "STOP sent: no machine to halt"
                };
                s.alarm = None;
                s.note = Some(Note {
                    text: t.into(),
                    alarm: false,
                    until,
                });
                self.say(Kind::Out, None, t);
            }
            StopNote::Refused(e) => {
                s.note = None;
                s.alarm = Some(Note {
                    text: format!("STOP refused: {e}"),
                    alarm: true,
                    until,
                });
                self.say(Kind::Error, None, &format!("STOP refused: {e}"));
            }
            StopNote::NoAnswer { lost } => {
                let (t, log) = if lost {
                    (
                        "STOP sent, no answer, connection gone",
                        "STOP sent, not answered, and the connection to the daemon is gone: \
                         it will not act later; it is not sent again",
                    )
                } else {
                    (
                        "STOP sent, no answer in 2 s",
                        "STOP sent, no answer in 2 s: it waits in the daemon's socket and acts \
                         if the daemon reads it later; it is not sent again",
                    )
                };
                s.alarm = None;
                s.note = Some(Note {
                    text: t.into(),
                    alarm: true,
                    until,
                });
                self.say(Kind::Error, None, log);
            }
            StopNote::NotSent { why } => {
                s.armed_until = None;
                s.chip_armed_until = None;
                let t = format!("Couldn't send emergency stop: printer NOT stopped ({why})");
                s.note = None;
                s.alarm = Some(Note {
                    text: t.clone(),
                    alarm: true,
                    until,
                });
                self.say_not_sent(match via {
                    Via::Keys => t,
                    Via::Chip => format!("Couldn't send emergency stop: printer NOT stopped ({why}; the STOP chip clicked twice)"),
                });
            }
            StopNote::LineUp => s.link = true,
            // Said by the stop line when it was up, and once per new reason
            // while it cannot come up (an API version that does not match,
            // a connect helper that failed).
            StopNote::LineDown(why) => {
                s.link = false;
                self.say(
                    Kind::Error,
                    None,
                    &format!("stop line down: {why} (the stop cannot be sent until it is back)"),
                );
            }
        }
    }

    /// What the terminal's decoder found beside the events.
    pub(crate) fn tty_side(&mut self, x: crate::tty::Side) {
        match x {
            crate::tty::Side::PasteIgnored => {
                self.say(Kind::Error, None, "paste too large or too slow: ignored");
            }
            crate::tty::Side::Reply(r) => {
                let size = self.term.size().ok().map(|s| (s.width, s.height));
                if let Some(n) = self.gfx.reply(&r, size) {
                    self.say(Kind::Info, None, &n);
                }
            }
        }
    }

    /// A bracketed paste: one line goes into the console line (control
    /// characters left out: a pasted 0x1C is not a stop and not text);
    /// several lines are refused whole and nothing is inserted.
    /// A paste that changed the text is a real edit ([`App::key`]).
    fn paste(&mut self, text: &str) {
        let before = self.edit_text();
        self.paste_inner(text);
        if before.is_some() && before != self.edit_text() {
            self.end_runs();
        }
    }

    fn paste_inner(&mut self, text: &str) {
        let t = text.replace("\r\n", "\n").replace('\r', "\n");
        let t = t.strip_suffix('\n').unwrap_or(&t);
        if t.contains('\n') {
            let n = t.split('\n').count();
            self.say(
                Kind::Error,
                None,
                &format!(
                    "paste of {n} lines refused, nothing inserted: paste one line at a time, \
                     or put the lines in a file and run `batch FILE`"
                ),
            );
            return;
        }
        if self.screen.question.take().is_some() {
            self.screen.flash = Some("question withdrawn: a paste is not an answer".into());
            return;
        }
        // An open field takes a one-line paste (control characters
        // dropped; a field that is not text takes what it accepts).
        if let Some(f) = &mut self.screen.field {
            f.paste(t);
            self.field_live();
            return;
        }
        if !(self.screen.tab == Tab::Console && self.screen.line_focus || self.screen.line_open) {
            self.say(
                Kind::Info,
                None,
                "paste ignored: the console line does not have the keyboard (Enter or `/` gives it)",
            );
            return;
        }
        for c in t.chars() {
            let c = if c == '\t' { ' ' } else { c };
            if c.is_control() {
                continue;
            }
            let _ = self.screen.ed.key(Key::Char(c), &self.comp);
        }
    }

    fn set_tab(&mut self, t: Tab) {
        let fresh = self.screen.tab != t;
        self.screen.tab = t;
        if fresh && let Some(b) = self.screen.board_mut().filter(|b| b.single) {
            b.opening = true;
            // What another client applied since: read again.
            self.heat_seen = None;
        }
        self.screen.line_focus = t == Tab::Console;
        self.screen.line_open = false;
        self.screen.popup = None;
    }

    fn term_size(&self) -> (u16, u16) {
        self.term.size().map_or((80, 24), |s| (s.width, s.height))
    }

    /// A terminal event read at `at` (tests drive it directly).
    pub(crate) fn handle(&mut self, e: TermEvent, at: Instant) -> Option<Input> {
        if e == TermEvent::Resize {
            let _ = self.term.autoresize();
            return None;
        }
        if !matches!(e, TermEvent::Key(_)) {
            // A key that is not an answer: the question goes, nothing
            // acts; a field and the key reference take it as nothing.
            if self.screen.question.take().is_some() {
                self.screen.flash = Some("question withdrawn".into());
                return None;
            }
            self.screen.flash = None;
            self.screen.flash_log = false;
            if self.screen.field.is_some() {
                return None;
            }
            if self.screen.help {
                self.screen.help = false;
                return None;
            }
        }
        if dashboard_keys(&self.screen, self.term_size()) {
            match e {
                TermEvent::BackTab => {
                    if let Some(b) = self.screen.board_mut() {
                        b.step(-1);
                    }
                }
                TermEvent::PageUp | TermEvent::PageDown => {
                    if let Some(k) = KeyId::of(&e) {
                        return self.panel_key(k, at);
                    }
                }
                TermEvent::Key(k) => return self.key(k, at),
                _ => {}
            }
            return None;
        }
        let page = self.view_h.saturating_sub(1).max(1);
        let m = &mut self.screen.model;
        match e {
            TermEvent::PageUp => m.scroll += page,
            TermEvent::PageDown => m.scroll = m.scroll.saturating_sub(page),
            TermEvent::ShiftUp => m.scroll += 1,
            TermEvent::ShiftDown => m.scroll = m.scroll.saturating_sub(1),
            TermEvent::Key(k) => return self.key(k, at),
            TermEvent::Resize | TermEvent::BackTab => {}
        }
        None
    }

    /// A mouse event read at `at` (the mouse is on; tests drive it
    /// directly). It is resolved against the frame the user saw (the last
    /// drawn) and dropped when the target at that cell has changed since.
    /// A click never answers a question (it withdraws it), never presses a
    /// panel's machine key, and acts on a footer key only through the
    /// key's own path ([`App::handle`]).
    pub(crate) fn mouse(&mut self, m: Mouse, at: Instant) -> Option<Input> {
        if matches!(m.kind, MouseKind::Up | MouseKind::Drag) {
            return None;
        }
        let then = self.hits.at(m.x, m.y).cloned();
        let now_hit = {
            let (w, h) = self.term_size();
            let mut b = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, w, h));
            shell::draw(&mut b, &self.screen, self.clock.now())
                .hits
                .at(m.x, m.y)
                .cloned()
        };
        if m.kind == MouseKind::Down && self.screen.question.is_some() {
            // Never an answer: the question goes, nothing acts.
            self.withdraw("a click is not an answer; nothing sent");
            return None;
        }
        if then != now_hit {
            if m.kind == MouseKind::Down && then.is_some() {
                self.screen.flash =
                    Some("click dropped: what was under the pointer changed".into());
            }
            return None;
        }
        let hit = then?;
        if matches!(m.kind, MouseKind::WheelUp | MouseKind::WheelDown) {
            if hit == Hit::Log {
                let sm = &mut self.screen.model;
                if m.kind == MouseKind::WheelUp {
                    sm.scroll += crate::mouse::WHEEL_LINES;
                } else {
                    sm.scroll = sm.scroll.saturating_sub(crate::mouse::WHEEL_LINES);
                }
            }
            return None;
        }
        let double = self.last_click.double(&hit, at);
        match hit {
            // The input thread acts on the chip; a control drawn disabled
            // does nothing; the log takes no click.
            Hit::Stop | Hit::Log => None,
            Hit::Off(k) => {
                let why = self.off_why(&k);
                self.screen.flash = Some(why.map_or_else(
                    || format!("{k} is off: a click does nothing"),
                    |w| format!("{k} is off: {w}"),
                ));
                None
            }
            // As Alt-N, the tab key that works from every mode.
            Hit::Tab(t) => {
                let c = char::from_digit(t.key() as u32, 10)?;
                self.handle(TermEvent::Key(Key::Alt(c)), at)
            }
            Hit::Panel(tab, id) | Hit::Strip(tab, id) => {
                // Only while no field, line or question has the keyboard.
                if tab != self.screen.tab || self.mode() != Mode::None {
                    return None;
                }
                let focused = self
                    .screen
                    .board()
                    .and_then(|b| b.focused())
                    .is_some_and(|p| p.id() == id);
                if !focused && let Some(b) = self.screen.board_mut() {
                    b.focus_on(id);
                    b.zoom = false;
                }
                if double {
                    return self.handle(TermEvent::Key(Key::Char('z')), at);
                }
                None
            }
            Hit::Key(_, e) => self.handle(e, at),
            Hit::Overlay => self.handle(TermEvent::Key(Key::Esc), at),
        }
    }

    /// A key read at `at`. Two rules come first, in this one place, before
    /// any field, form, search, line or question takes the key (review
    /// findings 1 and 2 of TUI stage 2):
    ///
    /// 3. **The key that aborted ours.** Ctrl-C (in every mode) or `x` (as
    ///    a panel key) that sent an abort of our operation starts a run of
    ///    that key; while the run goes on and that operation no longer
    ///    runs, the key is dropped: a held key never acts on what follows
    ///    (another client's operation queued behind ours: its question is
    ///    not opened nor answered, it is not aborted).
    ///
    /// 1. **Enter's run.** Every Enter event, wherever it goes, continues
    ///    Enter's run ([`crate::held`]: events closer than [`RUN`]); one
    ///    that continues a run does not act, except on the console line
    ///    and in its completion popup (a line typed there is the user's
    ///    own text). So a held Enter prints, runs a macro, submits a form
    ///    or a field, or closes the search once, and never also the thing
    ///    the first Enter opened or uncovered.
    /// 2. **A new mode never inherits a held key.** When a field, a form,
    ///    the search, the line or a question opens, every further event
    ///    of the key that opened it (Enter included) is dropped while it
    ///    continues that key's run.
    ///
    /// A run ends only after [`RUN`] without an event of its key, or by
    /// a real edit ([`App::edit_text`]): a key that inserted or deleted a
    /// character of the open field, form or line. Cursor moves, list
    /// picks, Tab, Esc and every other key leave both runs as they are
    /// (the delta review's finding 1: Enter alternated with a key that
    /// changes nothing acts once). So Enter after typing a value is a new
    /// press, and Enter, Left, Enter at any rate acts once. The panels'
    /// own held keys (jog, adjust) are timed in [`App::panel_key`].
    fn key(&mut self, k: Key, at: Instant) -> Option<Input> {
        let continues = |last: Instant| at.saturating_duration_since(last) < RUN;
        // Rule 1's run.
        let enter_held = k == Key::Enter && self.enter_last.is_some_and(continues);
        if k == Key::Enter {
            self.enter_last = Some(at);
        }
        // Rule 2: the mode the guard was set for is still the one open.
        if self.guard.is_some_and(|g| g.mode != self.mode()) {
            self.guard = None;
        }
        if let Some(g) = &mut self.guard
            && k == g.key
        {
            let held = g.last.is_some_and(continues);
            g.last = held.then_some(at);
            if held {
                return None;
            }
        }
        // Rule 3: the key run that aborted our operation acts on nothing
        // else once that operation has ended (Ctrl-C in every mode; `x`
        // where it is a panel key).
        let panel_mode = self.mode() == Mode::None;
        if let Some(run) = &mut self.abort_run
            && k == run.key
            && (k == Key::Ctrl('c') || panel_mode)
        {
            if continues(run.last) {
                run.last = at;
                let op = run.op;
                let what = run.what.clone();
                let ours_runs = self
                    .screen
                    .extra
                    .op
                    .as_ref()
                    .is_some_and(|o| o.running() && o.id == op);
                if !ours_runs {
                    self.screen.flash = Some(format!(
                        "held key: it aborted {what}; let go of it and press it again"
                    ));
                    return None;
                }
            } else {
                self.abort_run = None;
            }
        }
        // Rule 1.
        if enter_held && self.enter_ruled() {
            self.screen.flash = Some(
                "held key: Enter acts once per press; let go of Enter and press it again".into(),
            );
            return None;
        }
        let before = self.mode();
        let text = self.edit_text();
        let r = self.key_inner(k, at);
        // Rule 3's run starts with the key that sent an abort of ours.
        if let Some(Input::Send {
            call: Call::MachineAbort,
            tag,
        }) = &r
            && let Some(op) = self.abort_for.get(tag).copied()
            && let Some(o) = self
                .screen
                .extra
                .op
                .as_ref()
                .filter(|o| o.id == op && o.ours())
        {
            self.abort_run = Some(AbortRun {
                key: k,
                last: at,
                op,
                what: crate::panel::clean(&o.what),
            });
        }
        if edit_key(k) && text.is_some() && text != self.edit_text() {
            self.end_runs();
        }
        let after = self.mode();
        if after == Mode::None {
            self.guard = None;
        } else if after != before {
            self.guard = Some(Guard {
                mode: after,
                key: k,
                last: Some(at),
            });
        }
        r
    }

    /// What a real edit changes: the open field's (or form row's) text,
    /// else the line's; with the form row and the mode, so that a move
    /// to another row or mode is not an edit.
    fn edit_text(&self) -> Option<(Mode, usize, String)> {
        if let Some(f) = &self.screen.field {
            return Some((Mode::Field, f.cur(), f.text.clone()));
        }
        (self.mode() == Mode::Line).then(|| (Mode::Line, 0, self.screen.ed.line()))
    }

    /// A real edit ends Enter's run and the opening key's ([`App::key`]).
    fn end_runs(&mut self) {
        self.enter_last = None;
        if let Some(g) = &mut self.guard {
            g.last = None;
        }
    }

    /// Whether Enter is under the run rule now (rule 1 of [`App::key`]):
    /// everywhere but the console line and its popup.
    fn enter_ruled(&self) -> bool {
        let on_line = self.screen.tab == Tab::Console && self.screen.line_focus;
        self.screen.field.is_some()
            || !(on_line || self.screen.line_open || self.screen.popup.is_some())
    }

    /// The mode that has the keyboard (rule 2 of [`App::key`]).
    fn mode(&self) -> Mode {
        if self.screen.question.is_some() {
            Mode::Question
        } else if self.screen.field.is_some() {
            Mode::Field
        } else if self.screen.line_open || self.screen.tab == Tab::Console && self.screen.line_focus
        {
            Mode::Line
        } else {
            Mode::None
        }
    }

    fn key_inner(&mut self, k: Key, at: Instant) -> Option<Input> {
        // A long operation runs: Ctrl-C aborts it from every tab and every
        // mode (help, a field, a question, zoom, the search, the `/` line),
        // closing that mode; a console line running keeps Ctrl-C (it
        // aborts the line).
        if k == Key::Ctrl('c')
            && self.screen.model.busy.is_none()
            && let Some(r) = self.op_ctrl_c(at)
        {
            return r;
        }
        // An open question owns the keyboard: only `y` acts (after the
        // guard); any other key withdraws it without acting.
        // Its life and its target are checked before the key is given to
        // it: a key read after the 10 s, or after the target changed, is
        // not an answer (it withdraws the question and does nothing else).
        if self.screen.question.is_some()
            && let Some(why) = self.question_gone(at)
        {
            self.withdraw(why);
            return None;
        }
        if let Some(q) = &self.screen.question {
            let panel = q.panel;
            let origin = KeyId::Char(q.key);
            match q.key(k, at) {
                Answer::Stay => {}
                Answer::Withdraw => {
                    self.screen.question = None;
                    self.screen.flash = Some("question withdrawn: nothing sent".into());
                }
                Answer::Act(Req::Quit, _) => {
                    self.screen.question = None;
                    return Some(Input::Eof);
                }
                Answer::Act(req, what) => {
                    self.screen.question = None;
                    return self.send(panel, origin, req, what, at).ok().flatten();
                }
            }
            return None;
        }
        // A late `y` (its question just withdrawn) does nothing and keeps
        // the reason in view.
        if k == Key::Char('y')
            && self
                .screen
                .flash
                .as_deref()
                .is_some_and(|f| f.starts_with("question withdrawn"))
        {
            return None;
        }
        self.screen.flash = None;
        self.screen.flash_log = false;
        // A number field owns the keyboard.
        self.check_field();
        if let Some(f) = &mut self.screen.field {
            match f.key(k) {
                FieldStep::Edit => {}
                FieldStep::Cancel => {
                    let f = self.screen.field.take()?;
                    if f.live() {
                        // Esc leaves the search empty.
                        if let Some(b) = self.screen.board_mut()
                            && let Some(p) = b.panel_mut(f.panel)
                        {
                            p.live(&f.what, "");
                        }
                        self.sync_boards();
                    }
                    return None;
                }
                FieldStep::Done(v) => return self.field_done(Some(v), None, at),
                FieldStep::Text(t) => return self.field_done(None, Some(t), at),
            }
            // A live field (the search) gives its text as it is typed.
            self.field_live();
            return None;
        }
        if self.screen.help {
            self.screen.help = false;
            return None;
        }
        let busy = self.screen.model.busy.is_some();
        // Alt-1..7: a tab from anywhere, the console line included.
        if let Key::Alt(c) = k
            && let Some(t) = Tab::of_key(c)
        {
            self.set_tab(t);
            return None;
        }
        if busy && k == Key::Ctrl('c') {
            return Some(Input::Interrupt);
        }
        if self.screen.popup.is_some() {
            return self.popup_key(k);
        }
        let on_line = self.screen.tab == Tab::Console && self.screen.line_focus;
        if self.screen.line_open && !on_line {
            if k == Key::Esc && self.screen.ed.search_prompt().is_none() {
                self.screen.line_open = false;
                return None;
            }
            // A sent line keeps the line open (Esc leaves it), as the web's
            // console input keeps the focus.
            let r = self.line_key(k, at);
            if matches!(r, Some(Input::Line(_))) {
                self.screen.flash_log = true;
            }
            return r;
        }
        if k == Key::End && !dashboard_keys(&self.screen, self.term_size()) {
            self.screen.model.scroll = 0;
        }
        if on_line {
            // Esc leaves the line (its text stays), unless it ends a search.
            if k == Key::Esc && self.screen.ed.search_prompt().is_none() {
                self.screen.line_focus = false;
                return None;
            }
            return self.line_key(k, at);
        }
        if dashboard_keys(&self.screen, self.term_size()) {
            // The focused panel's table first: the only dispatch of a
            // panel's keys.
            if let Some(id) = KeyId::of(&TermEvent::Key(k))
                && !crate::panel::global(id)
            {
                let listed = self.screen.board().is_some_and(|b| {
                    b.focused().is_some_and(|p| {
                        let cx = self.screen.cx(self.clock.now());
                        p.shown(&cx) && crate::panel::find(&p.keys(&cx, b.view()), id).is_some()
                    })
                });
                if listed {
                    return self.panel_key(id, at);
                }
            }
            match k {
                Key::Tab => {
                    if let Some(b) = self.screen.board_mut() {
                        b.step(1);
                    }
                }
                Key::Char('z') => {
                    let console = self
                        .screen
                        .board()
                        .and_then(|b| b.focused())
                        .is_some_and(|p| p.id() == PanelId::Console);
                    let zoom = self.screen.board().is_some_and(|b| b.zoom);
                    if console && !zoom {
                        self.set_tab(Tab::Console);
                    } else if let Some(b) = self.screen.board_mut().filter(|b| !b.single) {
                        b.zoom = !b.zoom;
                    }
                }
                Key::Esc => {
                    if let Some(b) = self.screen.board_mut() {
                        b.zoom = false;
                    }
                }
                _ => return self.global_key(k, at),
            }
            return None;
        }
        self.global_key(k, at)
    }

    /// Ctrl-C while a long operation runs (`None`: none runs, the key goes
    /// on as usual). Every mode open closes; then the abort's effect
    /// ([`crate::calib::abort_effect`]): ours is aborted at once through
    /// the gate with its panel's `x`; another client's asks first.
    fn op_ctrl_c(&mut self, at: Instant) -> Option<Option<Input>> {
        let panel = self.screen.extra.op.as_ref().filter(|o| o.running())?.panel;
        // The question an abort opened: Ctrl-C withdraws it, as any other
        // key (and again asks).
        if self
            .screen
            .question
            .as_ref()
            .is_some_and(|q| q.key == 'x' && q.call == Req::Call(Call::MachineAbort))
        {
            return None;
        }
        self.close_modes();
        let e = {
            let cx = self.screen.cx(self.clock.now());
            crate::calib::abort_effect(&cx)
        };
        Some(self.effect(panel, KeyId::Char('x'), e, at))
    }

    /// Close every mode: the question (withdrawn), a field (a search
    /// cleared, as Esc does), help, the popup, the `/` line and zoom.
    fn close_modes(&mut self) {
        if let Some(q) = self.screen.question.take() {
            self.screen.flash = Some(format!(
                "question withdrawn (its \"{}\" not sent): Ctrl-C aborts the operation",
                crate::panel::clean(&q.yes)
            ));
        }
        if let Some(f) = self.screen.field.take()
            && f.live()
        {
            if let Some(b) = self.screen.board_mut()
                && let Some(p) = b.panel_mut(f.panel)
            {
                p.live(&f.what, "");
            }
            self.sync_boards();
        }
        self.screen.help = false;
        self.screen.popup = None;
        self.screen.line_open = false;
        if let Some(b) = self.screen.board_mut() {
            b.zoom = false;
        }
        self.guard = None;
    }

    /// The keys of every tab when nothing else takes them.
    fn global_key(&mut self, k: Key, at: Instant) -> Option<Input> {
        match k {
            Key::Char(c) if Tab::of_key(c).is_some() => {
                self.set_tab(Tab::of_key(c).unwrap_or(Tab::Console));
            }
            Key::Char('/') if self.screen.tab != Tab::Console => {
                self.screen.line_open = true;
            }
            Key::Char('/') | Key::Enter if self.screen.tab == Tab::Console => {
                self.screen.line_focus = true;
            }
            Key::Char('?') => self.screen.help = true,
            Key::Char('q') => {
                // A long operation of ours runs: ask first (the daemon goes
                // on with it; this TUI will not see how it ends).
                let Some(o) = self
                    .screen
                    .extra
                    .op
                    .as_ref()
                    .filter(|o| o.running() && o.ours())
                else {
                    return Some(Input::Eof);
                };
                let what = crate::panel::clean(&o.what);
                self.screen.question = Some(crate::ask::Question {
                    panel: o.panel,
                    key: 'q',
                    text: crate::oper::quit_text(o),
                    yes: format!("quit: {what} keeps running on the printer"),
                    no: "stay".into(),
                    call: Req::Quit,
                    what: "quit".into(),
                    target: Target::Machine,
                    opened: at,
                });
            }
            Key::Ctrl('l') => {
                let _ = self.term.clear();
            }
            _ => {}
        }
        None
    }

    /// A key on the console line (the Console tab's or the `/` line).
    fn line_key(&mut self, k: Key, at: Instant) -> Option<Input> {
        let busy = self.screen.model.busy.is_some();
        match self.screen.ed.key(k, &self.comp) {
            Action::None => {}
            Action::Submit(l) => {
                self.screen.model.scroll = 0;
                editor::append_history(self.hist.as_deref(), &l);
                // Typed while the session was not up (down, or still
                // connecting): never sent, then or later. Leaving works
                // whatever the connection.
                let leave = matches!(l.split_whitespace().next(), Some("quit" | "exit"));
                if !leave && !self.up_at(at) {
                    if !l.trim().is_empty() {
                        self.say(Kind::Error, None, &format!("not connected: not sent: {l}"));
                    }
                    return None;
                }
                // Echoed when it runs (`busy`), so that a line typed ahead
                // appears after the answer before it; an immediate word
                // goes at once, and so its echo.
                if busy {
                    if kiseki_cli::client::is_immediate(&l) {
                        self.say(Kind::Echo, None, &l);
                    } else if !l.trim().is_empty() {
                        self.say(Kind::Info, None, &format!("queued: {l}"));
                    }
                }
                return Some(Input::Line(l));
            }
            Action::Eof => return Some(Input::Eof),
            Action::Interrupt => return Some(Input::Interrupt),
            Action::Redraw => {
                let _ = self.term.clear();
            }
            Action::Candidates(c) => self.open_popup(c),
        }
        None
    }

    /// Completion candidates as a popup, each with its help and, where an
    /// enable rule maps to the word, why it would be refused now.
    fn open_popup(&mut self, c: Vec<String>) {
        let now = self.clock.now();
        let cx = self.screen.cx(now);
        let first = self.screen.ed.line().split_whitespace().count() <= 1;
        let cands = c
            .into_iter()
            .map(|w| {
                let about = if first { about(&w) } else { String::new() };
                let why = if first { word_why(&w, &cx) } else { None };
                (w, about, why)
            })
            .collect();
        self.screen.popup = Some(Popup { cands, sel: 0 });
    }

    fn popup_key(&mut self, k: Key) -> Option<Input> {
        let Some(p) = &mut self.screen.popup else {
            return None;
        };
        let n = p.cands.len();
        match k {
            Key::Up => p.sel = p.sel.checked_sub(1).unwrap_or(n.saturating_sub(1)),
            Key::Down => p.sel = if p.sel + 1 >= n { 0 } else { p.sel + 1 },
            Key::Tab | Key::Enter => {
                let w = p.cands.get(p.sel).map(|c| c.0.clone());
                self.screen.popup = None;
                if let Some(w) = w {
                    let line = self.screen.ed.line();
                    let cur = self.screen.ed.cursor();
                    let before: String = line.chars().take(cur).collect();
                    let after: String = line.chars().skip(cur).collect();
                    let (start, _) = kiseki_cli::editor::Completer::complete(&self.comp, &before);
                    let mut new = before[..start.min(before.len())].to_string() + &w;
                    if !w.ends_with('/') {
                        new.push(' ');
                    }
                    self.screen.ed.set_line(&(new + after.trim_start()));
                }
            }
            Key::Esc => self.screen.popup = None,
            _ => {
                // Any other key closes the popup and goes to the line
                // (the key's rules were applied when it came).
                self.screen.popup = None;
                return self.key_inner(k, self.clock.now());
            }
        }
        None
    }

    /// A key the focused Dashboard panel lists.
    fn panel_key(&mut self, k: KeyId, at: Instant) -> Option<Input> {
        let now = self.clock.now();
        // A key that moves or adjusts: every event of it is timed, taken
        // or not (one act per run of its events, so once while held).
        let held = self
            .screen
            .board()
            .and_then(|b| b.focused())
            .filter(|p| p.held(k))
            .map(|p| {
                let mm = p.held_mm(k);
                (self.held.pass((p.id(), k), at, mm), p.held_alt(k), mm)
            });
        let (id, r) = {
            let s = &mut self.screen;
            let cx = shell::cx_parts(
                s.blocked(),
                s.live_doc().map(|d| d.summary),
                s.stale(),
                s.objs.as_ref(),
                &s.theme,
                now,
                &s.hist,
                &s.model,
                &s.extra,
            );
            let b = board_in(&mut s.dash, &mut s.others, s.tab)?;
            let id = b.focused().map(|p| p.id());
            (id, dashboard::press(b, k, &cx))
        };
        let id = id?;
        match r {
            Press::NotListed => None,
            Press::Disabled(why) => {
                self.screen.flash = Some(format!("off: {why}"));
                None
            }
            Press::Acted(e)
                if held.is_some_and(|h| h.0 != Pass::Act)
                    && matches!(*e, Effect::Send { .. } | Effect::Field(_)) =>
            {
                let (pass, alt) = held.map_or((Pass::Drop, ""), |h| (h.0, h.1));
                self.screen.flash = Some(match pass {
                    Pass::Spent => "0.25 mm moved: pause for a second, then go on".into(),
                    Pass::Soon => "too quick: wait a moment between presses".into(),
                    _ if alt.is_empty() => {
                        "held key: one step per press; wait a second between presses".into()
                    }
                    _ => format!(
                        "held key: one step per press; wait a second between presses, or {alt}"
                    ),
                });
                None
            }
            Press::Acted(e) => {
                let sent = self.effect(id, k, *e, at);
                if let (Some(Input::Send { .. }), Some((_, _, Some(mm)))) = (&sent, held) {
                    self.held.moved((id, k), at, mm);
                }
                sent
            }
        }
    }

    /// What a panel's key `origin` (or its field) does.
    fn effect(&mut self, panel: PanelId, origin: KeyId, e: Effect, at: Instant) -> Option<Input> {
        match e {
            Effect::None => None,
            Effect::Send { call, what } => self
                .send(panel, origin, Req::Call(call), what, at)
                .ok()
                .flatten(),
            Effect::Upload { local, name } => {
                let what = format!("upload {}", crate::panel::clean(&name));
                self.send(panel, origin, Req::Upload { local, name }, what, at)
                    .ok()
                    .flatten()
            }
            Effect::StopUpload => {
                // The panel is free for a new upload at once, even when the
                // thread is stuck (it is left to end by itself; its end is
                // said under its own name).
                if let Some(u) = self.upload.take() {
                    u.stop();
                    self.pending.remove(&u.tag);
                    self.screen.extra.upload = None;
                    let name = crate::panel::clean(&u.name);
                    self.screen.flash = Some(match u.progress() {
                        None | Some((0, 1..)) => format!(
                            "upload of {name} stopped before anything was sent: the daemon \
                             keeps nothing of it"
                        ),
                        Some((sent, total)) if sent >= total => format!(
                            "upload of {name}: the whole file was sent already; the daemon may \
                             keep the file"
                        ),
                        Some(_) => format!("stopping the upload of {name}"),
                    });
                    self.abandoned.push(u);
                }
                None
            }
            Effect::Refuse(why) => {
                self.screen.flash = Some(format!("not sent: {why}"));
                None
            }
            Effect::Ask(q) => {
                self.screen.question = Some(q);
                None
            }
            Effect::Field(mut f) => {
                f.origin = Some(origin);
                self.screen.field = Some(f);
                None
            }
            Effect::Goto(t) => {
                self.set_tab(t);
                None
            }
            Effect::OpenLine => {
                self.screen.line_open = true;
                None
            }
            Effect::Monitor(a) => {
                self.screen.extra.mon.act(a);
                None
            }
            Effect::Scroll(n) => {
                let m = &mut self.screen.model;
                m.scroll = match n {
                    0 => 0,
                    n if n > 0 => m.scroll + n as usize,
                    n => m.scroll.saturating_sub(n.unsigned_abs() as usize),
                };
                None
            }
        }
    }

    /// The one gate of every machine request from a panel (its key, a
    /// question's `y`, a field's Enter): at the moment of sending,
    /// 1. the session was up when the key came (never sent later);
    /// 2. the action's key `origin` is still listed enabled in the
    ///    panel's table against the state now (what the footer would
    ///    show), so a field or a question cannot send what is now off;
    /// 3. no request of the same method is unanswered (the web's `isBusy`:
    ///    one `machine.jog` in flight, so a held key leaves no queue of
    ///    moves behind it).
    ///
    /// A refusal says why in the panel's title, the footer and the log,
    /// and is returned; nothing is sent. The answer comes to
    /// [`App::answer`].
    fn send(
        &mut self,
        panel: PanelId,
        origin: KeyId,
        req: Req,
        what: String,
        at: Instant,
    ) -> Result<Option<Input>, String> {
        let method = req.method();
        let why = if !self.up_at(at) {
            Some("not connected".to_string())
        } else if let Some(w) = self.enable_why(panel, origin) {
            Some(format!("off now: {w}"))
        } else if self.pending.values().any(|p| p.2 == method)
            && !(method == Call::MachineAbort.method()
                && self
                    .last_abort
                    .is_some_and(|t| at.saturating_duration_since(t) >= ABORT_AGAIN))
        {
            Some(busy_why(method))
        } else if let Req::Call(c) = &req
            && crate::oper::long(c).is_some()
            && let Some(o) = self.screen.extra.op.as_ref().filter(|o| o.running())
        {
            Some(format!(
                "{} is running: one long operation at a time",
                crate::panel::clean(&o.what)
            ))
        } else {
            None
        };
        if let Some(why) = why {
            self.refused(panel, &why, &what);
            return Err(why);
        }
        let tag = self.next_tag;
        self.next_tag += 1;
        match req {
            Req::Call(call) => {
                self.say(Kind::Info, None, &format!("→ {what}"));
                self.pending.insert(tag, (panel, what, method));
                if call == Call::MachineAbort {
                    self.last_abort = Some(at);
                    // For ours (the daemon runs its method or nothing yet:
                    // not the question about a command ahead of it), or
                    // ours whose connection dropped.
                    let running = self
                        .screen
                        .objs
                        .as_ref()
                        .and_then(|m| m.daemon())
                        .and_then(|d| d.queue_running.clone())
                        .filter(|r| !r.is_empty());
                    if let Some(o) = self.screen.extra.op.as_ref().filter(|o| {
                        o.running()
                            && (o.dropped
                                || o.ours()
                                    && running.as_deref().is_none_or(|r| Some(r) == o.method))
                    }) {
                        self.abort_for.insert(tag, o.id);
                    }
                }
                if let Call::HeaterCalibrate(p) = &call {
                    self.screen.extra.heat_asked = Some((p.clone(), None));
                }
                if let Some(o) = crate::oper::ours(&call, tag, self.clock.now()) {
                    self.screen.extra.op = Some(o);
                }
                Ok(Some(Input::Send { call, tag }))
            }
            // Never through the gate (the quit question answers it).
            Req::Quit => Ok(Some(Input::Eof)),
            Req::Upload { local, name } => {
                match Upload::start(&self.clock, &self.port, &local, &name, tag) {
                    Ok(u) => {
                        self.say(Kind::Info, None, &format!("→ {what}"));
                        self.pending.insert(tag, (panel, what, method));
                        self.upload = Some(u);
                        self.sync_upload();
                        Ok(None)
                    }
                    Err(e) => {
                        self.refused(panel, &e, &what);
                        Err(e)
                    }
                }
            }
        }
    }

    /// A request not sent: why, in the panel's title, the footer and the
    /// log.
    fn refused(&mut self, panel: PanelId, why: &str, what: &str) {
        self.say(Kind::Error, None, &format!("{why}: not sent: {what}"));
        self.screen.flash = Some(format!("not sent: {why}"));
        let until = self.clock.now() + NOTE_FOR;
        self.screen
            .notes
            .insert(panel, (format!("not sent: {why}"), until));
    }

    /// A read that is not an object (`macros.list`, `files.list`,
    /// `job.objects`), sent by the app itself when its data is wanted: the
    /// session is up and live, and none of that method is unanswered (the
    /// gate's rules 1 and 3; there is no key). Only the methods of
    /// [`FETCHED`], and only while the API lists them as reads; anything
    /// else is refused (`None`, nothing sent).
    pub(crate) fn fetch(&mut self, panel: PanelId, call: Call, what: &str) -> Option<Input> {
        let method = call.method();
        let read = FETCHED.contains(&method)
            && kiseki_api::METHODS
                .iter()
                .any(|(m, c)| *m == method && *c == kiseki_api::Class::Read);
        if !read
            || !self.up_at(self.clock.now())
            || self.screen.stale()
            || self.pending.values().any(|p| p.2 == method)
        {
            return None;
        }
        let tag = self.next_tag;
        self.next_tag += 1;
        self.pending.insert(tag, (panel, what.to_string(), method));
        Some(Input::Send { call, tag })
    }

    /// The reads due now: the macros once per session, the job's objects
    /// once per job and object count.
    fn fetch_due(&mut self) -> Option<Input> {
        if self.screen.stale() || !self.up_at(self.clock.now()) {
            return None;
        }
        if self.macros_asked != self.up_since {
            self.macros_asked = self.up_since;
            if let Some(i) = self.fetch(PanelId::Macros, Call::MacrosList, "read the macros") {
                return Some(i);
            }
        }
        if self.files_asked != self.up_since {
            self.files_asked = self.up_since;
            if let Some(i) = self.fetch(PanelId::Files, Call::FilesList, "list the files") {
                return Some(i);
            }
        }
        if self.res_asked != self.up_since {
            self.res_asked = self.up_since;
            if let Some(i) = self.fetch(
                PanelId::Shaper,
                Call::ResonanceLast,
                "read the last resonance results",
            ) {
                return Some(i);
            }
        }
        if self.heat_seen != self.up_since {
            self.heat_seen = self.up_since;
            if let Some(i) = self.fetch(
                PanelId::Models,
                Call::HeaterLast,
                "read the last heater calibrations",
            ) {
                return Some(i);
            }
        }
        let key = crate::panels2::plate_key(&self.screen.cx(self.clock.now()));
        if let Some(k) = key.filter(|k| k.1 > 0)
            && self.plate_asked.as_ref() != Some(&k)
        {
            self.plate_asked = Some(k);
            return self.fetch(PanelId::Objects, Call::JobObjects, "read the job's objects");
        }
        None
    }

    /// The upload's progress into the screen, its end into its answer.
    fn sync_upload(&mut self) {
        // Stopped uploads that ended: said as theirs, the list read again
        // (a stop after the last byte may have left the file).
        let mut ended = Vec::new();
        self.abandoned.retain(|u| match u.poll() {
            Some(r) => {
                ended.push((u.name.clone(), r));
                false
            }
            None => true,
        });
        for (name, r) in ended {
            let name = crate::panel::clean(&name);
            self.files_asked = None;
            match r {
                Ok(u) => self.say(
                    Kind::Out,
                    None,
                    &format!(
                        "upload {name}: it ended before the stop: the daemon has the file ({} bytes)",
                        u.size
                    ),
                ),
                Err(e) => self.say(Kind::Info, None, &format!("upload {name}: {e}")),
            }
        }
        let Some(u) = &self.upload else {
            self.screen.extra.upload = None;
            return;
        };
        let p = u.progress();
        let (sent, total) = p.unwrap_or_default();
        self.screen.extra.upload = Some(UploadView {
            name: u.name.clone(),
            sent,
            total,
            connecting: p.is_none().then(|| u.addr.clone()),
        });
        if let Some(r) = u.poll() {
            let tag = u.tag;
            self.upload = None;
            // The list read again with the new file.
            self.files_asked = None;
            self.screen.extra.upload = None;
            self.answer(
                tag,
                r.map(|u| serde_json::to_value(u).unwrap_or_default())
                    .map_err(AnswerError::from),
            );
        }
    }

    /// Why the key `origin` of `panel` is not enabled now (`None`: it is),
    /// from the panel's own table (on the tab shown) against the state now.
    pub(crate) fn enable_why(&self, panel: PanelId, origin: KeyId) -> Option<String> {
        let s = &self.screen;
        // The tab shown first; a Calibrate panel (whose operation Ctrl-C
        // aborts from any tab) on its own tab.
        let calib = panel.tool();
        let b = s
            .board()
            .filter(|b| b.panel(panel).is_some())
            .or_else(|| calib.then(|| s.board_of(Tab::Calibrate)).flatten());
        let Some(b) = b else {
            return Some("its tab is not shown".into());
        };
        let Some(p) = b.panel(panel) else {
            return Some("its tab is not shown".into());
        };
        let cx = s.cx(self.clock.now());
        if !p.shown(&cx) {
            return Some("its panel is not shown".into());
        }
        match crate::panel::find(&p.keys(&cx, b.view_of_id(panel)), origin) {
            None => Some("not offered now".into()),
            Some(h) => h.enabled.clone().err(),
        }
    }

    /// Why the footer's key shown as `shown` is off, from the focused
    /// panel's table (`None`: not one of its disabled keys).
    fn off_why(&self, shown: &str) -> Option<String> {
        let s = &self.screen;
        let cx = s.cx(self.clock.now());
        let b = s.board()?;
        let keys = b.focused()?.keys(&cx, b.view());
        keys.into_iter()
            .find(|h| h.shown == shown && h.enabled.is_err())?
            .enabled
            .err()
    }

    /// The answer to a panel's request: a refusal goes to the log and to
    /// the panel's title for [`NOTE_FOR`].
    pub fn answer(&mut self, tag: u64, r: Result<serde_json::Value, AnswerError>) {
        let Some((panel, what, method)) = self.pending.remove(&tag) else {
            return;
        };
        self.op_answer(tag, &r);
        self.abort_answer(tag, &r);
        // No answer from the daemon (not sent, the session ended) is not a
        // refusal: the request may still run.
        let unanswered = matches!(r, Err(AnswerError { code: None, .. }));
        // The nozzle may rest on the bed: kept until Z was lifted, or
        // homed all the same.
        match &r {
            Err(e) if e.code.is_some() => self.bed_press(&e.text),
            Ok(_) if what == crate::calib::LIFT || crate::calib::homes_z(&what) => {
                self.screen.extra.bed_press = None;
            }
            _ => {}
        }
        let r = r.map_err(|e| e.text);
        // Reads kept beside the objects: stored, an error said.
        if method == Call::MacrosList.method() {
            self.screen.extra.macros = Some(
                r.clone()
                    .and_then(|v| {
                        serde_json::from_value::<kiseki_api::MacrosResult>(v)
                            .map_err(|e| e.to_string())
                    })
                    .map(|m| m.macros),
            );
        } else if method == Call::JobObjects.method() {
            let key = self
                .plate_asked
                .clone()
                .or_else(|| crate::panels2::plate_key(&self.screen.cx(self.clock.now())))
                .unwrap_or_default();
            self.screen.extra.plate = Some(Plate {
                key,
                got: r.clone().and_then(|v| {
                    serde_json::from_value::<kiseki_api::JobObjectsResult>(v)
                        .map_err(|e| e.to_string())
                }),
            });
        } else if method == "resonance.last" {
            self.screen.extra.resonance = Some(r.clone().and_then(|v| {
                serde_json::from_value::<kiseki_api::ResonanceLastResult>(v)
                    .map_err(|e| e.to_string())
            }));
        } else if method == "heater.last" {
            self.screen.extra.heat_last = Some(r.clone().and_then(|v| {
                serde_json::from_value::<kiseki_api::HeaterLastResult>(v).map_err(|e| e.to_string())
            }));
        } else if method == "heater.calibrate" {
            if let Some((_, got)) = &mut self.screen.extra.heat_asked {
                *got = r.clone().ok().and_then(|v| serde_json::from_value(v).ok());
            }
            self.heat_seen = None;
        } else if method == "heater.apply" {
            self.heat_seen = None;
        } else if method == "resonance.check" {
            let axis = what.rsplit(' ').next().unwrap_or("").to_lowercase();
            self.screen.extra.check = Some((
                axis,
                r.clone().and_then(|v| {
                    serde_json::from_value::<kiseki_api::ResonanceCheckResult>(v)
                        .map(|c| text::resonance_check_lines(&c))
                        .map_err(|e| e.to_string())
                }),
            ));
        }
        let quiet = matches!(
            method,
            "macros.list" | "job.objects" | "files.list" | "resonance.last" | "heater.last"
        );
        // An abort that found nothing to end (ours not started yet, or
        // already ended): said, so Ctrl-C can be pressed again.
        let nothing = method == Call::MachineAbort.method()
            && r.as_ref().is_ok_and(|v| {
                serde_json::from_value::<kiseki_api::AbortResult>(v.clone())
                    .is_ok_and(|a| a.effect == kiseki_api::AbortEffect::Nothing)
            });
        match r {
            Ok(_) if quiet => {}
            Ok(_) if nothing => {
                let t = format!("{what}: the daemon ran no command: nothing was aborted");
                self.say(Kind::Out, None, &t);
                self.screen.flash = Some(t);
            }
            Ok(_) => self.say(Kind::Out, None, &format!("{what}: done")),
            Err(e) => {
                self.say(Kind::Error, None, &format!("{what}: {e}"));
                let until = self.clock.now() + NOTE_FOR;
                let note = if unanswered {
                    e
                } else {
                    format!("refused: {e}")
                };
                self.screen.notes.insert(panel, (note, until));
            }
        }
    }

    /// The daemon's words for something that failed: kept when they say
    /// that the nozzle may rest on the bed, whatever homed or probed (a
    /// tool's key, a typed line, a macro, a job).
    fn bed_press(&mut self, text: &str) {
        if kiseki_api::nozzle_on_bed(text) {
            self.screen.extra.bed_press = Some(crate::panel::BedPress {
                text: text.to_string(),
                z_lost: false,
            });
        }
    }

    /// Z was homed since the nozzle was said to rest on the bed, by
    /// whatever: seen not homed, then homed, in the live state.
    fn check_bed(&mut self) {
        let homed = {
            let cx = self.screen.cx(self.clock.now());
            if cx.blocked.is_some() {
                return;
            }
            cx.toolhead().map(|t| t.homed.z)
        };
        let x = &mut self.screen.extra;
        match (&mut x.bed_press, homed) {
            (Some(p), Some(false)) => p.z_lost = true,
            (Some(p), Some(true)) if p.z_lost => x.bed_press = None,
            _ => {}
        }
    }

    /// The daemon's answer to an abort of the operation: it takes no
    /// further abort; one whose connection dropped leaves "connection
    /// lost" (it was running; it ends from the state as before).
    fn abort_answer(&mut self, tag: u64, r: &Result<serde_json::Value, AnswerError>) {
        let Some(id) = self.abort_for.remove(&tag) else {
            return;
        };
        let Some(o) = self
            .screen
            .extra
            .op
            .as_mut()
            .filter(|o| o.running() && o.id == id)
        else {
            return;
        };
        if matches!(r, Ok(_) | Err(AnswerError { code: Some(_), .. })) {
            o.abort_answered = true;
            if o.dropped && r.is_ok() {
                o.seen_running = true;
            }
        }
    }

    /// The answer to the long operation's request ends it, and only that:
    /// done with its lines; the daemon's error with its code and text (an
    /// abort is told by the code `cancelled` only). No answer (not sent,
    /// the session ended) does not end it: it may still run
    /// ([`crate::oper::Op::drop_answer`]). A resonance result is read
    /// again.
    fn op_answer(&mut self, tag: u64, r: &Result<serde_json::Value, AnswerError>) {
        let now = self.clock.now();
        let seq = self.screen.objs.as_ref().map_or(0, |m| m.seq);
        let Some(o) = self.screen.extra.op.as_mut().filter(|o| o.tag == Some(tag)) else {
            return;
        };
        if let Err(AnswerError { code: None, .. }) = r {
            o.drop_answer(seq);
            return;
        }
        if o.name.as_deref() == Some("resonance") {
            self.res_asked = None;
        }
        o.finish(
            now,
            match r {
                Ok(v) => OpEnd::Done(
                    crate::oper::output(v)
                        .iter()
                        .map(|l| o.bare(l).to_string())
                        .collect(),
                ),
                Err(AnswerError {
                    code: Some(code),
                    text,
                }) => OpEnd::Failed {
                    code: *code,
                    why: text.clone(),
                },
                Err(AnswerError { code: None, .. }) => return,
            },
        );
    }

    /// A daemon event: a progress line goes to the operation the state
    /// says runs. The API names no run (a progress event carries only the
    /// operation's name; K-944), so: while our request is unanswered, a
    /// line of its name is ours (the daemon runs one command at a time; a
    /// line of another name is another command's, in the log only); a
    /// line of the name of another client's operation followed now is
    /// its; any other line starts another client's operation. No line is
    /// given to an operation that has ended.
    pub fn op_event(&mut self, e: &Event) {
        let Some(name) = e.progress.as_deref() else {
            return;
        };
        let now = self.clock.now();
        let seq = self.screen.objs.as_ref().map_or(0, |m| m.seq);
        match self.screen.extra.op.as_mut().filter(|o| o.running()) {
            Some(o) if o.ours() => {
                if o.name.as_deref() == Some(name) {
                    o.push(&e.message);
                }
            }
            Some(o) if o.name.as_deref() == Some(name) => {
                // A dropped one of ours is seen running again.
                o.seen_running = true;
                o.push(&e.message);
            }
            running => {
                // Another client's of another name replaces the one
                // followed (which ran no more: the daemon runs one).
                if let Some(o) = running {
                    o.finish(now, OpEnd::Ended);
                }
                self.screen.extra.op = Some(crate::oper::foreign(name, &e.message, seq, now));
            }
        }
    }

    /// The running operation against the state: a halt is noted beside it
    /// (ours still ends by its answer); another client's ends ("ended",
    /// its result not known here) on a state newer than its first line
    /// that runs no command.
    fn check_op(&mut self) {
        let now = self.clock.now();
        let halted = self
            .screen
            .live_doc()
            .filter(|d| crate::console_tab::halted(d))
            .map(crate::console_tab::halted_reason);
        let running = self
            .screen
            .objs
            .as_ref()
            .and_then(|m| m.daemon())
            .and_then(|d| d.queue_running.clone())
            .filter(|r| !r.is_empty());
        let seq = self.screen.objs.as_ref().map_or(0, |m| m.seq);
        let live = !self.screen.stale();
        let Some(o) = self.screen.extra.op.as_mut().filter(|o| o.running()) else {
            // One that only the state names: another client's, before its
            // next progress line. Not the command of an operation followed
            // before, which the state may still name after its answer.
            if live && self.op_method != running {
                self.op_method = None;
                if let Some(r) = running.as_deref()
                    && let Some(o) = crate::oper::seen(r, seq, now)
                {
                    self.op_method = running;
                    self.screen.extra.op = Some(o);
                }
            }
            return;
        };
        if live {
            self.op_method.clone_from(&running);
        }
        if let Some(h) = &halted {
            o.halt(h);
        }
        if !live {
            return;
        }
        if o.ours() {
            if running.is_some() && running.as_deref() == o.method {
                o.seen_running = true;
            }
            return;
        }
        // Ours whose answer the drop took: running when the state runs its
        // method; ended on a state newer than the drop that runs none.
        // Another client's: running while the state runs a command; ended
        // on a state newer than its first line that runs none.
        if o.dropped && running.is_some() {
            if running.as_deref() == o.method {
                o.seen_running = true;
            }
        } else if running.is_some() {
            o.seen_running = true;
        } else if seq > o.seq_at || o.dropped && o.renewed {
            o.finish(now, OpEnd::Ended);
            if o.name.as_deref() == Some("resonance") {
                self.res_asked = None;
            }
            if o.name.as_deref() == Some("heater-calibrate") {
                self.heat_seen = None;
            }
        }
    }

    /// The heaters' results may have changed by another client, or by a
    /// reload: read again when such a command ends, or when a heater's
    /// control changes.
    fn check_heat(&mut self) {
        if self.screen.stale() {
            return;
        }
        let now = {
            let cx = self.screen.cx(self.clock.now());
            let control = cx
                .heaters()
                .iter()
                .map(|(n, h)| (n.to_string(), h.control.clone()))
                .collect();
            let cmd = cx.queue_running().filter(|r| {
                matches!(
                    *r,
                    "heater.calibrate" | "heater.apply" | "config.reload" | "session.reconnect"
                )
            });
            (cmd.map(str::to_string), control)
        };
        // (Nothing to compare the first state with.)
        if self.heat_state.as_ref().is_some_and(|was| {
            let ended = was.0.is_some() && was.0 != now.0;
            ended || was.1 != now.1
        }) {
            self.heat_seen = None;
        }
        self.heat_state = Some(now);
    }

    /// Withdraw the question when its time is up or its target changed or
    /// went.
    fn check_question(&mut self) {
        let now = self.clock.now();
        if let Some(why) = self.question_gone(now) {
            self.withdraw(why);
        }
    }

    /// An open field's Enter: its value (`v`, a number field) or its text
    /// (`t`) to its panel, and what the panel makes of it through the gate
    /// with the field's opening key. Refused, the field stays, with why,
    /// stale (an edit takes Enter again).
    fn field_done(
        &mut self,
        v: Option<Option<f64>>,
        t: Option<String>,
        at: Instant,
    ) -> Option<Input> {
        let f = self.screen.field.take()?;
        let now = self.clock.now();
        let e = {
            let s = &mut self.screen;
            let cx = shell::cx_parts(
                s.blocked(),
                s.live_doc().map(|d| d.summary),
                s.stale(),
                s.objs.as_ref(),
                &s.theme,
                now,
                &s.hist,
                &s.model,
                &s.extra,
            );
            match board_in(&mut s.dash, &mut s.others, s.tab).and_then(|b| b.panel_mut(f.panel)) {
                Some(p) => match (v, &t) {
                    (Some(v), _) => p.field(&f.what, v, &cx),
                    (None, Some(t)) => p.text(&f.what, t, &cx),
                    _ => Effect::None,
                },
                None => Effect::None,
            }
        };
        // A field always has its opening key (set in `effect`); without
        // one nothing is sent.
        let origin = f.origin;
        let keep = |app: &mut Self, f: crate::field::Field, why: String| {
            let mut f = f;
            f.mark_stale(format!("{why}: edit the value to send it"));
            f.error = Some(why);
            app.screen.field = Some(f);
        };
        let req = match e {
            Effect::Send { call, what } => Some((Req::Call(call), what)),
            Effect::Upload { local, name } => {
                let what = format!("upload {}", crate::panel::clean(&name));
                Some((Req::Upload { local, name }, what))
            }
            Effect::Refuse(why) => {
                keep(self, f, why);
                return None;
            }
            e => {
                if f.live() {
                    // Enter keeps the search.
                    self.sync_boards();
                    return None;
                }
                // A question the field leads to (a calibration's target)
                // opens only while its key is still on, as a send would.
                if matches!(e, Effect::Ask(_))
                    && let Some(w) = match origin {
                        Some(o) => self.enable_why(f.panel, o),
                        None => Some("the key that opened it is not known".into()),
                    }
                {
                    keep(self, f, format!("off now: {w}"));
                    return None;
                }
                return self.effect(f.panel, origin.unwrap_or(KeyId::Enter), e, at);
            }
        };
        let (req, what) = req?;
        let r = match origin {
            Some(o) => self.send(f.panel, o, req, what, at),
            None => Err("the key that opened it is not known".into()),
        };
        match r {
            Ok(i) => i,
            Err(why) => {
                keep(self, f, why);
                None
            }
        }
    }

    /// The text of an open live field to its panel.
    fn field_live(&mut self) {
        let Some(f) = &self.screen.field else { return };
        if !f.live() {
            return;
        }
        let (panel, what, text) = (f.panel, f.what.clone(), f.text.clone());
        if let Some(b) = self.screen.board_mut()
            && let Some(p) = b.panel_mut(panel)
        {
            p.live(&what, &text);
        }
        // The list's pick follows the search at once (a key after this one
        // in the same poll sees it).
        self.sync_boards();
    }

    /// Why the open question is no longer valid at `at` (its 10 s are up,
    /// its target changed or went), against the state now; `None`: it
    /// stands (or there is none).
    fn question_gone(&self, at: Instant) -> Option<&'static str> {
        let q = self.screen.question.as_ref()?;
        if q.expired(at) || q.expired(self.clock.now()) {
            return Some("10 s passed");
        }
        // Quitting needs no key or target.
        if q.call == Req::Quit {
            return None;
        }
        let cx = self.screen.cx(self.clock.now());
        let gone = match &q.target {
            Target::Job(k) => {
                let r = rules::reasons(
                    cx.blocked.as_deref(),
                    cx.summary,
                    cx.job().map(|j| j.state.as_str()),
                );
                job_key(&cx).as_ref() != Some(k) || r.cancel.is_some()
            }
            Target::Heaters(names) => {
                let now: Vec<String> = cx.heaters().iter().map(|(n, _)| n.to_string()).collect();
                now != *names || rules::all_off_blocked(cx.summary, cx.busy, false).is_some()
            }
            Target::Machine => false,
            Target::Running(cmd) => {
                cx.m.and_then(|m| m.daemon())
                    .and_then(|d| d.queue_running.as_ref())
                    != Some(cmd)
            }
            Target::File { name, size } => !cx
                .files()
                .and_then(|f| f.files.as_ref())
                .is_some_and(|fs| fs.iter().any(|f| &f.name == name && f.size == *size)),
            Target::Object { job, name } => {
                crate::panels2::plate_key(&cx).map(|k| k.0).as_ref() != Some(job)
                    || !crate::panels2::objects(&cx)
                        .iter()
                        .any(|o| o.name == name && !o.excluded)
            }
            Target::Level(by) => cx.level_z().0 != *by,
            Target::Heater(name) => !cx.heaters().iter().any(|(n, _)| n == name),
            Target::Axis(_) => false,
            Target::Candidate {
                axis,
                shaper,
                result,
            } => !crate::calib::last_result(&cx, axis).is_some_and(|r| {
                r.t_s.to_bits() == *result && r.candidates.iter().any(|c| &c.shaper == shaper)
            }),
            Target::Eddy(id) => !cx
                .eddy()
                .and_then(|e| e.session.as_ref())
                .is_some_and(|s| s.id == *id && s.step == "open"),
            Target::Sensitivity(hz) => !cx
                .eddy()
                .and_then(|e| e.tap.as_ref()?.measured.as_ref())
                .is_some_and(|f| f.recommended_hz.to_bits() == *hz),
            Target::ZOffset(z) => !cx
                .m
                .and_then(|m| m.gcode_offset())
                .is_some_and(|o| o.z.to_bits() == *z),
        };
        // Every question also needs its opening key enabled still (the
        // panel's own rule: recover, reconnect, delete, exclude...).
        let gone = gone || self.enable_why(q.panel, KeyId::Char(q.key)).is_some();
        gone.then_some("its target changed")
    }

    /// Take what the input thread sent (stop notes are applied, the first
    /// input found is returned), then draw.
    pub fn poll_input(&mut self) -> Option<Input> {
        if self
            .sig
            .as_ref()
            .is_some_and(|s| s.swap(false, Ordering::SeqCst))
        {
            // The process ends soon even if the terminal blocks the way
            // out ([`exit_watch`]).
            self.leaving.store(true, Ordering::SeqCst);
            return Some(Input::Terminate);
        }
        // The state the runner applied since the last poll (objects,
        // state document) counts before this poll's keys: a question whose
        // target changed is withdrawn before any key reaches it.
        self.check_op();
        self.check_bed();
        self.check_heat();
        self.check_question();
        self.check_field();
        // The lists' picks against the state the runner applied (a list
        // read since the last poll), before any key.
        self.sync_boards();
        let mut got = None;
        while got.is_none()
            && let Some(m) = self.inbox.next()
        {
            match m {
                ToMain::Stop(n) => self.stop_note(n, Via::Keys),
                ToMain::Chip(n) => self.stop_note(n, Via::Chip),
                ToMain::Term(e, at) => got = self.handle(e, at),
                ToMain::Paste(p, _) => self.paste(&p),
                ToMain::Tty(x) => self.tty_side(x),
                ToMain::Mouse(m, at) => got = self.mouse(m, at),
                ToMain::Ended(why) => {
                    // No key and no stop works any more: leave (the
                    // caller restores the terminal and says why).
                    self.ended = Some(why);
                    got = Some(Input::Terminate);
                }
            }
        }
        self.check_question();
        if self.upload.is_some() || !self.abandoned.is_empty() {
            self.sync_upload();
        }
        if got.is_none() {
            got = self.fetch_due();
        }
        self.sync_feed();
        self.sync_boards();
        self.draw();
        got
    }

    /// Each tab's focus kept on a shown panel.
    fn sync_boards(&mut self) {
        let now = self.clock.now();
        let s = &mut self.screen;
        let cx = shell::cx_parts(
            s.blocked(),
            s.live_doc().map(|d| d.summary),
            s.stale(),
            s.objs.as_ref(),
            &s.theme,
            now,
            &s.hist,
            &s.model,
            &s.extra,
        );
        s.dash.sync(&cx);
        for b in &mut s.others {
            b.sync(&cx);
        }
    }
}

/// Which chain a stop note comes from: the keys' (Ctrl-\\ twice; also
/// every answer, which the stop line gives for either) or the STOP chip's
/// (two clicks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// Ctrl-\\ pressed twice (and the stop line's answers).
    Keys,
    /// The STOP chip clicked twice.
    Chip,
}

/// The methods the app sends by itself ([`App::fetch`]): reads only.
pub const FETCHED: [&str; 5] = [
    "macros.list",
    "files.list",
    "job.objects",
    "resonance.last",
    "heater.last",
];

/// What has the keyboard (rule 2 of [`App::key`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The panels and the global keys.
    None,
    /// A field, a macro's form or the search.
    Field,
    /// A question.
    Question,
    /// The console line (the Console tab's, or the `/` line).
    Line,
}

/// The mode last opened, by which key, and that key's last event while
/// it continues the run that opened the mode (`None`: that run ended).
#[derive(Debug, Clone, Copy)]
struct Guard {
    mode: Mode,
    key: Key,
    last: Option<Instant>,
}

/// The run of the key that aborted our operation ([`App::key`], rule 3).
#[derive(Debug, Clone)]
struct AbortRun {
    /// Ctrl-C or `x`.
    key: Key,
    /// Its last event.
    last: Instant,
    /// The operation it aborted ([`crate::oper::Op::id`]).
    op: u64,
    /// Its name, for people.
    what: String,
}

/// A key that inserts or deletes characters (a history recall, a
/// completion or a cursor move is not an edit, even when the text
/// changes).
fn edit_key(k: Key) -> bool {
    matches!(
        k,
        Key::Char(_) | Key::Backspace | Key::Delete | Key::Ctrl('h' | 'd' | 'k' | 'u' | 'w' | 'y')
    )
}

/// Why a request of `method` is not sent while one is unanswered (the
/// web's words where it has them).
fn busy_why(method: &str) -> String {
    match method {
        "machine.jog" => "waiting for the last jog".into(),
        "machine.force_move" => "waiting for the last Z step".into(),
        "gcode_offset.adjust" => "waiting for the last step".into(),
        m => format!("waiting for the answer to the last {m}"),
    }
}

/// The Dashboard's panels take keys now.
fn dashboard_keys(s: &Screen, term: (u16, u16)) -> bool {
    shell::dash_live(s, term) && s.popup.is_none()
}

/// A command word's one-line help (clap's `about`).
pub fn about(word: &str) -> String {
    use clap::CommandFactory as _;
    let c = kiseki_cli::cli::Line::command();
    c.find_subcommand(word)
        .and_then(|s| s.get_about())
        .map_or_else(String::new, |a| a.to_string())
}

/// Why a command word would be refused now, where an enable rule maps to
/// it (`None`: no rule says no).
pub fn word_why(word: &str, cx: &crate::panel::Cx) -> Option<String> {
    let r = rules::reasons(
        cx.blocked.as_deref(),
        cx.summary,
        cx.job().map(|j| j.state.as_str()),
    );
    let m = cx.machine_why();
    match word {
        "heater" | "fan" | "speed" | "flow" => r.heat,
        "home" | "jog" | "enable" | "disable" | "endstops" | "probe-at" => r.moves,
        "pause" => r.pause,
        "resume" => r.resume,
        "cancel" => r.cancel,
        "recover" => m.recover,
        "reconnect" => m.reconnect,
        _ => None,
    }
}

/// Leave the cells of the images `placed` out of the frame's diff: the
/// image covers them.
fn skip_cells(buf: &mut ratatui::buffer::Buffer, placed: &[crate::gfx::Placed]) {
    for p in placed {
        let a = p.cells.intersection(buf.area);
        for y in a.top()..a.bottom() {
            for x in a.left()..a.right() {
                buf[(x, y)].set_diff_option(ratatui::buffer::CellDiffOption::Skip);
            }
        }
    }
}

/// A backend that never asks the terminal where its cursor is: the
/// cursor position is the last one set (the origin before any).
///
/// ratatui's [`Terminal::clear`] asks (crossterm's `cursor::position`),
/// and crossterm reads that answer from stdin on the calling thread for up
/// to 2 s: a second reader beside the input thread's, which took the bytes
/// it found, a Ctrl-\ among them, and held the frame meanwhile. Nothing
/// but the input thread reads the terminal.
pub struct NoAsk<B> {
    inner: B,
    at: ratatui::layout::Position,
}

impl<B> NoAsk<B> {
    /// `inner`, its cursor at the origin.
    pub fn new(inner: B) -> NoAsk<B> {
        NoAsk {
            inner,
            at: ratatui::layout::Position::ORIGIN,
        }
    }
}

impl<B: ratatui::backend::Backend> ratatui::backend::Backend for NoAsk<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), B::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.inner.draw(content)
    }
    fn append_lines(&mut self, n: u16) -> Result<(), B::Error> {
        self.inner.append_lines(n)
    }
    fn hide_cursor(&mut self) -> Result<(), B::Error> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), B::Error> {
        self.inner.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<ratatui::layout::Position, B::Error> {
        Ok(self.at)
    }
    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        p: P,
    ) -> Result<(), B::Error> {
        let p = p.into();
        self.inner.set_cursor_position(p)?;
        self.at = p;
        Ok(())
    }
    fn clear(&mut self) -> Result<(), B::Error> {
        self.inner.clear()
    }
    fn clear_region(&mut self, t: ratatui::backend::ClearType) -> Result<(), B::Error> {
        self.inner.clear_region(t)
    }
    fn size(&self) -> Result<ratatui::layout::Size, B::Error> {
        self.inner.size()
    }
    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, B::Error> {
        self.inner.window_size()
    }
    fn flush(&mut self) -> Result<(), B::Error> {
        self.inner.flush()
    }
}

/// The TUI on the process's terminal.
pub type RealApp = App<NoAsk<ratatui::backend::CrosstermBackend<std::io::Stdout>>>;

impl RealApp {
    /// The alternate screen, raw mode and bracketed paste on, the history
    /// loaded.
    pub fn open(inbox: Box<dyn Inbox>, screen: Screen) -> kiseki_cli::client::Res<RealApp> {
        use ratatui::crossterm::terminal;
        panic_hook();
        let sig = term::signal_flag();
        let hist = editor::history_path();
        let fail = |e: std::io::Error| kiseki_cli::client::Fail::failed(format!("terminal: {e}"));
        // Not `ratatui::try_init`: its panic hook puts the terminal back on
        // a panic of any thread, which would leave raw mode off (Ctrl-\ a
        // SIGQUIT) while the main thread still runs. [`panic_hook`] does
        // it for the main thread only.
        terminal::enable_raw_mode().map_err(fail)?;
        let mut out = std::io::stdout();
        if let Err(e) = enter(&mut out, screen.mouse) {
            restore();
            return Err(fail(e));
        }
        let t = match Terminal::new(NoAsk::new(ratatui::backend::CrosstermBackend::new(out))) {
            Ok(t) => t,
            Err(e) => {
                restore();
                return Err(fail(e));
            }
        };
        let clock = Clock::real();
        let mut a = App::with(t, inbox, screen, clock.clone());
        a.screen.ed = editor::Editor::new(editor::load_history(hist.as_deref()));
        a.hist = hist;
        let nb = crate::gfx::open_nonblocking();
        let _ = exit_watch(
            &clock,
            sig.clone(),
            a.leaving.clone(),
            nb.as_ref().and_then(|f| f.try_clone().ok()),
        );
        a.sig = Some(sig);
        a.real = true;
        a.raw = Box::new(std::io::stdout());
        if let Some(f) = nb {
            a.pic_out = Some(Box::new(f));
        }
        a.window_px = Box::new(|| {
            ratatui::crossterm::terminal::window_size()
                .ok()
                .map(|w| (w.width, w.height))
                .filter(|p| p.0 > 0 && p.1 > 0)
        });
        Ok(a)
    }
}

/// After SIGTERM or SIGHUP the process ends within this long even when
/// the terminal takes nothing (a stalled terminal blocks the way out).
pub const EXIT_GRACE: Duration = Duration::from_millis(800);

/// Watch for a signal (`sig` still set: the main thread has not taken
/// it, or `leaving`: it has): if the process is still there
/// [`EXIT_GRACE`] later, put the terminal back without blocking (one
/// write to `out`, the terminal opened non-blocking, of what fits; raw
/// mode off) and end it (status 130).
pub fn exit_watch(
    clock: &Clock,
    sig: Arc<AtomicBool>,
    leaving: Arc<AtomicBool>,
    mut out: Option<std::fs::File>,
) -> std::io::Result<()> {
    let c = clock.clone();
    clock
        .spawn_daemon("ks-tui-exit", move || {
            let mut since: Option<Instant> = None;
            loop {
                c.sleep(Duration::from_millis(50));
                if since.is_none() && (sig.load(Ordering::SeqCst) || leaving.load(Ordering::SeqCst))
                {
                    since = Some(c.now());
                }
                if since.is_some_and(|s| c.elapsed(s) >= EXIT_GRACE) {
                    if let Some(o) = &mut out {
                        let _ = std::io::Write::write(o, &restore_bytes());
                    }
                    let _ = ratatui::crossterm::terminal::disable_raw_mode();
                    std::process::exit(130);
                }
            }
        })
        .map(|_| ())
}

/// What [`restore_to`] writes, in one piece (raw mode aside).
pub fn restore_bytes() -> Vec<u8> {
    use ratatui::crossterm::{cursor, event, queue, terminal};
    let mut v = crate::gfx::ST.to_vec();
    let _ = queue!(v, event::DisableMouseCapture, event::DisableBracketedPaste);
    v.extend(crate::gfx::leave_bytes());
    let _ = queue!(v, terminal::LeaveAlternateScreen, cursor::Show);
    v
}

/// Take the terminal: the alternate screen, bracketed paste, and the
/// mouse unless `mouse` is off (`--no-mouse`): button presses, drags and
/// the wheel. Shift + drag stays the terminal's own selection in most
/// terminals.
pub fn enter(out: &mut impl std::io::Write, mouse: bool) -> std::io::Result<()> {
    use ratatui::crossterm::{event, execute, terminal};
    execute!(
        out,
        terminal::EnterAlternateScreen,
        event::EnableBracketedPaste
    )?;
    if mouse {
        execute!(out, event::EnableMouseCapture)?;
    }
    Ok(())
}

/// Put the terminal back: mouse reporting off, bracketed paste off, raw
/// mode off, the main screen, the cursor shown.
pub fn restore() {
    restore_to(&mut std::io::stdout(), || {
        let _ = ratatui::crossterm::terminal::disable_raw_mode();
    });
}

/// [`restore`] writing to `out`, with `raw_off` turning raw mode off
/// (after the mouse and the paste, before the main screen comes back).
/// A string terminator comes first: a picture cut short ends there.
pub fn restore_to(out: &mut impl std::io::Write, raw_off: impl FnOnce()) {
    use ratatui::crossterm::{cursor, event, execute, terminal};
    let _ = out.write_all(crate::gfx::ST);
    let _ = execute!(
        out,
        event::DisableMouseCapture,
        event::DisableBracketedPaste
    );
    raw_off();
    crate::gfx::leave(out);
    let _ = execute!(out, terminal::LeaveAlternateScreen, cursor::Show);
}

/// A panic's report while the terminal is the TUI's, kept to be printed
/// once it is restored: the first [`LATE_KEPT`], then only their count (a
/// helper retried every second would otherwise pile them up for hours).
static LATE: std::sync::Mutex<(Vec<String>, usize)> = std::sync::Mutex::new((Vec::new(), 0));

/// How many panic reports of other threads are kept for [`late_panics`].
pub const LATE_KEPT: usize = 4;

/// The panic reports of threads other than the main one, taken (to print
/// after the terminal is restored); past [`LATE_KEPT`], one line counts
/// the rest.
pub fn late_panics() -> Vec<String> {
    LATE.lock()
        .map(|mut l| {
            let (mut v, more) = std::mem::take(&mut *l);
            if more > 0 {
                v.push(format!("... and {more} more panic reports like these"));
            }
            v
        })
        .unwrap_or_default()
}

/// A panic puts the terminal back only when it is the main thread's (the
/// process then ends). Another thread's panic leaves raw mode on, so
/// Ctrl-\ stays a key and never a SIGQUIT while the main thread still
/// runs; its report is kept for [`late_panics`]. The input thread's panic
/// also reaches the main thread ([`ToMain::Ended`]), which leaves.
pub fn panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            if restores_on_panic(std::thread::current().name()) {
                restore();
                prev(i);
            } else if let Ok(mut l) = LATE.lock() {
                if l.0.len() < LATE_KEPT {
                    let name = std::thread::current().name().unwrap_or("?").to_string();
                    l.0.push(format!("thread `{name}` panicked: {i}"));
                } else {
                    l.1 += 1;
                }
            }
        }));
    });
}

/// Whether a panic on the thread named `name` restores the terminal: the
/// main thread's only.
pub fn restores_on_panic(name: Option<&str>) -> bool {
    name == Some("main")
}

impl<B: Backend> Drop for App<B> {
    fn drop(&mut self) {
        if self.real {
            restore();
        }
    }
}

/// The app shared between the reconnect loop and the console runner (the
/// runner owns its front for one session at a time).
pub struct AppFront<B: Backend>(pub Rc<RefCell<App<B>>>);

impl<B: Backend> Front for AppFront<B> {
    fn poll(&mut self) -> Option<Input> {
        self.0.borrow_mut().poll_input()
    }

    fn line(&mut self, kind: Kind, text: &str) {
        let mut a = self.0.borrow_mut();
        a.say(kind, None, text);
        // Why a typed line failed.
        if kind == Kind::Error {
            a.bed_press(text);
        }
    }

    fn event(&mut self, e: &Event) {
        let k = match e.progress {
            Some(_) => Kind::Progress,
            None => Kind::Event(e.level),
        };
        let mut a = self.0.borrow_mut();
        a.say(k, Some(e.t_s), &text::event_line(e));
        if e.level == kiseki_api::Level::Error {
            a.bed_press(&e.message);
        }
        a.op_event(e);
    }

    fn busy(&mut self, running: Option<&str>) {
        let mut a = self.0.borrow_mut();
        if let Some(l) = running.filter(|l| !l.is_empty()) {
            a.say(Kind::Echo, None, l);
        }
        a.screen.model.busy = running.map(String::from);
    }

    fn objects(&mut self, m: &kiseki_api::objects::Model, _t_s: f64) {
        let mut a = self.0.borrow_mut();
        a.screen.model.hotends = crate::panel::tool_heaters(Some(m));
        a.screen.objs = Some(m.clone());
    }

    fn answer(&mut self, tag: u64, r: Result<serde_json::Value, AnswerError>) {
        self.0.borrow_mut().answer(tag, r);
    }

    fn state(&mut self, d: &StateDoc) {
        let mut a = self.0.borrow_mut();
        let now = a.clock.now();
        let hs: Vec<(String, Option<f64>, f64)> = d
            .heaters
            .iter()
            .map(|h| (h.name.clone(), h.temp, h.target))
            .collect();
        a.screen.hist.push(now, &hs);
        a.screen.daemon_at = Some((d.t_s, now));
        a.screen.model.doc = Some(d.clone());
        a.screen.state_fresh = true;
        a.screen.state_bad = false;
    }

    /// The objects stopped parsing (the runner logs why, once): the last
    /// good state stays drawn, marked stale, until one parses again.
    fn state_failed(&mut self, _why: &str) {
        let mut a = self.0.borrow_mut();
        a.screen.state_fresh = false;
        a.screen.state_bad = true;
    }

    fn wants_state(&self) -> bool {
        true
    }
}

/// The time now on the app's clock.
pub fn now<B: Backend>(a: &Rc<RefCell<App<B>>>) -> Instant {
    a.borrow().clock.now()
}

/// Each tab's panels synced to the state of `s` (as every poll does): for
/// screens drawn without an app (the `screens` example).
pub fn sync_for_dump(s: &mut Screen, now: Instant) {
    let cx = shell::cx_parts(
        s.blocked(),
        s.live_doc().map(|d| d.summary),
        s.stale(),
        s.objs.as_ref(),
        &s.theme,
        now,
        &s.hist,
        &s.model,
        &s.extra,
    );
    s.dash.sync(&cx);
    for b in &mut s.others {
        b.sync(&cx);
    }
}
