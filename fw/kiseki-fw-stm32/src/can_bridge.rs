// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The USB-to-CAN bridge (`docs/can-bridge-proposal.md`, slice 2; build
//! option `KISEKI_CAN_BRIDGE`, `cfg(can_bridge)`, STM32H7: the H723 and
//! the H750): the board's CAN link (FDCAN1) as a gs_usb interface (interface 0, bulk IN
//! 0x81 / OUT 0x02) beside the CDC-ACM link, so Linux's `gs_usb` driver
//! sees a CAN adapter. The protocol state is `kiseki_fw_support::gs_usb`
//! (slice 1); the message RAM layout, element formats and INIT/CCE
//! sequences are `kiseki_fw_support::fdcan_bridge` (host-tested); this
//! module is the register-level driver and the tasks.
//!
//! The H750 (RM0433 Rev 9) has the same FDCAN, CCU and message RAM at the
//! same addresses as the H723 (RM0468 Rev 3), checked fact by fact in
//! `docs/can-bridge-proposal.md` ("As built: the H750 bridge"): FDCAN1 at
//! 0x4000_A000, the CCU at 0x4000_A800, the message RAM (2560 words, shared
//! with FDCAN2, which no image uses) at 0x4000_AC00 (RM0433 p. 135); the
//! same register layout; TIM3 as the external timestamp counter and as
//! embassy's time driver on both parts.
//!
//! Execution contexts (slice 1's calling rules):
//!
//! * **FDCAN1_IT0** (HAL level, below the motion tick, like every NVIC
//!   line: `chip::set_interrupt_priorities`): moves Rx FIFO 0 elements
//!   and Tx events into two SPSC rings (`kiseki_fw_support::spsc`), counts
//!   losses in atomics, clears INIT after bus off while the channel is
//!   started, and wakes the tasks. It owns the producers through an
//!   [`IrqCell`] (no lock); its only critical sections are the three
//!   `AtomicWaker::wake`s (embassy-sync's `CriticalSectionRawMutex`, a
//!   PRIMASK section around a waker clone or wake: a few dozen cycles,
//!   during which the motion tick waits). It never touches [`GsUsb`].
//! * **Thread mode** (the USB task's join, `usb_link::run`): the EP0
//!   handler ([`Ep0`]), [`gs_out`], [`gs_in`] and [`status`] share one
//!   [`Bridge`] in a `RefCell` that lives in the task's frame; no borrow
//!   is held across an await, so there is no lock and no critical section.
//!
//! Worst-case interrupt work (UNMEASURED; hwtests 318 (H723) and 344
//! (H750) read the tick-lateness log under a saturated bus): per received frame one status
//! read, one time read (embassy's TIM3 driver: an atomic and the counter),
//! four message RAM reads, the element decode and timestamp
//! extension (about 40 instructions), the ring push (about 20), a barrier
//! and the acknowledge write; per Tx event one status read, one RAM read,
//! the push and the acknowledge. At most 32 frames and 16 events per
//! entry (the FIFO depths, each loop bounded by them), so a bound of
//! roughly 48 x 100 instructions plus 48 x 7 peripheral accesses on APB1
//! (100 MHz) per entry. At an estimated 50 to 60 core cycles per APB1
//! access that is about 1.5 us per element and about 70 us for a full
//! 48-element entry, reachable only as a burst after a hold; preempted by
//! the motion tick at any point except inside the waker sections.
//! At 1 Mbit/s a classic frame takes at least 47 us, so in steady state an
//! entry handles one or two elements.

use crate::chip;
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::{error, info, warn};
use embassy_futures::select::{Either, select};
use embassy_stm32::Peri;
use embassy_stm32::gpio::{AfType, Flex, OutputType, Pull, Speed};
use embassy_stm32::interrupt;
use embassy_stm32::pac;
use embassy_stm32::peripherals::FDCAN1;
use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use embassy_usb::driver::{Driver, Endpoint, EndpointAddress, EndpointIn, EndpointOut};
use kiseki_fw_support::fdcan_bridge::{self as fb, layout};
use kiseki_fw_support::gs_usb::{
    self, CanFrame, Command, Control, GsUsb, HostOut, InReply, Limits, OutReply,
};
use kiseki_fw_support::irq_cell::IrqCell;
use kiseki_fw_support::spsc::{Consumer, Producer, Ring};

/// The gs_usb interface's endpoints: fixed numbers, so kernels from
/// before the endpoint lookup bind (`docs/gs-usb-interface.md`, "Binding").
pub const EP_IN: u8 = 0x81;
/// See [`EP_IN`].
pub const EP_OUT: u8 = 0x02;
/// Full-speed bulk packet size.
const PACKET: u16 = 64;

