// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise step output by DMA playback on the STM32H7 (`step-output
//! "precise-dma"`; H723, H743 and H750).
//!
//! One ring of [`RING`] BSRR words per GPIO port that carries a STEP or
//! DIR pin of a driven motor (`board::DMA_RING_PORTS`, at most five). TIM5
//! paces: one period = one 1 us slot (PSC 0, ARR 199 at its 200 MHz
//! timer clock); its update request (ring 0) and compare requests CH1..CH4
//! (rings 1..4, CCRk = 20 k timer clocks, 100 ns apart, channels frozen,
//! no pin) make DMA1 stream `k` copy ring `k`'s next word to its port's
//! BSRR (DMAMUX1 channel `k`, request inputs 59 and 55..58: RM0433 Rev 9
//! Table 124 p. 697, RM0468 Rev 3 Table 118 p. 673; DMAMUX1 channels 0..7
//! feed DMA1 streams 0..7, RM0433 p. 696, RM0468 p. 672). Memory to
//! peripheral, 32-bit, memory increment, circular, direct mode, priority
//! very high. DMA1 reaches the AXI SRAM that holds the rings and the GPIO
//! ports (RM0433 Table 3 p. 104, RM0468 Table 2 p. 106); the D-cache is off.
//!
//! **The dead-man gate.** TIM5 runs in gated slave mode on ITR1 = TIM8's
//! TRGO (RM0433 Table 341 p. 1684, RM0468 Table 355 p. 1712; gated mode
//! p. 1669 / p. 1697): it counts only while TIM8's counter is enabled.
//! TIM8 is a one-pulse up-counter of [`GATE_US`] us (PSC to 1 MHz, OPM
//! clears CEN at its update, MMS = 001 puts CNT_EN on TRGO: RM0433 pp.
//! 1589, 1591; RM0468 pp. 1616, 1618). The last thing every motion tick
//! does is TIM8 CNT = 0 ([`DmaOut::retrigger`]): if no tick does so for
//! [`GATE_US`], TIM8 stops itself, TIM5 stops, no further DMA request is
//! made. Nothing in software needs to run for that. The retrigger never
//! sets CEN, so a closed gate stays closed until the board re-arms.
//!
//! **The motion tick's side** (SysTick, M; no interrupt of its own, no
//! priority change), in this order: [`DmaOut::begin`] (the gate and every
//! ring's position checked, then the renderer moved to the DMA's slot and
//! the played words cleared), fw-core evaluates and hands each sample over
//! ([`DmaOut::push`]: its `step_interval::Filler::entry`, then the device
//! tick read and the steps rendered into the rings,
//! `kiseki_fw_support::step_ring`), [`DmaOut::tick_end`] (steps that could
//! not be placed latch `StepRingOverflow`), and last [`DmaOut::retrigger`].
//! The renderer is the only writer of the DIR pins while playback is
//! armed: the burst path is not built in this image and the safe levels
//! touch STEP, never DIR.
//!
//! **DMA read-ahead.** In direct mode a memory-to-peripheral stream reads
//! its next word from memory as soon as it is enabled and after each
//! transfer, ahead of the request that writes it (RM0433 Rev 9 section
//! 15.3.11 "Direct mode", RM0468 Rev 3 section 15.3.11): a ring word is
//! read up to one slot before it reaches its pin. The device tick handed
//! to the renderer is therefore the one read plus one slot
//! ([`READ_AHEAD_TICKS`]): the earliest word a sample writes is then at
//! least three slots after the DMA's slot at the read, two after the
//! word the stream may already hold.
//!
//! **Stops.** A gate trip found by the next tick: with motion in flight
//! (fw-core streams, or steps placed and not played; user decision 2,
//! 2026-12-11, as confirmed) playback stops, the placed steps not played
//! are counted exactly (`Renderer::drop_all` scans each ring from its
//! stream's position) and the board latches `StepGateClosed`; idle, the
//! board re-arms silently. A ring out of step (a stream stopped by a
//! transfer error, its EN cleared, or more than `AHEAD` slots off the
//! pacer) stops playback and latches `StepStreamStopped` with the ring's
//! port. Lock-outs and `Shutdown` faults ([`DmaOut::discard`]) stop
//! playback and drop the unplayed steps. After a lock-out playback stays
//! stopped until reset: no tick arms it again (user decision
//! 2026-12-11); after a `Shutdown` fault that is not a lock-out the next
//! tick re-arms with zeroed rings. Every one of these
//! stops goes through [`halt`]: [`stop`] (the streams waited for, so NDTR
//! is final before the drop count is read, RM0433 Rev 9 p. 654), then
//! every STEP pin written inactive by CPU, at least one slot after the
//! stop (a stop between a step's set word and its reset word would leave
//! STEP active, and the first step after the re-arm would make no edge);
//! every arm does the same before its streams start. [`stop`] alone is
//! called by the safe-level paths (panic, hard fault, overrun guard trip,
//! refused tick, bootloader entry), whose safe levels lower STEP at once,
//! without the one-slot wait: a pulse they shorten does not matter, the
//! board is then faulted and must re-home.
//!
//! **Ring skew.** A stream that misses a pacing request plays one slot
//! late for good. The position check finds a ring more than two slots off;
//! a lag of up to `step_ring::SKEW` (3) slots can pass it, and the
//! renderer keeps a cross-ring motor's DIR hold and setup that much
//! longer, so such a lag never reorders DIR and STEP (the Sovol Zero's X:
//! DIR on ring D, STEP on ring E).
//!
//! **Debug halt:** DBG_TIM5 and DBG_TIM8 freeze both timers (set at
//! [`take`]), so a probe halt stops playback.
//!
//! **Motor groups** (`cfg(dma_groups)`, an image built with
//! `motor-groups`): a joined group's sample (the leader's, fw-core hands
//! no other) takes one entry and one render for every member
//! (`kiseki_fw_support::dma_group`, `Renderer::render_group`); the limit
//! of the grouping in force comes from [`GROUP_LIMITS`]. A join or split
//! (fw-core, every motor idle) changes two bytes and the group's words;
//! the rings play on unchanged.
//!
//! No `unsafe`: registers through `embassy_stm32::pac`, the rings are
//! `AtomicU32` statics whose addresses go to the streams as integers (as
//! `socket_bus.rs`'s buffers).

