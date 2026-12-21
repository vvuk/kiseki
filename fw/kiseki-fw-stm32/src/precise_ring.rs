// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise-ring step output (`step-output "precise-ring"`; EXPERIMENTAL):
//! one module for every family that builds it, the STM32G0 (K-736), the
//! STM32H7 (K-764, `docs/proposals/h7-precise-ring-proposal.md`), the
//! STM32F4 with its GD32F425 clone (K-1235,
//! `docs/proposals/step-output-consolidation-proposal.md` section 3) and
//! the STM32F103 (K-1236, the same proposal, section 4); none run on
//! hardware. What differs per family is in the chip module
//! (`chip::RING_FAMILY`, `chip::settle_gpio`, `chip::ring_mask_barrier`,
//! `chip::PRIO_SCHEME`) and `build.rs` (the H7's DTCM placement, the G0's
//! `tick-in-ram`):
//!
//! | | G0 | H7 | F4, GD32F425 | F103 |
//! |---|---|---|---|---|
//! | model (`chip::RING_FAMILY`) | `G0_RING` (ESTIMATES) | `H7_RING` (event and fill fitted) | `F4_RING` (ESTIMATES) | `F1_RING` (ESTIMATES) |
//! | motion tick | 5 kHz | 10 kHz | 10 kHz | 5 kHz |
//! | player rules | run cap 4, entry overhead 5 | run cap 8, overhead 1 | run cap 8, overhead 1 | run cap 4, overhead 2 |
//! | counter (`FAMILY.counter_mask`) | TIM2, 32-bit | the same | the same | the cascaded TIM2/TIM3 pair at entry, TIM2's low 16 bits in a run; CCR1 16-bit |
//! | ring (`FAMILY.ring_events`) | 256 events | 256 | 256 | 128 (RAM) |
//! | STEP ports per event (`W`) | `board::STEP_PORTS.len()`, at most 5 | the same | the same | the same |
//! | GPIO stores | single-cycle IOPORT: no settle | posted (AHB4): [`StepIo::settle`] reads the last STEP port's ODR, then DSB | posted (AHB1): the same | posted (APB2): the same |
//! | statics | `.bss` | [`RING`], [`PLAYER`], [`PLAY_STATS`] in the DTCM (`build.rs`) | `.bss` | `.bss`, the merger in `.data` (`MERGER_CELL`) |
//! | code | SRAM with `tick-in-ram` | flash through the I-cache | flash (ST: the ART accelerator; GD32F425: its code area) | flash (prefetch, two wait states) |
//! | [`stop`]'s barrier after the NVIC mask | none (the G0's code as hwtest 390 measures it) | DSB, ISB | DSB, ISB | DSB, ISB |
//!
//! The motion interrupt (SysTick, level 1 in this build) stages each
//! sample with steps as one entry of its motor
//! (`StepOutput::step_timed` -> [`TimedOut::push`] ->
//! `step_event_ring::Merger::stage`, O(1)) and, at the tick's end
//! ([`TimedOut::tick_end`]), merges every motor's entries in time order
//! into [`RING`]: ready-to-write BSRR words with their device tick. The
//! **step event interrupt** (TIM2 capture/compare 1, level 0, the
//! highest) plays them: [`TIM2`] runs `step_event_ring::RingPlayer::
//! service`, which takes the head event, waits for its tick, writes it
//! (a STEP event: every STEP port's set word, then (H7, F4, F103)
//! settle, the high time, every STEP port's reset word, then (H7, F4,
//! F103) settle) and arms
//! CCR1 `lead` before the next one (or plays it in the same run when it
//! is near). TIM2 is the device clock itself (32-bit, 8 MHz, `hal.rs`
//! `TickTimer`; on the F103 the low half of the cascaded TIM2/TIM3 pair,
//! with a 16-bit CCR1: `step_event_ring` "A 16-bit counter"), so step
//! times are device ticks.
//!
//! What it touches: its own state ([`PLAYER`], owned by it: no lock and
//! no claim word on the hot path), the ring's consumer side and idle
//! word, TIM2's CNT, CCR1 and SR, the BSRR of every STEP port and of
//! the DIR ports, (H7, F4, F103) the last STEP port's ODR, and
//! [`PLAY_STATS`] (plain stores). Never a lock, never a log.
//!
//! Arming (`step_event_ring` "Arming"): when the tick pushed events and
//! the player is idle, the motion tick arms CCR1 itself
//! (`EventRing::arm_idle` inside a PRIMASK section of a few instructions,
//! so no player run can interleave with it).
//!
//! What masks it: PRIMASK critical sections (every lock in the
//! firmware; the G0's M0+ has no BASEPRI, and on the H7 and F4 PRIMASK
//! is kept by the H7 proposal's decision 4), and [`stop`] for good (until
//! reset): every `force_safe_levels` (the stall supervisor, the overrun
//! guard's trip, a refused tick, the panic and hard-fault handlers,
//! bootloader entry) and `all_off` (the guard's trip, bootloader entry
//! through `all_off_masked`). The boot's `safe_outputs_early` also
//! calls `force_safe_levels` before [`start`]: that stop leaves the
//! interrupt startable ([`STOPPED`], `step_interval::EventIrqStop`'s
//! boot order). [`discard`] (lock-outs, `Shutdown` faults) drops the
//! events inside a critical section of a few instructions; lock-outs do
//! not stop the interrupt (fw-core refuses motion afterwards).
//!
//! **After a stop** nothing plays again, but the stall supervisor's
//! `MotionStalled` is cleared by `ClearFault`, so motion could resume:
//! [`TimedOut::tick_end`] then finds it not running ([`STOPPED`]) with steps
//! handed over or waiting, drops them and reports them lost, and the
//! board latches `InternalError` at once (K-736 review finding 1).
//!
//! The TIM2 register facts: RM0444 Rev 6, TIM2 NVIC
//! position 15 (table 61, p. 313); CC1IF set on CNT = CCR1 (22.3.8,
//! p. 639; 22.4.5, p. 671), raising the interrupt with CC1IE (22.4.4,
//! p. 668), cleared by writing 0 (rc_w0); CCR1 taken at once with OC1PE = 0
//! (22.4.8, p. 676); the channel in frozen output mode (the pin is not
//! driven, only the flag is used). On the H7 (RM0433 Rev 9): TIM2 NVIC
//! position 28 (Table 147, p. 754), the same TIMx_SR bits (39.4.5,
//! p. 1685), TIM2 32-bit at 8 MHz, the device clock (`chip/h7.rs`), its
//! CC1 used by nothing else (precise-dma takes TIM5 and TIM8). On the F4
//! (RM0090 Rev 23): TIM2 NVIC position 28 (Table 62, p. 375; Table 63,
//! p. 379 for the F42x), TIM2 32-bit (section 18.1, p. 586), the same
//! TIMx_SR bits (18.4.5, p. 630); the GD32F425's TIMER1 the same: IRQ 28
//! (GD32F4xx User Manual Rev 3.0, p. 162), a 32-bit counter (Table 18-1,
//! p. 365), CH0CV 32-bit (p. 454), the same TIMERx_INTF bits (p. 441)
//! and DMAINTEN CH0IE at bit 1 (p. 440), every register word-accessed
//! here. TIM2 is the device clock on the F4 at 8 MHz (`chip/f4.rs`), its
//! CC1 used by nothing else: the driver lines take TIM1, TIM8 and DMA2
//! streams 1 and 5 (`socket_bus_f4.rs`), the time driver TIM3, the UART
//! link DMA2 streams 2 and 6 or 7; none of them shares TIM2 or its
//! interrupt line. On the F103 (RM0008 Rev 21): TIM2 NVIC position 28
//! (Table 63, p. 205; the same in Tables 61 and 62), the same TIMx_SR
//! bits (15.4.5, pp. 410-411), CC1IF set on CNT = CCR1 and cleared by
//! writing 0, CCR1 16-bit (15.4.13, p. 419), taken at once with OC1PE = 0
//! (15.4.7, pp. 413-414). TIM2 is the low half of the device clock: it
//! clocks TIM3 through its update (MMS = 010, 15.4.2, p. 406), which the
//! compare does not touch (`chip/f1.rs`). Its CC1 is used by nothing else.
//!
//! **H7 player state.** [`PLAYER`] must be `.bss` to be linked in the
//! DTCM (`__pre_init` zeroes the DTCM; there is no load image for it), but
//! `RingPlayer::new(TIMING)` is not all zero. So on the H7 the static
//! starts as `RingPlayer::new` of an all-zero timing and [`start`] writes
//! the real one, with interrupts masked, before it unmasks TIM2: the
//! player never runs with the zero timing. ([`discard`] before [`start`]
//! only drops events, which reads no timing.)

