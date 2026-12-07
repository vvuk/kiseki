---
# ksk-wrp4
title: 'Resonance slice 4: excitation generator, measurement run, daemon methods, CLI'
status: completed
type: task
priority: normal
created_at: 2026-12-07T06:38:44Z
updated_at: 2026-12-07T17:38:26Z
parent: ksk-2xzs
---

Slice 4 of docs/resonance-measurement-proposal.md (section 7): excite.rs (chirped triangle, pre-flight, stop), MotorGen::add_cubic, the queue's exclusive source; Machine::resonance_measure; resonance.check / .measure / .last, CLI; end-to-end virtual-time tests of section 5.

- [x] generator (excite.rs) and MotorGen::add_cubic with unit tests
- [x] queue exclusive source and Machine::resonance_measure, end-to-end tests
- [x] suggestion_reduces_ringing un-ignored (ksk-qtza)
- [x] API, daemon, CLI subcommands
- [x] proposal 'As built: slice 4', host-architecture, motion, config, user guide, dev status, AGENTS.md row, handoff
- [x] hwtest beans (section 7's four slice-4 rows): hwtest 308 ksk-tea1, 309 ksk-1zln, 310 ksk-dn5j, 311 ksk-mmd3
- [x] ksk-bc92: kiseki-cli rejects the word resonance (fixed in fix round 1)
- [x] fix round 1 (review ksk-wrp4-review.md): every finding; handoff 'Fix round 1'

Handoff: docs/handoff/ksk-2xzs-slice4.md

## Summary of Changes

Built on the simulator, nothing on hardware: the excitation generator (chirped triangle wave of acceleration, one cubic per half period, pre-flight bounds, stop at rest) as the print-time queue's exclusive source, bypassing lookahead and shaping; the measurement run (stream, sweep, recording, analysis) with its refusals and the CAN-rate remedy; the daemon methods resonance.check/measure/last/apply; the kiseki-cli subcommands; docs. Details, figures and deviations: docs/resonance-measurement-proposal.md "As built: slice 4".

Fix round 1 (review ksk-wrp4-review.md): the CLI word works (ksk-bc92); the
pre-flight bounds the sweep and a stop begun from any knot (default sweep:
-5.013 mm and 30.45 mm/s, against the sweep's -2.602 mm and 22.76 mm/s);
the stop's velocity zeroing never exceeds its acceleration limit; travel
margin 1 mm; the run re-checks the state at install and ends within a poll
when the machine leaves Ready; the planner forgets its tail when the
excitation runs (the next move after a displaced stop faulted before); the
daemon clears an abort meant for the measurement; resonance.check configures
the sensor (chip id); resonance.apply takes the latest run only, refuses
unresolved results and says when a result is above the target; kept results
end with the machine; true messages for a stop after the sweep completed,
the CAN remedy computed for the bus, the per-run cap; tests at the extremes
(wire, bit-exact mirror) and of the alignment (a delay at the rates that
fit). Only hwtests 308 to 311 remain.
