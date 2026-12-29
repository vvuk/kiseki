// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bxCAN backend of the CAN link (STM32F103 `CAN`, STM32F4 `CAN1`).
//! The link logic is `can_link.rs`; this file holds what the bxCAN does
//! differently from the FDCAN. RM0008 Rev 21, section 24 "Controller area
//! network (bxCAN)", pp. 652-698, cited below; the F4's is the same
//! controller (RM0090 Rev 23, section 32).
//!
//! On the F4, CAN1 is the master of a pair and holds the filter banks of
//! both (28; CAN1's are those below FMR.CAN2SB, 14 at reset). The link uses
//! banks 0 and 1, and CAN2 stays off.
//!
//! * **Clock and bit timing**: the bxCAN runs from APB1 (36 MHz on the
//!   F103's 72 MHz tree). `board::CAN_TIMING` comes from
//!   `kiseki_fw_support::can_timing::nominal_bxcan`, which keeps TSEG1 <=
//!   16, TSEG2 <= 8, SJW <= 4 (CAN_BTR, p. 683) and takes the sample point
//!   closest to the target: 1 Mbit/s is prescaler 3, 1 + 8 + 3 quanta,
//!   sample point 75 % (as on the G0 and the host adapter), SJW 3. After a
//!   failed crystal check APB1 is 32 MHz and `board::CAN_TIMING_FALLBACK`
//!   is used (prescaler 2, 1 + 11 + 4, 75 %, SJW 4). On the F4 APB1 is
//!   36 MHz on both trees, and so is the timing.
//! * **Driver**: embassy-stm32 0.6's bxCAN driver for bring-up (pins and
//!   the AFIO remap, clock and reset, init/sleep sequencing, automatic
//!   bus-off management ABOM, its RX0/RX1 interrupts draining both FIFOs
//!   into [`RX_BUF`]). Automatic retransmission stays on (MCR.NART = 0,
//!   the driver's reset state; its `set_automatic_retransmit(true)` would
//!   set NART, i.e. turn retransmission OFF, so it is not called). The
//!   driver sets MCR.TTCM (time-triggered mode), which the errata say must
//!   stay clear (ES096 Rev 15, 2.11.1, p. 23, for the F103; ES0182 Rev 19,
//!   2.13.1, p. 29, for the F407): [`start`] clears it, and the frames'
//!   timestamps are not used.
//! * **Filters** (RM0008 section 24.7.4 "Identifier filtering", pp.
//!   662-667), written here by register: bank 0 in 32-bit identifier-list
//!   mode holds the discovery id `0x7E0` twice and feeds RX FIFO 1; bank 1,
//!   the same mode, holds the node's host -> device id once assigned and
//!   feeds RX FIFO 0, deactivated before. List entries compare IDE and RTR
//!   too, so extended and remote frames never match, and nothing else is
//!   accepted (no bank matches). The mode, scale and FIFO of both banks are
//!   set once under FMR.FINIT; a later id change only deactivates bank 1,
//!   writes it and activates it again (a bank's registers may change while
//!   its FACT bit is clear, p. 694), so discovery reception never stops.
//!   embassy's `MasterFilters` is not used: it sizes itself from FMR.CAN2SB,
//!   a field of the connectivity-line parts only.
//! * **Transmit**: three mailboxes, priority by identifier (MCR.TXFP = 0).
//!   One frame in flight at a time (`CanPort::next_frame`), so the mailbox
//!   choice never reorders fragments. The frame goes into a mailbox from
//!   the transmit task directly (embassy's unbuffered `CanTx::try_write`);
//!   the transmit-mailbox-empty interrupt is switched off (IER.TMEIE = 0)
//!   so that its handler does not clear the mailbox's TXOK before the task
//!   reads it (TSR.RQCP write clears TXOK, ALST, TERR, p. 677). The task
//!   polls TSR.TME every frame time (1 ms while error passive), like the
//!   FDCAN, and after `TX_TIMEOUT_US` aborts the mailbox (TSR.ABRQ) and
//!   waits for it to empty, bounded.
//! * **Receive**: two 3-deep FIFOs, drained by embassy's RX0/RX1
//!   interrupt handlers into the 64-frame buffer, the same sizing as the
//!   FDCAN (`can_link.rs`). The same honest limit holds: embassy drains
//!   inside its state lock, a critical section that masks SysTick.
//!   Overruns: RF0R/RF1R.FOVR (with MCR.RFLM = 0 the last message stored
//!   in the full FIFO is overwritten by the new one, section 24.7.3,
//!   p. 663), latched by [`FovrLatch`] in the same interrupts before
//!   embassy's drain clears the flag, counted as `rx lost`.
//! * **Errors**: ESR (p. 682): BOFF, EPVF, TEC, REC. Bus-off recovers by
//!   ABOM after 128 x 11 recessive bits. The status-change interrupt (SCE)
//!   is embassy's: it disables its own error interrupt after the first
//!   error (no interrupt storm) and is not needed here.
//! * **Bring-up waits** (HONEST LIMIT): embassy's init-mode
//!   and sleep-mode entries (`Can::new`, `modify_config`) spin on
//!   MSR.INAK / SLAK without a bound, in thread mode. The bxCAN finishes a
//!   frame in progress before it enters either mode; on a bus held
//!   dominant that may never happen, and the executor would hang there
//!   with the motion interrupt running: the supervisor stops feeding the
//!   IWDG and the chip resets (heaters off by the reset), over and over
//!   while the bus stays stuck. Joining the bus (`enable`) yields while
//!   it waits for 11 recessive bits, so a silent or absent bus only keeps
//!   the link down. Also embassy's: `Can::new` writes MCR (clearing
//!   SLEEP and INRQ) for a few microseconds at the reset bit timing
//!   before it enters init mode again, so on a busy bus the node may send
//!   one error flag at boot. Hardware test: hwtest 335 step "stuck bus".

