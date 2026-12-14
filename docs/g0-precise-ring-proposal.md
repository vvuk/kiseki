# Precise-ring step output on the STM32G0 (`step-output "precise-ring"`)

Status: **ACCEPTED** by the user on 2026-12-14 with all four
recommendations of section 9 (DECIDED there). Not yet built. Lific:
K-736, plan K-PLAN-18.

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
  (O(1) chord + incremental reciprocal), merges active motors in time
  order (*M*-way merge), groups coincident steps, enforces pulse and
  DIR clamps, and pushes ready-to-write BSRR events into a sparse SPSC
  cyclic ring. When a tick's events exceed an event budget, it widens the
  grouping window for that tick (graceful coarsening toward bursts) so
  high-speed travels fit without hitting a hard low speed wall or tripping
  `TickOverrun`.
* **Event ISR (`TIM2 CC1`, priority 0, SRAM via `tick-in-ram`):** a
  minimal ring consumer. It fires directly at each event's `due` tick
  (no 1 us `lead` busy-wait on entry), writes `STEP_GPIO.BSRR` active,
  re-arms `TIM2.CCR1` for the next event while the >= 250 ns (3 TIM2
  ticks) pulse-high time elapses, writes `STEP_GPIO.BSRR` inactive, and
  loops up to a bounded count when the next event is already near.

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
  tick).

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

| concern | `precise-interrupt` | `precise-ring` (PROPOSED) |
|---|---|---|
| ISR work per step | pop queue, interval math, clamps, multi-motor scan, 1 us spin, pulse, stats (~560 cy) | pop 1 event, BSRR set, re-arm CCR1 during 250 ns high, BSRR reset (~80-120 cy est.) |
| Motion tick work | O(1) per motor sample (~40 ticks) | `Filler::entry` + *M*-way merge over active motors (~25-35 cy/step est.) |
| Empty-slot overhead | none | none (sparse ring stores actual events only) |
| Over-budget behaviour | hard `steps_per_tick` cap (10k/s on SKR) | adaptive `group` widening in SysTick; high-speed travels degrade smoothly |

## 3. Structure and data flow

### Event format and SPSC ring

On the STM32G0, `STEP` pins sit on one GPIO port (`STEP_PORTS.len() ==
1`, `build.rs` enforced), while `DIR` pins may span ports (`DIR_PORTS`,
e.g. `PB` and `PC` on the SKR). Reusing `board::TIMED_BITS`,
`MIRROR_BITS`, and `DIR_MIRROR_BITS`:

```rust
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RingEvent {
    /// Device tick (8 MHz TIM2) at which the write is due.
    pub due: u32,
    /// BSRR word to write (STEP set word, or DIR word on `port`).
    pub word: u32,
    /// `0xFF` for STEP (reset word is `word.rotate_left(16)`),
    /// otherwise index into `DIR_GPIO[port]`.
    pub port: u8,
}
```

`sizeof::<RingEvent>() == 12` bytes. With ring capacity `N = 256`
(PROPOSED, power of two):

* **RAM:** `256 * 12 = 3072` bytes (**3 KiB**), comfortably covering
  `LEAD_TICKS = 2` ticks (400 us) of lookahead plus an event budget of
  up to ~50-64 events/tick without filling.
* **Lock-free SPSC (`EventRing<N>`):**
  * `head: AtomicU32` (written by `TIM2`, read by `SysTick`)
  * `tail: AtomicU32` (written by `SysTick`, read by `TIM2`)
  * `armed: AtomicU32` (`0` = ISR idle, `1` = CCR1 armed; written by
    `TIM2` on idle/arm, read/armed by `SysTick` via `arm_idle`)
  * `slots: [UnsafeCell<RingEvent>; N]` wrapped in a `Sync` cell (the
    exact single-writer/single-reader discipline of `spsc.rs`, Miri-tested
    on host; Cortex-M0+ uses native `load`/`store` with `Acquire`/
    `Release`, zero RMW/CAS).

### Motion tick (`Merger<M>`)

Runs at **5 kHz** (`G0_TIMED_PERIOD = 1600` device ticks, `LEAD_TICKS =
2`, `LEAD = 3200` ticks = 400 us; PROPOSED).

