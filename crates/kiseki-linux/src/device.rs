// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The device: the firmware core with a board of one accelerometer.
//!
//! Two threads. The caller's runs the core: it waits for a request until
//! the next motion tick, handles it, runs the ticks that are due and sends
//! what the core has to say. The other runs the firmware's accelerometer
//! task, whose SPI transfers block it. They share the core behind a mutex,
//! never held across a wait or a transfer.

use crate::Spec;
use kiseki_fw_core::ctx::{LinkCtx, MotionCtx};
use kiseki_fw_core::{
    AccelPort, Accelerometers, Config, DeviceIdentity, EddyProbes, Leds, LoadCells, Outbox,
    OutboxFull, Pins, Sensors, Shared, StepOutput, Thermal,
};
use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::accel_task::spi::SpiDevice;
use kiseki_fw_support::accel_task::{AccelLink, Own, Run, TaskTime, run_timed};
use kiseki_fw_support::{adxl345::Adxl345, lis2dw12::Lis2dw12};
use kiseki_link::BlockingLink;
use kiseki_proto::{
    AccelConfig, AccelConfigResult, AccelKind, AccelStatus, BootloaderKind, DeviceId, LinkKind,
    ResetCause, Tick, tick_diff,
};
use kiseki_time::Clock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The device's tick rate: microseconds of the host's monotonic clock.
pub const TICK_HZ: u32 = 1_000_000;
/// Its motion tick, µs. Nothing moves here: the tick drives the core's
/// housekeeping and bounds how long a sample batch waits (a poll at
/// 1600 Hz is 5 ms), so it is as slow as that allows.
pub const MOTION_TICK_US: u32 = 4_000;
/// Motion ticks run in one go after a late wake-up; the ones before them
/// are left out (every deadline of the core is in ticks of the clock).
const CATCH_UP: u32 = 8;
/// How often the idle accelerometer task looks for work, µs.
const IDLE_POLL_US: u64 = 10_000;

/// Motors, segments per motor (the core's least), pin slots.
const M: usize = 0;
const Q: usize = 2;
const P: usize = 0;

struct Hal {
    time: Clock,
    start: Instant,
    id: DeviceId,
    accel: Option<AccelPort>,
}

impl kiseki_fw_core::Clock for Hal {
    fn now(&self) -> Tick {
        // Wrapping by design, as every device's tick.
        self.time.elapsed(self.start).as_micros() as u32
    }
}
impl Pins for Hal {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Hal {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}
impl Sensors for Hal {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}
impl DeviceIdentity for Hal {
    fn device_id(&self) -> DeviceId {
        self.id
    }
}
impl Thermal for Hal {}
impl EddyProbes for Hal {}
impl LoadCells for Hal {}
impl Leds for Hal {}
impl Accelerometers for Hal {
    const ACCEL: bool = true;
    fn accel_count(&self) -> u8 {
        u8::from(self.accel.is_some())
    }
    fn accel_port(&mut self) -> Option<&mut AccelPort> {
        self.accel.as_mut()
    }
}

/// What the core sent, in order; unbounded (every message is an answer to
/// a request or limited in rate by the core).
struct Out {
    stage: Vec<u8>,
    queue: Vec<Vec<u8>>,
}

impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Ok(&mut self.stage)
    }
    fn commit(&mut self, len: usize) {
        self.queue
            .push(self.stage.get(..len).unwrap_or(&[]).to_vec());
    }
}

struct Core {
    hal: Hal,
    m: MotionCtx<'static, M, Q, P>,
    l: LinkCtx<'static, M, Q, P>,
    out: Out,
    /// The tick the next motion tick is due at.
    due: Tick,
}

