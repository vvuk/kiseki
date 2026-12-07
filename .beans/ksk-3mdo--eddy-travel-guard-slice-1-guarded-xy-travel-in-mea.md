---
# ksk-3mdo
title: 'Eddy travel guard slice 1: guarded X/Y travel in measure_bed (derived guard height, stop handling, sim tests)'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:04Z
updated_at: 2026-12-07T04:44:55Z
parent: ksk-qu3e
---

Slice 1 of docs/eddy-travel-guard-proposal.md (PROPOSED). kiseki-machine only: guard.rs with Inner::guarded_travel (vector triggered move, exact targets, idle motors left out, trigger::run_with_idle, outcome mapping, clock retries); measure_bed's X/Y leg for BedProbe::Eddy uses it with g = min(1.0, (scan-height - D)/2); on a stop: stationary reading, Z lift scan-height - g + 1, X/Y unhomed above 50 mm/s stop speed (constant), GuardStop record, refusal message with guard_stopped(); Z tilt treats it as 'grown', mesh/probe-at messages; sim min_nozzle_gap; tests of proposal question 5; docs (host-architecture, eddy-probe, user 06, dev 08, 12-status); hwtest beans listed in the proposal.


## Implementation

Handoff: docs/handoff/ksk-3mdo.md. Proposal section 'As built: slice 1'.
Hardware tests: hwtest 292 (ksk-9zmt), 293 (ksk-zz6r), 294 (ksk-84k5), 295 (ksk-yo7z). Deferred: ksk-od7d (per-travel overhead), ksk-rych (fault name when a coil fault latches between arm and queue).

## Summary of Changes

- kiseki-machine `guard.rs`: `Inner::guarded_travel` (vector triggered move with exact whole-microstep targets checked through the mirror, idle motors out of the group, queue-depth check, clock retries, outcome mapping), stop handling (read-back position, stationary reading, Z lift scan-height - g + 1 clamped to position-max, axes of the stopped motors unhomed above KEEP_HOMED_SPEED 50 mm/s, `GuardStop` record, refusal with GUARD_STOPPED incl. trigger/stop X/Y, bed height, reading, stop latency); constants GUARD_HEIGHT_MAX, KEEP_HOMED_SPEED, GUARD_LIFT_MARGIN; `guard_height(scan, D) = min(1, (scan - D)/2)`.
- `measure_bed` uses it for the eddy X/Y leg; `bed_probe` clears the record; `Machine::guard_stop()`; Z tilt treats a guard stop as 'grown'; homing's group run factored into `run_triggered`.
- Coil error/stale, keepalive loss, unconfirmed stop, halted device or abort during the travel fault the machine (decision 5 (a)); arm refused (no fresh sample) is a refusal.
- sim: `SimPrinter::nozzle_gap`, `min_nozzle_gap`, `reset_min_nozzle_gap`.
- Tests: tests/eddy_guard.rs (11: the nine of the proposal, far readings ignored, travel cost), guard.rs unit tests; probe.rs and ztilt_eddy.rs sensor-failure tests inject inside the reading now; the floor test accepts the Z tilt fault wording.
- Docs: proposal (status, As built: slice 1), host-architecture, triggered-stops, dev 08, eddy-probe, config.md, user 06, 12-status, AGENTS.md index.
- Measured (simulator): +105 ms per guarded travel; relayed stop latency 3.7 ms, local 2.6 ms.
- Fix round 1 (review): rebased onto main; member positions checked before the arm (as `prepare`); the simulator's nozzle-gap tracker also runs every 100 µs in virtual time (lowest gap 0.258 mm, was 0.277); tests for the nozzle-leading Ender side (covered slope pinned, the uncovered band pinned as a known limit) and for a coil already erroring at the start; the limit per printer and direction documented (proposal 'Coverage by direction', user 06); remedy left to the user (docs/handoff/ksk-3mdo.md 'Fix round 1').
