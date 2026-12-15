# Precise-ring step output on the STM32G0 (`step-output "precise-ring"`)

Status: **ACCEPTED** by the user on 2026-12-14 with all four
recommendations of section 9 (DECIDED there), and with the coordinator's
review amendments of the same day (folded into sections 1 to 7; they
override the first draft, see section 3a). Slice 1 (host and simulator)
is built (section 10), slice 2 (firmware) too (section 11); slice 3
(hardware, hwtests 390 to 392) is not run.
Lific: K-736, plan K-PLAN-18.

This proposal adds a build-time selectable G0 timed step-output mode
(`step-output "precise-ring"`) that pre-renders step events in the
motion tick into a sparse cyclic ring and plays them from a minimal
`TIM2 CC1` compare interrupt. It leaves `burst`, `precise-interrupt`,
and `precise-dma` unchanged.

References: `docs/step-timing-proposal.md` (chord placement, G0 chip
facts, interrupt priorities), `docs/motion.md` ("Precise-interrupt step
output", `G0_TIMED_PERIOD`, `G0_COST`), `fw/kiseki-fw-support/src/
step_interval.rs` (`Entry`, `Filler::entry`, `PlayTiming`, `StepIo`),
and RM0444 Rev 6 (STM32G0x1 reference manual).

## 1. What it is and is not

**Is:** a fourth `step-output` option for STM32G0 boards (`btt-skr-mini-
e3-v3.0`, `btt-ebb36-v1.2`), alongside `burst`, `precise-interrupt`, and
`precise-dma`:

* **Motion tick (`SysTick`, priority 1, 5 kHz):** converts each
  moving motor's sample into an `Entry` via `step_interval::Filler::entry`
  (O(1) chord + incremental reciprocal) and stages it (up to two per
  motor and tick: fw-core's catch-up); at the tick's end merges every
  motor's staged entries in time order (*M*-way merge), groups steps of
  different motors that are due together, places DIR changes as their
  own events, keeps the pulse, least-period and DIR rules, and pushes
  ready-to-write BSRR events into a sparse SPSC cyclic ring whose `due`
  never decreases. When a tick's steps exceed an event budget, it widens
  the grouping window for that tick (coarsening): events per tick stay
  about the budget whatever the motor count. One motor's steps are never
  merged, so a hard per-motor limit remains (`Late` above it, as today).
* **Event ISR (`TIM2 CC1`, priority 0, SRAM via `tick-in-ram`):** a
  minimal ring consumer. The compare is armed a short calibration `lead`
  before each event's `due` and the ISR waits for `due` itself before the
  write (constant step latency), writes `STEP_GPIO.BSRR` active, waits
  the >= 250 ns (3 TIM2 ticks) high time, writes it inactive, and loops
  over events that are near, or arms the compare for the next one.

**Is not:**

* A wire protocol or evaluator change (`SCHEMA_HASH` and
  `kiseki-motion-eval` stay untouched; positions remain bit-exact and
  tick-exact).
* A dense 512-slot `step_ring` array or occupancy-bitmap table (Rounds A
  and B in `docs/step-timing-proposal.md` replaced that because clearing
  empty slots and scanning bitmaps in both contexts cost too much flash
  and CPU).
* A fix for Cortex-M0+ `PRIMASK` critical-section jitter (~3-11 us from
  Embassy USB/FDCAN/time-driver locks; G0 has no `BASEPRI`, only `DMA`
  or `BASEPRI` chips avoid it).
* For STM32H7 (which has `precise-dma`) or STM32F1 (not built here; F1
  has 20 KiB RAM and uses `TIM2`/`TIM3` cascaded for the 32-bit device
  tick). The H7 port is proposed in `docs/h7-precise-ring-proposal.md`
  (ACCEPTED 2026-12-14, 10 kHz tick on the H7, K-764), with a per-port STEP event format that keeps this
  one-port format as its W = 1 case.

## 2. Why this beats `precise-interrupt` and Round A/B

Measured on the SKR Mini E3 V3 (`hwtest #173`, `docs/motion.md`):

* `precise-interrupt` (`step_interval.rs`) spends **~560 cycles (70
  device ticks = 8.75 us)** per isolated step event in `TIM2 CC1`,
  capping a 4-motor SKR at **2 steps/tick = 10,000 steps/s per motor**
  (5 kHz).
* Most of those ~560 cycles come from doing scheduling inside the
  priority-0 ISR: `kick` acquire, atomic per-motor queue `take()` with
  barriers, Q.16 `due += interval`, `min_period`/DIR clamping, `active`
  bitmask / `run_many` scanning, a 1 us `lead` busy-wait on every entry,
  and per-entry `PLAY_STATS` stores.
* Round A/B's dense 100-slot BSRR table + bitmap still cost **65 device
  ticks (~520 cycles)** per ISR entry and ~10 KiB of flash because the
  ISR still scanned bitmaps and managed 8-frame transitions while the
  motion tick filled and cleared dense tables.

Moving the *M*-way merge into `SysTick` over a **sparse event ring**
eliminates both the ISR's scheduling state machine and Round A/B's dense
table clearing/scanning:

| concern | `precise-interrupt` | `precise-ring` |
|---|---|---|
| ISR work per step | pop queue, interval math, clamps, multi-motor scan, 1 us spin, pulse, stats (~560 cy, measured) | pop 1 event, wait for `due`, BSRR set, 250 ns high, BSRR reset, next compare (estimate 150-200 cy; modelled 200) |
| Motion tick work | O(1) per motor sample (~40 ticks) | `Filler::entry` per sample + merge per step (estimate 60-100 cy; modelled 100) + push per event (48 cy) |
| Empty-slot overhead | none | none (sparse ring stores actual events only) |
| Limit (SKR, 4 motors, 5 kHz) | 2 steps/tick (measured cost) | 5 steps/tick from the conservative estimates (section 5) |
| Over-budget behaviour | hard `steps_per_tick` cap | the same per-motor cap (one motor's steps are never merged); above the event budget coarsening bounds the events per tick |

## 3. Structure and data flow

Code (slice 1): `fw/kiseki-fw-support/src/step_event_ring.rs` (the
module doc states the rules) and its tests.

### Event format and SPSC ring

On the STM32G0, `STEP` pins sit on one GPIO port (`STEP_PORTS.len() ==
1`, `build.rs` enforced), while `DIR` pins may span ports (`DIR_PORTS`,
e.g. `PB` and `PC` on the SKR). Reusing `board::TIMED_BITS`,
`MIRROR_BITS`, and `DIR_MIRROR_BITS` (as `step_interval::MotorBits`):

```rust
pub struct RingEvent {
    pub due: u32,   // device tick of the write
    pub word: u32,  // STEP set word (reset = halves swapped) or DIR word
    pub port: u8,   // STEP_EVENT (0xFF) or the DIR port index
    pub steps: u8,  // motor steps in a STEP event (discard, statistics)
}
```

Stored as three words per slot. With ring capacity `N = 256`
(`RING_EVENTS`):

* **RAM:** `256 * 12 = 3072` bytes (**3 KiB**): two to three motion ticks
  of events sit in the ring at the evaluation lead, at most about 32 per
  tick (the event budget plus slack), so it is at most about a third
  full in steady state.
* **Lock-free SPSC (`EventRing<N>`):** `head` (written by the player),
  `tail` (written by the merger), `armed` (0, idle: the player found the
  ring empty and armed nothing; written by the player at the end of each
  run, and by `arm_idle` and `drop_all` with the player held off; idle is
  0 so that the `static` ring is all zero, in `.bss`), the slots
  as `[[AtomicU32; 3]; N]`. Load/store atomics only (Release on the
  publishing index store, Acquire on the other side's): **no `unsafe`**
  (the first draft's `UnsafeCell` slots are not needed; on the
  Cortex-M0+ a Relaxed atomic load or store is a plain `ldr`/`str`).
  Miri-tested on two threads (`step_event_ring::tests::ring_`).

### Motion tick (`Merger<M>`)

Runs at **5 kHz** (`G0_TIMED_PERIOD = 1600` device ticks, `LEAD_TICKS =
2`, `LEAD = 3200` ticks = 400 us).

1. **Sample intake (`stage`, from `step_timed`):** `Filler::entry`
   computes one `Entry { first, frac, interval, steps, end }` per moving
   motor sample; staged per motor, at most `STAGE` = 2 per tick (fw-core's
   `CATCH_UP`: up to two samples per motor per tick, motor by motor, each
   with its own `at`; no common window is assumed). A third is counted
   lost (InternalError), as is the excess of a sample above `i16::MAX`.
2. **Tick end (`tick_end(ring, now)`):** the expiry of old instants
   (below) on every tick; nothing staged: nothing more. Otherwise:
   * **Group window, once per tick:** the base `group` (4 ticks = 0.5 us)
     when the staged step total is within `event_budget` per staged
     window (a catch-up tick stages two windows), else `T / event_budget`
     (57 ticks on the SKR). No mid-tick change.
   * **Per-motor state across ticks:** the planned DIR level (`pin`; 0
     unknown), the last step (`last`), the earliest next step (`allowed`
     = last + `min_period`, or DIR event + `dir_setup`). Instants older
     than 2^30 ticks are forgotten at every motion tick, idle ones too
     (a long idle, a wrapped counter). Until K-802 the check ran only in
     a tick with staged steps, so an idle of 2^32 - 2^30 to 2^32 ticks
     left them looking up to 2^30 ahead.
   * **Merge loop:** each motor's next action and its earliest time:
     * DIR (the entry's direction differs from `pin`): first step time -
       `dir_setup`, and not before `last + high + dir_hold` (the hold
       after the last falling edge). Pushed as its own DIR event.
     * STEP: its ideal time (integer part of the entry's Q.16 time), not
       before `allowed`.
     The earliest action wins. A STEP event is due at `best` = that time,
     not before the last STEP event + `high + low`; every motor joins it
     whose step is due by `best + group` **and whose own `allowed` is <=
     `best`** (grouping fires early by at most the group window, never
     before a motor's least period or DIR setup). Each joined motor
     advances one step (`last = best`, `allowed = best + min_period`).
   * **Ring order is an invariant:** every event is clamped to the last
     pushed `due` (counted in `MergeStats::clamped`): a step spilling past
     its window end, a DIR action before a window start, a motor lagging
     behind the others (a catch-up sample whose window precedes events
     already pushed: it plays late by up to its lag) all stay in order.
   * **Ring full:** the first refused push ends the tick; every step not
     placed counts in `lost` (the board latches `InternalError`, as
     `precise-interrupt`).
   * **Arm from idle:** `tick_end` returns whether it pushed; the board
     then calls `EventRing::arm_idle(io, lead)` inside a short
     `cortex_m::interrupt::free` section: when `idle`, the compare is
     armed `lead` before the head event (pended if already past). A
     player armed for a later event never misses an earlier one: by the
     order invariant new events are due no earlier than its head.

### Minimal `TIM2 CC1` ISR (`RingPlayer::service`)

The handler body is `RingPlayer::service` against the existing `StepIo`
trait (counter, compare, pend, BSRR writes), so slice 2's TIM2 handler is
glue and the simulator runs the same code. Per run, up to `max_events`
(4) STEP writes:

1. Peek the head. Empty: disarm, `idle = 1`, return.
2. Target time: the event's `due`; not before the previous write plus
   `min(due - previous due, min_period)` (catch-up, below); a STEP not
   before the last falling edge plus `low`.
3. Target more than `near` (2 us) ahead: arm the compare at `target -
   lead` and return (if that instant passed while arming, play on).
4. Wait until the target (always: by a compare entry or inside the run,
   the write happens at `due` plus the same few cycles), write (DIR: its
   port's BSRR; STEP: set word, high time from a counter read after it,
   reset word), pop (`head` Release).

**`lead`** (`RingTiming::lead`) is a calibration constant: 5 device
ticks (0.6 us) by default, an ESTIMATE of the exception entry and the
code before the wait; the bench raises it against PRIMASK sections
(slice 3).

**Catch-up.** A player held off (PRIMASK) finds events already due. It
never compresses a gap between two writes below the smaller of the
planned gap and `min_period`. Because `high + low`, `high + dir_hold`
and `dir_setup` are each at most `min_period` (`RingTiming::valid`), the
sum of the compressed gaps between two actions of one motor is at least
the smaller of their planned distance and `min_period`, so every
per-motor rule the merger planned (least period, DIR setup and hold,
pulse low time) still holds on the pins.

## 3a. Review amendments (2026-12-14), as built

1. Catch-up samples: two staged entries per motor, each with its own
   window.
2. Ring order is an invariant: the merger clamps to the last pushed
   `due`, counted; property-tested at every push.
3. DIR is its own action in the merge key: due at the first step minus
   `dir_setup`, not before the last step's falling edge plus `dir_hold`.
4. Grouping fires early: a motor joins an event at `best` only if its
   own earliest allowed time is `<= best`.
5. Coarsening, simplified: grouping merges only different motors' steps;
   `group` chosen once per tick from the staged step total. One motor's
   steps are never merged, so there is a per-motor limit
   (`MAX_STEPS_PER_TICK <= event_budget`; above it the sample still plays
   in full and the board raises `Late`), and a one-motor board (EBB36)
   gains nothing from coarsening. How this stands against the user's
   decision 3: the "As built" note under it (section 9).
6. Constant step latency: `lead` constant, armed at `due - lead`, always
   waiting for `due` before the write.
7. Cost model: conservative estimates, the limit derived by `g0_ring`
   with the bounds of `g0_timed` (section 5).
8. Discard returns the exact count of steps not played (ring and staged);
   scan bound in section 4.

## 4. Stops, faults, host loss, and restart

| condition | behaviour |
|---|---|
| Triggered stop, halt, host stop, session end, `StopMotion` fault, host loss | `fw-core` stops queuing new samples; events already rendered in the ring play out (at most the lead, two ticks, plus the current one). Positions stay bit-exact; no host change. |
| Lock-out or `Shutdown` fault (`discard_steps`) | Inside `cortex_m::interrupt::free`: `RingPlayer::drop_all` (O(1): the head moved to the tail, `idle` set), the compare disarmed, `Merger::clear` (staged steps; every motor's planned DIR becomes unknown, so its next entry writes DIR first). Afterwards, unmasked, `EventRing::steps_in` counts the dropped events' steps: the exact count of steps not on the pins, as `precise-interrupt`'s discard. **Bound** (fix round, review finding 4): by reading about 100-200 cycles masked (2-3 us at 64 MHz) with four tracks, the merger's clear being most of it; hwtest 390 measures it. (Before the fix round the drop popped every event under PRIMASK: about 8-10 k cycles, 130-160 us, for a full ring.) Lock-outs do not stop the event interrupt: fw-core refuses motion afterwards. |
| `force_safe_levels` (panic, hard fault, overrun guard trip, refused tick, bootloader entry, stall supervisor), `all_off` (guard trip, bootloader entry) | Call `precise_ring::stop()` (stops the latch, then `CC1IE = false`, `NVIC::mask(TIM2)`) **before** forcing STEP pins inactive. The player never returns with STEP active. The interrupt stays stopped until reset. The boot's `safe_outputs_early` also forces the safe levels, before `start()`: the latch (`step_interval::EventIrqStop`: not started, running, stopped) ignores a stop before `start()`, and `start()` runs it once; a later `start()` is refused (delta review D1). |
| Stall supervisor, then `ClearFault` (fix round, review finding 1) | The stall supervisor's `MotionStalled` is a `StopMotion` fault that `ClearFault` clears, but its `all_off` stopped the event interrupt for good. So the motion tick's end checks the stop latch (`step_interval::EventIrqStop`): once stopped, a tick with steps handed over or events waiting drops them (`discard`) and latches `InternalError` (`INTERNAL_STEPS_LOST`) at once, instead of leaving them silently unplayed until the ring fills. The interrupt is not restarted after a stall. In effect a stall ends motion until reset in both G0 timed outputs (`precise-interrupt` had the same defect and the same fix): a motion stall on a G0 timed image now needs a reset. |
| Restart after lock-out / stop | Lock-outs and a stopped event interrupt hold until reset. After a `Shutdown` cleared by `ClearFault` (the interrupt not stopped), the next entry of each motor writes DIR first. |

## 5. Config, build surface, and safety checks

* `step-output "precise-ring"` accepted in (slice 2):
  * `crates/kiseki-config/src/parse.rs`
  * `crates/kiseki-fwbuild/src/printer.rs` (G0 only, `driven > 0`, same
    refusal phrasing as `precise-interrupt`)
  * `fw/kiseki-fw-stm32/build.rs` (`cfg(step_precise_ring)` and
    `cfg(step_precise)`; refuses non-G0, `driven == 0`, `STEP_PORTS.len()
    != 1`; adds `precise_ring` hot symbols to `RAMTEXT` under
    `tick-in-ram`)
* **Cost model (`step_event_ring::g0_ring(motors, tracks)`, built):** the
  same shape of bounds as `g0_timed`: the player's share 1/2 of the tick
  (`events * event <= share`), the whole tick 7/8
  (`tick_guard::budget`: `other + m fill + m L s + events (push + event)
  <= budget`, a merged step costing `s = step + k step_track` with `k`
  the merger's tracks, every motor slot of the board, inert ones too),
  `L <= event_budget` (one motor's steps are one event each), `L *
  min_period <= T`; `events = min(m L, event_budget + COARSE_SLACK)`,
  `event_budget = share / event - COARSE_SLACK` (28). The catch-up tick
  (two samples per motor after a held tick: `2 other + 2 m fill + 2 m L s
  + E2 push + events event`, two windows pushed, one played meanwhile) is
  bounded by 3/2 of the period, as the burst output's catch-up tick: the
  next tick then enters at most half a period late. It is above the
  guard's per-tick budget at the limit (SKR about 1 960 of 1 400), which
  is safe: one follows each held tick, the guard trips only on 8
  over-budget ticks in a row, and a trip is the safe direction.
  `G0_RING_COST`, **ESTIMATES**, deliberately conservative until `hwtest
  390` measures: `event` 25 ticks (200 cycles; an instruction count gives
  150-200), `step` 5 + `step_track` 2 per track (13 = 100 cycles per
  merged step with four tracks, the top of the 60-100 estimate; fewer than
  four tracks are counted as four until measured), `push` 6 (48 cycles),
  `fill` 40 and `other` 190 (as `G0_COST`, measured for the interval
  filler and the four-motor tick). Result (motors = tracks): **SKR (four
  motors) 5 steps per tick = 25 000 steps/s per motor** (tick 1 230 of 1
  400, catch-up tick 1 960 of 2 400, player 500 of 800), three motors 8,
  two 12, one motor (EBB36) 26, five 4, six 3, seven 2 (3 before the fix
  round's per-track term), eight 2; more tracks than moving motors lower
  it (one motor with eight tracks 22). Compile-time asserts in
  `step_event_ring.rs` keep the modelled tick within the guard's budget,
  the catch-up tick within 3/2 of the period and the player within its
  share for 1 to 8 motors and every track count; slice 2 asserts the
  board's `MAX_STEPS_PER_TICK` against it.
* **Bench telemetry (`bench-stream`):**
  * Reuses `TimingPage::StepEvents` (setting `precise_interrupt: true`)
    and `TimingPage::StepFill` for event counts, busy ticks, max run,
    lateness histogram, late steps, coarsened ticks (`merged` / `held`),
    lost steps, and fill cost; **zero wire / `SCHEMA_HASH` change**.
    `RingPlayer` keeps `step_interval::PlayStats` and publishes through
    `SharedPlayStats`; the merger's figures are `MergeStats`.
* **Test configs:** `fw/test-configs/skr-precise-ring.kdl` in the normal
  set (`scripts/check-fw.sh`), `--print` line in `scripts/check-fw-
  config.sh`, plus `full/skr-bench-precise-ring-mirror.kdl` and
  `full/ebb36-precise-ring.kdl` in `fw/test-configs/full/` to track
  EBB36's 120 KiB flash budget.

## 6. Testing on the simulator (virtual time)

* **Host unit & property tests (`fw/kiseki-fw-support/src/
  step_event_ring_tests.rs`):** every pin write of merger + player on a
  virtual counter decoded per motor: exact counts and directions; STEP
  high >= 3 ticks, low >= 3, least period 16, DIR hold and setup 8 across
  multi-motor reversals and a second DIR port; the ring order at every
  push; placement against the ideal times; seeded runs of 1 to 4 motors
  with acceleration, reversals and catch-up pairs, on time and with a
  player 5 to 20 us late; coarsening at 4 motors with unequal rates
  (events per tick within the budget plus `COARSE_SLACK`); a lagging
  motor; a third sample; a full ring; lock-out drop counts; counter wrap
  and a long idle; the limit. The `ring_` tests (model queue across the
  index wrap, two threads) are in the Miri filter (landing gate).
* **Simulator & end-to-end:** `SimStepOutput::PreciseRing(SimTimedSpec)`
  runs the real `Merger` and `RingPlayer` on the simulated counter
  (`crates/kiseki-sim/src/timed.rs`), given to STM32G0 devices only;
  `crates/kiseki-gcode/tests/integration/precise_ring.rs` runs
  `timed.rs`'s Ender 3 scenarios on it (section 10).

## 7. Costs (estimates until measured on hardware)

| item | estimate | basis |
|---|---|---|
| RAM | ~3.8 KiB (`N = 256` * 12 B + `Merger<4>` about 0.6 KiB with its `Filler` + `RingPlayer` about 100 B) | G0B1 has 144 KiB |
| Flash | ~3-5 KiB over `burst` (similar to `precise-interrupt`, no dense clearing or `Player` state machine) | Check EBB36 (120 KiB, 95% budget) in Slice 2 |
| Wire | 0 bytes (`SCHEMA_HASH` unchanged) | Reuses `StepEvents`/`StepFill` |
| CPU (ISR) | 150-200 cycles per event (modelled 25 device ticks = 3.1 us) | Estimate; `hwtest 390` measures |
| CPU (motion tick) | 60-100 cycles per merged step with four tracks (modelled 5 + 2 per track: 13 ticks) + 48 per event + ~40 ticks per motor sample | Estimate; `hwtest 390` measures |

## 8. Staged build plan

| slice | content | crates / files | size | gate |
|---|---|---|---|---|
| 1 (built) | `step_event_ring` (`EventRing`, `Merger`, coarsening, `RingPlayer`, `g0_ring` cost model, host tests) + `SimStepOutput::PreciseRing` + `kiseki-gcode` integration tests | `kiseki-fw-support`, `kiseki-sim`, `kiseki-machine` (sim option), `kiseki-gcode` | M | `scripts/check-host.sh` |
| 2 | `precise_ring.rs`, `hal.rs`/`motion.rs`/`main.rs`/`chip/g0.rs` hooks, `build.rs` + `kiseki-config` + `kiseki-fwbuild` option & refusals, `decisions.md` `unsafe` register (the `NVIC::unmask`), test configs & `--print` lines, docs (`fw/README.md`, `docs/motion.md`, `docs/dev/12-status.md`) | `fw/kiseki-fw-stm32`, `kiseki-config`, `kiseki-fwbuild`, `kiseki-board`, `fw/test-configs/`, `scripts/check-fw-config.sh`, `docs/` | M | `scripts/check-host.sh`, `scripts/check-fw-config.sh`, `scripts/check-fw.sh`, adversarial + safety-critical review |
| 3 | SKR Mini E3 V3 (`deadender.kdl`) hardware bench & driven comparison | bench + real motors | 1 session | `hwtest 390` (ISR/fill cycles & jitter, `lead`), `hwtest 391` (coarsening sweep), `hwtest 392` (driven noise/print vs `burst`) |

## 9. Decisions (user, 2026-12-14: all recommendations accepted)

1. **Mode name and `precise-interrupt` coexistence:** **DECIDED:** add `"precise-ring"` alongside `"precise-interrupt"` (keeps side-by-side comparison easy until hardware confirms `"precise-ring"` dominates).
2. **Motion tick rate:** **DECIDED:** start at **5 kHz** (`G0_TIMED_PERIOD = 1600`, matches `precise-interrupt`, doubles per-tick merge horizon and lowers fixed tick overhead).
3. **Adaptive coarsening vs hard cap:** **DECIDED:** widen `group` automatically above `EVENT_BUDGET` so high-speed travels degrade smoothly without hitting `Late` or `TickOverrun`.

   **As built (not yet met; review finding 2, 2026-12-14):** the merger
   widens `group` above the event budget as decided, but one motor's steps
   are never merged, so the per-motor limit and `Late` above it remain.
   With today's ESTIMATED costs (section 5) the tick budget, not the event
   budget, sets the advertised limit at every motor count (`m L` stays
   below the event budget of 28), so coarsening acts only above the limit,
   in a tick that already raises `Late`. Whether it earns its keep is
   decided from the costs hwtests 390 and 391 measure (K-739, K-740): they
   may raise the limit past the event budget (coarsening then acts within
   the limit), or show it should be removed. The user decides then.
4. **New `unsafe`:** **DECIDED:** accept `NVIC::unmask(TIM2)` + single-writer/single-reader `EventRing` (`UnsafeCell` with `Acquire`/`Release` indices, Miri-tested like `spsc.rs`) in `docs/decisions.md`'s `unsafe` register.

Note on decision 4 as built: decision 4 accepted an
`UnsafeCell` ring; as built the ring needs no `unsafe` (atomic slots,
section 3), so only slice 2's `NVIC::unmask(TIM2)` and the player's
owned state (as `step_events.rs`) remain for the register.

## 10. As built: slice 1 (host and simulator)

* `kiseki-fw-support::step_event_ring`: `RingEvent`, `EventRing<N>`
  (`RING_EVENTS` = 256), `Merger<M>` (`stage`, `tick_end`, `clear`,
  `MergeStats`), `RingPlayer` (`service::<S, N, IO>`, `drop_all`),
  `RingTiming` (`for_tick`, `valid`), `RingCost`, `RingLimits`,
  `G0_RING_COST`, `g0_ring`, `COARSE_SLACK` = 4. `step_interval` only
  gained crate-visible helpers (`SharedPlayStats` publish helpers,
  `note_late`, `later`); its behaviour is unchanged.
* Slice 2 glue (the picture): `BoardHal::step_timed` ->
  `merger.stage(motor, steps, Chord::from_q55(eval.chord_before_last()),
  at)`; `flush_steps` -> `if merger.tick_end(&RING, now) {
  interrupt::free(|_| RING.arm_idle(&mut Io, TIMING.lead)) }` and the
  lost-steps latch from `merger.stats.lost`; TIM2 ->
  `player().service::<STATS, RING_EVENTS, Io>(&RING, &mut Io,
  &PLAY_STATS)`; `discard_steps` -> `interrupt::free(|_|
  player().drop_all(&RING) + merger.clear())`; `step_lead` = `LEAD_TICKS
  * MOTION_TICK_TICKS`; the advertised limit `g0_ring(moving
  motors).steps_per_tick` and the merger's budget its `event_budget`.
* Simulator: `SimStepOutput::PreciseRing(SimTimedSpec)` (the
  `handler_late` delays every player entry), STM32G0 devices only
  (`firmware_step_output`; other chips get burst), the limit from
  `g0_ring` for the driven motors (`firmware_step_limit`: SKR 5), the
  5 kHz motion tick; statistics in `TimedStats::ring` (`MergeStats`) and
  `TimedStats::play`.
* End to end (`kiseki-gcode` `precise_ring::*`, Ender 3 at 5 kHz):
  bit-exact positions; every step in its sample's window; worst error
  against the ideal cubic 0.4 us at one step per tick or more and 7.1 us
  at the slowest steps checked (the chord bound); X cruise intervals
  within one device tick of 125 us; no step lost, no clamp, no coarsened
  tick, at most 5 events per tick and 11 in the ring; a player 20 us late
  plays every step at most its lateness less `lead` late; halt plays
  out, lock-out drops and counts exactly.
* Host figures (`step_event_ring_tests.rs`): on time, worst step 16
  ticks (2 us, a least-period clamp at a sample boundary) late and 4
  (the group) early; a player 5 to 20 us late adds at most 39 ticks
  beyond its lateness; coarsened ticks at 4 motors with 42 to 54 steps
  per tick: at most 21 events per tick (budget 28).

## 11. As built: slice 2 (firmware)

* `fw/kiseki-fw-stm32/src/precise_ring.rs`: `RING` (`EventRing<256>`,
  `.bss`), `PLAYER` (`RingPlayer` in an owned `UnsafeCell`, as
  `step_events.rs`), the TIM2 handler (`RingPlayer::service` against the
  same `StepIo` as precise-interrupt), `start` (CC1IE, `NVIC::unmask`),
  `stop`, `discard`, `TimedOut` (the motion tick's side in `BoardHal`:
  `push` -> `Merger::stage`, `tick_end` -> `Merger::tick_end` and
  `arm_idle` under PRIMASK, the lost-step latch, `discard`, the bench's
  statistics and fill cost), `LIMITS` = `g0_ring(available motors)`,
  `LEAD` = two motion ticks. Compile-time asserts as `step_events.rs`
  (limit = `MAX_STEPS_PER_TICK` outside bench images, handler within its
  share, tick within the guard's budget, one STEP port, timing valid) plus
  the limit within the event budget and the merger constructible.
* The board glue shared with precise-interrupt is under a new cfg
  `step_event_irq` (either G0 timed output) and reaches the mode's module
  as `crate::step_irq` (a `use ... as` in `main.rs`): `hal.rs`
  (`force_safe_levels`, `all_off`, `step_lead`, `step_timed`,
  `flush_steps`, `discard_steps`, `timed_tick_end`, the bench words),
  `motion.rs` (5 kHz tick, `start` before SysTick, the player's busy time
  out of the tick's own cost, the lost-step latch), `chip/g0.rs` (the
  priority scheme). The precise-interrupt image is the same code as
  before (only the cfg and path names changed).
* Build: `step-output "precise-ring"` in `kiseki-config` (parse),
  `kiseki-fwbuild` (refused off the G0 at the option's line, the
  no-driven-motor refusal shared), `build.rs` (`cfg(step_precise_ring)`,
  `step_event_irq`, `step_precise`; refusals off the G0, with no driven
  motor, with STEP on more than one port; `MAX_STEPS_PER_TICK` from
  `g0_ring`; `RAMTEXT_RING` under `tick-in-ram`: `TIM2`,
  `step_timed_out`, `Merger::tick_end`, `recip_change`).
  `fw/check-tick-code.sh` bounds them on the SKR image.
* Slice 1 changed for the hardware: the ring's idle word became `armed`
  (0 idle) so the static ring needs no 3 KiB load image in flash;
  `Merger::tick_end` is `#[inline(never)]` (one function for the
  `tick-in-ram` list and the code bound); the budget test multiplies with
  `wrapping_mul` (`saturating_mul` called a 64-bit multiply helper on the
  M0+) and `Merger::new` refuses a budget above the period.
* Bench words (no wire change): `fw/README.md` "Precise-ring step output".
* Sizes (2026-12-14): SKR image 136 532 bytes of flash (precise-interrupt
  137 308, burst 132 744), static RAM 41 088 (precise-interrupt 37 664);
  EBB36 90 428 bytes (73.6 % of 122 880, budget 95 %; burst 87 084). No
  compile-out for one motor was needed.
* Test configs: `skr-precise-ring` (normal set, clippy and tick-code),
  `full/skr-bench-precise-ring-mirror`, `full/ebb36-precise-ring`,
  `refusals/h7-precise-ring.options.kdl` (build.rs's own refusal,
  `check-fw.sh full`).

## 12. As built: review fix round (2026-12-14)

The review (`precise-ring-slices-1-2.md`, 2 major, 6 minor, 6 notes)
changed:

* A stopped event interrupt is loud (finding 1, section 4's stall row),
  in both G0 timed outputs: `stop()` sets `step_interval::EventIrqStop`;
  `TimedOut::tick_end` drops what is handed over or waiting once stopped
  and latches `InternalError` at once.
* Decision 3's "As built" note (finding 2); the coarsening's
  `COARSE_SLACK` is documented as an observation from its own test, not a
  bound (note 13).
* The lock-out drop is O(1) under PRIMASK, the count taken afterwards
  (finding 4; section 4).
* The cost model grows with the merger's tracks and bounds the catch-up
  tick (findings 6 and 7; section 5): the limits of one to six and eight
  motors are unchanged, seven motors 2 (was 3), more tracks than motors
  lower.
* Tests: the armed word's polarity (finding 3), a stopped player
  (finding 1), a jittered player with spurious entries preempting the
  merge, one to four motors just under their limits (finding 8), the
  stop latch, the per-track and catch-up limits.
* The run length's DIR writes (note 10) and the `lead` against the
  instruction path (note 12) are stated in `RingTiming`; notes 11 and 14
  are K-744.
* Delta review D1 (2026-12-14): the boot's `safe_outputs_early` stop set
  the first latch for good, so no timed move could run; `EventIrqStop`
  now has the boot order (not started, running, stopped; a stop before
  `start()` ignored, a second `start()` refused), host-tested; the glue
  only calls it.
* Sizes after the fix round: SKR image 137 660 bytes of flash (static
  RAM 41 176), EBB36 90 724 (73.8 % of 122 880).