/// Received frames waiting for the IN endpoint: 17 ms of 8-byte frames at
/// 1 Mbit/s (proposal "Buffers and loss").
const RX_RING: usize = 128;
/// Tx events waiting for the echo: at least the Tx event FIFO's depth, so
/// none is lost (slice 1's rule: no call for a lost event).
const EVENT_RING: usize = 16;
const _: () = assert!(EVENT_RING >= layout::TX_EVENTS && EVENT_RING >= gs_usb::ECHO_SLOTS);

/// DEVICE_CONFIG versions. `sw_version` 1: the kernel uses IDENTIFY only
/// above 1 (`docs/gs-usb-interface.md`); the bridge offers neither.
const SW_VERSION: u32 = 1;
const HW_VERSION: u32 = 1;

/// A received frame with its extended timestamp (microseconds, the
/// embassy time base: TIM3).
#[derive(Clone, Copy)]
struct RxItem {
    frame: CanFrame,
    ts: u32,
}

/// A Tx event: the message marker and the extended timestamp.
#[derive(Clone, Copy)]
struct TxEvent {
    marker: u8,
    ts: u32,
}

static RX: static_cell::StaticCell<Ring<RxItem, RX_RING>> = static_cell::StaticCell::new();
static EVENTS: static_cell::StaticCell<Ring<TxEvent, EVENT_RING>> = static_cell::StaticCell::new();

/// The interrupt's side: the producers.
struct IsrSide {
    rx: Producer<'static, RxItem, RX_RING>,
    events: Producer<'static, TxEvent, EVENT_RING>,
}

/// Owned by FDCAN1_IT0 once installed (thread mode never calls `with`).
static ISR: IrqCell<IsrSide> = IrqCell::new();
/// MODE start done and no reset since: the interrupt may end a bus off.
static STARTED: AtomicBool = AtomicBool::new(false);
/// Received frames lost (ring full, one per Rx FIFO 0 message-lost flag).
static RX_LOST: AtomicU32 = AtomicU32::new(0);
/// Tx events lost (Tx event FIFO overflow or ring full): must stay 0.
static EVENTS_LOST: AtomicU32 = AtomicU32::new(0);
/// Bus-off recoveries started (interrupt and status poll).
static RECOVERIES: AtomicU32 = AtomicU32::new(0);
/// Woken when there is something for the IN endpoint.
static IN_WAKER: AtomicWaker = AtomicWaker::new();
/// Woken when the Tx FIFO may have room again (a Tx event, a reset).
static OUT_WAKER: AtomicWaker = AtomicWaker::new();
/// Woken on a MODE reset (the IN task drops a frame of the old session).
static SESSION_WAKER: AtomicWaker = AtomicWaker::new();
/// Set with [`STATE_WAKER`] on an error interrupt: the status task polls
/// at once instead of at its next 10 ms.
static STATE_POKE: AtomicBool = AtomicBool::new(false);
/// Woken on an error interrupt.
static STATE_WAKER: AtomicWaker = AtomicWaker::new();

const CAN: pac::can::Fdcan = pac::FDCAN1;

/// A word of the message RAM (`stm32-metapac` `FDCANRAM`, 2560 words): no
/// `unsafe` needed; the bound check makes the accessor's own assert dead.
fn ram_read(n: usize) -> u32 {
    if n < layout::RAM_WORDS {
        pac::FDCANRAM.ram(n).read()
    } else {
        0
    }
}

fn ram_write(n: usize, v: u32) {
    if n < layout::RAM_WORDS {
        pac::FDCANRAM.ram(n).write_value(v);
    }
}

/// FDCAN1_CCCR for the INIT/CCE sequences.
struct Cccr;

impl fb::Cccr for Cccr {
    fn read(&mut self) -> u32 {
        CAN.cccr().read().0
    }
    fn write(&mut self, v: u32) {
        CAN.cccr().write_value(pac::can::regs::Cccr(v));
    }
}

/// FDCAN_CCU_CCFG (RM0468 Rev 3, 61.7.2, p. 2628; RM0433 Rev 9, 56.7.2,
/// p. 2581): the clock calibration unit at 0x4000_A800 (memory maps:
/// RM0468 p. 137, RM0433 p. 135), register offset 0x004.
/// `stm32-metapac` 21 has no block for the CCU, so the register is built
/// from its address.
const CCU_CCFG_ADDR: usize = 0x4000_A804;

fn ccu_ccfg() -> pac::common::Reg<u32, pac::common::RW> {
    // SAFETY: CCU_CCFG_ADDR is FDCAN_CCU_CCFG, a 32-bit read/write
    // peripheral register of the STM32H723 (RM0468 Rev 3: CAN CCU at
    // 0x4000_A800..0x4000_ABFF, p. 137; CCFG at offset 0x004, p. 2628) and
    // of the STM32H750 (RM0433 Rev 9: the same range, p. 135; CCFG at
    // offset 0x0004, p. 2581), always mapped and word-aligned. `Reg` only performs volatile word
    // reads and writes of it; it is not memory any Rust object lives in, so
    // no reference aliases it. Written only from `Bridge::new` in thread
    // mode with FDCAN1 in INIT+CCE (the RM's condition for the write);
    // nothing else in the firmware touches the CCU.
    #[allow(unsafe_code)]
    unsafe {
        pac::common::Reg::from_ptr(CCU_CCFG_ADDR as *mut u32)
    }
}