use crate::board;
use embassy_stm32::interrupt;
use embassy_stm32::pac;
#[cfg(motor_groups)]
use kiseki_fw_support::motor_group::{GROUPINGS, GroupMerger, RingChip};
#[cfg(not(motor_groups))]
use kiseki_fw_support::step_event_ring::Merger;
use kiseki_fw_support::step_event_ring::{
    EventRing, RingFamily, RingLimits, RingPlayer, RingTiming,
};
use kiseki_fw_support::step_interval::{
    Chord, EventIrqStop, FillStats, LEAD_TICKS, MotorBits, STATS_BUSY, STATS_FULL, STATS_LEAN,
    SharedPlayStats, StepIo,
};

const M: usize = board::MOTOR_COUNT;

/// STEP ports per event: the board's STEP ports.
const W: usize = board::STEP_PORTS.len();

/// Motors that can step (inert slots never do).
#[cfg(not(motor_groups))]
const MOVING_MOTORS: u32 = {
    let mut n = 0;
    let mut i = 0;
    while i < board::MOTOR_COUNT {
        if board::MOTOR_AVAILABLE[i] {
            n += 1;
        }
        i += 1;
    }
    n
};

/// What this build carries (the family's model,
/// `step_event_ring::RingFamily::limits`: the player's share and the
/// whole tick with every available motor at the limit, an event a word
/// per STEP port).
#[cfg(not(motor_groups))]
pub const LIMITS: RingLimits = FAMILY.limits(MOVING_MOTORS, board::MOTOR_COUNT as u32, W as u32);

/// A motor group image (`motor-groups`,
/// `docs/proposals/motor-groups-proposal.md` section 7): the cost model
/// of the group merger, whose live tracks are the schedules of the
/// grouping in force (`motor_group::grouping_limit`).
#[cfg(motor_groups)]
const CHIP: RingChip = RingChip::new(FAMILY, M as u32, W as u32);

/// Per motor group, the DIR ports of its members (a joined group's
/// reversal writes one DIR event per port: `motor_group::group_extra`).
#[cfg(motor_groups)]
const GROUP_DIRS: [u8; kiseki_fw_support::motor_group::MAX_MOTOR_GROUPS] =
    kiseki_fw_support::motor_group::group_dir_ports(
        &kiseki_fw_support::motor_group::motor_dir_ports(&BITS),
        &board::MOTOR_GROUPS,
    );

