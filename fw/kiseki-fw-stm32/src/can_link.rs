// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The CAN link: the board's CAN controller in **classic** mode carrying
//! the Kiseki CAN framing, discovery and node traffic through
//! `kiseki_fw_core::can_port::CanPort` (the same glue the simulator runs).
//!
//! Two controllers behind one boundary, chosen by the chip: the G0's FDCAN
//! (`can_link/fdcan.rs`, run in classic mode: no FD frames, no bit-rate
//! switching) and the F1's bxCAN (`can_link/bxcan.rs`; also the F4's later,
//! ksk-rm47). This file holds what does not depend on the controller: the
//! port, the receive and transmit loops, the session handling and the
//! monitor. A backend provides `Raw` (the driver `main` creates), `start`
//! (bit timing, filters, buffered receive), `Ctl` (`set_filters`,
//! `cancel_pending`, `take_rx_lost`, `error_state`) and `Tx` (`send`: one
//! frame, waited for, cancelled after `TX_TIMEOUT_US`).
//!
//! The notes below describe the FDCAN; the bxCAN's differences (bit
//! timing fields, filter banks, three mailboxes, error reporting) are in
//! its file.
//!
//! * Clock and timing: FDCAN kernel clock = HSE (CCIPR2.FDCANSEL), nominal
//!   bit timing from `KISEKI_CAN_BITRATE` by `kiseki_fw_support::can_timing`
//!   at build time (`board::CAN_TIMING`; 8 MHz, 1 Mbit/s: prescaler 1,
//!   1 + 5 + 2 quanta, sample point 75 % (the rule is per rate: 75 % above
//!   800 k, 80 % above 500 k, else 87.5 %), SJW 2, 9803 ppm tolerance).
//! * Accept filters (RM0444, FDCAN "Acceptance filtering"; the global
//!   filter rejects every non-matching, remote and extended frame):
//!   standard filter 0 = `0x7E0` (discovery commands) into RX FIFO 1,
//!   filter 1 = the node's host -> device id into RX FIFO 0 once assigned
//!   (disabled before). The stop broadcast `0x000` is not accepted yet
//!   (bean blt-q5qq). Each hardware FIFO holds 3 frames (G0 message RAM
//!   layout).
//! * Transmit: queue mode (TXBC.TFQM = 1, priority by identifier), one
//!   frame in flight at a time chosen by `CanPort::next_frame` (same-id
//!   buffers in queue mode leave in buffer-index order, which would reorder
//!   fragments; see `can_port`). Automatic retransmission on. The frame
//!   goes through embassy's one-slot transmit channel; the FDCAN interrupt
//!   writes it into the controller at once. The task polls TXBRP (no
//!   completion wake-up reaches it in buffered mode) every frame time
//!   (135 us at 1 Mbit/s) while the controller is error active, growing to
//!   1 ms only while it is error passive (nobody acknowledges: a lone
//!   node), so it never spins; a frame still pending after `TX_TIMEOUT_US`
//!   (50 ms) is cancelled (TXBCR) and its message dropped. The port stays
//!   busy until the controller has really released the buffer.
//! * Discovery answer latency (duty: within 1 ms). A command is drained by
//!   the interrupt, then handled by the receive task; its reply waits for
//!   at most one node frame in flight. Without lost arbitration: task
//!   latency, plus the frame in flight (<= 135 us), one poll step
//!   (<= 135 us) and the reply itself (<= 135 us): about 0.4 ms plus the
//!   task latency.
//!   Frames with a lower identifier (the host's node traffic, other nodes)
//!   win arbitration and can delay the reply further; no node can bound
//!   that. So the 1 ms duty holds on a bus whose higher-priority traffic
//!   leaves room, not under saturating host traffic; the host's discovery
//!   retries cover the rest (docs/protocol.md).
//! * Receive buffering: embassy's **buffered** FDCAN mode. The FDCAN
//!   interrupt (line 0) drains both hardware FIFOs into [`RX_BUF_FRAMES`]
//!   frames of RAM ([`RX_BUF`]); the receive task works from there. Sizing:
//!   at 1 Mbit/s the shortest classic frame (standard id, no data, no
//!   stuffing, with the 3-bit interframe space) is 47 bit times, so at
//!   most 21.3 frames per ms reach the node, all of them accepted in the
//!   worst case; an 8-byte frame is 111..135 bit times (7.4..9 per ms).
//!   The receive task can be held off by the motion tick (up to ~30 us of
//!   every motion tick in a full step burst, 60 % of the CPU at 20 kHz), `Device::handle`
//!   in the device lock, the ADC and driver-bus tasks and log output; 2 ms
//!   is taken as the longest plausible latency (no USB on the EBB36 CAN
//!   build). 21.3 x 2 = 43 frames; [`RX_BUF_FRAMES`] = 64 covers 3 ms of
//!   back-to-back empty frames or 7 ms of 8-byte frames. A frame dropped
//!   because the buffer is full is not counted by the driver (embassy
//!   discards it after reading it out of the hardware FIFO, so `rx lost`
//!   stays 0 too). What is counted: a lost fragment of a node message is
//!   noticed by the framing's frame counter when the next node fragment
//!   arrives (`rx_gaps`); a lost *last* fragment is noticed at the next
//!   message, or never if none follows; lost discovery frames are not
//!   counted anywhere (the host retries). Hardware FIFO overruns are
//!   counted (`rx lost`): exactly on the FDCAN (IR.RF0L/RF1L, untouched
//!   by its driver), on the bxCAN by a latch in the receive interrupts
//!   (`can_link/bxcan.rs`, `FovrLatch`).
//! * Interrupt priority and the motion tick (HONEST LIMIT): the FDCAN
//!   interrupts run at level 2 (`set_can_priorities`, below SysTick at 0), but
//!   that does **not** keep it from delaying the motion tick. embassy-stm32
//!   0.6.0 runs the whole FDCAN interrupt body (transmit hand-off, then the
//!   drain of both receive FIFOs) inside its state lock, a critical
//!   section (`cpsid i`), which masks SysTick too; nesting priorities do
//!   not matter while interrupts are masked. So a motion tick can start
//!   late by up to one drain: up to six frames (two 3-deep FIFOs) plus
//!   one error push, each a 64-byte copy, a timestamp and a channel push;
//!   estimated 3..15 us per frame, so up to about 20..90 us, UNMEASURED.
//!   Consequence: step timing jitter up to the drain time; the tick
//!   catches up (the evaluator is sample-exact, only the step edges move);
//!   a sustained storm (one interrupt per frame, up to 21.3 frames/ms)
//!   costs an estimated 6..30 % of the CPU at interrupt level, and if it
//!   starves the executor the supervisor beat check (run in SysTick) turns
//!   heaters off. The firmware measures the real effect: the largest
//!   lateness of the motion tick's entry versus its expected time is
//!   logged next to the tick cost (hardware test #83). Bean: own FDCAN
//!   receive handler without a global critical section (or an upstream
//!   fix; bean ksk-03gf), so CAN traffic cannot delay the motion tick.
//! * Critical sections that mask the FDCAN interrupt (and SysTick): the
//!   FDCAN interrupt drain itself (above), the motion tick body (~30 us
//!   in a full step burst; a body over the motion tick period while moving raises `Late`)
//!   and `Device::handle` per completed message (unmeasured, plausibly
//!   tens of us; the firmware logs the longest hold). The hardware FIFO
//!   overflows only when the interrupt is held off for 3 frame times,
//!   at least 141 us at 1 Mbit/s (3 x 47 bit times), 405 us for 8-byte frames;
//!   no single section is measured to approach that, and a pending
//!   interrupt runs between two sections, so they do not add up (hardware
//!   test #83 measures `rx lost`).
//! * Receive: every accepted frame goes to `CanPort::on_frame` with
//!   `Device::host_active()`; discovery is answered from the port (never
//!   through `Device::handle`, which would count as host traffic); a
//!   completed node message goes to `Device::handle`. A forgotten node id,
//!   or an `ASSIGN` of a different id while assigned, is a host disconnect
//!   (`Device::host_link_lost`, queued datagrams cleared). RX FIFO overruns
//!   (IR.RF0L / RF1L: the controller discards the newest frame) are
//!   counted by [`monitor`]; a lost node fragment is caught by the
//!   framing's frame counter (the partial message is dropped, never
//!   delivered), a lost discovery command is retried by the host.
//! * Errors: bus-off recovers automatically (the driver clears CCCR.INIT
//!   on the bus-off interrupt; the controller then waits for 128
//!   occurrences of 11 recessive bits, ISO 11898-1); error-passive needs
//!   nothing. While the node cannot talk, the device's own timers act:
//!   CAN has no disconnect event, so a dead link (cable unplugged, host
//!   stopped, bus-off) is detected by the host-loss timer and the heater
//!   deadlines in `Device::poll` (motion interrupt), exactly the paths a
//!   USB disconnect also relies on for heaters and drivers.

