---
# ksk-5mvm
title: Printer diagnostics in the state document
status: completed
type: feature
priority: normal
created_at: 2026-12-04T01:39:38Z
updated_at: 2026-12-04T02:20:24Z
parent: ksk-jlr9
---

Merges ksk-dtbw, ksk-km1o, ksk-gnj9, ksk-v9hw, ksk-pylt (user decision 2026-12-03). The daemon keeps clock figures, driver release, heater control mode and ADC resolution, forced fans, motor-frame position, bed-mesh correction, motor microsteps, the simulated toolhead and link counters in the state document (diagnostics never cause a state push by themselves), and the heater hold summary and link/CAN-bus counters in gcode.batch statistics and a job's end summary. Clients: kiseki-cli status/temps [--verbose], batch --stats, exec --file --stats, run/print.

- [x] API types, fixture, web types
- [x] daemon: diagnostics in the state document, not a change for the publisher
- [x] batch stats and job end: hold summary, link counters, CAN bus
- [x] kiseki-cli status/temps --verbose, hold lines
- [x] tests (virtual time)
- [x] docs, decisions, hwtest beans
- [ ] independent review

Hardware tests that read these figures (none new; their procedures name the commands, not run since): hwtest 038 (ksk-u7ed, microsteps), 065 (ksk-xe5h, hold summary), 145 (ksk-dbrm) and 146 (ksk-0ctp) (mesh line), 180 (ksk-o6np, forced fan).

## Progress (builder round 1)

Built on the simulator: `diagnostics` in `StateDoc` (ignored by the publisher's change test), `drivers_unreleased`, `control`, `forced`; `gcode.batch` stats `heaters`, `links`, `can_bus`; `last_job.heaters`; `kiseki-cli status|temps --verbose`, hold lines after `print`/`run` and in `--stats`. Docs: `docs/daemon-proposal.md` section 17, `docs/binaries-proposal.md` section 24, `docs/decisions.md`, user guide page 9, dev chapter 12, AGENTS.md. Awaiting review.

## Fix round (review 2026-12-03)

Hold summary per run (batch or job window, `Machine::start_heater_window`; PROPOSED row rewritten per the coordinator's ruling); untouched heaters and heaters without a reading print nothing; a target not reached says so. Mesh readout from the same live motor snapshot as the motor position. Freshness caveat (no look while a command holds the machine; `machine_age_s`) and the hub counter lock stated in the docs; CAN load labelled an upper bound; hwtest 038 names `stepper-x`. Tests: `hold_summary_is_per_batch`, the mid-move mesh case, text unit tests.


## Summary of Changes

Landed 2026-12-03. The state document carries an optional `diagnostics` object (clock figures per device, link counters, motor position, bed-mesh correction, per-motor microsteps, simulated toolhead and CAN bus), rebuilt on each look the publisher already takes and ignored by its change check, so it never causes a push by itself; flags (drivers not yet released, heater control mode, fan forced on by the device) sit in the device, heater and fan entries. `kiseki-cli status|temps --verbose` print them. The heater hold summary is a run statistic in `--stats` and a job's end summary, counted from the start of the batch or job. Hwtests 038, 065, 145, 146 and 180 give the real commands (not run since). One review, one fix round (not reviewed again); landing gate passed except the known EBB36 eddy image size failure (ksk-k1u0) and a flaky ownership test that also fails on main (bug bean filed). Simulator only.
