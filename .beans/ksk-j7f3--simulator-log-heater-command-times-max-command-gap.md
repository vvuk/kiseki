---
# ksk-j7f3
title: 'Simulator: log heater command times (max command gap per phase)'
status: todo
type: task
priority: low
created_at: 2026-11-27T20:03:18Z
updated_at: 2026-11-27T20:03:18Z
---

Review N5 / not verified: the simulator keeps no heater-command timestamp log, so the maximum gap between heater commands per phase is inferred (no deadline expiry, held band). Record command times in SimThermal and assert the gap in the heated-print tests.
