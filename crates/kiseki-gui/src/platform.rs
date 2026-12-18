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
use std::time::{Duration, Instant};

use kiseki_time::{Clock, Monitor};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, PhysicalSize, PlatformError};

use crate::backend::Backend;
use crate::frame::{Frame, Rect};
use crate::palette::{self, Theme};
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

type Task = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    inputs: VecDeque<Input>,
    tasks: Vec<Task>,
    quit: bool,
}

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queue")
            .field("inputs", &self.inputs)
            .field("tasks", &self.tasks.len())
            .field("quit", &self.quit)
            .finish()
    }
}

/// What other threads hand to the loop: touches, tasks to run on the
/// loop's thread, and the request to end.
#[derive(Debug)]
pub struct Inbox(Monitor<Queue>);

impl Inbox {
    pub(crate) fn new(clock: &Clock) -> Arc<Inbox> {
        Arc::new(Inbox(Monitor::new(clock, Queue::default())))
    }

    /// The touches handed in and not yet taken (for tests).
    #[cfg(test)]
    pub(crate) fn pending_inputs(&self) -> Vec<Input> {
        self.0.lock().inputs.iter().copied().collect()
    }

    /// Hand a touch to the loop.
    pub fn input(&self, i: Input) {
        self.0.lock().inputs.push_back(i);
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
        })
    }

    /// The screens.
    pub fn app(&self) -> &ui::App {
        &self.app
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
        self.window
            .draw_if_needed(|r| rects = Some(frame.render(r)));
        let Some(rects) = rects else {
            return Ok(None);
        };
        self.backend.present(&self.frame, &rects)?;
        let d = Drawn { rects };
        self.stats.frames += 1;
        self.stats.pixels += d.pixels();
        Ok(Some(d))
    }

    /// Run until [`Inbox::quit`]: take the touches and tasks, draw what
    /// changed, then sleep until the next touch, task or Slint timer. An
    /// animation running wakes it every 16 ms; nothing else does.
    pub fn run(&mut self) -> std::io::Result<()> {
        loop {
            self.stats.wakes += 1;
            let (inputs, tasks, quit) = {
                let mut q = self.inbox.0.lock();
                (
                    std::mem::take(&mut q.inputs),
                    std::mem::take(&mut q.tasks),
                    q.quit,
                )
            };
            if quit {
                return Ok(());
            }
            slint::platform::update_timers_and_animations();
            for t in tasks {
                t();
            }
            for i in inputs {
                self.dispatch(i);
            }
            self.render()?;
            let next = if self.window.has_active_animations() {
                Some(Duration::from_millis(16))
            } else {
                slint::platform::duration_until_next_timer_update()
            };
            let deadline = next.and_then(|d| self.clock.now().checked_add(d));
            self.inbox.0.wait_until(deadline, |q| {
                (!q.inputs.is_empty() || !q.tasks.is_empty() || q.quit).then_some(())
            });
        }
    }
}