/// Microseconds of the embassy time base (TIM3, 1 MHz), whose low 16 bits
/// are TIM3's counter, the FDCAN timestamp source (`TSCC.TSS` = 10).
fn now_us() -> u32 {
    embassy_time::Instant::now().as_ticks() as u32
}

/// The bridge's thread-mode state: the gs_usb channel and the consumers.
pub struct Bridge {
    gs: GsUsb,
    rx: Consumer<'static, RxItem, RX_RING>,
    events: Consumer<'static, TxEvent, EVENT_RING>,
    /// [`RX_LOST`] when last reported to `gs`.
    lost_seen: u32,
    /// The controller came up at boot (INIT+CCE, layout written).
    hw: bool,
    /// The bus status last handed to `gs`.
    last_state: gs_usb::BusState,
    _periph: Peri<'static, FDCAN1>,
    _pins: [Flex<'static>; 2],
}

impl Bridge {
    /// Bring up FDCAN1 off the bus (INIT+CCE): clock and reset, the clock
    /// calibration unit bypassed, the message RAM layout, the interrupt;
    /// then the pins. `lockout`: the crystal, the FDCAN kernel clock, is
    /// not usable (boot check): nothing that needs the kernel clock is
    /// done and every MODE start is refused. After `set_interrupt_priorities`.
    pub fn new(
        periph: Peri<'static, FDCAN1>,
        rx: Peri<'static, impl embassy_stm32::can::RxPin<FDCAN1>>,
        tx: Peri<'static, impl embassy_stm32::can::TxPin<FDCAN1>>,
        lockout: bool,
        priorities_set: bool,
    ) -> Self {
        let (rx_p, rx_c) = RX.init(Ring::new()).split();
        let (ev_p, ev_c) = EVENTS.init(Ring::new()).split();
        let _ = ISR.install(IsrSide {
            rx: rx_p,
            events: ev_p,
        });
        let mut gs = GsUsb::new(gs_usb::Config {
            interface: 0,
            sw_version: SW_VERSION,
            hw_version: HW_VERSION,
            limits: Limits::fdcan(crate::board::BRIDGE_CLOCK_HZ),
            hw_timestamp: true,
            get_state: true,
        });
        gs.set_lockout(lockout);
        // The peripheral clock and reset (FDCAN1..3 share them); after the
        // reset FDCAN1_CCCR has INIT set: off the bus, TX recessive.
        embassy_stm32::rcc::enable_and_reset::<FDCAN1>();
        let hw = !lockout && priorities_set && configure();
        if lockout {
            error!(
                "CAN bridge: the crystal (FDCAN clock) failed its boot check: MODE start refused"
            );
        } else if !priorities_set {
            error!(
                "CAN bridge: interrupt priorities not set and checked: FDCAN1_IT0 stays masked, MODE start refused"
            );
        } else if !hw {
            error!("CAN bridge: FDCAN1 did not enter configuration (INIT/CCE): MODE start refused");
        }
        let af_rx = rx.af_num();
        let af_tx = tx.af_num();
        let mut rx_pin = Flex::new(rx);
        rx_pin.set_as_af_unchecked(af_rx, AfType::input(Pull::None));
        let mut tx_pin = Flex::new(tx);
        tx_pin.set_as_af_unchecked(af_tx, AfType::output(OutputType::PushPull, Speed::Medium));
        if hw {
            // SAFETY: unmasking an NVIC line is `unsafe` in cortex-m 0.7
            // because it can break a critical section that relies on the
            // line being masked; none does: every lock in this firmware is
            // a PRIMASK section, which masks this line too. The handler's
            // state is installed above (`ISR`), and `hw` implies
            // `priorities_set`: the caller set every line's priority
            // (`chip::set_interrupt_priorities`, the HAL level below the
            // motion tick) and read them back as right before this runs.
            #[allow(unsafe_code)]
            unsafe {
                cortex_m::peripheral::NVIC::unmask(interrupt::FDCAN1_IT0)
            };
        }
        info!(
            "CAN bridge on {} ({}, RX {} TX {}, AF {}/{}): FDCAN clock {} Hz, controller {}",
            crate::board::BRIDGE_PERIPH,
            crate::board::BRIDGE_LINK,
            crate::board::BRIDGE_PINS.0,
            crate::board::BRIDGE_PINS.1,
            af_rx,
            af_tx,
            crate::board::BRIDGE_CLOCK_HZ,
            if hw {
                "off the bus until MODE start"
            } else {
                "unavailable"
            }
        );
        Self {
            gs,
            rx: rx_c,
            events: ev_c,
            lost_seen: 0,
            hw,
            last_state: gs_usb::BusState::Active,
            _periph: periph,
            _pins: [rx_pin, tx_pin],
        }
    }