use crate::board;
use crate::hal::{TICK_HZ, TickTimer};
use core::sync::atomic::{AtomicBool, Ordering, fence};
use embassy_stm32::Peri;
use embassy_stm32::pac;
use embassy_stm32::peripherals::{DMA1_CH0, DMA1_CH1, DMA1_CH2, DMA1_CH3, DMA1_CH4, TIM5, TIM8};
use kiseki_fw_support::step_interval::{Chord, Filler};
use kiseki_fw_support::step_ring::{
    self, EMPTY_RING, GATE_TICKS, H7_SLOT_TICKS, H7_TICK_SLOTS, MotorPins, RING, Renderer, Ring,
};
use kiseki_proto::FaultCode;

const M: usize = board::MOTOR_COUNT;
const P: usize = board::DMA_RING_PORTS.len();

/// The gate time: [`GATE_TICKS`] motion ticks (user decision 3), in us.
pub const GATE_US: u32 = GATE_TICKS * crate::motion::MOTION_TICK_TICKS / (TICK_HZ / 1_000_000);
/// The gate time in device ticks.
const GATE_DEVICE_TICKS: u32 = GATE_TICKS * crate::motion::MOTION_TICK_TICKS;
/// One slot of DMA read-ahead added to the device tick handed to the
/// renderer (module doc "DMA read-ahead").
const READ_AHEAD_TICKS: u32 = H7_SLOT_TICKS;
/// Compare stagger between the rings' requests, timer clocks (100 ns at
/// 200 MHz: the port order within a slot is fixed by time).
const STAGGER: u32 = 20;
/// DMAMUX1 request inputs: TIM5_UP, then TIM5_CH1..CH4 (RM0433 Rev 9
/// Table 124 p. 697; RM0468 Rev 3 Table 118 p. 673).
const REQUESTS: [u8; 5] = [59, 55, 56, 57, 58];

const _: () = {
    assert!(P >= 1 && P <= step_ring::MAX_RINGS);
    assert!(M <= step_ring::MAX_MOTORS);
    // 8 MHz device tick, 1 us slot, 20 kHz motion tick (decisions 4, 5).
    assert!(TICK_HZ == 8_000_000);
    assert!(crate::motion::MOTION_TICK_TICKS == H7_TICK_SLOTS * H7_SLOT_TICKS);
    assert!(GATE_US == 200);
    // The advertised limit is the derived one; a bench image's
    // `steps-per-tick-limit` (K-697) may set any 1..=25 (the pulse rule).
    assert!(
        cfg!(feature = "bench-stream")
            || board::MAX_STEPS_PER_TICK
                == step_ring::h7_dma(MOVING_MOTORS, CROSS_PORT).steps_per_tick
    );
    assert!(
        board::MAX_STEPS_PER_TICK >= 1
            && board::MAX_STEPS_PER_TICK <= H7_TICK_SLOTS / step_ring::MIN_PERIOD
    );
    // Within one slot: every ring's request inside the slot.
    assert!(STAGGER * 4 < 200);
};

