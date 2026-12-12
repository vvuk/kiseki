# K-697: where 25 steps per tick caps or sizes something

Survey only; nothing here was changed for more than 25. Question: what
would `steps-per-tick-limit` up to 100 cost, per step-output mode and chip.

Terms: HARD = physical or structural (timer rate, ring length, field
width); POLICY = a chosen number that can move. "25" is a pulse rule only
where one slot is one ring word (precise-dma): `MIN_PERIOD` 2 slots, so a
motion tick of S slots holds S / 2 steps. In burst output one slot is one
whole step (both waits, STEP high and low, 3 + 3 device ticks, are inside
the slot, `step.rs:44-60`; fitted 1 us per slot, hwtest #73), so burst is
bounded by slot cost, not by a 2-slot rule.

**Decision (user, 2026-12-12):** the range stays 1..=25 on every mode, with
no per-mode table; the hash salt was renamed with the option. The per-mode
table recommended in sections 3 and 4 is not built.

## 1. The origin of 25, per mode and chip

| mode, chip | tick | slot | steps/tick by pulse rule | 100 reachable by pulse rule? |
|---|---|---|---|---|
| burst, G0B1 | 10 kHz, 100 us | 1 us (8 device ticks) | 100 us / 0.5 us = 200 (one slot is a whole step, so slot cost bounds it below 100: 1 us per slot, the slot loop alone is the whole tick at 100) | not by the pulse rule; slot cost stops it below 100; 25 is `step::MAX_STEPS_PER_TICK`, a POLICY ("PROPOSED 25") |
| burst, H723/H750 | 20 kHz, 50 us | 1 us | 50 us / 0.5 us = 100, bounded by slot cost (1 us per step: 50 at most) | not by the pulse rule; slot cost; 25 is POLICY |
| burst, F103 | as G0 burst | | as G0 burst | as G0 burst |
| precise-interrupt, G0B1 | 5 kHz, 200 us | 2 us least period (`PlayTiming`) | 100 | yes by the pulse rule; the cost model stops it far lower (see 2) |
| precise-dma, H7 | 20 kHz, 50 us | 1 us | `H7_TICK_SLOTS / MIN_PERIOD` = 25 | NO, HARD at 25 (one ring word per slot, 2 slots per step) |
| RP2040 (Eddy USB) | | | no step output: advertises `max_steps_per_tick: 0` (`fw/kiseki-fw-rp/src/main.rs:221`) | not applicable |

So 100 is above the hard bound on precise-dma (25, the 2-slot rule), and
above what slot cost allows on burst (G0/F103: the tick is 100 slots, the
loop alone fills it; H7: 50 slots per tick). Precise-interrupt (G0, 200 us
tick) reaches 100 by the pulse rule, the cost model stops it far lower.
Only precise-dma has a hard 25.

## 2. Places that cap or size on 25 / MAX_STEPS_PER_TICK

### Firmware

| where | what it bounds | kind | cost of 100 |
|---|---|---|---|
| `fw/kiseki-fw-support/src/step.rs:61` `MAX_STEPS_PER_TICK = 25` | cap of every burst build; `max_steps_per_tick()` (l.159, 169, 410, 425) never advertises more; the build.rs bench range uses it (`build.rs:1080`) | POLICY on burst (slot cost bounds it, not a pulse rule) | change the const per chip; burst slot loop at N slots costs N us of the 100 us tick (G0: 100 slots = the whole tick) so only `TickOverrun` (the tick-cost guard) trips, never useful |
| `step.rs:1082-1089` (tests) | asserts rate 250 000 and 500 000 steps/s at 25 | tests | move with the const |
| `fw/kiseki-fw-support/src/step.rs` `G0_BURST_COST` tables (l.293, 1116-1150) | cost model figures at 25 | model | none (derived; the bench image bypasses the model) |
| `fw/kiseki-fw-support/src/step_ring.rs:1228` `H7_TICK_SLOTS = 50`, `MIN_PERIOD = 2` (l.82), `RingLimit::derive` `pulse = tick_slots / MIN_PERIOD` (l.1185) | precise-dma pulse bound = 25 | HARD (the DMA writes one BSRR word per 1 us slot; one STEP needs 2 words) | cannot be raised without a slower/longer slot: 100 would need 200 slots per tick = a 200 us tick (5 kHz) or a different tick rate: a design change, not a limit change |
| `step_ring.rs:63` `RING = 512` words (2 KiB per ring, up to `MAX_RINGS` 5) | the ring's horizon (512 slots = ~10 ticks at 50 slots) | HARD for RAM | 25 steps = 50 slots per tick per motor-port; ring holds the whole horizon, so a larger N would not by itself overflow it (writes are slot-timed) but is moot above 25 |
| `fw/kiseki-fw-stm32/src/precise_dma.rs:129-134` (this change) | bench-image assert 1..=25 | HARD (pulse rule) | keep at 25; it is the build.rs refusal that must name the reason |
| `fw/kiseki-fw-support/src/step_interval.rs:2092-2108` `Limits::derive` | G0 timed: `cap = period / min_period` = 200 us / 2 us = 100, and an explicit `n > 127` (l.2105) | cap 100 HARD (pulse), 127 = wire | the cost model limits it far below (`entry` ~70 device ticks per step, handler share 1/2 of 1600 ticks => about 5-12 steps/tick); a bench override bypasses the model, `TickOverrun` (the tick-cost guard) trips |
| `step_interval.rs:386` `Entry.steps: i16` | steps per entry | HARD at 32767 | none for 100 |
| `step_interval.rs:116` `QUEUE = 4` entries per motor | queue depth in entries, independent of steps per entry | structural | none (entries carry the count; RAM unchanged) |
| `fw/kiseki-fw-stm32/src/step_events.rs:81` (this change) | bench-stream assert, was equality with `LIMITS` | policy | none |
| `fw/kiseki-fw-stm32/src/hal.rs:1746, 1800, 1842` | the sample guard: steps > `board::MAX_STEPS_PER_TICK` => `overrun` => `Late` StopMotion (on a bench image its threshold is the bench N) | threshold = N | stays |
| `fw/kiseki-fw-stm32/src/main.rs:437, 456` | advertised `max_steps_per_tick as u8` and its rate figure | wire u8 | fine up to 255 |
| `fw/kiseki-fw-support/src/step.rs` `emit`'s run list, `pending: [i32; M]`, `counts: [u32; M]` | per-motor counts | sized by motors, not steps | none |

No firmware buffer is sized from the step count (rings by slots,
queues by entries, burst by motors), so RAM does not grow with N in any
mode: the costs of a larger N are tick time (burst: N us per tick, the
slot loop; timed: handler share; dma: fill cost, about 175 cycles per step)
and the pulse rule above.

### Wire, evaluator, host

| where | what it bounds | kind | cost of 100 |
|---|---|---|---|
| `crates/kiseki-proto/src/lib.rs:136` `max_steps_per_tick: u8` | advertised limit | wire u8 (255) | none; no SCHEMA_HASH change |
| `crates/kiseki-motion-eval/src/lib.rs:135` `D1_LIMIT = 127 << FRAC_BITS` ("also bounds the steps emitted per sample to 128") | the evaluator's per-sample delta, host and device bit-exact | HARD for the wire contract: a segment cannot carry more than 127 microsteps per tick | 100 fits under 127; going beyond 127 changes the evaluator and `SCHEMA_HASH` |
| `crates/kiseki-machine/src/machine.rs:3861` `step_cap` clamp(0.5, 120.0), minus 0.05 margin | the planner's microsteps per tick for a device limit | POLICY (below the wire's 127) | 100 passes: the planner then plans up to 99.95; irrelevant to bench streams |
| `crates/kiseki-machine/src/machine.rs:3841`, `measure.rs:276`, `queue.rs:1760`, `guard.rs:551`, `homing.rs:993` | the step-rate check, shaping, queue and homing speeds from `step_cap` | derived | follow the advertised limit; no change |
| `crates/kiseki-sim/src/lib.rs:47` `SIM_MAX_STEPS_PER_TICK = 25` | the simulator's default | POLICY | tests only; `sim.rs:729-738` fall back to it |
| `crates/kiseki-device/src/bench.rs:122, 125, 291-325, 1285, 1608-1623, 2251, 2356` | `--steps`, `--from` are `u8`; profiles sweep up to `caps.max_steps_per_tick` | none (u8 255) | `--profile s/c` already sweeps to the advertised limit; nothing capped at 25 |
| `kiseki-fwbuild` / `kiseki-board` | the option is a free string; the 1..=25 range is checked only in `fw/kiseki-fw-stm32/build.rs:1080` via `step::MAX_STEPS_PER_TICK` | policy | one place to change |
| `docs`: `fw/README.md` (limit section), `docs/h7-dma-step-output-proposal.md`, `docs/motion.md:365`, `docs/dev/11-build-system.md` | prose says 1..=25 | docs | edit |

