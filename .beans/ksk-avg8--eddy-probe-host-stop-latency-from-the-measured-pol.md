---
# ksk-avg8
title: 'Eddy probe: host stop latency from the measured poll timing'
status: todo
type: task
created_at: 2026-12-01T22:26:03Z
updated_at: 2026-12-01T22:26:03Z
---

ProbeConfig::stop_latency_s (kiseki-config) assumes a 10 us SCL bit (10.1 ms at 100 kHz). With slow edges the poll rule gives about 12 ms (docs/eddy-probe.md). Decide: use the slow-edge figure for internal pull-ups, or read kiseki/eddy-probe/stats at bring-up and derive it. From ksk-yr89.

Added by the ldc fix round (review notes 11 and 15):
- [ ] `sample_offset_ticks` uses half the nominal poll period (1 ms at 100 kHz); with stretched polls (2.9 ms, up to 12.5 ms near the transfer timeout) the reading is stamped later than its conversion. Derive it from the measured stats too.
- [ ] Before a second reader (the daemon) reads `kiseki/eddy-probe/stats`: make the read non-destructive (monotonic counters, the host takes differences) or reset the window on `probe/cfg` and on a new link session; today each read resets the window, the counters survive reconfiguration, one reader at a time (docs/protocol.md).