    /// MODE start: NBTP from the kernel's timing (the controller is in
    /// INIT+CCE), then off INIT. `false` (caller: `start_failed`, STALL) if
    /// INIT does not clear; the controller is then put back to INIT+CCE.
    fn start(&mut self, nbtp: u32) -> bool {
        if !self.hw {
            return false;
        }
        CAN.nbtp().write_value(pac::can::regs::Nbtp(nbtp));
        if fb::leave_init(&mut Cccr, fb::SPIN_LIMIT) {
            STARTED.store(true, Ordering::Release);
            OUT_WAKER.wake();
            true
        } else {
            let _ = fb::enter_config(&mut Cccr, fb::SPIN_LIMIT);
            false
        }
    }

    /// MODE reset (and USB reset): the controller to INIT then CCE (every
    /// pending Tx request, the Tx FIFO and Tx event FIFO and the Rx FIFO
    /// status reset: RM0468 Rev 3 p. 2508, RM0433 Rev 9 p. 2462), both rings emptied, the
    /// gs_usb IN endpoint's armed transfer aborted, the tasks woken. `gs`
    /// has already been reset (`Command::Reset`). The interrupt may run
    /// between these steps; once CCE is set it finds nothing new, and it
    /// never preempts the discards half-way (it runs to completion).
    fn reset_hw(&mut self) {
        STARTED.store(false, Ordering::Release);
        if self.hw && !fb::enter_config(&mut Cccr, fb::SPIN_LIMIT) {
            error!("CAN bridge: FDCAN1 did not return to INIT+CCE at MODE reset");
        }
        self.rx.discard();
        self.events.discard();
        self.lost_seen = RX_LOST.load(Ordering::Acquire);
        self.last_state = gs_usb::BusState::Active;
        let ep = usize::from(EP_IN & 0x0f);
        let a = chip::usb_in_abort(ep);
        if a.armed != 0 {
            info!(
                "CAN bridge: MODE reset aborted the transfer armed on IN endpoint {} (still enabled: {=u32:#x}, flush late: {=u32:#x})",
                ep, a.stuck, a.flush_late
            );
        }
        SESSION_WAKER.wake();
        IN_WAKER.wake();
        OUT_WAKER.wake();
    }

    /// A MODE reset the host did not send: a USB bus reset or
    /// deconfiguration (the kernel unbinds gs_usb; the next bind starts
    /// afresh), a suspend (cable pulled: without VBUS sensing the bus just
    /// goes idle; host suspended or powered off) or power removed. As
    /// interface down (decision 4's session table): the controller off the
    /// bus, rings and pending echoes dropped. Resume restarts nothing: the
    /// host sends MODE start when it brings the interface up again.
    fn force_reset(&mut self, why: &str) {
        if self.gs.is_started() {
            info!("CAN bridge: stopped ({})", why);
        }
        let ctl = Control {
            request: gs_usb::request::MODE,
            value: 0,
            index: 0,
            length: 8,
        };
        if let OutReply::Accepted(Command::Reset) = self.gs.control_out(ctl, &[0; 8]) {
            self.reset_hw();
        }
    }

