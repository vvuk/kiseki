// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Our Slint platform: one `MinimalSoftwareWindow`, Slint's time from a
//! `kiseki-time` clock (virtual in the tests), and a loop that sleeps
//! until a touch, a task or Slint's next timer, and draws only when
//! Slint says the window changed.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kiseki_time::{Clock, Monitor};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, PhysicalSize, PlatformError};

use crate::backend::Backend;
use crate::frame::{Frame, Rect};
use crate::msg::{SessionUi, UiMsg};
use crate::palette::{self, Theme};
use crate::perf::{Auto, Level};
use crate::ui;

/// A touch (or a mouse button in the preview), in display pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// The finger went down.
    Press {
        /// X.
        x: f32,
        /// Y.
        y: f32,
    },
    /// The finger moved while down.
    Move {
        /// X.
        x: f32,
        /// Y.
        y: f32,
    },
    /// The finger lifted.
    Release {
        /// X.
        x: f32,
        /// Y.
        y: f32,
    },
}

/// Where a touch goes: the touch thread ([`crate::touch::Touches`]), or
/// the screens' loop directly ([`Inbox`]).
pub trait TouchIn: Send + Sync {
    /// Hand on a touch.
    fn input(&self, i: Input);
}

impl TouchIn for Inbox {
    fn input(&self, i: Input) {
        Inbox::input(self, i);
    }
}

type Task = Box<dyn FnOnce() + Send>;

/// What the touch thread hands the loop, kept in the order it was handed:
/// a touch it forwarded, or one of the stop's messages.
#[derive(Debug)]
enum Ordered {
    Input(Input),
    Stop(UiMsg),
}

#[derive(Default)]
struct Queue {
    /// Touches and the stop's messages, in the order they were handed:
    /// a touch forwarded while the guard was on is applied while it is
    /// on, however late the loop takes it.
    ordered: VecDeque<Ordered>,
    /// The touches among `ordered`.
    inputs: usize,
    /// The session's messages.
    session: VecDeque<UiMsg>,
    tasks: Vec<Task>,
    quit: bool,
}

impl Queue {
    fn idle(&self) -> bool {
        self.ordered.is_empty() && self.session.is_empty() && self.tasks.is_empty() && !self.quit
    }
}

/// At most this many touches wait for the loop; more are dropped. A
/// loop that is stuck does not collect touches to replay once it runs
/// again.
pub const MAX_INPUTS: usize = 64;

/// At most this many of the session's messages wait for the loop. A state
/// document replaces the one waiting (only the latest counts); past the
/// cap the oldest other session message is dropped (the extra, too,
/// replaces the one waiting). An answer is never dropped, nor the
/// connection's state (the latest of each kind waits). The stop's
/// messages are never dropped (they come at the pace of taps).
pub const MAX_SESSION_MSGS: usize = 64;

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queue")
            .field("ordered", &self.ordered)
            .field("session", &self.session)
            .field("tasks", &self.tasks.len())
            .field("quit", &self.quit)
            .finish()
    }
}

/// What other threads hand to the loop: touches, messages, tasks to run
/// on the loop's thread, and the request to end. The touches and the
/// stop's messages stay in one queue, in the order they were handed; the
/// session's messages are a queue of their own.
#[derive(Debug)]
pub struct Inbox(Monitor<Queue>);

impl Inbox {
    /// An empty inbox (the loop's own comes from [`Gui::inbox`]).
    pub fn new(clock: &Clock) -> Arc<Inbox> {
        Arc::new(Inbox(Monitor::new(clock, Queue::default())))
    }

    /// The touches handed in and not yet taken (for tests).
    #[cfg(test)]
    pub(crate) fn pending_inputs(&self) -> Vec<Input> {
        self.0
            .lock()
            .ordered
            .iter()
            .filter_map(|o| match o {
                Ordered::Input(i) => Some(*i),
                Ordered::Stop(_) => None,
            })
            .collect()
    }

    /// The messages handed in and not yet taken (for tests): the
    /// session's, then the stop's.
    #[cfg(test)]
    pub(crate) fn pending_msgs(&self) -> Vec<UiMsg> {
        let q = self.0.lock();
        q.session
            .iter()
            .cloned()
            .chain(q.ordered.iter().filter_map(|o| match o {
                Ordered::Stop(m) => Some(m.clone()),
                Ordered::Input(_) => None,
            }))
            .collect()
    }

