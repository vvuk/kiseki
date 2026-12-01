---
# ksk-sj09
title: 'Simulator: timed step output should use the timed firmware''s step limit'
status: todo
type: task
created_at: 2026-12-01T06:18:14Z
updated_at: 2026-12-01T06:18:14Z
---

Timed simulated printers (SimStepOutput::Timed) keep the simulator's default of 25 steps per motor per tick, while the timed SKR firmware advertises step_interval::g0_timed (2 steps per tick at 5 kHz = 10 000 steps/s per motor; DECIDED limit). A timed simulated Ender 3 plans up to 125 000 steps/s per motor against a firmware that would refuse above 10 000. Make kiseki_sim::firmware_step_limit take the step output (timed: g0_timed(driven motors).steps_per_tick on G0) and use it in kiseki-machine sim.rs; the tests in kiseki-gcode tests/timed.rs (moves at default speeds, halt and lock-out scenarios) then need slower moves or explicit limits. Found in the review of ksk-afus (finding 6); gap documented at the call site.