    /// Tx events to echoes, lost received frames to the overflow flag.
    fn pump(&mut self) {
        while let Some(e) = self.events.pop() {
            let _ = self.gs.tx_done(e.marker, e.ts);
        }
        let lost = RX_LOST.load(Ordering::Acquire);
        if lost != self.lost_seen {
            self.lost_seen = lost;
            self.gs.rx_overflow();
        }
    }
}

/// The controller's configuration, written once in INIT+CCE (RM0468 Rev 3,
/// 61.5; RM0433 Rev 9, 56.5): CCU bypass, message RAM layout, global filter, timestamps,
/// classic CAN with automatic retransmission, the interrupt on line 0.
/// `false` if INIT+CCE was not reached.
fn configure() -> bool {
    if !fb::enter_config(&mut Cccr, fb::SPIN_LIMIT) {
        return false;
    }
    // CCU bypass (CCFG writable with FDCAN1 in INIT+CCE, RM0468 p. 2529,
    // RM0433 p. 2582): the kernel clock straight to the time-quanta clock.
    // CCFG resets to 0x0000_0004 on both parts (BCC = 0, RM0468 p. 2628,
    // RM0433 p. 2581), so the bypass is written, not assumed.
    let c = ccu_ccfg();
    let ccfg = fb::ccfg_bypass(c.read());
    c.write_value(ccfg);
    if c.read() & (1 << 6) == 0 {
        warn!(
            "CAN bridge: CCU_CCFG.BCC reads 0 after the bypass write ({=u32:#010x})",
            c.read()
        );
    }
    for n in 0..layout::END {
        ram_write(n, 0);
    }
    CAN.cccr().modify(|w| {
        // Classic CAN, automatic retransmission, normal mode.
        w.set_fdoe(false);
        w.set_bse(false);
        w.set_dar(false);
        w.set_mon(false);
        w.set_test(false);
        w.set_asm(false);
    });
    CAN.sidfc().write(|w| {
        w.set_flssa(layout::STD_FILTER_SA as u16);
        w.set_lss(0);
    });
    CAN.xidfc().write(|w| {
        w.set_flesa(layout::EXT_FILTER_SA as u16);
        w.set_lse(0);
    });
    // Non-matching standard and extended frames into Rx FIFO 0 (ANFS =
    // ANFE = 0), remote frames filtered like data frames.
    CAN.gfc().write(|w| {
        w.set_anfs(0);
        w.set_anfe(0);
        w.set_rrfs(false);
        w.set_rrfe(false);
    });
    CAN.rxfc(0).write(|w| {
        w.set_fsa(layout::RX0_SA as u16);
        w.set_fs(layout::RX0 as u8);
        w.set_fwm(0);
        // Blocking mode: a full FIFO loses the new frame (IR.RF0L).
        w.set_fom(false);
    });
    CAN.rxfc(1).write(|w| {
        w.set_fsa(layout::RX1_SA as u16);
        w.set_fs(layout::RX1 as u8);
        w.set_fwm(0);
        w.set_fom(false);
    });
    // 8-byte data fields everywhere.
    CAN.rxesc().write_value(pac::can::regs::Rxesc(0));
    CAN.txesc().write_value(pac::can::regs::Txesc(0));
    CAN.txbc().write(|w| {
        w.set_tbsa(layout::TX_SA as u16);
        w.set_ndtb(layout::TX_DEDICATED as u8);
        w.set_tfqs(layout::TX_FIFO as u8);
        w.set_tfqm(pac::can::vals::Tfqm::FIFO);
    });
    CAN.txefc().write(|w| {
        w.set_efsa(layout::TX_EVENT_SA as u16);
        w.set_efs(layout::TX_EVENTS as u8);
        w.set_efwm(0);
    });
    // Timestamps from TIM3's counter (TSS = 10: RM0468 61.5.8 p. 2572,
    // RM0433 p. 2527).
    CAN.tscc().write(|w| {
        w.set_tss(0b10);
        w.set_tcp(0);
    });
    CAN.ie().write(|w| {
        w.set_rfne(0, true);
        w.set_rfle(0, true);
        w.set_tefne(true);
        w.set_tefle(true);
        w.set_epe(true);
        w.set_ewe(true);
        w.set_boe(true);
    });
    // Every interrupt on line 0 (FDCAN1_IT0).
    CAN.ils().write_value(pac::can::regs::Ils(0));
    CAN.ile().write(|w| {
        w.set_eint0(true);
        w.set_eint1(false);
    });
    CAN.ir().write_value(pac::can::regs::Ir(0xffff_ffff));
    true
}

/// FDCAN1 interrupt line 0: drain Rx FIFO 0 and the Tx event FIFO into
/// the rings, count losses, end a bus off while started, wake the tasks.
#[interrupt]
fn FDCAN1_IT0() {
    let ir = CAN.ir().read();
    // Clear what is handled below (write 1 to clear) before draining, so a
    // frame arriving meanwhile raises the line again.
    CAN.ir().write_value(ir);
    let mut events = false;
    let _ = ISR.with(|s| {
        for _ in 0..layout::RX0 {
            let st = CAN.rxfs(0).read();
            if st.ffl() == 0 {
                break;
            }
            // After the status read: every element it counts was stored
            // (and stamped) before this time, so its age is positive.
            let now = now_us();
            let gi = usize::from(st.fgi());
            if gi < layout::RX0 {
                let base = layout::RX0_SA + gi * layout::ELEMENT_WORDS;
                let w = [
                    ram_read(base),
                    ram_read(base + 1),
                    ram_read(base + 2),
                    ram_read(base + 3),
                ];
                let (frame, ts16) = fb::rx_element(w);
                let item = RxItem {
                    frame,
                    ts: fb::extend_timestamp(now, ts16),
                };
                if s.rx.push(item).is_err() {
                    RX_LOST.store(
                        RX_LOST.load(Ordering::Relaxed).wrapping_add(1),
                        Ordering::Release,
                    );
                }
            }
            // The element is read before the controller may reuse it.
            cortex_m::asm::dmb();
            CAN.rxfa(0).write(|w| w.set_fai(gi as u8));
        }
        for _ in 0..layout::TX_EVENTS {
            let st = CAN.txefs().read();
            if st.effl() == 0 {
                break;
            }
            let now = now_us();
            let gi = usize::from(st.efgi());
            if gi < layout::TX_EVENTS {
                let w1 = ram_read(layout::TX_EVENT_SA + gi * layout::EVENT_WORDS + 1);
                let (marker, ts16) = fb::tx_event(w1);
                let e = TxEvent {
                    marker,
                    ts: fb::extend_timestamp(now, ts16),
                };
                if s.events.push(e).is_err() {
                    EVENTS_LOST.store(
                        EVENTS_LOST.load(Ordering::Relaxed).wrapping_add(1),
                        Ordering::Release,
                    );
                }
                events = true;
            }
            cortex_m::asm::dmb();
            CAN.txefa().write(|w| w.set_efai(gi as u8));
        }
    });
    if ir.rfl(0) {
        RX_LOST.store(
            RX_LOST.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Release,
        );
    }
    if ir.tefl() {
        EVENTS_LOST.store(
            EVENTS_LOST.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Release,
        );
    }
    if ir.bo() && STARTED.load(Ordering::Acquire) && CAN.psr().read().bo() {
        // Bus off set INIT; clearing it (never CCE) starts the recovery
        // (128 x 11 recessive bits) and keeps the pending Tx FIFO, which
        // is sent and echoed afterwards. No wait here: the read-back is
        // the status task's.
        CAN.cccr().modify(|w| w.set_init(false));
        RECOVERIES.store(
            RECOVERIES.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Release,
        );
    }
    IN_WAKER.wake();
    if events {
        OUT_WAKER.wake();
    }
    if ir.ep() || ir.ew() || ir.bo() {
        STATE_POKE.store(true, Ordering::Release);
        STATE_WAKER.wake();
    }
}

/// The free Tx FIFO element at the put index (`fb::fifo_free_put_index`:
/// not full, not a dedicated buffer, its add request not pending).
fn free_put_index() -> Option<usize> {
    fb::fifo_free_put_index(CAN.txfqs().read().0, CAN.txbrp().read().0)
}

/// Room in the Tx FIFO for a forwarded frame, or the channel is stopped
/// (packets are then read and discarded). No room (full, or a put index
/// not yet past the frame just added) is back-pressure: the next host
/// frame is not read, so no echo is owed for it.
fn tx_room(b: &Bridge) -> bool {
    !b.gs.is_started() || free_put_index().is_some()
}

/// Put `frame` into the Tx FIFO with `marker`; `false` when the put index
/// is not a free FIFO element (full, a reserved dedicated buffer, or its
/// add request still pending).
fn transmit(frame: &CanFrame, marker: u8) -> bool {
    let Some(idx) = free_put_index() else {
        return false;
    };
    let base = layout::TX_SA + idx * layout::ELEMENT_WORDS;
    for (k, w) in fb::tx_element(frame, marker).into_iter().enumerate() {
        ram_write(base + k, w);
    }
    // The element is in the message RAM before the add request.
    cortex_m::asm::dsb();
    CAN.txbar().write_value(pac::can::regs::Txbar(1 << idx));
    true
}

/// The EP0 side: vendor requests to an interface go to `GsUsb`; MODE
/// start and reset drive the controller; a USB reset, deconfiguration,
/// suspend or power removal is a MODE reset (`Bridge::force_reset`).
pub struct Ep0<'a>(pub &'a RefCell<Bridge>);

