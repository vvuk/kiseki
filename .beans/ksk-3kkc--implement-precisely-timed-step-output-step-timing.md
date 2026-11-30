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
- [ ] Round B: G0 TIM2-compare event interrupt behind `KISEKI_STEP_OUTPUT=timed`, priorities 0 events / 1 M / 2 H+HAL, bench profiles, STEP mirrored on EXP1 PB5/PB8/PB9; hardware test #169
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
- [ ] Round B measurement on hardware (#169), then the review
- [ ] Open from round B: EBB36 timed image above its 85 % flash budget (decisions.md OPEN); the tick's own cost includes the step events that preempt it (guard margin at high event rates, measure); after a motion stall that clears, timed steps stay off until reset (PROPOSED)
