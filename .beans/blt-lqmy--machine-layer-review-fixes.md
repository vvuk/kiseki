---
# blt-lqmy
title: Machine layer review fixes
status: completed
type: task
priority: normal
created_at: 2026-11-27T04:49:29Z
updated_at: 2026-11-27T04:49:29Z
---

Independent review of the machine-layer commits (through 541d739d): 14 items.

## Summary of Changes
1. G4 bounded to 3600 s with try_from_secs_f64 (no overflow panic), CLI sleep 0..=3600 finite; fuzz tests for G-code (20k random lines) and config (300 mutated files); audit of float->Duration/int conversions (saturating secs() helper).
2. MachineError::Refused for anything decided before sending (bad feed, unplannable/too long move, step limit, clock too poor after re-syncs, homing approach longer than the queue): state and homing unchanged. Moves longer than the device queue are streamed under credit (acks, Credit topic, position probe).
3. xy-position validated against X/Y limits at load; move_toolhead limit-checks every internal move; homing retracts absolute and checked.
4. +0.5 ustep bug: device boot origin raw 0 is a rounding tie, inverted twins split by one microstep; enable/recover align every motor mid-step (no step); measured 0.0 ustep error, Z motors identical (relayed 4-Z and local mixed inversion tests).
5. Endstop query bullet/input/levels + Machine::endstops + CLI endstops; homing reads the endstop first; unhomed fast approach capped at travel + 2 x retract; example config VERIFY labels and max-current; run-current above the TMC2209 maximum for the sense resistor refused at load.
6. Protocol 10: Capabilities::max_steps_per_tick (STM32 8, sim 8 enforced with a Late fault); planner caps and refuses; bring-up StepRate error.
7. halt_all posts to all, healthy replies first, culprit not awaited: move_to returns 503 ms after a device vanishes (was 1.0 s).
8. CLI SIGINT/SIGTERM handler (ctrlc): abort, halt, release; Drop halts and releases bounded; hardware test 43.
9-14. NaN/inf feed refused; Position/Status Option per axis; adaptive lead with first-start retry; config ranges, cascade suppression, with_devices doc(hidden) test-only; board simulated #true refused by fw build and real links; README, config.md, Transport Display.
