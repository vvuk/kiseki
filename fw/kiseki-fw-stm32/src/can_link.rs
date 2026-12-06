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
//!   counted exactly (`rx lost`).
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
use embassy_stm32::can::{
    BufferedCanReceiver, BufferedCanSender, CanConfigurator, Frame, Properties, RxBuf, TxBuf,
};
use embassy_stm32::interrupt::InterruptExt;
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

/// Receive buffer depth in frames (see the module docs for the sizing).
pub const RX_BUF_FRAMES: usize = 64;

/// Both FDCAN interrupt lines (IT0 and IT1, shared with TIM16 and
/// TIM17, which nothing else enables) to the HAL level (2, below SysTick
/// and the reserved housekeeping level 1; `kiseki_fw_support::irq_prio`).
/// Boot already set every NVIC line to it (`chip::set_interrupt_priorities`);
/// set again by `main` just before `CanConfigurator::new`, which is what
/// unpends and enables the two lines (not `into_normal_mode`), so this
/// link does not depend on boot's order. Through `chip::hal_priority`: a named
/// `Priority::P2` is the byte 0x20, which the G0B1's two priority bits
/// store as level 0, above SysTick, and the boot-time re-check then locked
/// the board out (ksk-azro, hwtest 268).
pub(crate) fn set_can_priorities() {
    board::CAN_IT0.set_priority(crate::chip::hal_priority());
    board::CAN_IT1.set_priority(crate::chip::hal_priority());
}

/// Frames drained from the hardware FIFOs by the FDCAN interrupt.
static RX_BUF: static_cell::ConstStaticCell<RxBuf<RX_BUF_FRAMES>> =
    static_cell::ConstStaticCell::new(embassy_sync::channel::Channel::new());

/// One frame to transmit (one in flight: one slot).
static TX_BUF: static_cell::ConstStaticCell<TxBuf<1>> =
    static_cell::ConstStaticCell::new(embassy_sync::channel::Channel::new());

/// The node holds a node id (for the status LED).
static ASSIGNED: AtomicBool = AtomicBool::new(false);

/// New transmit work (a reply, a node message): wakes the transmit task.
static KICK: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether a host assigned this node an id (the CAN "session").
pub fn session_open() -> bool {
    ASSIGNED.load(Ordering::Relaxed)
}

/// The FDCAN runs from the crystal-free fallback tree
/// (`chip::fallback_rcc_config`, a failed crystal check): set once at
/// boot before [`run`]; the prescaler is scaled to the fallback clock.
pub static FALLBACK_CLOCK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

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
    let (Some(rxb), Some(txb)) = (RX_BUF.try_take(), TX_BUF.try_take()) else {
        // Only reachable if `run` were called twice. The device's own
        // timers still act (heater deadlines, host-loss timer).
        defmt::error!("CAN buffers already taken: link not started");
        return core::future::pending().await;
    };
    let can = can.into_normal_mode().buffered(txb, rxb);
    join3(
        rx_loop(can.reader(), can.properties(), port, &motion::TX),
        tx_loop(can.writer(), port, &motion::TX),
        monitor(port),
    )
    .await;
}

/// The FDCAN configuration: classic only, board bit timing, queue mode,
/// reject everything not matched by a filter.
pub fn config(base: FdCanConfig) -> FdCanConfig {
    let (prescaler, seg1, seg2, sjw) = board::CAN_TIMING;
    let prescaler = if FALLBACK_CLOCK.load(core::sync::atomic::Ordering::Relaxed) {
        prescaler.saturating_mul(crate::chip::CAN_FALLBACK_PRESCALER_MUL)
    } else {
        prescaler
    };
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
    props: &Properties,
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
                // The last error code (PSR.LEC) seen alongside the read:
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
        let Some(f) = CanFrame::new(u32::from(sid.as_raw()), frame.data()) else {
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
                set_filters(props, &p);
                ASSIGNED.store(p.node().node().is_some(), Ordering::Relaxed);
                if p.in_flight_is_stale() {
                    cancel_pending();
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
const FRAME_BITS: u32 = 135;

/// Longest wait for the controller to release a cancelled buffer.
const CANCEL_WAIT_MS: u32 = 2000;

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
    // Look every frame time (135 bit times, the longest 8-byte standard
    // frame with stuffing and interframe space: 135 us at 1 Mbit/s) while
    // the controller is error active; while error passive (no ACK: a lone
    // node or a dead bus) the step doubles up to 1 ms, so a dead bus costs
    // at most 1 kHz of wake-ups.
    let frame = Duration::from_micros(u64::from(FRAME_BITS * 1_000_000 / board::CAN_BITRATE));
    let mut step = frame;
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
        // Error passive by the counters (ECR): reading PSR here would
        // reset its last-error code (LEC), which the driver's error path
        // reports.
        let ecr = regs.ecr().read();
        step = if ecr.tec() >= 128 || ecr.rp() {
            (step * 2).min(Duration::from_millis(1))
        } else {
            frame
        };
    }
    // Cancellation finishes at the end of an attempt in progress (at most
    // one frame time) or at once in bus-off / when idle (RM0444). Until the
    // controller has released the buffer the port stays busy: a new frame
    // written next to a still-pending same-id one could leave out of order.
    // Bounded: if the controller still has not released the buffer after
    // `CANCEL_WAIT_MS` (stuck in INIT on a dead bus), give up waiting and
    // report the message as failed, so the transmit side keeps draining
    // (and dropping) work instead of wedging; a later frame may then
    // overtake a stale pending one (ordering is not guaranteed on a link
    // that broken). Heater safety is device-local and unaffected.
    cancel_pending();
    let mut waited: u32 = 0;
    while regs.txbrp().read().trp(idx) {
        if waited >= CANCEL_WAIT_MS * 5 {
            warn!(
                "CAN: cancelled frame still pending after {} ms: link treated as failed",
                CANCEL_WAIT_MS
            );
            return Sent::TimedOut;
        }
        Timer::after_micros(200).await;
        waited = waited.saturating_add(1);
        if waited.is_multiple_of(50) {
            // Every 10 ms: ask again, and say so once a second.
            cancel_pending();
        }
    }
    // The last attempt may have succeeded after all.
    if regs.txbto().read().to(idx) {
        Sent::Ok
    } else {
        Sent::TimedOut
    }
}

/// Transmit loop: datagrams -> port -> one frame at a time.
pub async fn tx_loop(mut tx: BufferedCanSender, port: &Port, ch: &TxChannel) -> ! {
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
            Some(frame) => {
                // One frame in flight: the controller's queue is empty, so
                // the interrupt writes it into the buffer at the put index
                // read here, displacing nothing. The slot is free (the
                // previous frame was taken before it was sent).
                core::future::poll_fn(|cx| tx.poll_ready_to_send(cx)).await;
                let idx = usize::from(board::CAN_REGS.txfqs().read().tfqpi()).min(2);
                match tx.try_write(frame) {
                    Ok(()) => {
                        // `try_write` pended the interrupt, which moves the
                        // frame into the controller; wait until it has.
                        core::future::poll_fn(|cx| tx.poll_ready_to_send(cx)).await;
                        wait_sent(idx).await
                    }
                    Err(_) => {
                        warn!("CAN: transmit slot unexpectedly full");
                        Sent::TimedOut
                    }
                }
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
                "CAN: TEC {} REC {}, rx lost {} (hardware FIFO), rx gaps {} (messages), tx timeouts {}, bus-off {}, reassigned {}, dropped unassigned {}, READ_ID ignored {}",
                ecr.tec(),
                ecr.rec(),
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