/// The driven motors 0..8 (mask): the group merger's live tracks when
/// every group is split.
#[cfg(motor_groups)]
const DRIVEN: u8 = {
    // Motors 0..8 only: the masks are 8 bits (a group member is one of
    // them, `tables::motor_groups`).
    let n = if board::MOTOR_COUNT < 8 {
        board::MOTOR_COUNT
    } else {
        8
    };
    let mut d = 0u8;
    let mut i = 0;
    while i < n {
        if board::MOTOR_AVAILABLE[i] {
            d |= 1 << i;
        }
        i += 1;
    }
    d
};

/// A motor group image: the boot grouping's limits (every group split,
/// `Capabilities::max_steps_per_tick`); the event budget is the same for
/// every grouping (asserted below), so the merger is built with it.
#[cfg(motor_groups)]
pub const LIMITS: RingLimits = kiseki_fw_support::motor_group::grouping_limit(
    CHIP,
    DRIVEN,
    &board::MOTOR_GROUPS,
    &GROUP_DIRS,
    0,
);

/// A motor group image: the step limit of every grouping, entry `j` with
/// the groups of mask `j` joined (`motor_group::grouping_limits`; a mask
/// naming an empty group gives the smaller mask's value). The device's
/// `Late` check uses the entry in force; join and split replies return it.
#[cfg(motor_groups)]
pub const GROUP_LIMITS: [u8; GROUPINGS] = kiseki_fw_support::motor_group::grouping_limits(
    CHIP,
    DRIVEN,
    &board::MOTOR_GROUPS,
    &GROUP_DIRS,
);

// Every grouping this image can have, at build time: the same rules as
// the boot grouping's limits (below) for each entry of the table, so no
// join or split can put the device in a grouping whose limit does not
// fit the tick, the catch-up, the player's share, the overrun guard or
// the least period of the graceful burst; and the event budget the
// merger is built with is the one of every grouping.
#[cfg(motor_groups)]
const _: () = {
    assert!(kiseki_fw_support::motor_group::groups_valid(
        board::MOTOR_COUNT,
        DRIVEN,
        &board::MOTOR_GROUPS
    ));
    assert!(GROUPINGS == 16);
    let mut j = 0;
    while j < GROUPINGS {
        let l = kiseki_fw_support::motor_group::grouping_limit(
            CHIP,
            DRIVEN,
            &board::MOTOR_GROUPS,
            &GROUP_DIRS,
            j as u8,
        );
        assert!(l.steps_per_tick >= 1 && l.steps_per_tick <= 127);
        assert!(GROUP_LIMITS[j] as u32 == l.steps_per_tick);
        assert!(l.steps_per_tick <= l.event_budget);
        assert!(l.event_budget == LIMITS.event_budget);
        assert!(l.handler <= l.share);
        assert!(l.tick_cost <= l.budget);
        assert!(l.catch_up_cost <= l.catch_up_budget);
        assert!(
            l.tick_cost <= kiseki_fw_support::tick_guard::budget(crate::motion::MOTION_TICK_TICKS)
        );
        assert!(l.budget <= crate::motion::MOTION_TICK_TICKS);
        assert!(l.steps_per_tick * TIMING.min_period <= crate::motion::MOTION_TICK_TICKS);
        // A join never lowers the limit.
        let mut g = 0;
        while g < 4 {
            if j & (1 << g) == 0 && board::MOTOR_GROUPS[g] != 0 {
                assert!(GROUP_LIMITS[j | (1 << g)] >= GROUP_LIMITS[j]);
            }
            g += 1;
        }
        j += 1;
    }
    // The capability is the boot grouping's limit (build.rs refuses
    // `steps-per-tick-limit` in a motor group image: no bench exception).
    assert!(board::MAX_STEPS_PER_TICK == GROUP_LIMITS[0] as u32);
};

/// The merger type of this image: `Merger` (every motor slot a track),
/// or in a motor group image the group merger (live tracks, the schedule
/// table).
#[cfg(not(motor_groups))]
type RingMerger = Merger<M, W>;
/// See the plain image's.
#[cfg(motor_groups)]
type RingMerger = GroupMerger<M, W>;

/// This family's ring model: cost terms, motion tick, run cap, entry
/// overhead (`chip::RING_FAMILY`).
const FAMILY: RingFamily = crate::chip::RING_FAMILY;

/// Pulse, DIR and spacing rules and the player's arming at the device
/// tick, with the family's run cap and entry overhead.
pub const TIMING: RingTiming = FAMILY.timing(crate::hal::TICK_HZ);

/// The motion tick this family's ring output runs at.
const RING_PERIOD: u32 = FAMILY.period;

/// The merger as built (const: its construction is checked at compile
/// time below).
#[cfg(not(motor_groups))]
const MERGER: Option<Merger<M, W>> = Merger::with_ports(
    BITS,
    board::RING_STEP_WORDS,
    crate::motion::MOTION_TICK_TICKS,
    TIMING,
    LIMITS.event_budget,
);
/// The group merger as built, every group split (the boot grouping;
/// const: its construction, which refuses groups that do not fit the
/// driven motors, is checked at compile time below), with the limit
/// table (the limit in force is the merger's, `GroupMerger::limit`).
#[cfg(motor_groups)]
const MERGER: Option<GroupMerger<M, W>> = match GroupMerger::with_ports(
    BITS,
    board::RING_STEP_WORDS,
    DRIVEN,
    board::MOTOR_GROUPS,
    crate::motion::MOTION_TICK_TICKS,
    TIMING,
    LIMITS.event_budget,
) {
    Some(m) => Some(m.with_limits(GROUP_LIMITS)),
    None => None,
};