/// Motors that can step.
const MOVING_MOTORS: u32 = {
    let mut n = 0;
    let mut i = 0;
    while i < M {
        if board::MOTOR_AVAILABLE[i] {
            n += 1;
        }
        i += 1;
    }
    n
};

/// A driven motor has its DIR on another ring (GPIO port) than its STEP:
/// the renderer's DIR skew applies, and the reversal rule
/// (`step_ring::reversal_limit`) lowers the limit to its cross-port value.
const CROSS_PORT: bool = {
    let mut cross = false;
    let mut i = 0;
    while i < M {
        // `DMA_PINS` has every driven motor (`None`: unused), as the
        // build script's `tables::precise_dma_cross_port`.
        if let Some((sr, _, _, dr, _, _)) = board::DMA_PINS[i]
            && sr != dr
        {
            cross = true;
        }
        i += 1;
    }
    cross
};

/// The rings (AXI SRAM, `.bss`: zero at reset). Read by DMA1, written by
/// the motion tick only.
static RINGS: [Ring; P] = [const { EMPTY_RING }; P];

/// The timers' clocks gave exact 1 us slots and a 1 MHz gate ([`take`]).
static HW_OK: AtomicBool = AtomicBool::new(false);

/// Each ring's GPIO port.
const RING_GPIO: [pac::gpio::Gpio; P] = {
    let mut g = [pac::GPIOA; P];
    let mut i = 0;
    while i < P {
        g[i] = match crate::chip::gpio_block(board::DMA_RING_PORTS[i]) {
            Some(b) => b,
            None => panic!("precise-dma ring port not handled by this chip"),
        };
        i += 1;
    }
    g
};

/// Every motor's ring words (`board::DMA_PINS`, with the analyser mirror
/// bits in the same words as their STEP or DIR bit; an unused motor has
/// none and is never rendered).
const PINS: [MotorPins; M] = {
    let mut out = [MotorPins {
        step_ring: 0,
        step_on: 0,
        step_off: 0,
        dir_ring: 0,
        dir_fwd: 0,
        dir_rev: 0,
    }; M];
    let mut i = 0;
    while i < M {
        if let Some((sr, sn, sl, dr, dn, dl)) = board::DMA_PINS[i] {
            #[cfg_attr(not(step_mirror), allow(unused_mut))]
            let mut p = MotorPins::new(sr, sn, sl, dr, dn, dl);
            #[cfg(step_mirror)]
            {
                use kiseki_fw_support::step::with_mirror_bit;
                let (s, d) = (board::MIRROR_BITS[i], board::DIR_MIRROR_BITS[i]);
                p.step_on = with_mirror_bit(p.step_on, s);
                p.step_off = with_mirror_bit(p.step_off, s);
                p.dir_fwd = with_mirror_bit(p.dir_fwd, d);
                p.dir_rev = with_mirror_bit(p.dir_rev, d);
            }
            out[i] = p;
        }
        i += 1;
    }
    out
};

/// The driven motors (bit per motor).
#[cfg(dma_groups)]
const DRIVEN: u8 = {
    let mut d = 0u8;
    let mut i = 0;
    while i < M {
        if board::MOTOR_AVAILABLE[i] {
            d |= 1 << i;
        }
        i += 1;
    }
    d
};

/// The limit of every grouping (entry `j`: the groups of mask `j`
/// joined; `kiseki_fw_support::dma_group::dma_grouping_limits`, the
/// group's own terms ESTIMATES). Entry 0 is the advertised limit.
#[cfg(dma_groups)]
pub const GROUP_LIMITS: [u8; kiseki_fw_support::motor_group::GROUPINGS] =
    kiseki_fw_support::dma_group::dma_grouping_limits(
        &kiseki_fw_support::dma_group::step_rings(&PINS),
        DRIVEN,
        &board::MOTOR_GROUPS,
        CROSS_PORT,
    );

#[cfg(dma_groups)]
const _: () = {
    assert!(GROUP_LIMITS[0] as u32 == board::MAX_STEPS_PER_TICK);
    assert!(kiseki_fw_support::motor_group::groups_valid(
        M,
        DRIVEN,
        &board::MOTOR_GROUPS
    ));
    let mut j = 0;
    while j < GROUP_LIMITS.len() {
        assert!(GROUP_LIMITS[j] >= 1);
        j += 1;
    }
};

/// Per ring, the BSRR word that drives every STEP pin on its port
/// inactive (mirror bits included): written after every stop.
const STEP_OFF: [u32; P] = step_ring::step_off_words(&PINS);

