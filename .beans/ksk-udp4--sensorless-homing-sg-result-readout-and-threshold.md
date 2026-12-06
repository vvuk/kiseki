---
# ksk-udp4
title: 'Sensorless homing: SG_RESULT readout and threshold tuning helper'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T08:13:47Z
updated_at: 2026-12-06T20:58:17Z
---

Read SG_RESULT (0x41, TMC2209 Rev. 1.09 p. 29) while moving at the homing speed to suggest SGTHRS (datasheet 11.2, p. 59: half the lowest value before stall). Socket lines need a quiet device, so on the Octopus this needs ksk-exc3 or a stop-and-read loop. Follow-up of blt-mupm.


Hardware: hwtest 281 (ksk-g8rl). Follow-ups: ksk-jl3z (socket lines, after ksk-exc3), ksk-ab4u (threshold override, speed sweep).

## Summary of Changes

- G-code `STALLGUARD_TUNE AXIS=<X|Y|Z> [DISTANCE=<mm>]` (console, files, macros) over `Machine::stall_tune`: one triggered move of a sensorless axis at its homing speed and acceleration, DIAG armed on the configured threshold as the stop (the homing approach's protection), default half the axis away from the homing end, at most the axis length, inside the limits when homed, at least 0.1 s at speed; the axis is unhomed afterwards.
- Drivers set up and restored by the homing's own code: `Inner::with_stall_drive` factored out of `home_stall_run` (StealthChop switch, homing current, restore on every exit, same fault rules); `abort_check` generalises `abort_point`.
- Sampling: `SgSampler` polled from the triggered move's idle hook (`Inner::triggered_sampled`) every 10 ms: TSTEP then SG_RESULT; a reading counts only at >= 1/(1+1/8) of the homing speed by the chip's own TSTEP. Every motor of the axis must be on the DIAG's device (blocking reads, local stop). A read error stops sampling; reported after the move and the restore.
- Report (`StallTuneReport`): count, min, max, mean, below-speed reads, stalled flag; limit `(min-1)/2`, suggestion `min/4`; none when DIAG stopped the move.
- Socket-line drivers refused naming ksk-exc3 (a stopped read only returns the deceleration's last full step).
- Simulator: SG_RESULT model (`sg_free`: full steps/s x 16 / (IRUN+1), max 510; 0 when blocked; held at standstill / in SpreadCycle); does not drive DIAG.
- Tests: `kiseki-machine/tests/stall_tune.rs` (8 e2e: shared UART with switch+current, StealthChop no writes, stall at the end, abort, device fault, read error, refusals, socket line), unit tests for the report, sim model, G-code parse/format, G-code e2e in `kiseki-gcode/tests/gcode.rs`.
- Docs: tmc2209.md "Tuning the threshold", config.md, user guide 05 and 07, dev 08, 12-status.
- Review fix round: DIAG active at arm time is a refusal that keeps the homed state (and the G-code G92 offset); an unhomed Z homing to max needs an explicit `DISTANCE`; a TSTEP read over 50 ms skips its SG_RESULT read (counted as skipped), bounding the idle hook's lifeline gap (`IdleHook` doc amended); the clock-quality refusal names the limit; the reply and docs state the risk of a lowered threshold on an unhomed axis (grind readings not valid, not detectable), with every suggestion. Four more e2e tests (12 in `stall_tune.rs`).