const _: () = {
    // The capability is the derived limit; a bench image's
    // `steps-per-tick-limit` (K-697) may set any 1..=25.
    assert!(cfg!(feature = "bench-stream") || board::MAX_STEPS_PER_TICK == LIMITS.steps_per_tick);
    assert!(LIMITS.steps_per_tick >= 1);
    // One motor's steps are never merged: the limit is within the event
    // budget.
    assert!(LIMITS.steps_per_tick <= LIMITS.event_budget);
    assert!(LIMITS.handler <= LIMITS.share);
    assert!(LIMITS.tick_cost <= LIMITS.budget);
    // A catch-up tick (two windows) within 3/2 of the period.
    assert!(LIMITS.catch_up_cost <= LIMITS.catch_up_budget);
    // Wall time at the limit (player preemptions included) within the
    // overrun guard's window budget, the rule as the guard applies it.
    assert!(
        LIMITS.tick_cost <= kiseki_fw_support::tick_guard::budget(crate::motion::MOTION_TICK_TICKS)
    );
    assert!(LIMITS.budget <= crate::motion::MOTION_TICK_TICKS);
    // The limits are derived for the motion tick this build runs.
    assert!(crate::motion::MOTION_TICK_TICKS == RING_PERIOD);
    assert!(LEAD == 2 * crate::motion::MOTION_TICK_TICKS);
    assert!(TIMING.valid());
    // The graceful burst (least period) is above the advertised limit (the
    // fitted one, or a bench image's `steps-per-tick-limit`).
    assert!(board::MAX_STEPS_PER_TICK * TIMING.min_period <= crate::motion::MOTION_TICK_TICKS);
    assert!(board::MOTOR_COUNT <= kiseki_fw_support::step_interval::MAX_MOTORS);
    // An event word per STEP port, at most five.
    assert!(W >= 1 && W <= kiseki_fw_support::step_event_ring::MAX_STEP_PORTS);
    assert!(MERGER.is_some());
    // The ring holds the lead's ticks of events at the event budget.
    assert!(kiseki_fw_support::step_event_ring::ring_holds(
        RING_EVENTS,
        LIMITS.event_budget,
        M as u32
    ));
};

/// The ring's capacity (`RingFamily::ring_events`: 256 events, 128 on
/// the F103).
const RING_EVENTS: usize = FAMILY.ring_events;

/// The events (pushed by the motion interrupt, played here).
pub static RING: EventRing<RING_EVENTS, W> = EventRing::new();

/// The event interrupt's state, owned by it.
static PLAYER: Owned = Owned(core::cell::UnsafeCell::new(PLAYER_INIT));

/// [`PLAYER`]'s first value: the player as built.
#[cfg(not(chip_family = "h7"))]
const PLAYER_INIT: RingPlayer<W> = RingPlayer::new(TIMING);
/// [`PLAYER`]'s first value on the H7: all zero, so the static is `.bss`
/// and linked in the DTCM (module doc, "H7 player state"); [`start`]
/// writes `RingPlayer::new(TIMING)` before TIM2 is unmasked.
#[cfg(chip_family = "h7")]
const PLAYER_INIT: RingPlayer<W> = RingPlayer::new(RingTiming {
    high: 0,
    low: 0,
    dir_setup: 0,
    dir_hold: 0,
    min_period: 0,
    group: 0,
    lead: 0,
    near: 0,
    max_events: 0,
    resume: 0,
    overhead: 0,
    ticks_per_us: 0,
});

/// [`PLAYER`]'s cell: no claim word, no `dmb` on the hot path (an
/// `IrqCell` costs both per entry).
struct Owned(core::cell::UnsafeCell<RingPlayer<W>>);

// SAFETY: needed because a `static` must be `Sync` and the handler's state
// must be mutable without a lock on the hot path. Sound because the chip
// has one core and exactly three places form a `&mut` to the value
// ([`player`]'s callers): the TIM2 handler (the highest priority, level 0:
// nothing that touches the value can preempt it, and it never re-enters),
// and [`discard`] and (H7) [`start`], which do so only inside
// `cortex_m::interrupt::free` (PRIMASK set: TIM2 cannot run until the
// reference is gone). So no two references coexist.
#[allow(unsafe_code)]
unsafe impl Sync for Owned {}

/// The handler's state.
///
/// # Safety
/// Only from the TIM2 handler, or with interrupts masked for as long as
/// the reference lives (see [`Owned`]).
#[allow(unsafe_code)]
#[inline(always)]
unsafe fn player() -> &'static mut RingPlayer<W> {
    // SAFETY: the caller is TIM2 or holds PRIMASK (contract above), so
    // this is the only live reference.
    unsafe { &mut *PLAYER.0.get() }
}

/// The handler's statistics level: everything in the bench, the three
/// cost counters in the lean bench, the busy total otherwise.
const STATS: u8 = if cfg!(feature = "bench-step-events") {
    STATS_LEAN
} else if cfg!(feature = "bench-stream") {
    STATS_FULL
} else {
    STATS_BUSY
};

/// The handler's statistics.
pub static PLAY_STATS: SharedPlayStats = SharedPlayStats::new();

