---
# ksk-enc8
title: Standard library of heater macros (SET_HEATER_TEMPERATURE, TEMPERATURE_WAIT, TURN_OFF_HEATERS)
status: in-progress
type: feature
created_at: 2026-12-04T21:27:01Z
updated_at: 2026-12-04T21:27:01Z
---

Provide named heater control and bounded sensor waits in console and job G-code, with optional standard macros. Design: docs/std-heater-macros-proposal.md.

- [ ] Machine API and virtual-time safety tests
- [ ] Builtin parser, dispatch, job and console policy
- [ ] Standard KDL library and config-load tests
- [ ] End-to-end simulator coverage and user docs