1. **Sample intake (`step_timed`):** `step_interval::Filler::entry`
   computes one `Entry { first, interval, count, dir, end }` per moving
   motor sample and stages it in `Merger::pending[m]` (at most `M <= 8`
   entries, O(1)).
2. **Tick end (`tick_end`):** if no motor has a pending entry and no
   carry remains, do nothing (idle cost: one zero-mask check). Otherwise:
   * Read `now = TIM2.CNT`. Any motor action clamped into the past moves
     to `>= now + AHEAD_TICKS` (e.g. `16` ticks = 2 us; late count
     tracked, never dropped).
   * Maintain per-motor state across ticks: `last_step: u32`, `last_dir:
     i8`, `next_allowed: u32` (so `min_period`, `dir_hold`, and
     `dir_setup` hold cleanly across tick boundaries and late ticks).
   * **Adaptive event budget (PROPOSED):** let `group` start at
     `timing.group` (4 ticks = 0.5 us). Count total steps across active
     entries; if the step count exceeds `EVENT_BUDGET` (or when
     emitted events reach `EVENT_BUDGET`, e.g. 48 events per 200 us
     tick, ~240k IRQs/s peak), double `group` (`4 -> 8 -> 16 -> 32 ->
     ...` ticks, capped at `T` or `min_period`-spaced burst) for the
     remaining steps of this tick.
   * **M-way merge loop:** pick the active motor with the smallest
     `due` (at most `M` comparisons, `M <= 4` on SKR, `M = 1` on EBB36):
     * If `dir != last_dir`: enforce `dir_at >= last_step + dir_hold`
       (and `>= now + AHEAD_TICKS`), emit a DIR `RingEvent`, advance that
       motor's `due` to `>= dir_at + dir_setup`, and continue.
     * Otherwise: collect every active motor whose `due <= best + group`
       into one `step_set` BSRR mask (`OR`), emit one STEP `RingEvent` at
       `best`, advance each included motor (`step += 1`, `next_due =
       max(ideal + interval, best + min_period)`), and repeat until all
       entries for the tick are drained or the ring has no free space.
   * **Ring full:** if `tail - head == N` (e.g. `TIM2` held off beyond
     capacity), count unplaced steps in `lost` and latch `InternalError`
     (same contract as `precise-interrupt`).
   * **Arm from idle:** publish `tail` (`Release`), then if `armed == 0`
     enter a short `cortex_m::interrupt::free` section (~15 instructions)
     to re-check `armed` and write `TIM2.CCR1 = first_due` (or pend
     `TIM2` if `first_due <= now`).

### Minimal `TIM2 CC1` ISR (`precise_ring.rs`)

Placed in `.rwtext` under `tick-in-ram` (`build.rs`):

1. Load `h = head` and `t = tail` (`Acquire`). If `h == t`: store
   `armed = 0`, clear `CC1IF`, return.
2. Read `ev = slots[h & (N - 1)]`, advance `h = h + 1`.
3. If `ev.port != 0xFF` (DIR event): wait until `now >= ev.due` (only if
   entered early), write `DIR_GPIO[ev.port].BSRR = ev.word`, update
   `head` (`Release`), and peek next event to loop or arm `CCR1`.
4. If `ev.port == 0xFF` (STEP event):
   * Ensure `now - last_low >= timing.low` (3 ticks) and `now >= ev.due`
     (with NO intentional 1 us `lead` busy-wait on entry).
   * Write `STEP_GPIO.BSRR = ev.word`, record `t_set = TIM2.CNT`, store
     `head` (`Release`).
   * **Overlap pulse high with next-event arm:** while the >= 3-tick
     (250-375 ns) STEP high pulse runs, check if `h != t`:
     * If `h == t`: store `armed = 0`, disarm `CC1IF`, finish waiting
       until `TIM2.CNT - t_set >= 3`, write `STEP_GPIO.BSRR =
       ev.word.rotate_left(16)`, record `last_low`, return.
     * If `next.due` is within `near` (e.g. 16 ticks = 2 us) and
       `pulses < max_pulses`: finish waiting until `t_set + 3`, write
       `STEP_GPIO.BSRR = ev.word.rotate_left(16)`, record `last_low`,
       and loop on `next` without leaving the ISR.
     * Otherwise: write `TIM2.CCR1 = next.due`, clear `CC1IF`, check
       `(next.due - TIM2.CNT) <= 0` (race caught -> finish pulse-low and
       loop instead of exiting!). Finish waiting until `t_set + 3`, write
       `STEP_GPIO.BSRR = ev.word.rotate_left(16)`, record `last_low`,
       return.