use super::{
    CANCEL_WAIT_MS, Control, ErrState, FRAME_BITS, KICK, Port, RX_BUF_FRAMES, Sent, Transmit,
};
use crate::board;
use defmt::{info, warn};
use embassy_futures::select::select;
use embassy_stm32::can::util::NominalBitTiming;
use embassy_stm32::can::{BufferedCanReceiver, Can, CanTx, Frame, RxBuf};
use embassy_stm32::interrupt::InterruptExt;
use embassy_time::{Duration, Instant, Timer};
use kiseki_fw_core::can_port::{CanPort, TX_TIMEOUT_US};
use kiseki_link::can::CanFrame;

/// The driver `main` creates (`Can::new`, which also enables its four
/// interrupt lines).
pub type Raw = Can<'static>;

/// The bxCAN's four interrupt lines to the HAL level (2, below SysTick;
/// `kiseki_fw_support::irq_prio`), before `Can::new` enables them. Boot
/// already set every line there (`chip::set_interrupt_priorities`); set
/// again so this link does not depend on boot's order. TX and RX0 are the
/// lines the F103 shares with the USB device, which is never enabled (the
/// F4's lines are the CAN's own).
pub(crate) fn set_can_priorities() {
    for irq in board::CAN_IRQS {
        irq.set_priority(crate::chip::hal_priority());
    }
}

/// Receive FIFO overruns seen by [`FovrLatch`] since the last
/// [`Ctl::take_rx_lost`].
static RX_LOST: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// First handler of the RX0 (`FIFO` 0) and RX1 (`FIFO` 1) interrupts,
/// bound before embassy's (`board::CanIrqs`; `bind_interrupts!` calls a
/// line's handlers in order): counts an overrun (RFxR.FOVR) into
/// [`RX_LOST`] and clears it. It has to come first: embassy's drain
/// releases each frame with a read-modify-write of RFxR, which writes the
/// FOVR it read back as 1 and so clears it (rc_w1, RM0008 Rev 21, section
/// 24.9.2 "CAN receive FIFO 0 register (CAN_RF0R)", p. 679) before
/// anything else could see it. An overrun always leaves the FIFO full,
/// so the interrupt is pending and this handler runs. One count per
/// interrupt that finds FOVR set (at least one frame lost: with MCR.RFLM
/// = 0 the controller overwrites the last message stored in the full FIFO
/// with each new one, section 24.7.3 "Reception handling", "Overrun",
/// p. 663). Not seen: an overrun
/// during embassy's drain of the same interrupt, after this handler read
/// the flag (the FIFO is being emptied then, so it needs four frames
/// arriving within one drain).
pub struct FovrLatch<const FIFO: usize>;