use crate::motion;
use crate::outbox::{Datagram, TxChannel};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{debug, info, warn};
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_stm32::can::{BufferedCanReceiver, Frame};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use embedded_can::Id;
use kiseki_fw_core::can_port::{CanPort, Queued};
use kiseki_link::can::CanFrame;

/// The controller of this chip.
#[cfg(not(can_bxcan))]
#[path = "can_link/fdcan.rs"]
mod backend;
#[cfg(can_bxcan)]
#[path = "can_link/bxcan.rs"]
mod backend;

/// The bxCAN's receive-interrupt overrun latch (`board::CanIrqs`).
#[cfg(can_bxcan)]
pub(crate) use backend::FovrLatch;
pub(crate) use backend::{Raw, set_can_priorities};

/// Largest message the device accepts on this link: the CAN framing's
/// limit (`kiseki_link::can::MAX_MESSAGE`).
pub const MAX_MESSAGE: usize = kiseki_link::can::MAX_MESSAGE;

/// The port, shared by the receive and transmit tasks (one executor).
pub type Port = Mutex<NoopRawMutex, RefCell<CanPort>>;

/// Receive buffer depth in frames (see the module docs for the sizing).
pub const RX_BUF_FRAMES: usize = 64;

/// The node holds a node id (for the status LED).
static ASSIGNED: AtomicBool = AtomicBool::new(false);