/// Most reads of a stream's EN bit waiting for it to clear (RM0433 Rev 9
/// p. 654: the transfer in progress completes first; one word, well under
/// a microsecond, against roughly 10 us for this many reads).
const EN_WAIT_READS: u32 = 1000;

/// DMA1 streams 0..4, the rings' (all five taken whatever the ring count).
pub type Streams = (
    Peri<'static, DMA1_CH0>,
    Peri<'static, DMA1_CH1>,
    Peri<'static, DMA1_CH2>,
    Peri<'static, DMA1_CH3>,
    Peri<'static, DMA1_CH4>,
);

/// Boot, before the motion tick starts: take TIM5, TIM8 and DMA1 streams
/// 0..4 (their `Peri` tokens: nothing else can claim them), clocks on,
/// DMAMUX1 routed, both timers set up stopped, debug freeze on. Playback
/// is armed by the first motion tick ([`DmaOut::begin`]). `false` (logged)
/// when a timer clock gives no exact 1 us slot or 1 MHz gate: no playback,
/// every step handed over counts as not placed (`StepRingOverflow` at the
/// first move).
pub fn take(tim5: Peri<'static, TIM5>, tim8: Peri<'static, TIM8>, _dma: Streams) -> bool {
    // Clock on and peripheral reset; the timers are never dropped.
    let t5 = embassy_stm32::timer::low_level::Timer::new(tim5);
    let clk5 = t5.get_clock_frequency().0;
    core::mem::forget(t5);
    let t8 = embassy_stm32::timer::low_level::Timer::new(tim8);
    let clk8 = t8.get_clock_frequency().0;
    core::mem::forget(t8);
    pac::RCC.ahb1enr().modify(|w| w.set_dma1en(true));
    stop();
    let slot = clk5 / 1_000_000;
    let psc8 = clk8 / 1_000_000;
    if !clk5.is_multiple_of(1_000_000)
        || !clk8.is_multiple_of(1_000_000)
        || slot <= STAGGER * 4
        || slot > 65_536
        || psc8 == 0
        || psc8 > 65_536
        || clk5 / TICK_HZ == 0
    {
        defmt::error!(
            "precise-dma: timer clocks {=u32}/{=u32} Hz give no 1 us slot or 1 MHz gate: no step playback",
            clk5,
            clk8
        );
        return false;
    }
    for (k, req) in REQUESTS.iter().enumerate().take(P) {
        pac::DMA1.st(k).cr().write(|_| {});
        pac::DMAMUX1.ccr(k).write(|w| w.set_dmareq_id(*req));
    }
    // TIM5: the pacer, stopped; gated by ITR1 (TIM8's TRGO). Update DMA
    // requests on overflow only (URS = 1), never from the UG below.
    let t = pac::TIM5;
    t.cr1()
        .write(|w| w.set_urs(pac::timer::vals::Urs::COUNTER_ONLY));
    t.dier().write(|_| {});
    t.psc().write_value(0);
    t.arr().write_value(slot - 1);
    for k in 1..5 {
        t.ccr(k - 1).write_value(STAGGER * k as u32);
    }
    t.egr().write(|w| w.set_ug(true));
    t.sr().write(|_| {});
    t.smcr().write(|w| {
        w.set_ts(pac::timer::vals::Ts::ITR1);
        w.set_sms(pac::timer::vals::Sms::GATED_MODE);
    });
    // TIM8: the gate, a one-pulse up-counter at 1 MHz; TRGO = CNT_EN.
    let g = pac::TIM8;
    g.cr1().write(|w| {
        w.set_opm(true);
        w.set_urs(pac::timer::vals::Urs::COUNTER_ONLY);
    });
    g.dier().write(|_| {});
    g.psc().write_value((psc8 - 1) as u16);
    g.arr().write(|w| w.set_arr((GATE_US - 1) as u16));
    g.cr2().write(|w| w.set_mms(pac::timer::vals::Mms::ENABLE));
    g.egr().write(|w| w.set_ug(true));
    g.sr().write(|_| {});
    // A debug halt freezes both (DBGMCU_APB1LFZ1.DBG_TIM5, bit 3, and
    // DBGMCU_APB2FZ1.DBG_TIM8, bit 1: RM0433 Rev 9 pp. 3198-3199).
    pac::DBGMCU.apb1lfzr1().modify(|w| w.set_tim5(true));
    pac::DBGMCU.apb2fzr1().modify(|w| w.set_tim8(true));
    HW_OK.store(true, Ordering::Relaxed);
    defmt::info!(
        "precise-dma: {=usize} rings on ports {=[u8]} (A = 0), TIM5 {=u32} clocks per 1 us slot, TIM8 gate {=u32} us, DMA1 streams 0..{=usize}",
        P,
        board::DMA_RING_PORTS,
        slot,
        GATE_US,
        P
    );
    true
}

