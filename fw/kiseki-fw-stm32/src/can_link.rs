// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The CAN link: the board's FDCAN in **classic** mode (no FD frames, no
//! bit-rate switching) carrying the Kiseki CAN framing, discovery and node
//! traffic through `kiseki_fw_core::can_port::CanPort` (the same glue the
//! simulator runs).
//!
//! * Clock and timing: FDCAN kernel clock = HSE (CCIPR2.FDCANSEL), nominal
//!   bit timing from `KISEKI_CAN_BITRATE` by `kiseki_fw_support::can_timing`
//!   at build time (`board::CAN_TIMING`; 8 MHz, 1 Mbit/s: prescaler 1,
//!   1 + 6 + 1 quanta, sample point 87.5 %, SJW 1, 4854 ppm tolerance).
//! * Accept filters (RM0444, FDCAN "Acceptance filtering"; the global
//!   filter rejects every non-matching, remote and extended frame):
//!   standard filter 0 = `0x7E0` (discovery commands) into RX FIFO 1,
//!   filter 1 = the node's host -> device id into RX FIFO 0 once assigned
//!   (disabled before). The stop broadcast `0x000` is not accepted yet
//!   (bean blt-q5qq). Each FIFO holds 3 frames (G0 message RAM layout).
//! * Transmit: queue mode (TXBC.TFQM = 1, priority by identifier), one
//!   frame in flight at a time chosen by `CanPort::next_frame` (same-id
//!   buffers in queue mode leave in buffer-index order, which would reorder
//!   fragments; see `can_port`). Automatic retransmission on. The task
//!   polls TXBRP (no completion interrupt reaches it through the driver)
//!   first after one frame time, then with a growing interval (50 us ..
//!   1 ms) and is woken early by new
//!   work, so it never spins; a frame still pending after
//!   `TX_TIMEOUT_US` (50 ms: nobody acknowledges, e.g. a lone node) is
//!   cancelled (TXBCR) and its message dropped.
//! * Receive: every accepted frame goes to `CanPort::on_frame` with
//!   `Device::host_active()`; discovery is answered from the port (never
//!   through `Device::handle`, which would count as host traffic); a
//!   completed node message goes to `Device::handle`. A forgotten node id
//!   is a host disconnect (`Device::host_link_lost`). RX FIFO overruns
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

use crate::board;
use crate::motion;
use crate::outbox::{Datagram, TxChannel};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{debug, info, warn};
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_stm32::can::config::{
    FdCanConfig, FrameTransmissionConfig, GlobalFilter, NominalBitTiming, TxBufferMode,
};
use embassy_stm32::can::filter::{Action, FilterType, StandardFilter, StandardFilterSlot};
use embassy_stm32::can::{CanConfigurator, CanRx, CanTx, Frame, Properties};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use embedded_can::{Id, StandardId};
use kiseki_fw_core::can_port::{CanPort, Queued, TX_TIMEOUT_US};
use kiseki_link::can::CanFrame;

/// Largest message the device accepts on this link: the CAN framing's
/// limit (`kiseki_link::can::MAX_MESSAGE`).
pub const MAX_MESSAGE: usize = kiseki_link::can::MAX_MESSAGE;

/// The port, shared by the receive and transmit tasks (one executor).
pub type Port = Mutex<NoopRawMutex, RefCell<CanPort>>;

/// The node holds a node id (for the status LED).
static ASSIGNED: AtomicBool = AtomicBool::new(false);

/// New transmit work (a reply, a node message): wakes the transmit task.
static KICK: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether a host assigned this node an id (the CAN "session").
pub fn session_open() -> bool {
    ASSIGNED.load(Ordering::Relaxed)
}

/// Configure and start the FDCAN, then run the link forever.
pub async fn run(mut can: CanConfigurator<'static>, port: &Port) {
    can.set_config(config(can.config()));
    port.lock(|p| {
        if let Ok(p) = p.try_borrow() {
            set_filters(can.properties(), &p);
        }
    });
    info!(
        "CAN {} at {} bit/s from {} Hz: prescaler/TSEG1/TSEG2/SJW {}, sample point {} per mille, tolerance {} ppm",
        board::CAN_PERIPH,
        board::CAN_BITRATE,
        board::CAN_CLOCK_HZ,
        board::CAN_TIMING,
        board::CAN_SAMPLE_PERMILLE,
        board::CAN_TOLERANCE_PPM
    );
    let (tx, rx, props) = can.into_normal_mode().split();
    join3(
        rx_loop(rx, &props, port, &motion::TX),
        tx_loop(tx, port, &motion::TX),
        monitor(port),
    )
    .await;
}