/// New transmit work (a reply, a node message): wakes the transmit task.
static KICK: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether a host assigned this node an id (the CAN "session").
pub fn session_open() -> bool {
    ASSIGNED.load(Ordering::Relaxed)
}

/// The controller runs from the crystal-free fallback tree
/// (`chip::fallback_rcc_config`, a failed crystal check): set once at
/// boot before [`run`]; the backend then uses the fallback clock's timing.
pub static FALLBACK_CLOCK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Error state of the controller.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ErrState {
    /// Bus-off.
    pub bus_off: bool,
    /// Error passive.
    pub passive: bool,
    /// Transmit error counter.
    pub tec: u8,
    /// Receive error counter.
    pub rec: u8,
}

/// Configure and start the controller, then run the link forever.
pub async fn run(raw: Raw, port: &Port) {
    let Some((rx, ctl, tx)) = backend::start(raw, port).await else {
        // Only reachable if `run` were called twice. The device's own
        // timers still act (heater deadlines, host-loss timer).
        defmt::error!("CAN buffers already taken: link not started");
        return core::future::pending().await;
    };
    join3(
        rx_loop(rx, &ctl, port, &motion::TX),
        tx_loop(tx, port, &motion::TX),
        monitor(&ctl, port),
    )
    .await;
}

/// Hand the node message the port just completed (`n` bytes, `arrived`:
/// TIM2 when it completed, its `now`) to the device.
fn handle_message(
    port: &Port,
    n: usize,
    arrived: u32,
    prep: &mut motion::Prep,
    out: &mut crate::outbox::ChannelOutbox<'_>,
) {
    port.lock(|p| {
        let Ok(p) = p.try_borrow() else {
            return;
        };
        let msg = p.message().get(..n).unwrap_or(&[]);
        // Segment arithmetic before the device lock (ksk-t9n3).
        let t0 = crate::hal::TickTimer::now_raw();
        let work = prep.work(msg);
        let t1 = crate::hal::TickTimer::now_raw();
        let held = motion::with_link_at(crate::sites::Site::CanHandle, |l| {
            let t0 = crate::hal::TickTimer::now_raw();
            l.ctx
                .handle_prepared(&mut l.hal, msg, arrived, work, prep, out);
            let held = crate::hal::TickTimer::now_raw().wrapping_sub(t0);
            l.hal.note_handle_hold(held);
            held
        });
        if work.is_some() {
            crate::sites::note_segment(held.unwrap_or(0), t1.wrapping_sub(t0));
        }
    });
}

