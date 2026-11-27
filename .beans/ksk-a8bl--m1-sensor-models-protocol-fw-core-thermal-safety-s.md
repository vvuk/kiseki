---
# ksk-a8bl
title: 'M1: sensor models, protocol, fw-core thermal safety, sim plant'
status: completed
type: task
priority: normal
created_at: 2026-11-27T08:18:30Z
updated_at: 2026-11-27T08:31:04Z
parent: ksk-11g0
---

Milestone of the thermal epic.

## Summary of Changes
- kiseki-proto: thermal messages (endpoints 0x28 thermal/info, 0x29 heater/cfg, 0x2a fan/cfg; topics 0x48 thermal/report, 0x68 heater/set, 0x69 fan/set), FaultSource::Heater, thermal FaultCodes.
- kiseki-fw-core thermal module: oversampled ADC, soft PWM for heaters/fans, raw-unit safety rules (range, hot limit, jump, stuck, runaway, stale ADC), deadlines, configuration gate, tighten-only reconfiguration, heater-linked fans, heaters off on any latched fault/host loss/disconnect; tests_thermal.
- kiseki-thermal crate: sensor curves (EPCOS, Semitec tables, beta, Steinhart-Hart from 3 points, PT1000 CVD), divider, controllers, model fit, plant, monitor.
- kiseki-sim: thermal plant hardware with fault injection; kiseki-host Client thermal helpers; protocol-level sim tests.
