// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The FDCAN backend of the CAN link (STM32G0; the notes are in
//! `can_link.rs`): classic mode, standard filters 0 (discovery, RX FIFO 1)
//! and 1 (node id, RX FIFO 0), transmit in queue mode, one frame in flight
//! through embassy's one-slot buffered sender, TXBRP polled.

use super::{
    CANCEL_WAIT_MS, Control, ErrState, FRAME_BITS, KICK, Port, RX_BUF_FRAMES, Sent, Transmit,
};
use crate::board;
use defmt::{info, warn};
use embassy_futures::select::select;
use embassy_stm32::can::config::{
    FdCanConfig, FrameTransmissionConfig, GlobalFilter, NominalBitTiming, TxBufferMode,
};
use embassy_stm32::can::filter::{Action, FilterType, StandardFilter, StandardFilterSlot};
use embassy_stm32::can::{
    BufferedCan, BufferedCanReceiver, BufferedCanSender, CanConfigurator, Frame, Properties, RxBuf,
    TxBuf,
};
use embassy_stm32::interrupt::InterruptExt;
use embassy_time::{Duration, Instant, Timer};
use embedded_can::StandardId;
use kiseki_fw_core::can_port::{CanPort, TX_TIMEOUT_US};
use kiseki_link::can::CanFrame;

/// The driver `main` creates (`CanConfigurator::new`).
pub type Raw = CanConfigurator<'static>;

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

/// The controller after [`start`]: filters, cancellation, error state.
pub struct Ctl {
    can: BufferedCan<'static, 1, RX_BUF_FRAMES>,
}

/// The transmit side: one frame in flight.
pub struct Tx {
    tx: BufferedCanSender,
}

/// Bit timing, filters and the buffered mode; `None` if the buffers were
/// already taken.
pub async fn start(
    mut can: CanConfigurator<'static>,
    port: &Port,
) -> Option<(BufferedCanReceiver, Ctl, Tx)> {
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
        return None;
    };
    let can = can.into_normal_mode().buffered(txb, rxb);
    let (rx, tx) = (can.reader(), can.writer());
    Some((rx, Ctl { can }, Tx { tx }))
}

/// Receive FIFO overruns [`Ctl::take_rx_lost`] has not taken yet.
pub fn pending_rx_lost() -> u32 {
    let ir = board::CAN_REGS.ir().read();
    u32::from(ir.rfl(0)) + u32::from(ir.rfl(1))
}

impl Control for Ctl {
    /// Program the accept filters for the port's ids.
    fn set_filters(&self, port: &CanPort) {
        set_filters(self.can.properties(), port);
    }

    /// Cancel whatever is pending in the transmit buffers.
    fn cancel_pending(&self) {
        cancel();
    }

    /// Receive FIFO overruns since the last call (IR.RF0L / RF1L, cleared).
    fn take_rx_lost(&self) -> u32 {
        let regs = board::CAN_REGS;
        let ir = regs.ir().read();
        let lost = u32::from(ir.rfl(0)) + u32::from(ir.rfl(1));
        if lost > 0 {
            regs.ir().write(|w| {
                w.set_rfl(0, ir.rfl(0));
                w.set_rfl(1, ir.rfl(1));
            });
        }
        lost
    }

    /// Thread mode is the only writer (no RMW on the M0+).
    fn note_rx_lost(&self, lost: u32) {
        use core::sync::atomic::Ordering::Relaxed;
        let n = crate::sites::RX_OVERRUNS.load(Relaxed);
        crate::sites::RX_OVERRUNS.store(n.wrapping_add(lost), Relaxed);
    }

    /// Bus-off and error passive (PSR), the counters (ECR).
    fn error_state(&self) -> ErrState {
        let regs = board::CAN_REGS;
        let psr = regs.psr().read();
        let ecr = regs.ecr().read();
        ErrState {
            bus_off: psr.bo(),
            passive: psr.ep(),
            tec: ecr.tec(),
            rec: ecr.rec(),
        }
    }
}

impl Transmit for Tx {
    type Raw = Frame;

    fn frame(f: &CanFrame) -> Option<Frame> {
        super::frame(f)
    }

    /// Send one frame and wait until it has left or was cancelled.
    async fn send(&mut self, frame: Frame) -> Sent {
        let tx = &mut self.tx;
        // One frame in flight: the controller's queue is empty, so the
        // interrupt writes it into the buffer at the put index read here,
        // displacing nothing. The slot is free (the previous frame was
        // taken before it was sent).
        core::future::poll_fn(|cx| tx.poll_ready_to_send(cx)).await;
        let idx = usize::from(board::CAN_REGS.txfqs().read().tfqpi()).min(2);
        match tx.try_write(frame) {
            Ok(()) => {
                // `try_write` pended the interrupt, which moves the frame
                // into the controller; wait until it has.
                core::future::poll_fn(|cx| tx.poll_ready_to_send(cx)).await;
                wait_sent(idx).await
            }
            Err(_) => {
                warn!("CAN: transmit slot unexpectedly full");
                Sent::TimedOut
            }
        }
    }
}

/// Cancel whatever is pending in the transmit buffers.
fn cancel() {
    board::CAN_REGS.txbcr().write(|w| w.0 = 0b111);
}

/// The FDCAN configuration: classic only, board bit timing, queue mode,
/// reject everything not matched by a filter.
fn config(base: FdCanConfig) -> FdCanConfig {
    let (prescaler, seg1, seg2, sjw) = board::CAN_TIMING;
    let prescaler = if super::FALLBACK_CLOCK.load(core::sync::atomic::Ordering::Relaxed) {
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
fn set_filters(props: &Properties, port: &CanPort) {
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
    cancel();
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
            cancel();
        }
    }
    // The last attempt may have succeeded after all.
    if regs.txbto().read().to(idx) {
        Sent::Ok
    } else {
        Sent::TimedOut
    }
}