/// The FDCAN configuration: classic only, board bit timing, queue mode,
/// reject everything not matched by a filter.
pub fn config(base: FdCanConfig) -> FdCanConfig {
    let (prescaler, seg1, seg2, sjw) = board::CAN_TIMING;
    let nz16 = |v: u16| core::num::NonZeroU16::new(v).unwrap_or(core::num::NonZeroU16::MIN);
    let nz8 = |v: u16| {
        core::num::NonZeroU8::new(u8::try_from(v).unwrap_or(u8::MAX))
            .unwrap_or(core::num::NonZeroU8::MIN)
    };
    base.set_nominal_bit_timing(NominalBitTiming {
        prescaler: nz16(prescaler),
        seg1: nz8(seg1),
        seg2: nz8(seg2),
        sync_jump_width: nz8(sjw),
    })
    .set_frame_transmit(FrameTransmissionConfig::ClassicCanOnly)
    .set_tx_buffer_mode(TxBufferMode::Priority)
    .set_automatic_retransmit(true)
    .set_automatic_bus_off_recovery(true)
    .set_global_filter(GlobalFilter::reject_all())
}

fn single(id: u32, action: Action) -> StandardFilter {
    match u16::try_from(id).ok().and_then(StandardId::new) {
        Some(sid) => StandardFilter {
            filter: FilterType::DedicatedSingle(sid),
            action,
        },
        None => StandardFilter::disable(),
    }
}

/// Program the accept filters for the port's ids.
pub fn set_filters(props: &Properties, port: &CanPort) {
    let ids = port.accept_ids();
    props.set_standard_filter(
        StandardFilterSlot::_0,
        single(ids.discovery, Action::StoreInFifo1),
    );
    let node = match ids.node {
        Some(id) => single(id, Action::StoreInFifo0),
        None => StandardFilter::disable(),
    };
    props.set_standard_filter(StandardFilterSlot::_1, node);
}

/// Cancel whatever is pending in the transmit buffers.
fn cancel_pending() {
    board::CAN_REGS.txbcr().write(|w| w.0 = 0b111);
}