Notice that reading the next event, writing `CCR1`, and clearing `CC1IF`
already take ~16+ cycles (~250 ns at 64 MHz), so the pulse-high spin loop
is 0-1 iterations on almost every event.

## 4. Stops, faults, host loss, and restart

| condition | behaviour |
|---|---|
| Triggered stop, halt, host stop, session end, `StopMotion` fault, host loss | `fw-core` stops queuing new samples; events already rendered in the sparse ring play out cleanly (at most `LEAD_TICKS` = 2 ticks = 400 us). Positions stay bit-exact and tick-exact; no host change. |
| Lock-out or `Shutdown` fault (`discard_steps`) | Inside `cortex_m::interrupt::free`: disarm `CCR1`, count unplayed STEP events in `[head..tail)` plus any staged steps in `Merger`, set `head = tail`, `armed = 0`, reset `Merger` state. On a recoverable `Shutdown` (not a lock-out), `TIM2` stays enabled so `ClearFault` can resume. |
| `force_safe_levels`, panic, hard fault, overrun guard trip, `all_off` | Call `precise_ring::stop()` (`CC1IE = false`, `NVIC::mask(TIM2)`) **before** forcing STEP pins inactive. |
| Restart after lock-out / stop | Lock-outs hold until reset (unchanged). After a `Shutdown` cleared by `ClearFault`, the next `tick_end` arms cleanly from `last_dir = 0` (first step re-emits DIR). |

## 5. Config, build surface, and safety checks

* `step-output "precise-ring"` accepted in:
  * `crates/kiseki-config/src/parse.rs`
  * `crates/kiseki-fwbuild/src/printer.rs` (G0 only, `driven > 0`, same
    refusal phrasing as `precise-interrupt`)
  * `fw/kiseki-fw-stm32/build.rs` (`cfg(step_precise_ring)` and
    `cfg(step_precise)`; refuses non-G0, `driven == 0`, `STEP_PORTS.len()
    != 1`; adds `precise_ring` hot symbols to `RAMTEXT` under
    `tick-in-ram`)
* **Cost model (`g0_ring(motors)` in `fw-support`):**
  * Initial conservative `RingCost` fitted from estimates until `hwtest
    390` measures real hardware cycles; compile-time `const _` assertions
    in `precise_ring.rs` verify `MAX_STEPS_PER_TICK` fits within
    `tick_guard::budget(G0_TIMED_PERIOD)` (`1400` ticks) and `min_period`.
  * With adaptive coarsening, `MAX_STEPS_PER_TICK` can be advertised
    higher than `precise-interrupt`'s 2 steps/tick (PROPOSED: e.g. 12
    steps/tick = 60,000 steps/s at 5 kHz, or 25 for 1 motor, bounded by
    worst-case coarsened fill + `EVENT_BUDGET` ISR share inside 7/8 of
    1600 ticks).
* **Bench telemetry (`bench-stream`):**
  * Reuses `TimingPage::StepEvents` (setting `precise_interrupt: true`)
    and `TimingPage::StepFill` for event counts, busy ticks, max run,
    lateness histogram, late steps, coarsened ticks (`merged` / `held`),
    lost steps, and fill cost—**zero wire / `SCHEMA_HASH` change**.
* **Test configs:** `fw/test-configs/skr-precise-ring.kdl` in the normal
  set (`scripts/check-fw.sh`), `--print` line in `scripts/check-fw-
  config.sh`, plus `full/skr-bench-precise-ring-mirror.kdl` and
  `full/ebb36-precise-ring.kdl` in `fw/test-configs/full/` to track
  EBB36's 120 KiB flash budget.

## 6. Testing on the simulator (virtual time)

* **Host unit & property tests (`fw/kiseki-fw-support/src/
  step_ring_event_tests.rs`):**
  * Exact step counts per motor across steady, accelerating, reversing,
    and catch-up streams.
  * Pulse-rule checker (`Decoder` / pin trace): STEP high >= 3 ticks,
    low >= 3 ticks, `min_period >= 16` ticks, `dir_hold >= 8` ticks,
    `dir_setup >= 8` ticks across multi-motor reversals and SKR's cross-
    port DIR (`PC5`).
  * Multi-motor grouping within `group` and adaptive coarsening under
    high step rates (counts exact, events <= `EVENT_BUDGET`).
  * Ring wrap across `u32` and `N = 256` boundaries, ring-full `lost`
    accounting, late-fill clamping (`now + AHEAD`), and `discard` exact
    dropped-step counts.
  * Miri test on `EventRing` (two-thread SPSC push/pop + wrap) during
    landing gate.
