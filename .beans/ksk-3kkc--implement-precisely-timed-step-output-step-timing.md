---
# ksk-3kkc
title: Implement precisely timed step output (step-timing proposal, accepted 2026-11-29)
status: completed
type: feature
priority: high
created_at: 2026-11-30T02:41:04Z
updated_at: 2026-12-03T06:59:23Z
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
- [x] bench profile b recorded at the device's tick rate (done 2026-11-30, branch handshape)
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

## BadStart race found by Miri (landing round, 2026-11-30) -- fixed

Miri (`-Zmiri-seed=2`, two threads) refused segment 1, a plain Enqueue
right after StartStream, with `BadStart` and no fault latched.

- [x] cause confirmed deterministically, without Miri: new preemption
  point `IdleCheck` between the two loads of L's idle decision in
  `LinkCore::enqueue`; test
  `ctx_sched_enqueue_idle_check_preempted_by_the_stream_start` (forced
  preemption of 1-4 motion ticks there, start 1 or 3 ticks out) failed
  before the fix: `[Ok, Err(BadStart), Err(SequenceGap {1, 2})]`.
  Interleaving: L pushes the start segment; L's Enqueue of segment 1
  loads the status (not ACTIVE: M has not taken the start in); the
  motion interrupt (or the other core) runs one tick: intake
  `scan_starts` sets active and publishes ACTIVE, then the start segment
  is popped (`stage_one` ahead of the start, or `start_segment` at the
  start tick); L loads the ring length: 0. Old status + empty ring =
  idle, so a plain Enqueue is `BadStart`.
- [x] `main` is affected (same code: status then `seg_len`, link.rs
  1359-1361): M pops the first segment in `start_segment` at the start
  tick, so the same window exists when the intake and the start tick
  fall into one preemption (a start within one tick of the push, or L
  held off across several ticks). Narrower than on this branch, where
  staging pops ahead of the start. The fix below applies to `main` as
  is and lands with this branch.
- [x] fix: L loads the ring length first (acquire), then the status.
  M publishes ACTIVE (release, intake `publish_summary`) before any pop
  of that stream's start segment (release store of the ring head), so
  an empty ring caused by that pop makes ACTIVE visible to the second
  load; an empty ring with nothing pushed is truly idle; ACTIVE cleared
  since is a stream that really ended. The acquire keeps the load order
  on two cores; on one core an interrupt between the loads is the same
  case. Same fix in `LinkCore::busy` (used by `motion_idle`,
  `socket_quiet` for socket UART jobs, `host_link_lost`, bootloader
  entry's `MotorsMoving`, `driver_configured`, `motor_active`), which
  had the same two-load order and could read a starting motor as idle.
  Decision row (impl) in `docs/decisions.md`.
- [x] other places where L combines words of M/H, argued safe:
  Credit (`credit_kick` then `seg_len` then `completed`: the kick read
  first is covered; free from an earlier or equal ring state is a lower
  bound, completed only informational); enqueue ack (free then
  completed, same); `sync_epoch` (epoch then stop position tagged with
  that epoch, retried on mismatch; existing); post-push epoch recheck
  (SeqCst fences paired with `stop_motor`; existing); `ready()`
  (command ring then reply counter; M/H publish and answer before the
  pop; existing); `faulted` (sticky latches, each alone suffices);
  enqueue group checks (one word); MotionCtx `motor_busy` (M's own
  field, not a shared load).
- [x] Miri seed sweep (bounded repeat, justified: chasing this specific
  race), the fw-core line with `MIRIFLAGS=-Zmiri-seed=N`, each run alone under `timeout 600`: seeds 1-8 all pass (34 passed, 1 ignored each), 186-190 s wall each. Seed 2 failed before the fix.

## 5 kHz tick and hand-shaped handler (branch handshape, 2026-11-30)

- [x] G0 timed motion tick 5 kHz (1600 device ticks, `G0_TIMED_PERIOD`, assert ties it to MOTION_TICK_TICKS); step lead 3200
- [x] limits recomputed (PROPOSED): SKR 4 steps/tick = 20 000 steps/s, one motor 16
- [x] simulator defaults to 2000 ticks/motion tick for timed printers; e2e test at 5 kHz (window end inclusive, chord bound per slots/tick)
- [x] bench stream: recording at the device's tick rate (print-mix half-speed bug fixed, test)
- [x] check-tick-code: allowed wide calls are maxima; timed function list updated
- [x] docs: motion.md, fw/README, proposal status, decisions rows, hardware queue #173, dev/user pages
- [ ] hardware #173

## Hardware results (#173, 2026-11-30, handshape 3c0428e9, SKR, no motor driven)

- [x] 5 kHz timed tick and hand-shaped handler run on the SKR: all four bench profiles bit-exact, 0 overruns; profile c (4 motors x 2 steps/tick) tick median 543 of 1600; handler 69.9 ticks per isolated step, 112.8 per entry with four sharing
- [x] advertised limit recomputed from the measured cost (PROPOSED): SKR 2 steps/tick = 10 000 steps/s per motor, one motor 11 (the earlier 4 / 16 rested on an estimate of 50)
- [x] four-motor print mix: interval-to-interval change 3.6 us median / 11.5 us p90 (timed) against 45.5 / 52.3 us (burst)
- [ ] OPEN: on one constant-rate motor about 10 % of intervals deviate by more than 1 us (up to +-4.5 us), timed and burst; attributed (not proven) to interrupt-masked sections
- [ ] `lead` calibration, driven motors, default switch, EBB36, H723

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 169 (ksk-fixw, todo)
- hwtest 170 (ksk-6q8k, todo)
- hwtest 171 (ksk-3uzb, todo)
- hwtest 172 (ksk-nx6m, todo)
- hwtest 173 (ksk-2247, todo)


## Summary of Changes
Rounds A and B built (experimental KISEKI_STEP_OUTPUT=timed on the G0). Rounds C, D and every open leftover moved to ksk-kqav as future exploration (user decision 2026-12-02). Unchecked lines above are carried there.