    /// Hand a touch to the loop (dropped when [`MAX_INPUTS`] wait).
    pub fn input(&self, i: Input) {
        {
            let mut q = self.0.lock();
            if q.inputs >= MAX_INPUTS {
                return;
            }
            q.inputs += 1;
            q.ordered.push_back(Ordered::Input(i));
        }
        self.0.notify_all();
    }

    /// Hand a message to the screens. The stop's are never dropped and
    /// keep their place among the touches. A state document replaces the
    /// one waiting, and the session's messages are capped
    /// ([`MAX_SESSION_MSGS`]): a loop that is stuck does not make the
    /// inbox grow.
    pub fn post(&self, m: UiMsg) {
        {
            let mut q = self.0.lock();
            if let UiMsg::Stop(_) = m {
                q.ordered.push_back(Ordered::Stop(m));
            } else {
                // Only the latest state document, the latest extra and
                // the latest progress line (a flood of progress never
                // pushes a result out).
                let latest = |x: &UiMsg| match x {
                    UiMsg::Session(SessionUi::State(_)) => 1,
                    UiMsg::Session(SessionUi::Extra(_)) => 2,
                    UiMsg::Session(SessionUi::Progress { .. }) => 3,
                    _ => 0,
                };
                let k = latest(&m);
                if k != 0 {
                    q.session.retain(|x| latest(x) != k);
                }
                // The connection's state is never dropped (a lost one
                // frees every slot): one of each kind waits, the latest,
                // so the last one waiting is the connection's state now.
                if let UiMsg::Session(SessionUi::Link(l)) = &m {
                    let kind = std::mem::discriminant(l);
                    q.session.retain(|x| {
                        !matches!(x, UiMsg::Session(SessionUi::Link(o))
                            if std::mem::discriminant(o) == kind)
                    });
                }
                // An answer is never dropped: it frees its slot (there is
                // exactly one per request the screens made).
                if q.session.len() >= MAX_SESSION_MSGS
                    && let Some(i) = q.session.iter().position(|x| {
                        !matches!(
                            x,
                            UiMsg::Session(SessionUi::Answered { .. } | SessionUi::Link(_))
                        )
                    })
                {
                    q.session.remove(i);
                }
                q.session.push_back(m);
            }
        }
        self.0.notify_all();
    }

    /// Run `f` on the loop's thread.
    pub fn task(&self, f: impl FnOnce() + Send + 'static) {
        self.0.lock().tasks.push(Box::new(f));
        self.0.notify_all();
    }

    /// End the loop.
    pub fn quit(&self) {
        self.0.lock().quit = true;
        self.0.notify_all();
    }
}

struct Proxy(Arc<Inbox>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.0.quit();
        Ok(())
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), EventLoopError> {
        self.0.task(event);
        Ok(())
    }
}

struct GuiPlatform {
    window: Rc<MinimalSoftwareWindow>,
    clock: Clock,
    start: Instant,
    inbox: Arc<Inbox>,
}

impl Platform for GuiPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.elapsed(self.start)
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.inbox.clone())))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        Err(PlatformError::Other(
            "ks-gui runs its own loop (Gui::run)".into(),
        ))
    }
}

/// Counts of the loop's work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Times the loop woke (a touch, a task, a timer or the first pass).
    pub wakes: u64,
    /// Frames drawn.
    pub frames: u64,
    /// Pixels drawn, summed over the frames.
    pub pixels: u64,
    /// The last frame's time: drawing it, turning it and handing it to
    /// the display (what `auto` judges).
    pub last_frame: Duration,
}

/// One drawn frame: what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    /// The changed rectangles (at most three).
    pub rects: Vec<Rect>,
}

impl Drawn {
    /// Pixels drawn.
    pub fn pixels(&self) -> u64 {
        self.rects.iter().map(Rect::area).sum()
    }
}

/// What runs the screens on the loop's thread: the messages of the
/// other threads, and a look after each frame drawn.
pub trait Shell {
    /// Apply a message.
    fn message(&mut self, app: &ui::App, m: UiMsg);
    /// A frame was drawn (the layout may have changed).
    fn drawn(&mut self, app: &ui::App);
}