/// Playback off: the gate and the pacer stopped (no further DMA request),
/// every ring's stream disabled and waited for (EN reads 0: the transfer
/// in progress has completed, RM0433 Rev 9 p. 654; at most
/// [`EN_WAIT_READS`] reads per stream, so no hang on any hardware state).
/// Afterwards no DMA write reaches a pin and each stream's NDTR is final.
/// Safe in any context (the panic and fault handlers call it through
/// `hal::force_safe_levels`, whose STEP write then follows the last DMA
/// write). A pulse cut short is lowered by the caller: [`halt`] here, the
/// safe levels there.
#[inline(never)]
pub fn stop() {
    pac::TIM8.cr1().modify(|w| w.set_cen(false));
    pac::TIM5.cr1().modify(|w| w.set_cen(false));
    pac::TIM5.dier().write(|_| {});
    for k in 0..P {
        pac::DMA1.st(k).cr().modify(|w| w.set_en(false));
    }
    for k in 0..P {
        let s = pac::DMA1.st(k);
        for _ in 0..EN_WAIT_READS {
            if !s.cr().read().en() {
                break;
            }
        }
    }
    fence(Ordering::SeqCst);
}

/// [`stop`], then every STEP pin inactive by CPU write (each ring's
/// [`STEP_OFF`] word to its port's BSRR): a stop between a step's set
/// word and its reset word leaves STEP active, and the first step after
/// the re-arm would then make no rising edge. The write waits until one
/// slot has passed since the stop, so a pulse the stop cut short is still
/// at least one slot (1 us) long. Every stop path of the playback calls
/// this (lock-out, gate trip, desync, the idle re-arm through
/// [`arm_hw`]); the panic and fault paths call [`stop`] and the safe
/// levels.
fn halt() {
    stop();
    let t0 = TickTimer::now_raw();
    for _ in 0..EN_WAIT_READS {
        if TickTimer::now_raw().wrapping_sub(t0) >= H7_SLOT_TICKS {
            break;
        }
    }
    for (g, w) in RING_GPIO.iter().zip(STEP_OFF.iter()) {
        if *w != 0 {
            g.bsrr().write_value(pac::gpio::regs::Bsrr(*w));
        }
    }
}

/// The pacer or the gate is stopped.
fn stopped() -> bool {
    !pac::TIM8.cr1().read().cen() || !pac::TIM5.cr1().read().cen()
}

/// Ring `k`'s next word to be written (its stream's position).
fn next_word(k: usize) -> u32 {
    let n = u32::from(pac::DMA1.st(k).ndtr().read().ndt());
    (RING as u32).wrapping_sub(n) & (RING as u32 - 1)
}

fn clear_flags(st: usize) {
    pac::DMA1.ifcr(st / 4).write(|w| {
        w.set_tcif(st % 4, true);
        w.set_htif(st % 4, true);
        w.set_teif(st % 4, true);
        w.set_dmeif(st % 4, true);
        w.set_feif(st % 4, true);
    });
}

/// Start playback with zeroed rings: the streams programmed and enabled,
/// TIM5 enabled (gated: it waits), then, with interrupts masked, the gate
/// opened and the two counters read back to back. Returns `t_s`, the
/// device tick at which slot 0 began (within one device tick).
fn arm_hw() -> u32 {
    halt();
    for k in 0..P {
        let s = pac::DMA1.st(k);
        clear_flags(k);
        if let (Some(g), Some(r)) = (RING_GPIO.get(k), RINGS.get(k)) {
            s.par().write_value(g.bsrr().as_ptr() as u32);
            s.m0ar().write_value(r.as_ptr() as u32);
        }
        s.ndtr().write(|w| w.set_ndt(RING as u16));
        s.fcr().write(|_| {});
    }
    // The zeroed words (Normal memory) before the enables (Device memory,
    // another bus path): a DMB, as in `socket_bus.rs`.
    fence(Ordering::SeqCst);
    for k in 0..P {
        use pac::dma::vals::{Dir, Pl, Size};
        pac::DMA1.st(k).cr().write(|w| {
            w.set_dir(Dir::MEMORY_TO_PERIPHERAL);
            w.set_minc(true);
            w.set_circ(true);
            w.set_psize(Size::BITS32);
            w.set_msize(Size::BITS32);
            w.set_pl(Pl::VERY_HIGH);
            w.set_en(true);
        });
    }
    let t = pac::TIM5;
    let arr = t.arr().read();
    // The first clock after the gate opens overflows: slot 0's update
    // request, then the compares 100 ns apart.
    t.cnt().write_value(arr);
    t.sr().write(|_| {});
    t.dier().write(|w| {
        w.set_ude(true);
        for k in 1..P {
            w.set_ccde(k - 1, true);
        }
    });
    t.cr1().modify(|w| w.set_cen(true));
    pac::TIM8.cnt().write(|w| w.set_cnt(0));
    let clocks_per_tick = (arr.wrapping_add(1) / H7_SLOT_TICKS).max(1);
    let (tick, c5) = cortex_m::interrupt::free(|_| {
        pac::TIM8.cr1().modify(|w| w.set_cen(true));
        (TickTimer::now_raw(), t.cnt().read())
    });
    // The pacer counted `c5` clocks since slot 0 began (at most a few);
    // `t_s` never late (`arm_tick`).
    step_ring::arm_tick(tick, c5, arr, clocks_per_tick)
}