impl Core {
    fn new(spec: &Spec, clock: &Clock, mtu: usize) -> Self {
        let hal = Hal {
            time: clock.clone(),
            start: clock.now(),
            id: spec.device_id(),
            accel: spec.accel.as_ref().map(|_| AccelPort::new()),
        };
        let cfg = Config {
            board_hash: spec.build_hash,
            // No physical layer.
            link: LinkKind::Virtual,
            tick_rate_hz: TICK_HZ,
            motion_tick_ticks: MOTION_TICK_US,
            max_segment_order: 3,
            max_message: u16::try_from(mtu).unwrap_or(u16::MAX),
            max_steps_per_tick: 1,
            bootloader: BootloaderKind::None,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        };
        // Leaked, as the firmware's statics: the device lives for its
        // process.
        let shared: &'static mut Shared<M, Q> = Box::leak(Box::default());
        let store = Box::leak(Box::new(std::mem::MaybeUninit::uninit()));
        let (m, l) = kiseki_fw_core::ctx::split(shared, store, &hal, cfg);
        Self {
            hal,
            m,
            l,
            out: Out {
                stage: vec![0; mtu],
                queue: Vec::new(),
            },
            due: MOTION_TICK_US,
        }
    }

    fn now(&self) -> Tick {
        kiseki_fw_core::Clock::now(&self.hal)
    }

    fn tick(&mut self) {
        let done = self.m.tick(&mut self.hal);
        self.l
            .flush_accel_batches(&mut self.hal, done.now, &mut self.out);
        self.l.pump(&mut self.out);
    }

    fn handle(&mut self, msg: &[u8]) {
        // The core takes a request once it has taken in what the last one
        // forwarded, which a tick does at the latest.
        self.l.pump(&mut self.out);
        for _ in 0..CATCH_UP {
            if self.l.ready() {
                break;
            }
            self.tick();
        }
        let now = self.now();
        self.l.handle(&mut self.hal, msg, now, &mut self.out);
        self.l.pump(&mut self.out);
    }

    /// Run the motion ticks that are due.
    fn run_due(&mut self) {
        for _ in 0..CATCH_UP {
            if tick_diff(self.now(), self.due) < 0 {
                return;
            }
            self.due = self.due.wrapping_add(MOTION_TICK_US);
            self.tick();
        }
        if tick_diff(self.now(), self.due) >= 0 {
            self.due = self.now().wrapping_add(MOTION_TICK_US);
        }
    }

    /// Until the next motion tick.
    fn wait(&self) -> Duration {
        Duration::from_micros(tick_diff(self.due, self.now()).max(0) as u64)
    }
}

/// The accelerometer task panicked.
const POISONED: &str = "the accelerometer thread failed";

fn lock(core: &Mutex<Core>) -> Result<MutexGuard<'_, Core>, String> {
    core.lock().map_err(|_| POISONED.to_string())
}

/// The accelerometer task's hand-off to the core.
struct Hook(Arc<Mutex<Core>>);

impl Hook {
    fn with<R>(&self, f: impl FnOnce(&mut Core) -> R) -> Option<R> {
        lock(&self.0).ok().map(|mut c| f(&mut c))
    }
}

impl AccelLink for Hook {
    fn take_job(&mut self) -> Option<AccelConfig> {
        self.with(|c| c.l.take_accel_job(&mut c.hal))
            .flatten()
            .map(|j| j.cfg)
    }
    fn run(&mut self) -> Option<Run> {
        self.with(|c| c.l.accel_run(&mut c.hal, 0))
            .flatten()
            .map(|r| Run {
                cfg: r.cfg,
                run: r.run,
            })
    }
    fn tick(&mut self) -> u32 {
        self.with(|c| c.now()).unwrap_or_default()
    }
    fn push(&mut self, tick: u32, left: u8, raw: [u8; 6]) {
        self.with(|c| c.l.accel_push(&mut c.hal, 0, tick, left, raw));
    }
    fn event(&mut self, status: AccelStatus) {
        self.with(|c| c.l.accel_event(&mut c.hal, 0, status));
    }
    async fn finish(&mut self, r: AccelConfigResult) {
        self.with(|c| c.l.finish_accel_job(&mut c.hal, r, &mut c.out));
    }
}

