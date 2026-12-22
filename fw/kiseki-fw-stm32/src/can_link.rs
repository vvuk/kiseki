// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The CAN link: the board's CAN controller in **classic** mode carrying
//! the Kiseki CAN framing, discovery and node traffic through
//! `kiseki_fw_core::can_port::CanPort` (the same glue the simulator runs).
//!
//! Two controllers behind one boundary, chosen by the chip: the G0's FDCAN
//! (`can_link/fdcan.rs`, run in classic mode: no FD frames, no bit-rate
//! switching) and the bxCAN of the F1 and the F4 (`can_link/bxcan.rs`).
//! The port, the receive and transmit loops, the session handling and the
//! monitor are in `can_link_common.rs`, which the RP2040 image shares; this
//! file has what both STM32 controllers and `motion.rs` need for it. A
//! backend provides `Raw` (the driver `main` creates), `start` (bit timing,
//! filters, buffered receive), `Ctl` ([`Control`]) and `Tx` (`send`: one
//! frame, waited for, cancelled after `TX_TIMEOUT_US`).
//!
//! The notes below describe the FDCAN; the bxCAN's differences (bit
//! timing fields, filter banks, three mailboxes, error reporting) are in
//! its file.
//!
//! * Clock and timing: FDCAN kernel clock = HSE (CCIPR2.FDCANSEL), nominal
//!   bit timing from `can-bitrate` by `kiseki_fw_support::can_timing`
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
//! * RX FIFO overruns (IR.RF0L / RF1L: the controller discards the newest
//!   frame) are counted by the monitor; a lost node fragment is caught by
//!   the framing's frame counter (the partial message is dropped, never
//!   delivered), a lost discovery command is retried by the host.
//! * Errors: bus-off recovers automatically (the driver clears CCCR.INIT
//!   on the bus-off interrupt; the controller then waits for 128
//!   occurrences of 11 recessive bits, ISO 11898-1); error-passive needs
//!   nothing.

use crate::can_link_common::{Control, Device, ErrState, KICK, Port, Receive, Sent, Transmit};
use crate::motion;
use crate::outbox::ChannelOutbox;
use core::cell::Cell;
use core::sync::atomic::Ordering;
use defmt::debug;
use embassy_stm32::can::enums::BusError;
use embassy_stm32::can::frame::Envelope;
use embassy_stm32::can::{BufferedCanReceiver, Frame};
use embedded_can::Id;
use kiseki_link::can::CanFrame;

pub use crate::can_link_common::{MAX_MESSAGE, session_open};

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

/// Receive buffer depth in frames (see the module docs for the sizing).
pub const RX_BUF_FRAMES: usize = 64;

