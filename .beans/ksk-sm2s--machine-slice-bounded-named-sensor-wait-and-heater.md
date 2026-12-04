---
# ksk-sm2s
title: 'Machine slice: passive temperature range wait and immediate heater cutoff'
status: completed
type: task
priority: normal
created_at: 2026-12-04T21:28:06Z
updated_at: 2026-12-04T22:43:12Z
parent: ksk-enc8
---

Slice 1: wait on a standalone sensor or a heater thermistor with a bounded, interruptible drain and wait; clear every heater immediately and invalidate older queued targets. Verify in virtual time. See docs/std-heater-macros-proposal.md.

## Summary of Changes

- `kiseki-machine`: `TemperatureSource`, `RangeWait`, `RANGE_WAIT_MAX`/`RANGE_WAIT_POLL`;
  `Machine::{begin,poll,wait}_temperature_range` (read-only closed-range wait on a
  standalone sensor or a heater thermistor; 1 s freshness from host-clock stamps per
  report; stop/fault, then deadline, then predicate; after the queued work, and only
  readings stamped at or after the poll that saw the drain complete).
- `Machine::{begin_drain, poll_drain}` + `DrainTicket`: `wait_idle` split into a
  pollable ticket that checks the queue's fault generation.
- `Machine::turn_off_heaters` over `Thermal::all_off_checked` (every reachable output
  attempted, unsent ones reported; `all_off` is the same pass for faults/shutdown);
  `Thermal::off_gen` drops targets queued before an all-off.
- Fix round: drain-time cutoff for readings; the public test hook
  `turn_off_heaters_failing` removed in favour of a severed-link sim test.
- Second fix round (slice 2 review): a range-wait poll that sees the abort lets
  a pending drain settle (at most 2 s) so the queue stop the abort causes is
  consumed, then consumes the abort flag itself (`RangeWait::aborted()`), as the
  heat wait does; drain stamp re-reads the clock; stale doc comment fixed.
- Heater lookup error says `none` for an empty list; new `no sensor` lookup.
- Fixture `configs/sim/trident-chamber-heat.kdl`; tests in
  `kiseki-machine/tests/thermal.rs` and `machine::range_tests`.
- Docs: proposal "As built", thermal.md, host-architecture.md.
- No hwtest bean: nothing user-facing reaches these yet; the hardware check of the
  commands belongs to slice 3 (ksk-ivoo).