/// The interface on one display: Slint's window and screens, the frame
/// and the back end that shows it.
pub struct Gui {
    window: Rc<MinimalSoftwareWindow>,
    app: ui::App,
    frame: Frame,
    backend: Box<dyn Backend>,
    inbox: Arc<Inbox>,
    clock: Clock,
    stats: Stats,
    shell: Option<Box<dyn Shell>>,
    perf: Auto,
    slow: Option<Arc<AtomicBool>>,
}

impl Gui {
    /// Install the platform and create the screens at the back end's
    /// size and pixel format. Once per process: Slint keeps one platform
    /// (its event-loop proxy is process-wide), so a second call fails.
    pub fn new(clock: Clock, backend: Box<dyn Backend>, theme: Theme) -> Result<Gui, String> {
        let (w, h) = backend.size();
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        let inbox = Inbox::new(&clock);
        slint::platform::set_platform(Box::new(GuiPlatform {
            window: window.clone(),
            start: clock.now(),
            clock: clock.clone(),
            inbox: inbox.clone(),
        }))
        .map_err(|e| format!("Slint platform: {e}"))?;
        let app = ui::App::new().map_err(|e| format!("screens: {e}"))?;
        window.set_size(PhysicalSize::new(w, h));
        app.show().map_err(|e| format!("window: {e}"))?;
        palette::of(theme).apply(&app.global::<ui::Palette>());
        Ok(Gui {
            window,
            frame: Frame::new(w, h, backend.format()),
            app,
            backend,
            inbox,
            clock,
            stats: Stats::default(),
            shell: None,
            perf: Auto::new(Level::Normal),
            slow: None,
        })
    }

    /// Run at the performance level `level` (proposal section 6.4,
    /// [`crate::perf`]); `slow` is set while values should come at most
    /// once a second (the session reads it). `auto` times the frames
    /// drawn from now on.
    pub fn set_performance(&mut self, level: Level, slow: Arc<AtomicBool>) {
        self.perf = Auto::new(level);
        self.slow = Some(slow);
        self.apply_level(self.perf.level());
    }

    /// The performance level in force.
    pub fn performance(&self) -> Level {
        self.perf.level()
    }

    /// A frame of `pixels` drawn in `took`, as the loop counts it for
    /// `auto` (the tests give made-up times; the loop gives its own).
    pub fn frame_timed(&mut self, pixels: u64, took: Duration) {
        let total = u64::from(self.frame.width()) * u64::from(self.frame.height());
        if let Some(l) = self.perf.frame(pixels, total, took) {
            self.apply_level(l);
        }
    }

    fn apply_level(&self, l: Level) {
        self.app.global::<ui::Perf>().set_slide(l.slides());
        if let Some(s) = &self.slow {
            s.store(l.slow_values(), Ordering::SeqCst);
        }
    }

    /// The shell the messages go to.
    pub fn set_shell(&mut self, s: Box<dyn Shell>) {
        self.shell = Some(s);
    }

    /// Apply a message now (to the shell; dropped without one).
    pub fn message(&mut self, m: UiMsg) {
        if let Some(s) = &mut self.shell {
            s.message(&self.app, m);
        }
    }

    /// The screens.
    pub fn app(&self) -> &ui::App {
        &self.app
    }

    /// The clock the loop and Slint's timers run on.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// The inbox other threads hand touches and tasks to.
    pub fn inbox(&self) -> Arc<Inbox> {
        self.inbox.clone()
    }

    /// The frame as last drawn.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// The loop's counts.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Hand a touch to Slint now.
    pub fn dispatch(&self, i: Input) {
        let pos = |x: f32, y: f32| LogicalPosition::new(x, y);
        let ev = match i {
            Input::Press { x, y } => WindowEvent::PointerPressed {
                position: pos(x, y),
                button: PointerEventButton::Left,
            },
            Input::Move { x, y } => WindowEvent::PointerMoved {
                position: pos(x, y),
            },
            Input::Release { x, y } => WindowEvent::PointerReleased {
                position: pos(x, y),
                button: PointerEventButton::Left,
            },
        };
        let _ = self.window.dispatch_event_with_result(ev);
        if let Input::Release { .. } = i {
            // A finger that lifts is gone: no hover stays behind.
            let _ = self
                .window
                .dispatch_event_with_result(WindowEvent::PointerExited);
        }
    }