/// The controller runs from the crystal-free fallback tree
/// (`chip::fallback_rcc_config`, a failed crystal check): set once at
/// boot before [`run`]; the backend then uses the fallback clock's timing.
pub static FALLBACK_CLOCK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Longest classic data frame on the bus in bit times (8 data bytes,
/// standard id, worst-case stuffing, interframe space).
pub(crate) const FRAME_BITS: u32 = 135;

/// Longest wait for the controller to release a cancelled buffer.
pub(crate) const CANCEL_WAIT_MS: u32 = 2000;

/// Configure and start the controller, then run the link forever.
pub async fn run(raw: Raw, port: &Port) {
    let Some((rx, ctl, tx)) = backend::start(raw, port).await else {
        // Only reachable if `run` were called twice. The device's own
        // timers still act (heater deadlines, host-loss timer).
        defmt::error!("CAN buffers already taken: link not started");
        return core::future::pending().await;
    };
    let rx = Rx {
        rx,
        bus_errors: Cell::new(0),
    };
    crate::can_link_common::run::<Dev>(rx, &ctl, tx, port, &motion::TX).await;
}

/// Received frames out of [`RX_BUF_FRAMES`].
struct Rx {
    rx: BufferedCanReceiver,
    bus_errors: Cell<u32>,
}

impl Receive for Rx {
    type Raw = Result<Envelope, BusError>;

    fn receive(&self) -> impl Future<Output = Self::Raw> {
        self.rx.receive()
    }

    fn frame(&self, raw: Self::Raw) -> Option<CanFrame> {
        let env = match raw {
            Ok(e) => e,
            Err(e) => {
                // The last error code (FDCAN PSR.LEC) seen alongside the read:
                // the controller's own handling (error frames, counters)
                // already happened; this is diagnostics only.
                let n = self.bus_errors.get().wrapping_add(1);
                self.bus_errors.set(n);
                debug!("CAN bus error {} ({} so far)", &e, n);
                return None;
            }
        };
        let (frame, _ts) = env.parts();
        let Id::Standard(sid) = *frame.id() else {
            return None; // rejected by the global filter anyway
        };
        if frame.header().rtr() {
            return None;
        }
        // Never `frame.data()`: embassy's bxCAN frame keeps a DLC of 9..15
        // as its length and `data()` would slice past its 8-byte buffer
        // (`kiseki_fw_support::can_rx`).
        let payload =
            kiseki_fw_support::can_rx::classic_payload(frame.header().len(), frame.raw_data());
        CanFrame::new(u32::from(sid.as_raw()), payload)
    }
}

/// `f` as embassy's frame (`None`: not a standard id, never the port's).
fn frame(f: &CanFrame) -> Option<Frame> {
    let id = u16::try_from(f.id).ok()?;
    Frame::new_standard(id, f.bytes()).ok()
}

/// fw-core through `motion.rs`, each access at its lateness site.
struct Dev {
    prep: motion::Prep,
}

impl Device for Dev {
    fn new() -> Self {
        Self {
            prep: motion::Prep::new(),
        }
    }

    fn host_active(&mut self) -> bool {
        motion::with_link_at(crate::sites::Site::CanHandle, |l| l.ctx.host_active())
            .unwrap_or(false)
    }

    fn link_ready(&mut self) -> bool {
        motion::link_ready(crate::sites::Site::CanHandle)
    }

    // Out of line: inlined into the receive loop's future it costs over 700
    // bytes, which the F103 toolheads do not have.
    #[inline(never)]
    fn handle(&mut self, port: &Port, n: usize, arrived: u32, out: &mut ChannelOutbox<'_>) {
        port.lock(|p| {
            let Ok(p) = p.try_borrow() else {
                return;
            };
            let msg = p.message().get(..n).unwrap_or(&[]);
            // Segment arithmetic before the device lock (ksk-t9n3).
            let t0 = crate::hal::TickTimer::now_raw();
            let work = self.prep.work(msg);
            let t1 = crate::hal::TickTimer::now_raw();
            let held = motion::with_link_at(crate::sites::Site::CanHandle, |l| {
                let t0 = crate::hal::TickTimer::now_raw();
                l.ctx
                    .handle_prepared(&mut l.hal, msg, arrived, work, &mut self.prep, out);
                let held = crate::hal::TickTimer::now_raw().wrapping_sub(t0);
                l.hal.note_handle_hold(held);
                held
            });
            if work.is_some() {
                crate::sites::note_segment(held.unwrap_or(0), t1.wrapping_sub(t0));
            }
        });
    }

    /// Counted with the framing drops (timing page `rx_dropped`). Thread
    /// mode is the only writer (no RMW on the M0+).
    fn note_dropped(&mut self) {
        let n = crate::sites::RX_DROPPED.load(Ordering::Relaxed);
        crate::sites::RX_DROPPED.store(n.wrapping_add(1), Ordering::Relaxed);
    }

    fn end_session(&mut self) {
        motion::end_session(crate::sites::Site::CanHandle, |l| {
            l.ctx.cancel_driver_job();
            l.ctx.cancel_eddy_probe_job();
            l.ctx.host_link_lost(&mut l.hal);
        });
    }
}