/// Receive loop: frames -> port -> device.
pub async fn rx_loop(
    rx: BufferedCanReceiver,
    ctl: &backend::Ctl,
    port: &Port,
    ch: &TxChannel,
) -> ! {
    let mut out = crate::outbox::ChannelOutbox::new(ch);
    let mut prep = motion::Prep::new();
    let mut bus_errors: u32 = 0;
    let mut since_yield: u8 = 0;
    loop {
        // Under a frame storm `receive` is always ready: give the other
        // tasks (transmit, monitor, ADC, supervisor) a turn every 8 frames.
        since_yield += 1;
        if since_yield >= 8 {
            since_yield = 0;
            embassy_futures::yield_now().await;
        }
        let env = match rx.receive().await {
            Ok(e) => e,
            Err(e) => {
                // The last error code (FDCAN PSR.LEC) seen alongside the read:
                // the controller's own handling (error frames, counters)
                // already happened; this is diagnostics only.
                bus_errors = bus_errors.wrapping_add(1);
                debug!("CAN bus error {} ({} so far)", &e, bus_errors);
                continue;
            }
        };
        let (frame, _ts) = env.parts();
        let Id::Standard(sid) = *frame.id() else {
            continue; // rejected by the global filter anyway
        };
        if frame.header().rtr() {
            continue;
        }
        // Never `frame.data()`: embassy's bxCAN frame keeps a DLC of 9..15
        // as its length and `data()` would slice past its 8-byte buffer
        // (`kiseki_fw_support::can_rx`).
        let payload =
            kiseki_fw_support::can_rx::classic_payload(frame.header().len(), frame.raw_data());
        let Some(f) = CanFrame::new(u32::from(sid.as_raw()), payload) else {
            continue;
        };
        let host_alive =
            motion::with_link_at(crate::sites::Site::CanHandle, |l| l.ctx.host_active())
                .unwrap_or(false);
        let r = port.lock(|p| {
            let Ok(mut p) = p.try_borrow_mut() else {
                return None;
            };
            let r = p.on_frame(&f, host_alive);
            if r.filters_changed {
                ctl.set_filters(&p);
                ASSIGNED.store(p.node().node().is_some(), Ordering::Relaxed);
                if p.in_flight_is_stale() {
                    ctl.cancel_pending();
                }
            }
            Some(r)
        });
        let Some(r) = r else { continue };
        if let Some(n) = r.message {
            // A completed node message: room for its reply first (`outbox`:
            // replies are never dropped). Only here: discovery, ASSIGN and
            // forget frames never wait, so a session end is handled at
            // once. The message stays in the port's reassembly buffer
            // (only this task feeds the port); later frames wait in the
            // receive buffer. No await from the wait to the handling.
            // And only once M and H answered what L forwarded before
            // (`LinkCtx::ready`: replies in request order, ksk-gati): at
            // most a motion tick while TX has room.
            // Arrival time, before any wait: the request's `now` (review
            // ctx3b major 1).
            let arrived = crate::hal::TickTimer::now_raw();
            let mut ok = true;
            loop {
                if crate::outbox::wait_room(ch).await.is_err() {
                    ok = false;
                    break;
                }
                if motion::link_ready(crate::sites::Site::CanHandle) && !ch.is_full() {
                    break;
                }
                embassy_futures::yield_now().await;
            }
            if ok {
                handle_message(port, n, arrived, &mut prep, &mut out);
            }
        }
        if r.lost {
            // A partial message the reassembly dropped: counted with the
            // framing drops (timing page `rx_dropped`). Thread mode is the
            // only writer (no RMW on the M0+).
            let n = crate::sites::RX_DROPPED.load(Ordering::Relaxed);
            crate::sites::RX_DROPPED.store(n.wrapping_add(1), Ordering::Relaxed);
        }
        if r.forgotten {
            info!("CAN node id dropped or replaced: host session ended");
            // Replies queued for the old session must not go out on a new
            // node id; the old session's motion stops now and heaters are
            // off (drivers stay enabled until the host-loss timer releases
            // them). The port already restarted the framing and dropped
            // its queued frames.
            // `motion::end_session`: after `host_link_lost`, what M and H
            // still answer for the old session is dropped, then the queue
            // is cleared (new session number, waiters woken), so no
            // old-session datagram leaves on the new node id. The HostLost
            // fault record itself is dropped with them.
            let _ = ch;
            motion::end_session(crate::sites::Site::CanHandle, |l| {
                l.ctx.cancel_driver_job();
                l.ctx.cancel_eddy_probe_job();
                l.ctx.host_link_lost(&mut l.hal);
            });
        }
        if r.filters_changed {
            match port.lock(|p| p.try_borrow().ok().and_then(|p| p.node().node())) {
                Some(n) => info!("CAN node id {} assigned", n),
                None => info!("CAN node id cleared"),
            }
        }
        if r.tx_ready || r.message.is_some() {
            KICK.signal(());
        }
    }
}