/// The task's time on a thread of its own: a wait blocks the thread. Once
/// `stop` is set a wait never ends, which ends the task ([`run_task`]).
#[derive(Clone, Copy)]
struct ThreadTime<'a> {
    clock: &'a Clock,
    stop: &'a AtomicBool,
}

impl TaskTime for ThreadTime<'_> {
    type Instant = Instant;
    type Late = std::convert::Infallible;
    const IDLE_POLL_US: u64 = IDLE_POLL_US;

    fn now(self) -> Instant {
        self.clock.now()
    }
    fn after(t: Instant, us: u64) -> Instant {
        t + Duration::from_micros(us)
    }
    async fn until(self, t: Instant) {
        if self.stop.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        self.clock.sleep_until(t);
    }
    /// Not bounded: a spidev transfer cannot be given up, and the kernel's
    /// SPI drivers have their own timeout.
    async fn bounded<F: Future>(self, _us: u64, f: F) -> Result<F::Output, Self::Late> {
        Ok(f.await)
    }
}

/// Run the sampling task for chip `C` until `stop`. Every await of it
/// blocks the thread instead of yielding, so one poll runs all of it and
/// comes back only for the wait that `stop` made endless.
fn run_task<C: AccelChip, S: SpiDevice>(spi: S, core: Arc<Mutex<Core>>, t: ThreadTime<'_>) {
    let mut port = Own(spi);
    let mut hook = Hook(core);
    let task = std::pin::pin!(run_timed::<C, _, _, _>(&mut port, &mut hook, t));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let _ = task.poll(&mut cx);
}

/// Be the device `spec` on `link` until the link ends, reading its
/// accelerometer through `spi` (`None`, or a `spec` without one: none).
/// `Ok` when the host closed the link.
pub fn serve<L, S>(mut link: L, spec: &Spec, spi: Option<S>, clock: &Clock) -> Result<(), String>
where
    L: BlockingLink,
    S: SpiDevice + Send + 'static,
{
    let core = Arc::new(Mutex::new(Core::new(spec, clock, link.mtu())));
    let stop = Arc::new(AtomicBool::new(false));
    let task = spi
        .zip(spec.accel.as_ref().map(|a| a.kind))
        .map(|(spi, kind)| {
            let (core, stop, clock) = (core.clone(), stop.clone(), clock.clone());
            clock.clone().spawn("accelerometer", move || {
                let t = ThreadTime {
                    clock: &clock,
                    stop: &stop,
                };
                match kind {
                    AccelKind::Adxl345 => run_task::<Adxl345, S>(spi, core, t),
                    AccelKind::Lis2dw12 => run_task::<Lis2dw12, S>(spi, core, t),
                }
            })
        })
        .transpose()
        .map_err(|e| format!("the accelerometer thread: {e}"))?;
    let r = serve_core(&mut link, &core, || {
        task.as_ref().is_some_and(kiseki_time::Joiner::is_finished)
    });
    stop.store(true, Ordering::Relaxed);
    if let Some(t) = task {
        t.join().map_err(|_| POISONED.to_string())?;
    }
    r
}

/// `task_ended`: the accelerometer's thread is gone, which only a panic
/// does; the device then ends rather than answer without its sensor.
fn serve_core<L: BlockingLink>(
    link: &mut L,
    core: &Mutex<Core>,
    task_ended: impl Fn() -> bool,
) -> Result<(), String> {
    let mut buf = vec![0u8; link.mtu()];
    loop {
        if task_ended() {
            return Err(POISONED.into());
        }
        let wait = lock(core)?.wait();
        // Any error is the end of the link: the socket's only one is its
        // other end closing.
        let Ok(got) = link.recv_timeout(&mut buf, wait) else {
            return Ok(());
        };
        let out = {
            let mut c = lock(core)?;
            if let Some(n) = got {
                c.handle(buf.get(..n).unwrap_or(&[]));
            }
            c.run_due();
            std::mem::take(&mut c.out.queue)
        };
        for m in out {
            if link.send(&m).is_err() {
                return Ok(());
            }
        }
    }
}