## 3. What raising the range to 100 would mean

* Host and wire: nothing blocks it. `u8` fields, D1 limit 127, planner clamp 120. No
  SCHEMA_HASH change as long as N <= 127.
* Precise-dma (H7): HARD 25. 26..=100 must be refused at build time:
  "a 1 us slot holds a 2-slot STEP, so a 50 us tick plays at most 25".
  H7 burst is not a 2-slot case: one slot is a whole step, bounded by slot
  cost (50 us tick / 1 us).
* Burst on G0B1 / F103: bounded by slot cost, not a 2-slot rule (the loop
  takes N us of the 100 us tick; `TickOverrun` trips well before 100).
* Precise-interrupt on G0B1: pulse bound 100, the build range could be 1..=100; the
  cost model puts the real limit at a handful, the guard trips low (the
  intended outcome of a sweep).
* RAM: none per mode (nothing is sized by steps per tick).
* Tick time: burst, N us per tick; timed, N x ~70 device ticks of handler per motor
  per tick; dma, ~175 cycles per step on the fill (100 steps x 3 motors
  = 52 500 cycles, more than the 20 000-cycle tick: `TickOverrun` trips).
* If a per-mode bound is wanted in `build.rs`: a small table
  (mode, chip family) -> bound {burst: slot cost (about 100 on G0/F1,
  about 50 on H7), precise-interrupt: 100, precise-dma: 25}. NOT built:
  the user decided 2026-12-12 to keep 1..=25 everywhere.
  This is about ten lines in `build.rs` plus `fw/README.md`; the
  const `step::MAX_STEPS_PER_TICK` stays the normal-image policy.