/// Longest classic data frame on the bus in bit times (8 data bytes,
/// standard id, worst-case stuffing, interframe space).
pub(crate) const FRAME_BITS: u32 = 135;

/// Longest wait for the controller to release a cancelled buffer.
pub(crate) const CANCEL_WAIT_MS: u32 = 2000;

/// How a transmission ended.
pub(crate) enum Sent {
    Ok,
    TimedOut,
}

/// Transmit loop: datagrams -> port -> one frame at a time.
pub async fn tx_loop(mut tx: backend::Tx, port: &Port, ch: &TxChannel) -> ! {
    let mut held: Option<(Datagram, u32)> = None;
    loop {
        if held.is_none() {
            // The session number (`outbox::session`, bumped when the node
            // id is dropped or replaced) goes with the datagram, so one
            // taken for the old session is never sent on a new node id.
            held = crate::outbox::try_receive(ch).map(|d| (d, crate::outbox::session()));
        }
        if held
            .as_ref()
            .is_some_and(|(_, s)| *s != crate::outbox::session())
        {
            // Taken for a session that has ended: drop it.
            held = None;
        }
        if let Some((d, _)) = &held {
            let q = port.lock(|p| {
                p.try_borrow_mut()
                    .map(|mut p| p.queue_message(d.bytes()))
                    .unwrap_or(Queued::Busy)
            });
            if q != Queued::Busy {
                held = None;
            }
        }
        let next = port.lock(|p| p.try_borrow_mut().ok().and_then(|mut p| p.next_frame()));
        let Some(f) = next else {
            if held.is_none() {
                match select(crate::outbox::receive(ch), KICK.wait()).await {
                    Either::First(d) => held = Some((d, crate::outbox::session())),
                    Either::Second(()) => {}
                }
            } else {
                KICK.wait().await;
            }
            continue;
        };
        let frame = u16::try_from(f.id)
            .ok()
            .and_then(|id| Frame::new_standard(id, f.bytes()).ok());
        let sent = match frame {
            Some(frame) => tx.send(frame).await,
            None => Sent::Ok,
        };
        port.lock(|p| {
            if let Ok(mut p) = p.try_borrow_mut() {
                match sent {
                    Sent::Ok => p.tx_done(),
                    Sent::TimedOut => p.tx_failed(),
                }
            }
        });
    }
}

/// Error state, overrun counting and a counter log every 10 s.
pub async fn monitor(ctl: &backend::Ctl, port: &Port) -> ! {
    let mut last = (false, false);
    let mut ticks: u32 = 0;
    loop {
        let lost = ctl.take_rx_lost();
        if lost > 0 {
            port.lock(|p| {
                if let Ok(mut p) = p.try_borrow_mut() {
                    p.note_rx_lost(lost);
                }
            });
            warn!("CAN receive FIFO overrun: frame(s) lost");
        }
        let e = ctl.error_state();
        let state = (e.bus_off, e.passive);
        if state != last {
            if state.0 {
                port.lock(|p| {
                    if let Ok(mut p) = p.try_borrow_mut() {
                        p.note_bus_off();
                    }
                });
                warn!("CAN bus-off (TEC {}): recovering automatically", e.tec);
            } else if state.1 {
                warn!("CAN error passive (TEC {}, REC {})", e.tec, e.rec);
            } else {
                info!("CAN error active");
            }
            last = state;
        }
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(100) {
            let c = port.lock(|p| p.try_borrow().map(|p| p.counters()).unwrap_or_default());
            info!(
                "CAN: TEC {} REC {}, rx lost {} (hardware FIFO), rx gaps {} (messages), tx timeouts {}, bus-off {}, reassigned {}, dropped unassigned {}, READ_ID ignored {}",
                e.tec,
                e.rec,
                c.rx_lost,
                c.rx_gaps,
                c.tx_timeouts,
                c.bus_off,
                c.reassigned,
                c.dropped_unassigned,
                c.read_id_ignored
            );
        }
        Timer::after_millis(100).await;
    }
}