/// Every STEP port, in `board::STEP_PORTS` order (an event's words).
const STEP_GPIOS: [pac::gpio::Gpio; W] = {
    let mut g = [pac::GPIOA; W];
    let mut i = 0;
    while i < W {
        g[i] = match crate::chip::gpio_block(board::STEP_PORTS[i]) {
            Some(b) => b,
            None => panic!("STEP port not handled by this chip family"),
        };
        i += 1;
    }
    g
};
/// The port whose ODR [`StepIo::settle`] reads back where the family
/// settles its stores (the H7, F4 and F103: the last STEP port, the burst
/// path's choice, `chip::settle_gpio`; the G0 reads nothing).
const SETTLE_GPIO: pac::gpio::Gpio = STEP_GPIOS[W - 1];
const DIR_PORTS: usize = board::DIR_PORTS.len();
const DIR_GPIO: [pac::gpio::Gpio; DIR_PORTS] = {
    let mut g = [pac::GPIOA; DIR_PORTS];
    let mut i = 0;
    while i < DIR_PORTS {
        g[i] = match crate::chip::gpio_block(board::DIR_PORTS[i]) {
            Some(b) => b,
            None => panic!("DIR port not handled by this chip family"),
        };
        i += 1;
    }
    g
};

/// TIM2 SR bits that exist (UIF, CC1IF..CC4IF, TIF, CC1OF..CC4OF;
/// RM0444 Rev 6 22.4.5, p. 669; the same bits on the H7, RM0433 Rev 9
/// 39.4.5, p. 1685, the F4, RM0090 Rev 23 18.4.5, p. 630, the F103,
/// RM0008 Rev 21 15.4.5, pp. 410-411, and the GD32F425's TIMER1, GD32F4xx
/// User Manual Rev 3.0, p. 441): written as 1
/// (no effect, rc_w0) except the one cleared.
const SR_BITS: u32 = 0x1E5F;
const CC1IF: u32 = 1 << 1;

/// The player's counter, compare and pins.
struct Io;

impl StepIo for Io {
    /// Every STEP port of the board.
    const STEP_PORTS: usize = W;
    /// The counter bits the compare and the reads inside a run see: the
    /// whole counter, or on the F103 TIM2's low 16 bits (`chip/f1.rs`).
    const SHORT_MASK: u32 = FAMILY.counter_mask;
    /// The whole device tick (`chip::ring_now`: TIM2's CNT, or on the
    /// F103 the cascaded pair, three loads): once per player entry.
    #[inline(always)]
    fn now(&self) -> u32 {
        crate::chip::ring_now()
    }
    /// The F103: TIM2's CNT alone (one load), for every read inside a
    /// run (`step_event_ring::extend_short`). Unused elsewhere.
    #[inline(always)]
    fn now_short(&self) -> u32 {
        crate::chip::ring_now_short()
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        // CCR1 first: the old instant cannot match after this write; the
        // player re-reads the counter after the flag clear, so a match
        // the clear erased is caught there. On the F103 CCR1 is 16 bits:
        // it matches `at` when `at` is less than 2^16 ticks ahead (the
        // player arms at most three motion ticks ahead), earlier
        // otherwise, which only enters the player early (it finds nothing
        // due and arms again).
        crate::chip::ring_compare(at);
        self.disarm();
    }
    #[inline(always)]
    fn disarm(&mut self) {
        pac::TIM2
            .sr()
            .write_value(pac::timer::regs::SrGp16(SR_BITS & !CC1IF));
    }
    #[inline(always)]
    fn pend(&mut self) {
        cortex_m::peripheral::NVIC::pend(interrupt::TIM2);
    }
    /// STEP port 0's BSRR.
    #[inline(always)]
    fn step_word(&mut self, w: u32) {
        self.step_port_word(0, w);
    }
    /// STEP port `port`'s BSRR (posted on the H7, F4 and F103; [`Io::settle`]
    /// follows a run of them).
    #[inline(always)]
    fn step_port_word(&mut self, port: usize, w: u32) {
        if let Some(g) = STEP_GPIOS.get(port) {
            g.bsrr().write_value(pac::gpio::regs::Bsrr(w));
        }
    }
    /// The posted GPIO stores performed before the player reads the
    /// counter (`chip::settle_gpio`: on the H7, F4 and F103 an ODR read of the
    /// last STEP port, then DSB; the H7's design argument and hwtest 118;
    /// nothing on the G0's IOPORT). The set words' edges then start the
    /// high time, and the reset words' edges have happened when the
    /// player times the low time and DIR hold from them.
    #[inline(always)]
    fn settle(&mut self) {
        crate::chip::settle_gpio(SETTLE_GPIO);
    }
    /// No settle after the DIR store: decided by the user 2026-12-14
    /// after hwtest 394 (992 ns setup measured on Z, 996 ns on
    /// precise-dma: the analyser's resolution); DIR setup stays 1 us.
    #[inline(always)]
    fn dir_word(&mut self, port: usize, w: u32) {
        if let Some(g) = DIR_GPIO.get(port) {
            g.bsrr().write_value(pac::gpio::regs::Bsrr(w));
        }
    }
}

/// TIM2 (capture/compare 1 only): the step event interrupt.
#[interrupt]
fn TIM2() {
    // SAFETY: this is the TIM2 handler ([`player`]'s contract).
    #[allow(unsafe_code)]
    let p = unsafe { player() };
    let _ = p.service::<STATS, RING_EVENTS, Io>(&RING, &mut Io, &PLAY_STATS);
}

/// Every motor's DIR words (`board::RING_BITS`: the analyser DIR mirrors
/// folded in by `build.rs`, `tables::precise_ring_bits`); its STEP words
/// per port are `board::RING_STEP_WORDS` (STEP mirrors folded in). `step`
/// is the port-0 word, which [`Merger::with_ports`] does not read.
const BITS: [MotorBits; M] = {
    let mut b = [MotorBits {
        step: 0,
        dir_port: 0,
        dir_fwd: 0,
        dir_rev: 0,
    }; M];
    let mut i = 0;
    while i < M {
        let (_, dir_port, dir_fwd, dir_rev) = board::RING_BITS[i];
        b[i] = MotorBits {
            step: board::RING_STEP_WORDS[i][0],
            dir_port,
            dir_fwd,
            dir_rev,
        };
        i += 1;
    }
    b
};