fn control(req: &Request) -> Option<Control> {
    (req.request_type == RequestType::Vendor && req.recipient == Recipient::Interface).then_some(
        Control {
            request: req.request,
            value: req.value,
            index: req.index,
            length: req.length,
        },
    )
}

impl embassy_usb::Handler for Ep0<'_> {
    // Every callback runs in the USB task's poll of `usb.run()`, where no
    // other bridge task holds the `RefCell` (no borrow across an await).
    fn reset(&mut self) {
        if let Ok(mut b) = self.0.try_borrow_mut() {
            b.force_reset("USB reset");
        }
    }

    fn configured(&mut self, configured: bool) {
        if !configured && let Ok(mut b) = self.0.try_borrow_mut() {
            b.force_reset("USB deconfigured");
        }
    }

    fn suspended(&mut self, suspended: bool) {
        if suspended && let Ok(mut b) = self.0.try_borrow_mut() {
            b.force_reset("USB suspend");
        }
    }

    fn enabled(&mut self, enabled: bool) {
        if !enabled && let Ok(mut b) = self.0.try_borrow_mut() {
            b.force_reset("USB power removed");
        }
    }

    fn control_out(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        let ctl = control(&req)?;
        let Ok(mut b) = self.0.try_borrow_mut() else {
            return Some(OutResponse::Rejected);
        };
        match b.gs.control_out(ctl, data) {
            OutReply::NotMine => None,
            OutReply::Refused(r) => {
                warn!("CAN bridge: request {} refused: {}", ctl.request, r);
                Some(OutResponse::Rejected)
            }
            OutReply::Accepted(Command::None) => Some(OutResponse::Accepted),
            OutReply::Accepted(Command::Start(t)) => {
                if b.start(t.nbtp()) {
                    info!(
                        "CAN bridge: started (prescaler {}, tseg1 {}, tseg2 {}, sjw {}; {} B frames)",
                        t.prescaler,
                        t.seg1,
                        t.seg2,
                        t.sjw,
                        b.gs.frame_len()
                    );
                    Some(OutResponse::Accepted)
                } else {
                    b.gs.start_failed();
                    error!("CAN bridge: FDCAN1 did not leave INIT: MODE start refused");
                    Some(OutResponse::Rejected)
                }
            }
            OutReply::Accepted(Command::Reset) => {
                b.reset_hw();
                info!("CAN bridge: stopped (MODE reset)");
                Some(OutResponse::Accepted)
            }
        }
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        let ctl = control(&req)?;
        let Ok(mut b) = self.0.try_borrow_mut() else {
            return Some(InResponse::Rejected);
        };
        match b.gs.control_in(ctl, buf, now_us()) {
            InReply::NotMine => None,
            InReply::Refused(r) => {
                warn!("CAN bridge: request {} refused: {}", ctl.request, r);
                Some(InResponse::Rejected)
            }
            InReply::Data(n) => Some(InResponse::Accepted(buf.get(..n).unwrap_or(&[]))),
        }
    }
}