/// Playback statistics beside the renderer's (device-local, wrapping).
#[derive(Clone, Copy, Default)]
pub struct DmaStats {
    /// Gate trips with motion in flight (lock-outs).
    pub gate_trips: u32,
    /// Idle gate trips, re-armed silently.
    pub rearms: u32,
    /// Rings found out of step (lock-outs).
    pub desyncs: u32,
}

/// The motion tick's side of the playback (owned by `BoardHal`).
pub struct DmaOut {
    r: Option<Renderer<M, P, H7_SLOT_TICKS>>,
    filler: Option<Filler<M>>,
    /// Playback runs (armed by a tick, not stopped since).
    armed: bool,
    /// Device tick of the last retrigger.
    retrig: u32,
    /// Steps not placed outside the renderer (no entry, an entry's cut,
    /// no playback).
    lost_extra: u32,
    /// Steps not placed already reported.
    lost_seen: u32,
    /// Statistics.
    pub stats: DmaStats,
    /// The grouping (`cfg(dma_groups)`).
    #[cfg(dma_groups)]
    groups: kiseki_fw_support::dma_group::DmaGroups<M, P>,
    /// Fill cost per motion tick with samples (device ticks).
    #[cfg(feature = "bench-stream")]
    pub fill: kiseki_fw_support::tick_guard::CostStats,
    #[cfg(feature = "bench-stream")]
    fill_acc: u32,
}

impl DmaOut {
    /// Not armed (the first motion tick arms).
    pub fn new() -> Self {
        let r = Renderer::new(PINS, H7_TICK_SLOTS);
        if r.is_none() {
            defmt::error!("precise-dma: the pin map does not fit the rings: no step playback");
        }
        Self {
            r,
            filler: Filler::new(crate::motion::MOTION_TICK_TICKS),
            armed: false,
            retrig: 0,
            lost_extra: 0,
            lost_seen: 0,
            stats: DmaStats::default(),
            #[cfg(dma_groups)]
            groups: kiseki_fw_support::dma_group::DmaGroups::new(
                PINS,
                board::MOTOR_GROUPS,
                GROUP_LIMITS,
            ),
            #[cfg(feature = "bench-stream")]
            fill: kiseki_fw_support::tick_guard::CostStats::new(),
            #[cfg(feature = "bench-stream")]
            fill_acc: 0,
        }
    }