    /// Update Slint's timers and animations, and draw the frame if Slint
    /// says it changed; the back end shows the changed rectangles.
    pub fn render(&mut self) -> std::io::Result<Option<Drawn>> {
        slint::platform::update_timers_and_animations();
        let mut rects = None;
        let frame = &mut self.frame;
        let t0 = self.clock.now();
        self.window
            .draw_if_needed(|r| rects = Some(frame.render(r)));
        let Some(rects) = rects else {
            return Ok(None);
        };
        // The whole frame: drawing, the rotation's copy and the write to
        // the display (on an SPI panel the write is the slow part).
        self.backend.present(&self.frame, &rects)?;
        let took = self.clock.elapsed(t0);
        self.stats.last_frame = took;
        if let Some(s) = &mut self.shell {
            s.drawn(&self.app);
        }
        let d = Drawn { rects };
        self.stats.frames += 1;
        self.stats.pixels += d.pixels();
        self.frame_timed(d.pixels(), took);
        Ok(Some(d))
    }

    /// Run until [`Inbox::quit`]: apply the session's messages, then the
    /// touches and the stop's messages in the order they were handed, run
    /// the tasks, draw what changed, then sleep until the next touch, task or Slint timer. An
    /// animation running wakes it every 16 ms; nothing else does.
    pub fn run(&mut self) -> std::io::Result<()> {
        loop {
            self.stats.wakes += 1;
            let (ordered, session, tasks, quit) = {
                let mut q = self.inbox.0.lock();
                q.inputs = 0;
                (
                    std::mem::take(&mut q.ordered),
                    std::mem::take(&mut q.session),
                    std::mem::take(&mut q.tasks),
                    q.quit,
                )
            };
            if quit {
                return Ok(());
            }
            slint::platform::update_timers_and_animations();
            for m in session {
                self.message(m);
            }
            // The touches and the stop's messages in the order they were
            // handed: a touch forwarded under the guard meets the guard.
            for o in ordered {
                match o {
                    Ordered::Input(i) => self.dispatch(i),
                    Ordered::Stop(m) => self.message(m),
                }
            }
            for t in tasks {
                t();
            }
            self.render()?;
            let next = if self.window.has_active_animations() {
                Some(Duration::from_millis(16))
            } else {
                slint::platform::duration_until_next_timer_update()
            };
            let deadline = next.and_then(|d| self.clock.now().checked_add(d));
            self.inbox
                .0
                .wait_until(deadline, |q| (!q.idle()).then_some(()));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::msg::{Link, StopUi};

    fn doc(t: f64) -> UiMsg {
        let mut d: kiseki_api::StateDoc = serde_json::from_str(
            &std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../kiseki-tui/tests/fixtures/printing.json"),
            )
            .unwrap(),
        )
        .unwrap();
        d.t_s = t;
        UiMsg::Session(SessionUi::State(Box::new(d)))
    }

    /// A flood of progress lines keeps only the latest, and never pushes
    /// a result out of a stuck loop's inbox.
    #[test]
    fn a_progress_flood_keeps_the_results() {
        let clock = kiseki_time::World::new(1);
        let inbox = Inbox::new(&clock);
        inbox.post(UiMsg::Session(SessionUi::Output {
            what: "Level Z".into(),
            lines: vec!["z-tilt: done".into()],
        }));
        for i in 0..1_000 {
            inbox.post(UiMsg::Session(SessionUi::Progress {
                op: "bed-mesh".into(),
                line: format!("bed-mesh: point {i}/1000"),
            }));
        }
        let m = inbox.pending_msgs();
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(matches!(&m[0], UiMsg::Session(SessionUi::Output { .. })));
        assert!(
            matches!(&m[1], UiMsg::Session(SessionUi::Progress { line, .. }) if line == "bed-mesh: point 999/1000")
        );
    }

    /// A loop that never takes its messages: the state documents keep
    /// only the latest, the session's other messages stay capped, and
    /// the stop's are all kept, in order.
    #[test]
    fn a_stuck_loop_does_not_grow_the_inbox() {
        let clock = kiseki_time::World::new(1);
        let inbox = Inbox::new(&clock);
        inbox.post(UiMsg::Stop(StopUi::Armed(true)));
        for i in 0..10_000 {
            inbox.post(doc(f64::from(i)));
        }
        for _ in 0..1_000 {
            inbox.post(UiMsg::Session(SessionUi::Link(Link::Lost {
                why: "x".into(),
            })));
        }
        inbox.post(doc(20_000.0));
        inbox.post(UiMsg::Stop(StopUi::Sent));
        let m = inbox.pending_msgs();
        assert!(m.len() <= MAX_SESSION_MSGS + 2, "{}", m.len());
        let states: Vec<f64> = m
            .iter()
            .filter_map(|x| match x {
                UiMsg::Session(SessionUi::State(d)) => Some(d.t_s),
                _ => None,
            })
            .collect();
        assert_eq!(states, vec![20_000.0], "only the latest state");
        let stops: Vec<&UiMsg> = m.iter().filter(|x| matches!(x, UiMsg::Stop(_))).collect();
        assert_eq!(
            stops,
            vec![
                &UiMsg::Stop(StopUi::Armed(true)),
                &UiMsg::Stop(StopUi::Sent)
            ]
        );
        // The latest state comes after the links posted before it.
        let session: Vec<&UiMsg> = m
            .iter()
            .filter(|x| matches!(x, UiMsg::Session(_)))
            .collect();
        assert!(matches!(
            session.last(),
            Some(UiMsg::Session(SessionUi::State(_)))
        ));
    }

    /// The connection's state is never dropped past the cap: a lost
    /// connection reaches the screens (it frees every slot) however many
    /// refusals came around it, and the last one waiting is the latest.
    #[test]
    fn the_connections_state_is_never_dropped() {
        let clock = kiseki_time::World::new(1);
        let inbox = Inbox::new(&clock);
        let refused = || {
            UiMsg::Session(SessionUi::Refused {
                what: "x".into(),
                why: "y".into(),
            })
        };
        inbox.post(UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })));
        for _ in 0..500 {
            inbox.post(refused());
        }
        inbox.post(UiMsg::Session(SessionUi::Link(Link::Lost {
            why: "reset".into(),
        })));
        for _ in 0..500 {
            inbox.post(refused());
        }
        let links: Vec<UiMsg> = inbox
            .pending_msgs()
            .into_iter()
            .filter(|m| matches!(m, UiMsg::Session(SessionUi::Link(_))))
            .collect();
        assert_eq!(
            links,
            vec![
                UiMsg::Session(SessionUi::Link(Link::Up {
                    printer: "p".into()
                })),
                UiMsg::Session(SessionUi::Link(Link::Lost {
                    why: "reset".into()
                })),
            ]
        );
        assert!(inbox.pending_msgs().len() <= MAX_SESSION_MSGS + 2);
    }

    /// The touches and the stop's messages keep the order they were
    /// handed in, whatever the loop's lag: touches past [`MAX_INPUTS`] are
    /// dropped, the stop's messages never.
    #[test]
    fn touches_and_the_stops_messages_stay_in_order() {
        let clock = kiseki_time::World::new(1);
        let inbox = Inbox::new(&clock);
        let p = |x: f32| Input::Press { x, y: 0.0 };
        inbox.post(UiMsg::Stop(StopUi::Guard(true)));
        inbox.input(p(1.0));
        inbox.post(UiMsg::Session(SessionUi::Link(Link::Lost {
            why: "x".into(),
        })));
        inbox.input(p(2.0));
        inbox.post(UiMsg::Stop(StopUi::Guard(false)));
        for i in 0..1000 {
            inbox.input(p(10.0 + i as f32));
        }
        inbox.post(UiMsg::Stop(StopUi::Armed(true)));
        let q = inbox.0.lock();
        let order: Vec<String> = q.ordered.iter().take(4).map(|o| format!("{o:?}")).collect();
        assert_eq!(
            order,
            vec![
                format!("{:?}", Ordered::Stop(UiMsg::Stop(StopUi::Guard(true)))),
                format!("{:?}", Ordered::Input(p(1.0))),
                format!("{:?}", Ordered::Input(p(2.0))),
                format!("{:?}", Ordered::Stop(UiMsg::Stop(StopUi::Guard(false)))),
            ]
        );
        assert_eq!(q.inputs, MAX_INPUTS);
        assert_eq!(
            q.ordered
                .iter()
                .filter(|o| matches!(o, Ordered::Input(_)))
                .count(),
            MAX_INPUTS
        );
        assert!(matches!(
            q.ordered.back(),
            Some(Ordered::Stop(UiMsg::Stop(StopUi::Armed(true))))
        ));
        assert_eq!(q.session.len(), 1);
    }
}
