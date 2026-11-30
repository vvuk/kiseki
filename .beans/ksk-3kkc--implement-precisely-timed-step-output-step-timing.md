---
# ksk-3kkc
title: Implement precisely timed step output (step-timing proposal, accepted 2026-11-29)
status: in-progress
type: feature
priority: high
created_at: 2026-11-30T02:41:04Z
updated_at: 2026-11-30T04:46:50Z
---

Implements docs/step-timing-proposal.md (accepted with all section 8 recommendations; G0 tick 10 kHz). Migration plan section 7. Rounds: (A) steps 2+3: fw-support placement (chord, reciprocal), per-tick event table, merging and budget, DIR clamps, late fill, host property tests; fw-core evaluates one tick ahead, StepOutput carries fraction and d1, simulator records sub-tick step times, e2e checks. (B) step 4: G0 TIM2-compare event interrupt behind a build option, priorities 0 events / 1 M / 2 H+HAL, bench profiles, mirror STEP bits on EXP1 header pins (PB5/PB8/PB9) for the logic analyser. (C) driven motors comparison, timed output default, 10 kHz. (D) H723 DMA playback with dead-man, EBB36. Related: ksk-afus (step-limit profile fails; the event budget replaces the 25 steps/tick limit), ksk-dhie.

## Progress

- [x] Round A: fw-support placement (chord, reciprocal), event frames and player, merging and budget, DIR clamps, late fill, host property tests; fw-core timed hand-over (`step_lead`, `step_timed`, `discard_steps`); simulator timed back end, 10 kHz selectable; e2e tests (`crates/kiseki-gcode/tests/timed.rs`); docs (2026-11-29, branch `steptime`, HANDOFF.md)
- [x] Round B: G0 TIM2-compare event interrupt behind `KISEKI_STEP_OUTPUT=timed`, priorities 0 events / 1 M / 2 H+HAL, bench profiles, STEP mirrored on EXP1 PB5/PB8/PB9; hardware test #169
- [ ] Round C: driven motors burst vs timed, timed default on the G0, 10 kHz
- [ ] Round D: H723 DMA playback with the dead-man gate; EBB36

## Proposal corrections found in round A

- Two halves one tick ahead cannot work: a stream starts at the host's tick, so a sample window straddles two output ticks. Built: a ring of four frames, evaluation two ticks ahead; stop latency up to three ticks of travel (proposal: two).
- DIR hold clamp "last old step at or before slot S-2" needs the next tick's direction, unknown at fill time. Built: DIR changes at the first frame after the last old step, first new step at slot >= 1 (same margins); a reversal may delay its first step by up to one tick (near zero speed).
- Reciprocal accuracy bound: the last step's slot error is S x e (u <= 1), not n x S x e; 2^-12 after Newton gives 0.025 slot (proposal asked 2^-13 relative for n = 50).
- Fill cost is several times the estimate (about 620 instructions per motor, 70 per step under QEMU): ksk-3380.
- Section 5's "homing improves without host changes": the host computes the trigger-instant position with the burst staircase convention; timed steps follow the ideal trajectory, so the host needs the output's lead to benefit (a capability, wire change).
- Budget merging cannot coincide steps of motors whose stream phases differ without moving steps out of their windows: best effort there.

## Round A fixes (2026-11-29)