    /// The renderer's statistics.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub fn ring_stats(&self) -> step_ring::RingStats {
        self.r.as_ref().map(|r| r.stats).unwrap_or_default()
    }

    /// Zeroed rings, playback started, the renderer on the new slot line.
    fn arm(&mut self) {
        let Some(r) = self.r.as_mut() else {
            return;
        };
        if !HW_OK.load(Ordering::Relaxed) {
            return;
        }
        // Zero every word before the streams start (a word played but not
        // yet cleared would replay otherwise), then the slot line once
        // `t_s` is known (no second zeroing).
        r.arm(&RINGS, 0);
        let t_s = arm_hw();
        r.rebase(t_s);
        self.retrig = t_s;
        self.armed = true;
    }

    /// Each ring's position as a slot on the renderer's line
    /// (`step_ring::ring_offset`), and the first ring out of step (more
    /// than `AHEAD` slots off) or with its stream disabled. `exp(now)`:
    /// the slot the next word should be at device tick `now`, read just
    /// before each ring's position (a slot boundary between the two reads
    /// shifts a ring in step by one slot at most).
    fn positions(exp: impl Fn(u32) -> u32) -> ([u32; P], Option<usize>) {
        let mut pos = [0; P];
        let mut bad = None;
        for (k, p) in pos.iter_mut().enumerate() {
            let e = exp(TickTimer::now_raw());
            let (at, off) = step_ring::ring_offset(next_word(k), e);
            *p = at;
            if (off || !pac::DMA1.st(k).cr().read().en()) && bad.is_none() {
                bad = Some(k);
            }
        }
        (pos, bad)
    }

    /// The slot the streams' next word is, playback stopped: at the
    /// earlier of the present and the gate's close after the retrigger at
    /// `retrig`.
    fn stopped_exp(r: &Renderer<M, P, H7_SLOT_TICKS>, retrig: u32, now: u32) -> u32 {
        let run = r.slot_of(now).wrapping_add(1);
        let gate = r
            .slot_of(retrig.wrapping_add(GATE_DEVICE_TICKS))
            .wrapping_add(1);
        if (gate.wrapping_sub(run) as i32) < 0 {
            gate
        } else {
            run
        }
    }

    /// Start of the motion tick, before fw-core's fast path (`streaming`:
    /// fw-core's motion hint; `locked`: its lock-out is latched). Arms
    /// when not armed, unless locked out: after a lock-out playback stays
    /// stopped until reset (user decision 2026-12-11). Otherwise checks
    /// the gate and every ring's position, then moves the renderer to the
    /// DMA's slot and clears the played words. `Some((code, detail))`:
    /// playback stopped with motion in flight or a ring out of step; latch
    /// that lock-out.
    pub fn begin(&mut self, streaming: bool, locked: bool) -> Option<(FaultCode, u32)> {
        if locked {
            // `discard` has stopped it (fw-core calls it at the lock-out);
            // should it not have, stop it now. Never armed again.
            if self.armed {
                self.discard();
            }
            return None;
        }
        if !self.armed {
            self.arm();
            return None;
        }
        let now = TickTimer::now_raw();
        let retrig = self.retrig;
        let r = self.r.as_mut()?;
        if stopped() {
            // The gate closed (or a safe-level path stopped playback):
            // streams stopped and waited for, STEP lowered.
            halt();
            let exp = Self::stopped_exp(r, retrig, now);
            let (pos, _) = Self::positions(|_| exp);
            if !streaming && r.idle_at(&RINGS, &pos) {
                self.stats.rearms = self.stats.rearms.wrapping_add(1);
                self.armed = false;
                self.arm();
                return None;
            }
            let dropped = r.drop_all(&RINGS, &pos);
            self.armed = false;
            self.stats.gate_trips = self.stats.gate_trips.wrapping_add(1);
            return Some((FaultCode::StepGateClosed, dropped));
        }
        if let (_, Some(k)) = Self::positions(|t| r.slot_of(t).wrapping_add(1)) {
            // Stop first (streams waited for, STEP lowered), then read
            // where every ring stopped (NDTR final).
            halt();
            let exp = r.slot_of(TickTimer::now_raw()).wrapping_add(1);
            let (pos, _) = Self::positions(|_| exp);
            let dropped = r.drop_all(&RINGS, &pos);
            self.armed = false;
            self.stats.desyncs = self.stats.desyncs.wrapping_add(1);
            let port = board::DMA_RING_PORTS.get(k).copied().unwrap_or(0);
            return Some((
                FaultCode::StepStreamStopped,
                kiseki_proto::step_stream_detail(port, dropped),
            ));
        }
        r.advance(now);
        r.clear(&RINGS);
        None
    }

    /// One sample's steps (`StepOutput::step_timed`): its entry, then the
    /// device tick read and the steps rendered. Steps that cannot be
    /// placed count as lost ([`DmaOut::tick_end`]).
    #[inline(always)]
    pub fn push(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        #[cfg(feature = "bench-stream")]
        let t0 = TickTimer::now_raw();
        let n = steps.unsigned_abs();
        let m = usize::from(motor);
        let (f, d) = eval.chord_before_last();
        let e = match self.filler.as_mut() {
            Some(fl) if self.armed => fl.entry(m, steps, Chord::from_q55(f, d), at),
            _ => None,
        };
        match (e, self.r.as_mut()) {
            (Some(e), Some(r)) => {
                // At most 0x7FFF steps per entry: the rest can never reach
                // the pins (unreachable under the limit).
                let cut = n.saturating_sub(u32::from(e.steps.unsigned_abs()));
                self.lost_extra = self.lost_extra.wrapping_add(cut);
                let now = TickTimer::now_raw().wrapping_add(READ_AHEAD_TICKS);
                #[cfg(not(dma_groups))]
                r.render(&RINGS, m, &e, now);
                // A joined group's leader renders for every member.
                #[cfg(dma_groups)]
                self.groups.render(r, &RINGS, m, &e, now);
            }
            _ => self.lost_extra = self.lost_extra.wrapping_add(n),
        }
        #[cfg(feature = "bench-stream")]
        {
            // At least 1: a tick with samples is counted.
            let c = TickTimer::now_raw().wrapping_sub(t0).max(1);
            self.fill_acc = self.fill_acc.wrapping_add(c);
        }
    }

    /// Join or split (fw-core's motion intake, every motor idle): the
    /// grouping's two bytes and the group's words; the rings play on.
    #[cfg(dma_groups)]
    pub fn switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        self.groups.switch(group, join).map(|_| ())
    }

    /// The limit with the groups of `joined` joined.
    #[cfg(dma_groups)]
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.groups.grouping_limit(joined)
    }

    /// The limit of the grouping in force.
    #[cfg(dma_groups)]
    #[inline(always)]
    pub fn limit(&self) -> u32 {
        u32::from(self.groups.limit())
    }

    /// Steps handed over another way than `push` (cannot reach the pins).
    pub fn not_placed(&mut self, n: u32) {
        self.lost_extra = self.lost_extra.wrapping_add(n);
    }

    /// Steps not placed since boot (the renderer's and the rest).
    pub fn lost(&self) -> u32 {
        self.ring_stats().lost.wrapping_add(self.lost_extra)
    }

    /// After fw-core's fast path: `Some(n)` when `n` more steps could not
    /// be placed (the caller latches `StepRingOverflow`).
    #[inline(always)]
    pub fn tick_end(&mut self) -> Option<u32> {
        #[cfg(feature = "bench-stream")]
        if self.fill_acc != 0 {
            self.fill.note(core::mem::take(&mut self.fill_acc));
        }
        let lost = self.lost();
        let new = lost.wrapping_sub(self.lost_seen);
        if new != 0 {
            self.lost_seen = lost;
            return Some(new);
        }
        None
    }

    /// The last thing in the motion tick: the gate restarts its pulse
    /// (TIM8 CNT = 0; never sets CEN, a closed gate stays closed).
    #[inline(always)]
    pub fn retrigger(&mut self) {
        if self.armed {
            self.retrig = TickTimer::now_raw();
            pac::TIM8.cnt().write(|w| w.set_cnt(0));
        }
    }

    /// Lock-out or `Shutdown` fault: playback stops where it is and the
    /// steps not played are dropped (counted in `RingStats::dropped`).
    /// After a lock-out it stays stopped until reset ([`DmaOut::begin`]);
    /// after a `Shutdown` fault that is not one the next tick re-arms
    /// with zeroed rings.
    pub fn discard(&mut self) {
        halt();
        if !self.armed {
            return;
        }
        self.armed = false;
        let now = TickTimer::now_raw();
        let retrig = self.retrig;
        if let Some(r) = self.r.as_mut() {
            let exp = Self::stopped_exp(r, retrig, now);
            let (pos, _) = Self::positions(|_| exp);
            let _ = r.drop_all(&RINGS, &pos);
        }
    }
}