/// The gs_usb interface (interface 0, vendor class) with its fixed
/// endpoints. Called first on the builder, so it is interface 0 and takes
/// 0x81/0x02 before CDC-ACM allocates its own.
pub fn interface<'d, D: Driver<'d>>(
    builder: &mut embassy_usb::Builder<'d, D>,
) -> (D::EndpointIn, D::EndpointOut) {
    let mut func = builder.function(0xff, 0, 0);
    let mut iface = func.interface();
    let mut alt = iface.alt_setting(0xff, 0, 0, None);
    let ep_in = alt.endpoint_bulk_in(Some(EndpointAddress::from(EP_IN)), PACKET);
    let ep_out = alt.endpoint_bulk_out(Some(EndpointAddress::from(EP_OUT)), PACKET);
    (ep_in, ep_out)
}

/// The bridge's tasks: host frames to the bus, frames and echoes to the
/// host, the bus state.
pub async fn run<'d, D: Driver<'d>>(
    b: &RefCell<Bridge>,
    ep_in: D::EndpointIn,
    ep_out: D::EndpointOut,
) -> ! {
    embassy_futures::join::join3(gs_out::<D>(b, ep_out), gs_in::<D>(b, ep_in), status(b)).await;
    loop {
        core::future::pending::<()>().await;
    }
}

/// Bulk OUT: one host frame per transfer, read only while the Tx FIFO has
/// room (or the channel is stopped: then read and discarded), so a full
/// FIFO NAKs the endpoint and the kernel's ten slots fill (ENOBUFS).
async fn gs_out<'d, D: Driver<'d>>(b: &RefCell<Bridge>, mut ep: D::EndpointOut) -> ! {
    let mut buf = [0u8; PACKET as usize];
    loop {
        ep.wait_enabled().await;
        loop {
            core::future::poll_fn(|cx| {
                OUT_WAKER.register(cx.waker());
                match b.try_borrow() {
                    Ok(b) if tx_room(&b) => core::task::Poll::Ready(()),
                    _ => core::task::Poll::Pending,
                }
            })
            .await;
            let n = match ep.read(&mut buf).await {
                Ok(n) => n,
                Err(_) => break,
            };
            // The session in the same poll as the read (no await between):
            // a packet read before a MODE reset is never sent after the
            // next MODE start.
            let now = now_us();
            let Ok(mut br) = b.try_borrow_mut() else {
                continue;
            };
            let session = br.gs.session();
            match br.gs.host_frame(buf.get(..n).unwrap_or(&[]), now, session) {
                HostOut::Transmit { frame, marker } => {
                    if !transmit(&frame, marker) {
                        // Not expected (room was checked); echoed, not sent.
                        let _ = br.gs.tx_unsent(marker, now);
                        warn!("CAN bridge: no free Tx FIFO element: frame echoed unsent");
                        IN_WAKER.wake();
                    }
                }
                HostOut::Echoed => IN_WAKER.wake(),
                HostOut::Dropped(_) => {}
            }
        }
    }
}

/// Session `s` is over (a MODE reset since): the IN task drops the frame
/// it holds instead of arming it.
async fn session_over(b: &RefCell<Bridge>, s: u8) {
    core::future::poll_fn(|cx| {
        SESSION_WAKER.register(cx.waker());
        match b.try_borrow() {
            Ok(b) if b.gs.is_session(s) => core::task::Poll::Pending,
            Ok(_) => core::task::Poll::Ready(()),
            Err(_) => core::task::Poll::Pending,
        }
    })
    .await
}

