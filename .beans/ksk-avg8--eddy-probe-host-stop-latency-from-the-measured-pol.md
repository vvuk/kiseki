---
# ksk-avg8
title: 'Eddy probe: host stop latency from the measured poll timing'
status: todo
type: task
created_at: 2026-12-01T22:26:03Z
updated_at: 2026-12-01T22:26:03Z
---

ProbeConfig::stop_latency_s (kiseki-config) assumes a 10 us SCL bit (10.1 ms at 100 kHz). With slow edges the poll rule gives about 12 ms (docs/eddy-probe.md). Decide: use the slow-edge figure for internal pull-ups, or read kiseki/eddy-probe/stats at bring-up and derive it. From ksk-yr89.