/// `gate-stall-test` feature (bench, hardware test (b)): the motion tick
/// spins for six motion ticks (300 us, more than the gate) without its
/// retrigger, twice: once 5 s after boot (idle: the next tick re-arms
/// silently) and once when a motor has been busy for 0.1 s (motion in
/// flight: `StepGateClosed`). `true`: this tick stalled.
#[cfg(feature = "gate-stall-test")]
pub fn stall_test(start: u32, busy: bool) -> bool {
    use core::sync::atomic::AtomicU32;
    static STATE: AtomicU32 = AtomicU32::new(0);
    static BUSY: AtomicU32 = AtomicU32::new(0);
    let n = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
    let b = if busy {
        BUSY.load(Ordering::Relaxed).saturating_add(1)
    } else {
        0
    };
    BUSY.store(b, Ordering::Relaxed);
    let st = STATE.load(Ordering::Relaxed);
    let stall = (st == 0 && !busy && n >= 5 * crate::motion::MOTION_HZ)
        || (st == 1 && b >= crate::motion::MOTION_HZ / 10);
    if !stall {
        return false;
    }
    STATE.store(st + 1, Ordering::Relaxed);
    defmt::warn!(
        "gate-stall-test: motion tick stalls 300 us (busy: {})",
        busy
    );
    while TickTimer::now_raw().wrapping_sub(start) < 6 * crate::motion::MOTION_TICK_TICKS {}
    true
}