/// Bulk IN: echoes, error frames, received frames, one per transfer
/// (`GsUsb::frame_len` bytes: 24 only when MODE start set HW_TIMESTAMP).
/// The write races the session: the session is polled first, so a frame
/// taken before a MODE reset is never armed after it (the transfer the
/// core already holds is aborted by the reset itself, `reset_hw`).
async fn gs_in<'d, D: Driver<'d>>(b: &RefCell<Bridge>, mut ep: D::EndpointIn) -> ! {
    let mut buf = [0u8; gs_usb::FRAME_LEN_TS];
    loop {
        ep.wait_enabled().await;
        loop {
            let (n, s) = core::future::poll_fn(|cx| {
                IN_WAKER.register(cx.waker());
                let Ok(mut br) = b.try_borrow_mut() else {
                    return core::task::Poll::Pending;
                };
                br.pump();
                let s = br.gs.session();
                let Bridge { gs, rx, .. } = &mut *br;
                match gs.next_in(&mut buf, now_us(), || rx.pop().map(|i| (i.frame, i.ts))) {
                    Some(n) => core::task::Poll::Ready((n, s)),
                    None => core::task::Poll::Pending,
                }
            })
            .await;
            match select(session_over(b, s), ep.write(buf.get(..n).unwrap_or(&[]))).await {
                Either::First(()) | Either::Second(Ok(())) => {}
                Either::Second(Err(_)) => break,
            }
        }
    }
}

/// The bus state every 10 ms and on the error interrupts (error frames,
/// GET_STATE), the bus-off recovery the interrupt may have missed, and
/// the counters in the log every 10 s when they moved.
async fn status(b: &RefCell<Bridge>) -> ! {
    let mut ticks: u32 = 0;
    let mut logged = (0u32, 0u32, 0u32, 0u32);
    loop {
        let _ = select(
            embassy_time::Timer::after_millis(10),
            core::future::poll_fn(|cx| {
                STATE_WAKER.register(cx.waker());
                if STATE_POKE.swap(false, Ordering::AcqRel) {
                    core::task::Poll::Ready(())
                } else {
                    core::task::Poll::Pending
                }
            }),
        )
        .await;
        // A put index that lagged the last add (`tx_room`) moves without an
        // interrupt; the OUT task re-checks at least every 10 ms (a Tx event
        // wakes it sooner when a frame went out).
        if STARTED.load(Ordering::Acquire) {
            OUT_WAKER.wake();
        }
        let psr = CAN.psr().read();
        let ecr = CAN.ecr().read();
        let st = fb::bus_status(psr.bo(), psr.ep(), psr.ew(), ecr.tec(), ecr.rec(), ecr.rp());
        if STARTED.load(Ordering::Acquire) && psr.bo() && CAN.cccr().read().init() {
            // Bus off with INIT still set: the interrupt saw it before the
            // channel counted as started. Same recovery: INIT only.
            CAN.cccr().modify(|w| w.set_init(false));
            RECOVERIES.store(
                RECOVERIES.load(Ordering::Relaxed).wrapping_add(1),
                Ordering::Release,
            );
        }
        if let Ok(mut br) = b.try_borrow_mut() {
            br.gs.bus_status(st);
            if st.state != br.last_state {
                br.last_state = st.state;
                if br.gs.is_started() {
                    info!(
                        "CAN bridge: bus {} (tx errors {}, rx errors {})",
                        st.state, st.tx_err, st.rx_err
                    );
                }
                IN_WAKER.wake();
            }
            ticks = ticks.wrapping_add(1);
            if ticks.is_multiple_of(1000) {
                let s = *br.gs.stats();
                let now = (
                    s.tx_queued,
                    s.rx,
                    RX_LOST.load(Ordering::Relaxed),
                    s.refused
                        .wrapping_add(s.dropped)
                        .wrapping_add(s.stale_events),
                );
                if now != logged {
                    logged = now;
                    info!(
                        "CAN bridge: tx queued {} sent {} refused {} unsent {} dropped {} stale events {}; rx {} lost {} (ring/FIFO) overflows {}; error frames {} (lost {}); tx events lost {}; bus-off recoveries {}",
                        s.tx_queued,
                        s.tx_sent,
                        s.refused,
                        s.unsent,
                        s.dropped,
                        s.stale_events,
                        s.rx,
                        RX_LOST.load(Ordering::Relaxed),
                        s.rx_overflows,
                        s.error_frames,
                        s.error_frames_lost,
                        EVENTS_LOST.load(Ordering::Relaxed),
                        RECOVERIES.load(Ordering::Relaxed)
                    );
                }
            }
        }
    }
}