## 4. Verdict

The user's wish (100) is physically possible only on precise-interrupt by
the pulse rule; precise-dma is hard at 25 and burst is bounded by slot
cost. Decision of 2026-12-12: the range stays 1..=25 on every mode, no
per-mode table. A per-mode table would be about ten lines in `build.rs`;
no firmware buffer or constant needs change for it.

## Fix round

* Finding 1: `bench_key` (`--set` and a test config's `set`) consults
  `build_options::REMOVED` first: `--set burst-limit=N` now says "was
  removed, renamed `steps-per-tick-limit`". Tests: `tool.rs`
  `argument_errors_say_what_is_wrong`, the `testcfg.rs` error table.
* Finding 2: Lific K-160, K-219, K-237 are for the coordinator.
* Finding 3: burst bounds corrected above; the 2026-12-12 decision recorded.
* Finding 4: `step_events.rs` asserts the advertised
  `board::MAX_STEPS_PER_TICK`; `precise_dma.rs` spells the bound
  `H7_TICK_SLOTS / step_ring::MIN_PERIOD`.
* Finding 5: `TickOverrun` (the motion tick's cost guard) named in
  `fw/README.md`, the test config and the h7 proposal. Older "overrun
  guard" wording (`12-status.md`, h7 proposal bench results) predates the
  branch and is left.
* Finding 6: not changed (pre-existing, RP2040 has no step output).
* Checks: `check-fw.sh full` 4m 45s; `check-fw-config.sh` 11 s;
  `check-host.sh` 1m 45s total (test-quick 1m 41s); all passed.
* Commits: vznttyzlzrwv 35f4e221, ztkpqokrqoqq ff716f0b (bookmark `k697`),
  base `main` ec92be91, nothing conflicted.
