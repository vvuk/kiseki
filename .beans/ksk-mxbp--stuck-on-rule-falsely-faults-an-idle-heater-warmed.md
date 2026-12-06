---
# ksk-mxbp
title: Stuck-on rule falsely faults an idle heater warmed from outside (hot bed, chamber)
status: completed
type: bug
priority: high
created_at: 2026-12-05T20:18:40Z
updated_at: 2026-12-06T19:00:00Z
parent: ksk-q0p2
---

Repo audit 2026-12-05, finding 3.

crates/kiseki-thermal/src/monitor.rs:271-284 (defaults :69-101): with duty 0, after stuck_grace the rule tracks the lowest temperature and faults on any later rise of stuck_rise (10 C), with no check of whether the heater could cause it.

Case: Trident bed heat soak at 110 C for ~20 min with the hotend off, or eddy meshing a few mm over a hot bed: hotend drifts 25 -> 35-50 C, machine faults 'heater stuck on (shorted switch?)' before the print. Slicer start M190, G28, M109 can hit it. Tests (kiseki-thermal/tests/control.rs:340-354, kiseki-machine/tests/thermal.rs:279-293) cover only a real short.

Proposed: rate rule (rise of stuck_rise within a sliding stuck_grace window) instead of rise since the minimum; a shorted heater climbs in C/s, passive warming under ~1 C/min.

- [x] sim test: hot bed next to an idle hotend, no fault
- [x] keep the real-short test passing
- [x] change the rule; docs/thermal.md
- [x] hwtest bean for the real passive warming rate (Ender bed soak)

## Summary of Changes

- `crates/kiseki-thermal/src/monitor.rs`: "stuck on" (duty 0, after the
  `stuck_grace` settling time) is three rules, any one faulting (user
  decision 2026-12-06, after review finding 1: the rate rule alone missed
  every bed short at print temperature on a real 24 V bed with bang-bang):
  - rate: a rise of `stuck_rise` within a sliding window of the last
    `stuck_grace` s (monotone deque);
  - above target: target > 0, temperature >= target + `stuck_rise` and
    >= `stuck_rise` above its minimum since the settling time ended or the
    target last changed;
  - passive ceiling: temperature > `passive_ceiling` (new, default 75 °C
    hotend and bed) and `stuck_rise` above its own minimum since the
    settling time ended, which a target change does not restart (delta
    review finding 1: one `M140 S0` after a slow short hid it for good).
  An idle heater warmed from outside stays under the ceiling and climbs
  slower than the rate, so the original false fault stays fixed.
- `kiseki-config`: runaway key `passive-ceiling` (at most `max-temp` -
  `stuck-rise`; the default is lowered to that with a warning, an
  explicit value above it refused); `stuck-grace` at least 10 s (review finding 2: 0 to 2 s
  switched the rate rule off).
- Detection (`kiseki-thermal/tests/stuck_on.rs`, the review's matrix):
  every row reported; table in `docs/thermal.md` "Stuck on" with the
  exact gaps (a partial short whose equilibrium is below the temperature
  where it starts; bean ksk-gi5s). Machine-simulator real-short times
  unchanged: 22.3 / 20.9 s at 200 °C, 24.4 / 25.4 s from cold.
- The device (fw-core) has no stuck-on rule of its own (only `OverTemp`
  at `max-temp`, the runaway rule while heating, and the frozen-reading
  rule), so it has no such flaw.
- Tests: `kiseki-thermal` `stuck_on.rs` (matrix, raised ceiling, smallest
  `stuck-grace`, holding/overshoot/lowered targets, passive ceiling,
  target changes after a short) and
  `control.rs` `monitor_ignores_an_idle_heater_warmed_from_outside`,
  `monitor_stuck_rule_rate_threshold`; `kiseki-config`
  `stuck_on_numbers_cannot_switch_the_rule_off`; `kiseki-machine`
  `thermal.rs` `bed_heat_soak_does_not_fault_the_idle_hotend`.
- Docs: `docs/thermal.md` (safety row, "Stuck on"), `docs/config.md`,
  `docs/decisions.md` (user decision 2026-12-06).
- hwtest 277 (ksk-stgy): the real passive warming on the Ender 3, soak
  and the nozzle lowered over a soaked bed.

## Hardware tests

- hwtest 277 (ksk-stgy)
