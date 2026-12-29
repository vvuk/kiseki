// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The CAN link's controller-independent half, shared by the STM32 and
//! RP2040 images: the receive and transmit loops around
//! `kiseki_fw_core::can_port::CanPort` (the same glue the simulator runs),
//! the session flag for the status LED, and the monitor. What differs is
//! behind small traits: the controller ([`Receive`], [`Transmit`],
//! [`Control`]) and how the crate's `motion.rs` reaches fw-core
//! ([`Device`]).
//!
//! * **Receive**: every accepted frame goes to `CanPort::on_frame` with
//!   `Device::host_active()`; discovery is answered from the port (never
//!   through fw-core's `handle`, which would count as host traffic); a
//!   completed node message goes to [`Device::handle`]. A forgotten node
//!   id, or an `ASSIGN` of a different id while assigned, is a host
//!   disconnect ([`Device::end_session`]).
//! * **Transmit**: one frame in flight at a time, chosen by
//!   `CanPort::next_frame`; the controller sends it within `TX_TIMEOUT_US`
//!   (50 ms) or takes it back, and its message is dropped.
//! * **Errors**: bus-off is counted and logged by [`monitor`], which asks
//!   for the recovery of a controller that does not start it by itself.
//!   While the node cannot talk, the device's own timers act: CAN has no
//!   disconnect event, so a dead link (cable unplugged, host stopped,
//!   bus-off) is detected by the host-loss timer and the heater deadlines
//!   in the motion interrupt.
//!
//! Shared source: `kiseki-fw-rp` includes this file by `#[path]` (an edit
//! here must build there too: `scripts/check-fw.sh sht36-v3-can`).

use crate::outbox::{ChannelOutbox, Datagram, TxChannel};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{info, warn};
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use kiseki_fw_core::can_port::{CanPort, Queued};
use kiseki_link::can::CanFrame;

/// Largest message the device accepts on this link: the CAN framing's
/// limit (`kiseki_link::can::MAX_MESSAGE`).
pub const MAX_MESSAGE: usize = kiseki_link::can::MAX_MESSAGE;

/// The port, shared by the receive and transmit tasks (one executor).
pub type Port = Mutex<NoopRawMutex, RefCell<CanPort>>;

/// The node holds a node id (for the status LED).
static ASSIGNED: AtomicBool = AtomicBool::new(false);

/// New transmit work (a reply, a node message): wakes the transmit task.
pub static KICK: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether a host assigned this node an id (the CAN "session").
pub fn session_open() -> bool {
    ASSIGNED.load(Ordering::Relaxed)
}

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

/// Received frames. In two steps, so that a controller's own future is
/// awaited directly: wrapped in another it costs flash that the F103
/// toolheads do not have.
pub trait Receive {
    /// What the controller's driver gives.
    type Raw;
    /// The next one.
    fn receive(&self) -> impl Future<Output = Self::Raw>;
    /// It as a frame; `None` for one that is no classic standard data
    /// frame, or a bus error reported in its place.
    fn frame(&self, raw: Self::Raw) -> Option<CanFrame>;
}

/// The transmit side, in two steps as [`Receive`].
pub trait Transmit {
    /// What the controller's driver takes.
    type Raw;
    /// A frame as that; `None` for one it cannot send (never the port's).
    fn frame(f: &CanFrame) -> Option<Self::Raw>;
    /// Send one frame and wait until it has left or was cancelled, at the
    /// latest after `TX_TIMEOUT_US`.
    fn send(&mut self, frame: Self::Raw) -> impl Future<Output = Sent>;
}

/// Filters, cancellation, error state.
pub trait Control {
    /// Program the accept filters for the port's ids.
    fn set_filters(&self, port: &CanPort);
    /// Cancel whatever is waiting to be sent.
    fn cancel_pending(&self);
    /// Frames that may have been for this node, lost since the last call.
    fn take_rx_lost(&self) -> u32;
    /// `lost` more of them were found (every 100 ms), for the board's
    /// `kiseki/link/stats`.
    fn note_rx_lost(&self, _lost: u32) {}
    /// Bus-off, error passive, the counters.
    fn error_state(&self) -> ErrState;
    /// Called every 100 ms while bus-off: start the recovery, if the
    /// controller does not by itself.
    fn recover(&self) {}
    /// Log what else it counts (every 10 s).
    fn log(&self) {}
}