* **Simulator & end-to-end (`crates/kiseki-sim`, `crates/kiseki-gcode/
  tests/integration/`):**
  * `SimStepOutput::PreciseRing(SimRingSpec)` driving the real `Merger` +
    simulated `TIM2` player on the virtual clock.
  * End-to-end Ender 3 print & homing scenarios comparing final and
    tick-boundary positions bit-exact against `Burst`, verifying sub-tick
    chord accuracy at print speeds and adaptive coarsening at fast
    travel speeds.

## 7. Costs (estimates until measured on hardware)

| item | estimate | basis |
|---|---|---|
| RAM | ~3.3 KiB (`N = 256` * 12 B + `Merger<4>` state) | G0B1 has 144 KiB |
| Flash | ~3-5 KiB over `burst` (similar to `precise-interrupt`, no dense clearing or `Player` state machine) | Check EBB36 (120 KiB, 95% budget) in Slice 2 |
| Wire | 0 bytes (`SCHEMA_HASH` unchanged) | Reuses `StepEvents`/`StepFill` |
| CPU (ISR) | ~80-120 cycles (~10-15 device ticks = 1.25-1.9 us) per event | Estimate; `hwtest 390` measures |
| CPU (motion tick) | ~25-35 cycles/step merge + ~40 ticks/motor sample | Estimate; `hwtest 390` measures |

## 8. Staged build plan

| slice | content | crates / files | size | gate |
|---|---|---|---|---|
| 1 | `step_ring_event` (`EventRing`, `Merger`, adaptive `group`, `RingPlayer`, `g0_ring` cost model, host tests) + `SimStepOutput::PreciseRing` + `kiseki-gcode` integration tests | `kiseki-fw-support`, `kiseki-sim`, `kiseki-machine` (sim option), `kiseki-gcode` | M | `scripts/check-host.sh` |
| 2 | `precise_ring.rs`, `hal.rs`/`motion.rs`/`main.rs`/`chip/g0.rs` hooks, `build.rs` + `kiseki-config` + `kiseki-fwbuild` option & refusals, `decisions.md` `unsafe` register, test configs & `--print` lines, docs (`fw/README.md`, `docs/motion.md`, `docs/dev/12-status.md`) | `fw/kiseki-fw-stm32`, `kiseki-config`, `kiseki-fwbuild`, `kiseki-board`, `fw/test-configs/`, `scripts/check-fw-config.sh`, `docs/` | M | `scripts/check-host.sh`, `scripts/check-fw-config.sh`, `scripts/check-fw.sh`, adversarial + safety-critical review |
| 3 | SKR Mini E3 V3 (`deadender.kdl`) hardware bench & driven comparison | bench + real motors | 1 session | `hwtest 390` (ISR/fill cycles & jitter), `hwtest 391` (adaptive coarsening sweep), `hwtest 392` (driven noise/print vs `burst`) |

## 9. Decisions (user, 2026-12-14: all recommendations accepted)

1. **Mode name and `precise-interrupt` coexistence:** **DECIDED:** add `"precise-ring"` alongside `"precise-interrupt"` (keeps side-by-side comparison easy until hardware confirms `"precise-ring"` dominates).
2. **Motion tick rate:** **DECIDED:** start at **5 kHz** (`G0_TIMED_PERIOD = 1600`, matches `precise-interrupt`, doubles per-tick merge horizon and lowers fixed tick overhead).
3. **Adaptive coarsening vs hard cap:** **DECIDED:** widen `group` automatically above `EVENT_BUDGET` so high-speed travels degrade smoothly without hitting `Late` or `TickOverrun`.
4. **New `unsafe`:** **DECIDED:** accept `NVIC::unmask(TIM2)` + single-writer/single-reader `EventRing` (`UnsafeCell` with `Acquire`/`Release` indices, Miri-tested like `spsc.rs`) in `docs/decisions.md`'s `unsafe` register.