/// Boot, before the motion interrupt starts: enable the CC1 interrupt in
/// TIM2 and unmask the line (its priority was set with the others,
/// `chip::set_interrupt_priorities`; the player's state is a `const`
/// initialiser). Nothing is armed: the ring is empty and the player idle
/// until the first tick with steps arms the compare.
pub fn start() {
    // The event interrupt's boot order: running from here, unless
    // started before or stopped after a start (then it stays off and every
    // step latches `InternalError`, `TimedOut::tick_end`).
    if !STOPPED.start() {
        defmt::error!("step event interrupt: start refused (started before or stopped)");
        return;
    }
    // A motor group image: its groups and the split and all-joined limits
    // in the boot log (review note 9; here, not in `main.rs`, whose panic
    // locations every image carries).
    #[cfg(motor_groups)]
    defmt::info!(
        "motor groups {=[?]} (motor masks), limit {} split, {} all joined steps/tick",
        board::MOTOR_GROUPS,
        GROUP_LIMITS.first().copied().unwrap_or(0),
        GROUP_LIMITS.last().copied().unwrap_or(0)
    );
    // H7: the player's real value (module doc, "H7 player state"), TIM2
    // still masked.
    #[cfg(chip_family = "h7")]
    cortex_m::interrupt::free(|_| {
        // SAFETY: interrupts are masked for the reference's whole life
        // ([`player`]'s contract; TIM2 is not even unmasked yet).
        #[allow(unsafe_code)]
        let p = unsafe { player() };
        *p = RingPlayer::new(TIMING);
    });
    pac::TIM2.dier().modify(|w| w.set_ccie(0, true));
    // SAFETY: unmasking an NVIC line is `unsafe` in cortex-m 0.7.10
    // (`src/peripheral/nvic.rs`) because it can break a critical section
    // that relies on the line being masked; none does here: every lock is
    // a PRIMASK critical section, which masks this line too. The handler
    // owns its state ([`PLAYER`]), shares the ring with the motion
    // interrupt only through the `step_event_ring` atomics and writes only
    // TIM2's CCR1/SR and the STEP/DIR BSRRs.
    #[allow(unsafe_code)]
    unsafe {
        cortex_m::peripheral::NVIC::unmask(interrupt::TIM2)
    };
}

/// Lock-out or `Shutdown` fault: with every interrupt masked, drop every
/// event not yet written (O(1): the ring's head moved to its tail), the
/// compare disarmed, the merger's staged steps forgotten via `clear` (a
/// pass over the tracks). By reading about 100-200 cycles masked (2-3 us
/// at 64 MHz, well under 1 us at 400 MHz) with four tracks; hwtests 390
/// (G0) and 394 (H7) measure it (hwtest 491 on the F4). The dropped
/// events' steps are counted afterwards, unmasked (the merger pushes only
/// in the motion tick, which is the caller's context). Returns the steps
/// not on the pins.
pub fn discard(clear: impl FnOnce() -> u32) -> u32 {
    let (d, staged) = cortex_m::interrupt::free(|_| {
        // SAFETY: interrupts are masked for the reference's whole life
        // ([`player`]'s contract).
        #[allow(unsafe_code)]
        let d = unsafe { player() }.drop_all(&RING);
        Io.disarm();
        (d, clear())
    });
    RING.steps_in(d).wrapping_add(staged)
}

/// The event interrupt's boot order (`step_interval::EventIrqStop`):
/// running from [`start`], stopped for good by a [`stop`] after it; the
/// boot's stop before [`start`] (`hal::safe_outputs_early`) leaves it
/// startable.
static STOPPED: EventIrqStop = EventIrqStop::new();

/// No step event once this returns (until reset): CC1IE off and the line
/// masked, [`STOPPED`] stopped first (after [`start`]). A load, a store,
/// register writes and (H7, F4) two barriers only (the panic and fault
/// handlers call it); safe in any context. A run of the handler that
/// preempts the caller before the mask takes effect finishes before this
/// returns. A pulse in progress has completed: the handler never returns
/// with STEP active, and nothing below it runs while it does (a hard
/// fault inside it never returns to it). Steps handed over afterwards
/// latch `InternalError` ([`TimedOut::tick_end`]).
///
/// On the H7 (Cortex-M7) and the F4 (Cortex-M4) a TIM2 request already
/// pending can still be taken for a few instructions after the
/// `NVIC_ICER` store, so a DSB then an ISB follow it
/// (`chip::ring_mask_barrier`): the mask has taken effect before the
/// caller's next instruction (ARM's rule for an NVIC disable that must
/// hold before the code after it; K-774 review finding 1). The G0's code
/// is kept byte-identical to the image hwtest 390 measures. The window
/// exists on every Cortex-M (ARM DAI 0321A, AN321, section 4.6: a
/// pending interrupt can be taken for a few instructions after the NVIC
/// disable store; an ISB closes it). On the G0 the first pin write is
/// past that window (a literal load, a branch and the table loads sit
/// between the `ICER` store and it), so a late step interrupt finishes
/// before any pin is forced.
pub fn stop() {
    STOPPED.stop();
    pac::TIM2.dier().modify(|w| w.set_ccie(0, false));
    cortex_m::peripheral::NVIC::mask(interrupt::TIM2);
    crate::chip::ring_mask_barrier();
}

/// Evaluation lead: two motion ticks (`step_interval::LEAD_TICKS`): 400
/// us on the G0, 200 us on the H7 and F4.
pub const LEAD: u32 = LEAD_TICKS * crate::motion::MOTION_TICK_TICKS;