/// fw-core, as this crate's `motion.rs` gives access to it.
pub trait Device {
    /// Its state (the receive loop makes it, once).
    fn new() -> Self;
    /// `LinkCtx::host_active`.
    fn host_active(&mut self) -> bool;
    /// The next request may be handled (`LinkCtx::ready`).
    fn link_ready(&mut self) -> bool;
    /// Hand over the node message the port just completed (`n` bytes,
    /// `arrived`: the device tick when it completed, its `now`).
    fn handle(&mut self, port: &Port, n: usize, arrived: u32, out: &mut ChannelOutbox<'_>);
    /// A partial message was dropped (the framing drops' counter).
    fn note_dropped(&mut self) {}
    /// The host session ended: jobs cancelled, `host_link_lost`, a new
    /// session number.
    fn end_session(&mut self);
}

/// The three tasks of the link, forever.
pub fn run<D: Device>(
    rx: impl Receive,
    ctl: &impl Control,
    tx: impl Transmit,
    port: &Port,
    ch: &TxChannel,
) -> impl Future {
    join3(
        rx_loop::<D>(rx, ctl, port, ch),
        tx_loop(tx, port, ch),
        monitor(ctl, port),
    )
}

/// Receive loop: frames -> port -> device.
async fn rx_loop<D: Device>(
    rx: impl Receive,
    ctl: &impl Control,
    port: &Port,
    ch: &TxChannel,
) -> ! {
    let mut out = crate::outbox::ChannelOutbox::new(ch);
    let mut dev = D::new();
    let mut since_yield: u8 = 0;
    loop {
        // Under a frame storm `receive` is always ready: give the other
        // tasks (transmit, monitor, ADC, supervisor) a turn every 8 frames.
        since_yield += 1;
        if since_yield >= 8 {
            since_yield = 0;
            embassy_futures::yield_now().await;
        }
        let Some(f) = rx.frame(rx.receive().await) else {
            continue;
        };
        let host_alive = dev.host_active();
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
                if dev.link_ready() && !ch.is_full() {
                    break;
                }
                embassy_futures::yield_now().await;
            }
            if ok {
                dev.handle(port, n, arrived, &mut out);
            }
        }
        if r.lost {
            // A partial message the reassembly dropped.
            dev.note_dropped();
        }
        if r.forgotten {
            info!("CAN node id dropped or replaced: host session ended");
            // Replies queued for the old session must not go out on a new
            // node id; the old session's motion stops now and heaters are
            // off (drivers stay enabled until the host-loss timer releases
            // them). The port already restarted the framing and dropped
            // its queued frames.
            // `Device::end_session`: after `host_link_lost`, what M and H
            // still answer for the old session is dropped, then the queue
            // is cleared (new session number, waiters woken), so no
            // old-session datagram leaves on the new node id. The HostLost
            // fault record itself is dropped with them.
            dev.end_session();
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

/// How a transmission ended.
pub enum Sent {
    /// It left.
    Ok,
    /// It did not within `TX_TIMEOUT_US`, or was cancelled.
    TimedOut,
}

/// Transmit loop: datagrams -> port -> one frame at a time.
async fn tx_loop<T: Transmit>(mut tx: T, port: &Port, ch: &TxChannel) -> ! {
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
        let sent = match T::frame(&f) {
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
async fn monitor(ctl: &impl Control, port: &Port) -> ! {
    let mut last = (false, false);
    let mut ticks: u32 = 0;
    loop {
        let lost = ctl.take_rx_lost();
        if lost > 0 {
            ctl.note_rx_lost(lost);
            port.lock(|p| {
                if let Ok(mut p) = p.try_borrow_mut() {
                    p.note_rx_lost(lost);
                }
            });
            warn!("CAN receive overrun ({} events): frames may be lost", lost);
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
        if e.bus_off {
            ctl.recover();
        }
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(100) {
            let c = port.lock(|p| p.try_borrow().map(|p| p.counters()).unwrap_or_default());
            info!(
                "CAN: TEC {} REC {}, rx lost {} (events), rx gaps {} (messages), tx timeouts {}, bus-off {}, reassigned {}, dropped unassigned {}, READ_ID ignored {}",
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
            ctl.log();
        }
        Timer::after_millis(100).await;
    }
}
