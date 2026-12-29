// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The CAN link: `rp_pio_can`'s controller on PIO1, for a board with a
//! CAN transceiver on two plain GPIOs (`docs/rp2040.md`, "CAN link").
//! The receive and transmit loops, the session handling and the monitor
//! are the STM32 crate's `can_link_common.rs` (by `#[path]`).
//!
//! * The controller has PIO1 and DMA channels 1 and 2 to itself. Its
//!   interrupt (`PIO1_IRQ_1`) is above every other line of core 0 (`main.rs`,
//!   `kiseki_fw_support::irq_prio::RP2040_CAN`): it has
//!   a few us to spare when it acknowledges a frame. It holds
//!   embassy-rp's critical section while it runs, which core 1 never takes
//!   (`fw/check-rp-ram.sh`), so the motion tick does not wait for it.
//! * An acknowledge that comes too late is not an error of the link: the
//!   sender repeats the frame. It happens when a critical section on core 0
//!   is in the way, sending a frame included (up to about 9 us), and only
//!   shows when no other node acknowledged. It is logged as a count
//!   ([`Control::log`]) and never warned about or counted as lost.
//! * A frame for this node that found no room, or one on the bus while the
//!   interrupt was held up for more than about 800 bit times, can be lost if
//!   another node acknowledged it: those count as lost
//!   ([`Control::take_rx_lost`]).
//! * One frame at a time is given to the controller and taken back after
//!   `TX_TIMEOUT_US`. One on its way at that moment may still go out.
//! * CAN TX is one of the image's safe pins, at high (recessive), until
//!   [`Can::new`] gives it to PIO1, and again after `safe::force_terminal`.

use crate::board;
use crate::can_link_common::{Control, Device, ErrState, Port, Receive, Sent, Transmit};
use crate::motion;
use crate::outbox::ChannelOutbox;
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicU32, Ordering};
use defmt::{error, info};
use embassy_futures::select::{Either3, select3};
use embassy_rp::Peri;
use embassy_rp::peripherals::{DMA_CH1, DMA_CH2, PIO1};
use embassy_rp::pio::PioPin;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::once_lock::OnceLock;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use kiseki_fw_core::can_node::{IDENTITY_MSG_MAX, identity_reply};
use kiseki_fw_core::can_port::{CanPort, TX_TIMEOUT_US};
use kiseki_fw_support::entropy::Entropy;
use kiseki_link::can::CanFrame;
use rp_pio_can::{BusState, Can, Config, Filter, Frame, Id, InterruptHandler, StandardId};

pub use crate::can_link_common::{MAX_MESSAGE, session_open};

embassy_rp::bind_interrupts!(struct CanIrqs {
    PIO1_IRQ_1 => InterruptHandler<PIO1>;
});

/// Bits of the ring oscillator's random bit in the nonce, a microsecond
/// apart: several of its periods, so that they do not repeat each other.
const NONCE_WORDS: u32 = 32;

/// The frame in flight belongs to a node id that is gone: take it back.
static CANCEL: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The controller, for [`link_counters`]. Set once, by [`run`].
static CAN: OnceLock<Can<'static>> = OnceLock::new();

/// Node messages dropped because a fragment was missing, since boot
/// (wrapping). Written by the receive loop only.
static RX_GAPS: AtomicU32 = AtomicU32::new(0);

/// The link's part of `kiseki/link/stats`, read from the controller at the
/// call, so that a loss just before the request is in it. Request handling
/// only.
pub fn link_counters() -> kiseki_proto::LinkStats {
    let c = CAN.try_get().map(Can::counters).unwrap_or_default();
    kiseki_proto::LinkStats {
        line_overrun: c.overruns,
        line_framing: c.receive_errors,
        rx_overruns: c.refused.wrapping_add(c.overruns),
        frames_dropped: RX_GAPS.load(Ordering::Relaxed),
        ..Default::default()
    }
}

/// The 32 random bits that tell two boards with one unique id apart
/// (`docs/protocol.md`, "CAN firmware duties"): the ring oscillator's phase
/// against the crystal (RP2040 datasheet 2.17.5, RANDOMBIT), which
/// `embassy_rp::init` leaves running, mixed with the unique id. About 1 ms.
fn nonce(uid: &[u8; 8]) -> u32 {
    let mut e = Entropy::new();
    e.add_bytes(uid);
    for _ in 0..NONCE_WORDS {
        let mut w = 0u32;
        for _ in 0..u32::BITS {
            w = w << 1 | u32::from(embassy_rp::pac::ROSC.randombit().read().randombit());
            cortex_m::asm::delay(board::SYSCLK_HZ / 1_000_000);
        }
        e.add(w);
    }
    e.finish()
}

