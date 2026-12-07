---
# ksk-3mdo
title: 'Eddy travel guard slice 1: guarded X/Y travel in measure_bed (derived guard height, stop handling, sim tests)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T04:19:04Z
updated_at: 2026-12-07T04:20:28Z
parent: ksk-qu3e
---

Slice 1 of docs/eddy-travel-guard-proposal.md (PROPOSED). kiseki-machine only: guard.rs with Inner::guarded_travel (vector triggered move, exact targets, idle motors left out, trigger::run_with_idle, outcome mapping, clock retries); measure_bed's X/Y leg for BedProbe::Eddy uses it with g = min(1.0, (scan-height - D)/2); on a stop: stationary reading, Z lift scan-height - g + 1, X/Y unhomed above 50 mm/s stop speed (constant), GuardStop record, refusal message with guard_stopped(); Z tilt treats it as 'grown', mesh/probe-at messages; sim min_nozzle_gap; tests of proposal question 5; docs (host-architecture, eddy-probe, user 06, dev 08, 12-status); hwtest beans listed in the proposal.
