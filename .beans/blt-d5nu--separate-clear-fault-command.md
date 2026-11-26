---
# blt-d5nu
title: Separate clear-fault command
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

Halt currently clears latched faults. Proposed: Halt only stops; a distinct ClearFault endpoint re-arms the device, so a halt can never mask a fault. Awaiting user decision.

- [ ] User confirms
- [ ] Add endpoint, change Halt semantics in fw-core
- [ ] Update host client, sim, e2e test
- [ ] Record in design doc decision log