/// Start the controller and run the link forever.
pub async fn run(
    pio: Peri<'static, PIO1>,
    rx: Peri<'static, impl PioPin>,
    tx: Peri<'static, impl PioPin>,
    dma: (Peri<'static, DMA_CH1>, Peri<'static, DMA_CH2>),
    uid: &[u8; 8],
    device_id: &kiseki_proto::DeviceId,
) {
    let key = kiseki_proto::identity::discovery_key(uid, device_id);
    let nonce = nonce(uid);
    let mut port = CanPort::new(key, nonce);
    let mut buf = [0u8; IDENTITY_MSG_MAX];
    let n = motion::with_link(|l| identity_reply(&l.ctx.identity(&l.hal), &mut buf)).unwrap_or(0);
    port.set_identity(buf.get(..n).unwrap_or(&[]));
    let config = Config {
        filters: filters(&port),
        ..Config::default()
    };
    let can = match Can::new(pio, rx, tx, dma, CanIrqs, board::CAN_BITRATE, config) {
        Ok(can) => CAN.get_or_init(|| can),
        // The build checked the bit rate and the pins. The device's own
        // timers still act.
        Err(e) => {
            error!("CAN controller not started: {}", e);
            return core::future::pending().await;
        }
    };
    info!(
        "CAN on PIO1 (RX GPIO{=u8}, TX GPIO{=u8}) at {=u32} bit/s, discovery key {=u64:012x}, nonce {=u32:08x}",
        board::CAN_PINS.0,
        board::CAN_PINS.1,
        board::CAN_BITRATE,
        key,
        nonce
    );
    let port: Port = Mutex::new(RefCell::new(port));
    let ctl = Ctl {
        can,
        lost: Cell::new(0),
    };
    crate::can_link_common::run::<Dev>(can, &ctl, can, &port, &motion::TX).await;
}

/// The accept filters for the port's ids.
fn filters(port: &CanPort) -> [Option<Filter>; 4] {
    let single = |id: u32| {
        let id = Id::Standard(StandardId::new(u16::try_from(id).ok()?)?);
        Some(Filter { id, mask: 0x7FF })
    };
    let ids = port.accept_ids();
    [single(ids.discovery), ids.node.and_then(single), None, None]
}

impl Receive for &Can<'_> {
    type Raw = Frame;

    fn receive(&self) -> impl Future<Output = Frame> {
        Can::receive(self)
    }

    fn frame(&self, raw: Frame) -> Option<CanFrame> {
        let Id::Standard(id) = raw.id() else {
            return None;
        };
        if raw.is_remote() {
            return None;
        }
        CanFrame::new(u32::from(id.as_raw()), raw.data())
    }
}

impl Transmit for &Can<'_> {
    type Raw = Frame;

    fn frame(f: &CanFrame) -> Option<Frame> {
        Frame::new_data(StandardId::new(u16::try_from(f.id).ok()?)?, f.bytes())
    }

    async fn send(&mut self, frame: Frame) -> Sent {
        // One left from a frame that was sent before it was seen.
        CANCEL.reset();
        let timeout = Timer::after_micros(u64::from(TX_TIMEOUT_US));
        // Dropping the controller's future takes the frame back.
        match select3(Can::send(self, &frame), timeout, CANCEL.wait()).await {
            Either3::First(Ok(())) => Sent::Ok,
            _ => Sent::TimedOut,
        }
    }
}

struct Ctl<'a> {
    can: &'a Can<'static>,
    /// Lost frames reported so far.
    lost: Cell<u32>,
}

impl Control for Ctl<'_> {
    fn set_filters(&self, port: &CanPort) {
        self.can.set_filters(filters(port));
    }

    fn cancel_pending(&self) {
        CANCEL.signal(());
    }

    fn take_rx_lost(&self) -> u32 {
        let c = self.can.counters();
        let lost = c.refused.wrapping_add(c.overruns);
        lost.wrapping_sub(self.lost.replace(lost))
    }

    fn error_state(&self) -> ErrState {
        let state = self.can.state();
        let (tec, rec) = self.can.error_counters();
        let byte = |n: u16| u8::try_from(n).unwrap_or(u8::MAX);
        ErrState {
            bus_off: state == BusState::Off,
            passive: state == BusState::Passive,
            tec: byte(tec),
            rec: byte(rec),
        }
    }

    fn recover(&self) {
        self.can.recover();
    }

    fn log(&self) {
        let c = self.can.counters();
        info!(
            "CAN: {=u32} frames received, {=u32} sent, {=u32} acknowledged too late (normal while this node sends: the sender repeats them), errors in {=u32} received and {=u32} sent frames, arbitration lost {=u32}",
            c.received,
            c.sent,
            c.late_acknowledges,
            c.receive_errors,
            c.transmit_errors,
            c.arbitration_lost
        );
    }
}

/// fw-core through `motion.rs`.
struct Dev;

impl Device for Dev {
    fn new() -> Self {
        Self
    }

    fn host_active(&mut self) -> bool {
        motion::with_link(|l| l.ctx.host_active()).unwrap_or(false)
    }

    fn link_ready(&mut self) -> bool {
        motion::link_ready()
    }

    fn handle(&mut self, port: &Port, n: usize, arrived: u32, out: &mut ChannelOutbox<'_>) {
        port.lock(|p| {
            let Ok(p) = p.try_borrow() else {
                return;
            };
            let msg = p.message().get(..n).unwrap_or(&[]);
            motion::with_link(|l| l.ctx.handle(&mut l.hal, msg, arrived, out));
        });
    }

    /// Thread mode is the only writer (no RMW on the M0+).
    fn note_dropped(&mut self) {
        let n = RX_GAPS.load(Ordering::Relaxed);
        RX_GAPS.store(n.wrapping_add(1), Ordering::Relaxed);
    }

    fn end_session(&mut self) {
        motion::end_session(|l| {
            l.ctx.cancel_driver_job();
            l.ctx.cancel_eddy_probe_job();
            l.ctx.host_link_lost(&mut l.hal);
        });
    }
}