/// Receive loop: frames -> port -> device.
pub async fn rx_loop(mut rx: CanRx<'_>, props: &Properties, port: &Port, ch: &TxChannel) -> ! {
    let mut out = crate::outbox::ChannelOutbox::new(ch);
    let mut bus_errors: u32 = 0;
    loop {
        let env = match rx.read().await {
            Ok(e) => e,
            Err(e) => {
                // The last error code (PSR.LEC) seen alongside the read:
                // the controller's own handling (error frames, counters)
                // already happened; this is diagnostics only.
                bus_errors = bus_errors.wrapping_add(1);
                debug!(
                    "CAN bus error {} ({} so far)",
                    defmt::Debug2Format(&e),
                    bus_errors
                );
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
        let Some(f) = CanFrame::new(u32::from(sid.as_raw()), frame.data()) else {
            continue;
        };
        let host_alive = motion::with_device(|d| d.host_active()).unwrap_or(false);
        let r = port.lock(|p| {
            let Ok(mut p) = p.try_borrow_mut() else {
                return None;
            };
            let r = p.on_frame(&f, host_alive);
            if let Some(n) = r.message {
                let msg = p.message().get(..n).unwrap_or(&[]);
                motion::with_device(|d| d.handle(msg, &mut out));
            }
            if r.filters_changed {
                set_filters(props, &p);
                ASSIGNED.store(p.node().node().is_some(), Ordering::Relaxed);
                if p.in_flight_is_stale() {
                    cancel_pending();
                }
            }
            Some(r)
        });
        let Some(r) = r else { continue };
        if r.forgotten {
            info!("CAN node id dropped: host session ended");
            // Replies queued for the old session must not go out on a new
            // node id; the old session's motion stops now (drivers stay
            // enabled until the host-loss timer releases them).
            ch.clear();
            motion::with_device(|d| {
                d.cancel_driver_job();
                d.host_link_lost();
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
const FRAME_BITS: u32 = 135;

/// How a transmission ended.
enum Sent {
    Ok,
    TimedOut,
}

/// Wait until the frame in flight in transmit buffer `idx` has left
/// (TXBRP clear), or cancel it after [`TX_TIMEOUT_US`]. TXBTO.TOn says
/// whether it was sent; it is reset when the buffer is requested again
/// (RM0444, FDCAN_TXBTO), so only bit `idx` is meaningful.
async fn wait_sent(idx: usize) -> Sent {
    let regs = board::CAN_REGS;
    let start = Instant::now();
    let timeout = Duration::from_micros(u64::from(TX_TIMEOUT_US));
    // First look after one frame time (135 bit times, the longest 8-byte
    // standard frame with stuffing and interframe space), then every 50 us
    // growing to 1 ms: a few polls per frame on a working bus, 1 kHz on a
    // dead one.
    let mut step = Duration::from_micros(u64::from(FRAME_BITS * 1_000_000 / board::CAN_BITRATE));
    loop {
        if !regs.txbrp().read().trp(idx) {
            return if regs.txbto().read().to(idx) {
                Sent::Ok
            } else {
                // Cleared by a cancellation (node id forgotten meanwhile).
                Sent::TimedOut
            };
        }
        if start.elapsed() >= timeout {
            break;
        }
        // Woken early by new work only to look again (the work itself is
        // picked up after this frame).
        let _ = select(Timer::after(step), KICK.wait()).await;
        step = if step < Duration::from_micros(50) {
            Duration::from_micros(50)
        } else {
            (step * 2).min(Duration::from_millis(1))
        };
    }
    // Cancellation finishes at the end of an attempt in progress (at most
    // one frame time) or at once in bus-off / when idle.
    cancel_pending();
    let deadline = Instant::now() + Duration::from_millis(10);
    while regs.txbrp().read().trp(idx) && Instant::now() < deadline {
        Timer::after_micros(200).await;
    }
    // The last attempt may have succeeded after all.
    if regs.txbto().read().to(idx) {
        Sent::Ok
    } else {
        Sent::TimedOut
    }
}

/// Transmit loop: datagrams -> port -> one frame at a time.
pub async fn tx_loop(mut tx: CanTx<'_>, port: &Port, ch: &TxChannel) -> ! {
    let mut held: Option<Datagram> = None;
    loop {
        if held.is_none() {
            held = ch.try_receive().ok();
        }
        if let Some(d) = &held {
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
                match select(ch.receive(), KICK.wait()).await {
                    Either::First(d) => held = Some(d),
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
            Some(frame) => {
                // One frame in flight: the queue has room, the driver
                // writes it into the buffer at the put index, and nothing
                // is displaced (write returns a displaced frame otherwise).
                let idx = usize::from(board::CAN_REGS.txfqs().read().tfqpi()).min(2);
                if tx.write(&frame).await.is_some() {
                    warn!("CAN: a pending frame was displaced");
                }
                wait_sent(idx).await
            }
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
pub async fn monitor(port: &Port) -> ! {
    let regs = board::CAN_REGS;
    let mut last = (false, false);
    let mut ticks: u32 = 0;
    loop {
        let ir = regs.ir().read();
        let lost = u32::from(ir.rfl(0)) + u32::from(ir.rfl(1));
        if lost > 0 {
            regs.ir().write(|w| {
                w.set_rfl(0, ir.rfl(0));
                w.set_rfl(1, ir.rfl(1));
            });
            port.lock(|p| {
                if let Ok(mut p) = p.try_borrow_mut() {
                    p.note_rx_lost(lost);
                }
            });
            warn!("CAN receive FIFO overrun: frame(s) lost");
        }
        let psr = regs.psr().read();
        let state = (psr.bo(), psr.ep());
        if state != last {
            let ecr = regs.ecr().read();
            if state.0 {
                port.lock(|p| {
                    if let Ok(mut p) = p.try_borrow_mut() {
                        p.note_bus_off();
                    }
                });
                warn!("CAN bus-off (TEC {}): recovering automatically", ecr.tec());
            } else if state.1 {
                warn!("CAN error passive (TEC {}, REC {})", ecr.tec(), ecr.rec());
            } else {
                info!("CAN error active");
            }
            last = state;
        }
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(100) {
            let c = port.lock(|p| p.try_borrow().map(|p| p.counters()).unwrap_or_default());
            let ecr = regs.ecr().read();
            info!(
                "CAN: TEC {} REC {}, rx lost {}, tx timeouts {}, bus-off {}, dropped unassigned {}, READ_ID ignored {}",
                ecr.tec(),
                ecr.rec(),
                c.rx_lost,
                c.tx_timeouts,
                c.bus_off,
                c.dropped_unassigned,
                c.read_id_ignored
            );
        }
        Timer::after_millis(100).await;
    }
}