- [x] Lagging-player harness (unit tests across lags 0-2; simulator `SimTimedSpec::player_lag`, e2e `timed_steps_with_a_late_player`); majors 1-4 shown failing under lag, then fixed (clear keeps sealed frames, DIR forgotten on clear, tail rounds per motor + lost-step fault `INTERNAL_STEPS_LOST`, ring of 8 + clamped/seal_waits + refuse-and-latch)
- [x] Minors: DIR setup held by the player (`Event::due`); coarse-path DIR-shift collision (a step merged onto its own slot) fixed; reversal `div_euclid` gone
- [x] Stops DECIDED (user, 2026-11-29): play out on ordinary stops, drop on lock-outs/Shutdown/hard fault
- [x] Cost round (ksk-3380 progress)
- [ ] Recorded minors left: relocated late steps do not update the track (next frame's first step may be 1 slot after a relocated one); tail rounds may run into the next frame; regrid uses each motor's latest window phase (a stream restarted mid-frame may let a merged step cross its old window); derivation of the empirical error bound (+5 %, S 2^-12) in docs
- [x] Round B build (2026-11-29, branch steptimeb): event interrupt (fw-support step_play + step_events.rs), 10 kHz, priorities with boot check, SRAM, bench statistics pages 3-4, mirror pins, round A minors (tail assert, fast/general equivalence test, bench SAFETY, comments)
- [x] Round B measurement on hardware (#169, coordinator, on da52bf9e) and review (findings 1-4 major)
- [ ] Open from round B: EBB36 timed image above its 85 % flash budget (decisions.md OPEN); after a motion stall that clears, timed steps stay off until reset (PROPOSED)
- [x] Fix round B (2026-11-29): advertised limit derived from the handler's cost (`step_play::G0_TIMED`: 4 steps/tick = 40 k steps/s per motor, PROPOSED), event budget applied at the fill with overflow to the shared tail (regrid gone), early frame begin, idle frames without entries, kick only for work or half-ring backlog, per-run cap 2 pulses + 3 us resume, run-path statistics (wire `run_path`), busy in every build + guard per-tick rule on SysTick's own work (PROPOSED), host tests (limit with 4/6 motors and lags 0-2, above-limit, idle, entries, cap); hardware #170
- [ ] Fix round B leftovers: placement cost (item 5: one motor-sample about 330 QEMU instructions, place 224 of them; not reduced this round beyond removing the kick entry per tick), measure `G0_COST` on hardware and re-derive the limit (#170)

## Thread-mode critical sections in a timed build (fix round B, item 6; estimates from code, not measured)

TIM2 is level 0, so only PRIMASK holds it off. Sections that can exceed about 1 us (64 cycles):

| section | where | estimated length | ours? | recommendation |
|---|---|---|---|---|
| TX channel send / receive (`outbox::TxChannel`, `Channel<CriticalSectionRawMutex, Datagram, 8>`) | every reply, report, pump | the 65-byte `Datagram` copied inside the lock (in and out, through `Option`): about 100-200 cycles, 1.5-3 us | yes | shrink the copy: queue indices into a static slot array (copy outside the lock), or a single-producer ring without a critical section (thread mode is the only writer and reader) |
| embassy-time queue (alarm scheduling, timer-queue scan on `Timer::after`/`with_timeout`) | every timed await | proportional to queued timers; a few us with several tasks | no | measure (#170 lateness bins); if it dominates, fewer concurrent timers or a queue with O(1) insert |
| embassy-stm32 USB driver (endpoint state under `critical_section`) and the USB interrupt itself (level 2, preempted by TIM2: no hold-off) | USB transfers | short register sequences, likely < 1 us; the 11.5 us stretch measured before is unattributed | no | attribute with the sites mechanism (`sites.rs`) extended to PRIMASK-held time |
| embassy-sync `Signal::signal` (`LINK_WORK`, waker wake inside the lock) | every tick that has link work | tens of cycles | no | none needed |
| defmt logger (`logger.rs` GATE) | each log line | a few instructions per access (the line itself is encoded outside) | yes | none needed |
| `step_events::discard` (full PRIMASK while the table is cleared) | lock-outs only | up to about 8 frames x 100 slots: tens of us | yes | rare (lock-outs); acceptable |

Recommendation for the user: shorten ours (the TX channel copy) next; measure the embassy time queue and USB before considering the "mask every line but TIM2" scheme (not built, as instructed).

## Flash (fix round B, item 7)

EBB36 CAN (no probe), `cargo build-small`: burst 103 080 bytes, timed 109 912 bytes (budget 104 448: **timed over by 5 464 bytes**; was 109 660 before this round). The +6 832 bytes: `place_slow` 1 368, TIM2 1 224, `place` 616, `relocate_late` 584, `motion::install` +416, `MotionCore::raise` +480, `recip_change` 372, SysTick +364, `Filler::fill` 344, `step_timed_out` 260, `steps_lost` 212, `place_fast` 192, `budget_tail` 188, `Player::begin` 120, `__divmoddi4` 108 + `q16_div` 66 (host-grid division, dead on the firmware's power-of-two grid), rest small. Cheap give-backs (the divider, about 200 bytes) do not reach the budget; the regrid's removal gave back what this round added. Not done: the budget was not raised.

## Fix round B2 (2026-11-29)

* Idle path: the seal writes `ready` = 1 (idle) or 2 (work); `Table::sealed` reads one word (no idle() scan), `Player::pass_idle` passes idle frames with one load and one store each, `playing` once. QEMU: 3 idle frames + a frame begun + its event armed = 248 instructions (about 460 cycles, ~58 device ticks with exception entry); an entry that finds the next frame unsealed = 61.
* Bench: `PlayStats::idle_run_max`; wire `StepFill.busy/entries/idle_run_max` (schema hash changes, no PROTOCOL_VERSION bump); kiseki-cli prints mean cost per entry and per pulse, the handler's share of the frames' time, the longest run without a pulse. Lateness edges precomputed in ticks.
* Placement max 65535: the busy total was read after the end tick, so a handler run after the end was subtracted from the placement and the u32 wrapped (saturated to 65535 on the wire). `SharedPlayStats::busy_at` reads tick and busy as a pair (re-read when a run ended in between); placement uses it with saturating_sub; the guard's end too (a run after the end no longer hides own work).
* Limit: `TimedLimits::with_tick` + `G0_FILL` + `g0_timed(motors)` (ksk-afus): SKR 2 steps/tick (PROPOSED).
* check-tick-code: step_timed_out bound 170 -> 210 (bench image only: the bench's busy/tick pair calls; normal timed image 125).

## Interval mechanism (user decision 2026-11-29)

The slot table (frames, bitmaps, budget, regrid, tail, ring, player) is
replaced by per-motor step intervals (`fw-support::step_interval`): one
entry per motor sample (first step time, interval, count, window end),
O(1) in the motion tick, per-motor queues of 4, the TIM2 handler emits
every motor's steps from them and arms the earliest motor. Stats rebuilt
(one snapshot, busy and run max from one measurement); mirror marker on
the motion tick entry in both images; simulator and e2e on the new
handler; old code, bench and tests removed.

- [x] fill + queues + handler + host property tests (counts, monotone,
  least period, pulse, DIR setup/hold, placement bound, counter wrap,
  late handler, coincident motors, full queue, lock-out)
- [x] firmware glue (step_events.rs, hal.rs, motion.rs, build.rs), tick
  code check, QEMU bench (`fw/step-time-bench`)
- [x] statistics (pages 3/4 rebuilt), mirrors, simulator, e2e
- [x] slot-table code, tests, bench and docs removed or superseded
- [ ] hardware #171: cost model, limits, analyser
- [ ] optimisation: the handler runs ~300 instructions per event (Rust
  codegen, spills); a hand-shaped hot loop (target ~120) would raise the
  four-motor limit from 1 to about 3 steps/tick (bean ksk-3380)

## Review C fix round (2026-11-30)

- [x] one handler entry per step event: the fill arms CCR1 for idle motors (`Queues::arm_idle`, PRIMASK section ~20 instructions); host test `arming_interleavings`
- [x] step time path-independent: arm `lead` before, spin to the exact tick, then write; host test `steps_written_at_their_time_on_every_path`
- [x] step lateness statistic per step against its planned time (7 bins, max, late > 1 us); levels busy / lean (`bench-timed-lean`) / full
- [x] no `IrqCell` in TIM2 (`UnsafeCell` static, SAFETY); single-motor fast path; cold paths out of line; hot functions in RAM
- [x] overrun monitor on the tick's own cost (wall less TIM2 busy), PROPOSED
- [x] stream start: first segment staged before the start (0 start pops); division-free reseed
- [x] major 4: two held slots per motor; host test held off 300 us across a reversal
- [x] `G0_COST` from measurement/estimate (entry 70): SKR 1 step/tick, one motor 5
- [x] minor 7 (credit kick on ring length), minor 8 (catch-up cap counted; fault OPEN)
- [ ] handler cost target <= 200 cycles/step not met (QEMU: 491-676 cycles + ~45): hand-shaped hot path (ksk-3380)
- [ ] 64-tick stream-start trace (`--trace`) not built
- [ ] bench profile b recorded at the device's tick rate (half speed on 10 kHz) not done
- [x] hardware #172 (2026-11-30: lean, print mix, limit profile, analyser; results in the queue)

## Landing fix round (2026-11-30, review D findings 1-3 + experimental marking)

- [x] finding 1, flaky `ctx_two_threads_stream_without_refusal_bit_exactly`: refusals now print the latched fault. Reproduced deliberately (a 20 ms sleep in L at segment 50; no load loop needed, so no repeated run): `QueueUnderrun` StopMotion, motor 0 -- the test's M thread free-ran device time. Fix: M's clock is gated to the end of what L has queued less two ticks (still two real threads); passes with sleeps at segments 0, 50 and 120.
- [x] finding 2: `catch_up_capped` reported (timing page 2 `Motion::catch_up`, `kiseki-cli bench stream`, 10 s log line; schema hash changes); test in `late_tick_catch_up_is_bounded`; fault stays OPEN
- [x] finding 3: `G0_COST.entry` 79 (measured); compile-time asserts tie the modelled tick at the limit to `tick_guard::budget`; limit unchanged: SKR 1 step/tick, one motor 5
- [x] option marked EXPERIMENTAL (fw/README, motion.md, decisions.md, boot warning); #172 results recorded; EBB36 timed build documented with `KISEKI_SIZE_BUDGET_PCT=90` (no check builds it)

## Remaining (later branch)

- [ ] hand-shaped handler (ksk-3380) and 5 kHz tick (user decision 2026-11-30)
- [ ] review D finding 4: our PRIMASK sections (outbox copy, TxRoom, LINK_WORK) shorter, then calibrate `lead`
- [ ] driven motors burst vs timed; timed default switch
- [ ] EBB36 (flash budget), H723 DMA playback

## STOP: possible real race found by Miri (landing round, 2026-11-30) -- blocks landing

`cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule` fails
`ctx_two_threads_stream_without_refusal_bit_exactly` under
`-Zmiri-seed=2` (seeds 1 and 3 pass): `segment 1 refused: BadStart,
latched fault None` (the plain Enqueue right after StartStream). Native
runs pass, also with a 5 ms sleep in L before segment 1. Suspect:
`LinkCore::enqueue` (link.rs ~1359) decides `idle = status & ACTIVE == 0
&& seg_len == 0` from two separate loads; if M activates the stream,
publishes ACTIVE and `stage_one` pops the start segment between them, L
sees the old status and the new (empty) ring, so `idle` is true and a
plain Enqueue is `BadStart`. Staging (this branch) pops the first segment
ticks before the start, which opens this window; on hardware the motion
interrupt can preempt L between the two loads. Not fixed (brief: stop and
report). Candidate fix for the coordinator: read the ring length first and
publish ACTIVE (release) before the pop, or have L count `staged` through a
published word; then a Miri seed sweep and an adversarial `schedule` test.
