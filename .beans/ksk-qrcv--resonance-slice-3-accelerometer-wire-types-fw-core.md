---
# ksk-qrcv
title: 'Resonance slice 3: accelerometer wire types, fw-core module, simulated plant and sensor'
status: in-progress
type: task
priority: normal
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-07T00:49:55Z
parent: ksk-2xzs
---

Slice 3 of docs/resonance-measurement-proposal.md (sections 3.3, 3.4, 3.7, 5). kiseki/accel/cfg, kiseki/accel/stream, topic kiseki/accel/batch with first/left/tick (64 B worst, SCHEMA_HASH changes), fw-core accel module, kiseki-host client, the sim plant as a World event handler at 20 kHz (single mode, two coupled masses, CoreXY cross-axis term), kiseki-sim::accel, config accelerometer and resonance-test nodes with their bounds. No dependency on other slices.