impl<I: embassy_stm32::interrupt::typelevel::Interrupt, const FIFO: usize>
    embassy_stm32::interrupt::typelevel::Handler<I> for FovrLatch<FIFO>
{
    // SAFETY: (of the `unsafe fn` the trait declares) nothing here relies
    // on its contract: two register accesses of this controller's FIFO
    // `FIFO` and an atomic add, sound from any context. The write sets
    // only FOVR (RFOM and FULL written 0: no release, no effect), so
    // embassy's drain that follows sees the FIFO unchanged.
    #[allow(unsafe_code)]
    unsafe fn on_interrupt() {
        let rfr = board::CAN_REGS.rfr(FIFO);
        if rfr.read().fovr() {
            rfr.write(|w| w.set_fovr(true));
            RX_LOST.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Frames drained from the receive FIFOs by the RX0/RX1 interrupts.
static RX_BUF: static_cell::ConstStaticCell<RxBuf<RX_BUF_FRAMES>> =
    static_cell::ConstStaticCell::new(embassy_sync::channel::Channel::new());

/// The discovery filter bank (FIFO 1).
const BANK_DISCOVERY: usize = 0;
/// The node id filter bank (FIFO 0).
const BANK_NODE: usize = 1;

/// The controller after [`start`]: filters, cancellation, error state.
/// Holds the driver: dropping it would reset the controller.
pub struct Ctl {
    _can: Can<'static>,
}

/// The transmit side: one mailbox in use at a time.
pub struct Tx {
    tx: CanTx<'static>,
}

/// A 32-bit identifier-list filter entry for a standard data frame
/// (RM0008 Figure 230, p. 665: STID in bits 31..21, IDE = 0, RTR = 0).
const fn list_entry(id: u16) -> u32 {
    ((id as u32) & 0x7FF) << 21
}

/// Bit timing, filters, the receive buffer; then join the bus (waits for
/// 11 recessive bits, yielding). `None` if the buffer was already taken.
pub async fn start(mut can: Can<'static>, port: &Port) -> Option<(BufferedCanReceiver, Ctl, Tx)> {
    let fallback = super::FALLBACK_CLOCK.load(core::sync::atomic::Ordering::Relaxed);
    let (clock, (prescaler, seg1, seg2, sjw)) = if fallback {
        (board::CAN_FALLBACK_CLOCK_HZ, board::CAN_TIMING_FALLBACK)
    } else {
        (board::CAN_CLOCK_HZ, board::CAN_TIMING)
    };
    let nz16 = |v: u16| core::num::NonZeroU16::new(v).unwrap_or(core::num::NonZeroU16::MIN);
    let nz8 = |v: u16| {
        core::num::NonZeroU8::new(u8::try_from(v).unwrap_or(u8::MAX))
            .unwrap_or(core::num::NonZeroU8::MIN)
    };
    // Time-triggered mode off (module docs, "Driver").
    board::CAN_REGS.mcr().modify(|w| w.set_ttcm(false));
    // Enters init mode; leaving it (the drop) puts the controller to sleep
    // until `enable`.
    can.modify_config().set_bit_timing(NominalBitTiming {
        prescaler: nz16(prescaler),
        seg1: nz8(seg1),
        seg2: nz8(seg2),
        sync_jump_width: nz8(sjw),
    });
    let regs = board::CAN_REGS;
    // No transmit-mailbox-empty interrupt (module docs, "Transmit").
    regs.ier().modify(|w| w.set_tmeie(false));
    // Both banks: 32-bit scale, identifier-list mode, their FIFOs; bank 0
    // active, bank 1 until a node id is assigned.
    regs.fmr().modify(|w| w.set_finit(true));
    regs.fa1r().modify(|w| {
        w.set_fact(BANK_DISCOVERY, false);
        w.set_fact(BANK_NODE, false);
    });
    regs.fm1r().modify(|w| {
        w.set_fbm(BANK_DISCOVERY, true);
        w.set_fbm(BANK_NODE, true);
    });
    regs.fs1r().modify(|w| {
        w.set_fsc(BANK_DISCOVERY, true);
        w.set_fsc(BANK_NODE, true);
    });
    regs.ffa1r().modify(|w| {
        w.set_ffa(BANK_DISCOVERY, true);
        w.set_ffa(BANK_NODE, false);
    });
    regs.fmr().modify(|w| w.set_finit(false));
    port.lock(|p| {
        if let Ok(p) = p.try_borrow() {
            set_filters(&p);
        }
    });
    info!(
        "CAN {} (bxCAN) at {} bit/s from {} Hz: prescaler/TSEG1/TSEG2/SJW {}, sample point {} per mille, tolerance {} ppm{}",
        board::CAN_PERIPH,
        board::CAN_BITRATE,
        clock,
        (prescaler, seg1, seg2, sjw),
        board::CAN_SAMPLE_PERMILLE,
        board::CAN_TOLERANCE_PPM,
        if fallback {
            " (crystal-free fallback clock)"
        } else {
            ""
        }
    );
    let rxb = RX_BUF.try_take()?;
    let (tx, rx) = can.split();
    let rx = rx.buffered(rxb);
    let reader = rx.reader();
    // The buffered receiver lives as long as the link (forever); its
    // reader is what the receive loop uses.
    core::mem::forget(rx);
    can.enable().await;
    info!("CAN joined the bus");
    Some((reader, Ctl { _can: can }, Tx { tx }))
}

/// Receive FIFO overruns [`Ctl::take_rx_lost`] has not taken yet.
pub fn pending_rx_lost() -> u32 {
    RX_LOST.load(core::sync::atomic::Ordering::Relaxed)
}

impl Control for Ctl {
    /// Program the node id filter for the port's ids (the discovery bank
    /// never changes: `accept_ids().discovery` is the constant 0x7E0).
    fn set_filters(&self, port: &CanPort) {
        set_filters(port);
    }

    /// Abort whatever is pending in the transmit mailboxes.
    fn cancel_pending(&self) {
        cancel();
    }

    /// Receive FIFO overruns since the last call, as [`FovrLatch`] counted
    /// them in the receive interrupts. `can-overrun-test` (hardware test
    /// only): every 10 s the FIFO 0 interrupt is held off for one call
    /// (100 ms, IER.FMPIE0 = 0), so node traffic overruns the FIFO and the
    /// count must go up.
    fn take_rx_lost(&self) -> u32 {
        #[cfg(feature = "can-overrun-test")]
        {
            use core::sync::atomic::{AtomicU32, Ordering};
            static CALLS: AtomicU32 = AtomicU32::new(0);
            let n = CALLS.fetch_add(1, Ordering::Relaxed);
            let hold = n % 100 == 99;
            if hold {
                warn!("can-overrun-test: FIFO 0 interrupt held off for 100 ms");
            }
            board::CAN_REGS.ier().modify(|w| w.set_fmpie(0, !hold));
        }
        RX_LOST.swap(0, core::sync::atomic::Ordering::Relaxed)
    }

    /// Thread mode is the only writer (no RMW on the M0+).
    fn note_rx_lost(&self, lost: u32) {
        use core::sync::atomic::Ordering::Relaxed;
        let n = crate::sites::RX_OVERRUNS.load(Relaxed);
        crate::sites::RX_OVERRUNS.store(n.wrapping_add(lost), Relaxed);
    }

    /// Bus-off, error passive and the counters (ESR).
    fn error_state(&self) -> ErrState {
        let esr = board::CAN_REGS.esr().read();
        ErrState {
            bus_off: esr.boff(),
            passive: esr.epvf(),
            tec: esr.tec(),
            rec: esr.rec(),
        }
    }
}

impl Transmit for Tx {
    type Raw = Frame;

    fn frame(f: &CanFrame) -> Option<Frame> {
        super::frame(f)
    }

    /// Send one frame and wait until it has left or was aborted.
    async fn send(&mut self, frame: Frame) -> Sent {
        match self.tx.try_write(&frame) {
            Ok(status) => wait_sent(status.mailbox() as usize).await,
            Err(_) => {
                // Every mailbox full or a same-id frame pending: not with
                // one frame in flight, unless an earlier abort is still
                // being processed.
                warn!("CAN: no transmit mailbox free");
                Sent::TimedOut
            }
        }
    }
}

/// Program the filter banks for the port's ids: the discovery bank once,
/// the node bank deactivated, rewritten and activated again for an id,
/// left off without one.
fn set_filters(port: &CanPort) {
    let regs = board::CAN_REGS;
    let ids = port.accept_ids();
    let disc = u16::try_from(ids.discovery).unwrap_or(0x7FF);
    let fb = regs.fb(BANK_DISCOVERY);
    if !regs.fa1r().read().fact(BANK_DISCOVERY) {
        fb.fr1()
            .write_value(embassy_stm32::pac::can::regs::Fr1(list_entry(disc)));
        fb.fr2()
            .write_value(embassy_stm32::pac::can::regs::Fr2(list_entry(disc)));
        regs.fa1r().modify(|w| w.set_fact(BANK_DISCOVERY, true));
    }
    regs.fa1r().modify(|w| w.set_fact(BANK_NODE, false));
    if let Some(id) = ids.node.and_then(|id| u16::try_from(id).ok()) {
        let fb = regs.fb(BANK_NODE);
        fb.fr1()
            .write_value(embassy_stm32::pac::can::regs::Fr1(list_entry(id)));
        fb.fr2()
            .write_value(embassy_stm32::pac::can::regs::Fr2(list_entry(id)));
        regs.fa1r().modify(|w| w.set_fact(BANK_NODE, true));
    }
}

/// Abort every mailbox (TSR.ABRQ; one write, no read-modify-write of the
/// flags: writing 0 to the others changes nothing).
fn cancel() {
    board::CAN_REGS.tsr().write(|w| {
        for i in 0..3 {
            w.set_abrq(i, true);
        }
    });
}

/// Wait until mailbox `idx` is empty (TSR.TME), or abort it after
/// [`TX_TIMEOUT_US`]. With automatic retransmission a mailbox empties only
/// when its frame was sent (TXOK) or aborted, so TXOK says which.
async fn wait_sent(idx: usize) -> Sent {
    let regs = board::CAN_REGS;
    let start = Instant::now();
    let timeout = Duration::from_micros(u64::from(TX_TIMEOUT_US));
    // Every frame time while error active; while error passive (a lone
    // node, a dead bus) the step doubles up to 1 ms.
    let frame = Duration::from_micros(u64::from(FRAME_BITS * 1_000_000 / board::CAN_BITRATE));
    let mut step = frame;
    loop {
        let tsr = regs.tsr().read();
        if tsr.tme(idx) {
            return if tsr.txok(idx) {
                Sent::Ok
            } else {
                // Aborted by a cancellation (node id forgotten meanwhile).
                Sent::TimedOut
            };
        }
        if start.elapsed() >= timeout {
            break;
        }
        let _ = select(Timer::after(step), KICK.wait()).await;
        let esr = regs.esr().read();
        step = if esr.epvf() {
            (step * 2).min(Duration::from_millis(1))
        } else {
            frame
        };
    }
    // The abort finishes at the end of a transmission in progress or at
    // once (RM0008 section 24.7.1 "Transmission handling", pp. 660-661). Bounded,
    // as on the FDCAN: a mailbox that never empties is reported as failed.
    regs.tsr().write(|w| w.set_abrq(idx, true));
    let mut waited: u32 = 0;
    while !regs.tsr().read().tme(idx) {
        if waited >= CANCEL_WAIT_MS * 5 {
            warn!(
                "CAN: aborted frame still pending after {} ms: link treated as failed",
                CANCEL_WAIT_MS
            );
            return Sent::TimedOut;
        }
        Timer::after_micros(200).await;
        waited = waited.saturating_add(1);
        if waited.is_multiple_of(50) {
            regs.tsr().write(|w| w.set_abrq(idx, true));
        }
    }
    // The last attempt may have succeeded after all.
    if regs.tsr().read().txok(idx) {
        Sent::Ok
    } else {
        Sent::TimedOut
    }
}