/// The merger's home on the F103: a static built at compile time and
/// taken once by [`TimedOut::new`]. In `BoardHal` (which the boot builds
/// on the stack and moves into `motion::MOTION`) it made the SV08 main
/// board's boot frame 2.3 KiB, over the F103's frame budget
/// (`fw/check-stack-frames.sh`); the other families keep it in
/// `BoardHal` (the H7's in the DTCM with `MOTION`).
#[cfg(chip_family = "f1")]
static MERGER_CELL: static_cell::ConstStaticCell<RingMerger> =
    static_cell::ConstStaticCell::new(match MERGER {
        Some(m) => m,
        None => panic!("the merger does not build"),
    });

/// The merger as [`TimedOut`] holds it: by value, or on the F103 a
/// reference to [`MERGER_CELL`].
#[cfg(not(chip_family = "f1"))]
type MergerSlot = Option<RingMerger>;
/// See the other families'.
#[cfg(chip_family = "f1")]
type MergerSlot = Option<&'static mut RingMerger>;

/// The merger in `slot`, if any.
#[inline(always)]
fn slot_mut(slot: &mut MergerSlot) -> Option<&mut RingMerger> {
    #[cfg(not(chip_family = "f1"))]
    {
        slot.as_mut()
    }
    #[cfg(chip_family = "f1")]
    {
        slot.as_deref_mut()
    }
}

/// See [`slot_mut`].
#[inline(always)]
fn slot_ref(slot: &MergerSlot) -> Option<&RingMerger> {
    #[cfg(not(chip_family = "f1"))]
    {
        slot.as_ref()
    }
    #[cfg(chip_family = "f1")]
    {
        slot.as_deref()
    }
}

/// The motion interrupt's side of the ring output (owned by `BoardHal`):
/// the merger, the lost-step latch, the bench's fill cost.
pub struct TimedOut {
    merger: MergerSlot,
    /// `MergeStats::lost` already reported as a fault.
    lost_seen: u32,
    /// A sample with steps was staged this tick.
    handed: bool,
    #[cfg(feature = "bench-stream")]
    cost: FillCost,
}

impl TimedOut {
    /// Nothing staged.
    pub fn new() -> Self {
        Self {
            #[cfg(not(chip_family = "f1"))]
            merger: MERGER,
            // `None` only on a second `new` (there is none): `push` then
            // places nothing and `tick_end` reports a lost step for every
            // tick that handed one over, so the board latches
            // `InternalError` (and in a group image the fast path's `Late`
            // check sees limit 0).
            #[cfg(chip_family = "f1")]
            merger: MERGER_CELL.try_take(),
            lost_seen: 0,
            handed: false,
            #[cfg(feature = "bench-stream")]
            cost: FillCost::new(),
        }
    }

    /// One sample's steps (`StepOutput::step_timed`): its entry staged,
    /// O(1).
    #[inline(always)]
    pub fn push(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        #[cfg(feature = "bench-stream")]
        let (t0, b0) = bench_pair();
        let (f, d) = eval.chord_before_last();
        self.handed = true;
        if let Some(m) = slot_mut(&mut self.merger) {
            m.stage(usize::from(motor), steps, Chord::from_q55(f, d), at);
        }
        #[cfg(feature = "bench-stream")]
        self.cost.add(t0, b0);
    }

    /// Every tick, after the fast path: the staged entries merged into
    /// the ring, and the compare armed when the player was idle (the
    /// player held off for the few instructions). `Some(lost)`: steps
    /// newly lost (the caller latches `InternalError`): steps the merger
    /// could not place, and, once the event interrupt is stopped
    /// ([`stop`]), every step handed over or waiting (dropped here; at
    /// least 1 is reported).
    #[inline(always)]
    pub fn tick_end(&mut self) -> Option<u32> {
        let Some(m) = slot_mut(&mut self.merger) else {
            // No merger (the F103's cell taken twice): nothing staged
            // plays, so a tick that handed steps over lost them.
            return core::mem::take(&mut self.handed).then_some(1);
        };
        #[cfg(feature = "bench-stream")]
        let (t0, b0) = bench_pair();
        if m.tick_end(&RING, crate::hal::TickTimer::now_raw()) {
            cortex_m::interrupt::free(|_| RING.arm_idle(&mut Io, TIMING.lead));
        }
        #[cfg(feature = "bench-stream")]
        {
            if self.cost.had {
                self.cost.add(t0, b0);
            }
            self.cost.end_tick();
        }
        let lost = m.stats.lost;
        let mut new = lost.wrapping_sub(self.lost_seen);
        self.lost_seen = lost;
        let handed = core::mem::take(&mut self.handed);
        if STOPPED.unplayable(handed, || !RING.is_empty()) {
            new = new.wrapping_add(self.drop_unplayable());
        }
        (new != 0).then_some(new)
    }

    /// The event interrupt is stopped and steps wait: drop them all and
    /// return their count, at least 1 (a ring of DIR events only).
    #[cold]
    #[inline(never)]
    fn drop_unplayable(&mut self) -> u32 {
        let m = &mut self.merger;
        discard(|| slot_mut(m).map_or(0, RingMerger::clear)).max(1)
    }

    /// Lock-out or `Shutdown` fault: drop every step not yet on the pins
    /// (interrupts masked meanwhile, [`discard`]). Every motor's DIR is
    /// unknown afterwards: its next entry writes DIR first.
    pub fn discard(&mut self) {
        let m = &mut self.merger;
        let _ = discard(|| slot_mut(m).map_or(0, RingMerger::clear));
    }

