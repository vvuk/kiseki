---
# blt-d5nu
title: Separate clear-fault command
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:10:43Z
parent: blt-dxq9
---

Halt currently clears latched faults. Proposed: Halt only stops; a distinct ClearFault endpoint re-arms the device, so a halt can never mask a fault. Awaiting user decision.

- [x] User confirms
- [x] Add endpoint, change Halt semantics in fw-core
- [x] Update host client, sim, e2e test
- [ ] Record in design doc decision log

## Summary of Changes

- `bullet/halt` only stops motion and discards queues/toggles; a latched fault stays latched.
- New `ClearFaultEp` (`bullet/fault/clear`, `ClearFault` -> `ClearFaultAck { tick, cleared: Option<Fault> }`) re-arms the device.
- fw-core `Device::clear_fault`; host `Client::halt` / `Client::clear_fault`; CLI `halt` and `clear-fault` commands. The sim needs no change (it runs fw-core). fw-core and e2e tests check that Halt leaves the device faulted and ClearFault re-arms it.
