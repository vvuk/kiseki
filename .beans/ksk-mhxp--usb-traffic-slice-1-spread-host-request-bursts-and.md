---
# ksk-mhxp
title: 'USB traffic slice 1: spread host request bursts and lighten the StallGuard tune sampler (sim traffic budgets)'
status: todo
type: task
priority: high
created_at: 2026-12-07T18:18:06Z
updated_at: 2026-12-07T18:18:06Z
parent: ksk-hfcm
blocked_by:
    - ksk-noih
---

docs/usb-traffic-proposal.md C1 + C2. Gate: hwtest 301 points at traffic (E1-both or E3 storms, or the first error follows a burst). Take the pacing rate and the budgets from its numbers.

- [ ] clock re-sync samples at >= 5 ms (ensure_clocks / sync_clock callers in kiseki-host trigger.rs and kiseki-machine)
- [ ] per-link minimum spacing between synchronous requests in register sequences (retune_motor, status reads) and a triggered move's queuing; relay priority queue (group stop/alive), host/alive, halt exempt; the lead covers the longer queuing
- [ ] SgSampler: one read per sample (TSTEP every 4th or from the plan), 20 ms period
- [ ] sim: counting wrapper on the links; e2e budgets for sensorless homing, a tune and a short print (requests per 10 ms per USB device, re-sync spacing, sampler rate); list every recorded result that moves
- [ ] docs: host-architecture/tmc2209 (sampler), the proposal's as-built section
- [ ] hwtest: E3/E5 under capture