    /// The merger's statistics in the timing page's step-fill words (no
    /// wire change): `held` = events moved later for the ring's order
    /// (`clamped`), `merged` = coarsened ticks (`coarse`), `lost`, and
    /// `queue_max` = [most events in one tick, most events in the ring
    /// (255 and above: 255), 0, ...].
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub fn stats(&self) -> FillStats {
        let Some(m) = slot_ref(&self.merger) else {
            return FillStats::default();
        };
        let s = m.stats;
        let byte = |v: u32| u8::try_from(v).unwrap_or(u8::MAX);
        let mut queue_max = [0u8; kiseki_fw_support::step_interval::MAX_MOTORS];
        if let Some(q) = queue_max.get_mut(..2) {
            q.copy_from_slice(&[byte(s.events_max), byte(s.ring_max)]);
        }
        FillStats {
            entries: s.entries,
            steps: s.steps,
            held: s.clamped,
            merged: s.coarse,
            lost: s.lost,
            queue_max,
            ..FillStats::default()
        }
    }

    /// A motor group image: the step limit of the grouping in force (the
    /// merger's entry of its joined mask, `GroupMerger::limit`; 0 without
    /// a merger, which the build asserts it has: every sample `Late`).
    #[cfg(motor_groups)]
    #[inline(always)]
    pub fn limit(&self) -> u32 {
        slot_ref(&self.merger).map_or(0, |m| u32::from(m.limit()))
    }

    /// A motor group image: the limit with the groups of `joined` joined
    /// (the merger's table).
    #[cfg(motor_groups)]
    pub fn grouping_limit(&self, joined: u8) -> Option<u8> {
        slot_ref(&self.merger).map(|m| m.grouping_limit(joined))
    }

    /// A motor group image: join (`Some(invert)`) or split group `group`
    /// (fw-core's `StepOutput::motor_group_switch`, from the motion core's
    /// intake: this context, with every motor idle). The schedule table
    /// and the tracks belong to the merger, which only this context
    /// touches; the player (TIM2) reads only the ring, whose events carry
    /// ready-made port words and play unchanged across the switch. A
    /// refusal (the merger's, e.g. members sharing a DIR pin inverted)
    /// changes nothing. The limit in force is the merger's: it follows
    /// the new grouping (`motor_group::switch_grouping`).
    #[cfg(motor_groups)]
    pub fn switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        let Some(m) = slot_mut(&mut self.merger) else {
            return Err(kiseki_proto::MotorGroupError::NoSuchGroup);
        };
        kiseki_fw_support::motor_group::switch_grouping(m, group, join).map(|_| ())
    }

    /// Bench: the fill cost since the last take (minimum, median,
    /// maximum, ticks), restarted.
    #[cfg(feature = "bench-stream")]
    pub fn take_cost(&mut self) -> [u32; 4] {
        self.cost.take()
    }
}

/// Bench: the device tick and the event interrupt's busy total as a pair
/// (`SharedPlayStats::busy_at`), out of line: the measured paths stay as
/// in the normal image.
#[cfg(feature = "bench-stream")]
#[inline(never)]
fn bench_pair() -> (u32, u32) {
    PLAY_STATS.busy_at(crate::hal::TickTimer::now_raw)
}

/// Bench: fill cost per tick with steps (every stage and the merge of the
/// tick, the event interrupt's preemptions and the evaluation taken out):
/// minimum, maximum and a histogram in 1 us bins for the median.
#[cfg(feature = "bench-stream")]
struct FillCost {
    acc: u32,
    had: bool,
    min: u32,
    max: u32,
    n: u32,
    hist: [u16; FILL_BINS],
}

#[cfg(feature = "bench-stream")]
const FILL_BINS: usize = 128;

#[cfg(feature = "bench-stream")]
impl FillCost {
    const fn new() -> Self {
        Self {
            acc: 0,
            had: false,
            min: u32::MAX,
            max: 0,
            n: 0,
            hist: [0; FILL_BINS],
        }
    }

    /// The span since `(t0, b0)` (a [`bench_pair`]) less the player's
    /// preemptions in it.
    #[inline(always)]
    fn add(&mut self, t0: u32, b0: u32) {
        let (t1, b1) = bench_pair();
        let own = t1.wrapping_sub(t0).saturating_sub(b1.wrapping_sub(b0));
        self.acc = self.acc.wrapping_add(own);
        self.had = true;
    }

    #[inline(always)]
    fn end_tick(&mut self) {
        if !self.had {
            return;
        }
        let c = self.acc;
        self.acc = 0;
        self.had = false;
        self.min = self.min.min(c);
        self.max = self.max.max(c);
        self.n = self.n.wrapping_add(1);
        let tpu = crate::hal::TICK_HZ / 1_000_000;
        let bin = ((c / tpu) as usize).min(FILL_BINS - 1);
        if let Some(h) = self.hist.get_mut(bin) {
            *h = h.saturating_add(1);
        }
    }

    fn take(&mut self) -> [u32; 4] {
        let half = self.n.div_ceil(2);
        let mut seen = 0u32;
        let mut med = 0u32;
        for (i, h) in self.hist.iter().enumerate() {
            seen = seen.saturating_add(u32::from(*h));
            if seen >= half && self.n > 0 {
                // The bin's upper edge.
                med = (i as u32 + 1).saturating_mul(crate::hal::TICK_HZ / 1_000_000);
                break;
            }
        }
        let r = [
            if self.n == 0 { 0 } else { self.min },
            med,
            self.max,
            self.n,
        ];
        let (acc, had) = (self.acc, self.had);
        *self = Self::new();
        self.acc = acc;
        self.had = had;
        r
    }
}
