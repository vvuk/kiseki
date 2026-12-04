---
# ksk-enc8
title: Builtin heater commands (SET_HEATER_TEMPERATURE, TEMPERATURE_WAIT, TURN_OFF_HEATERS)
status: in-progress
type: feature
priority: normal
created_at: 2026-12-04T21:27:01Z
updated_at: 2026-12-04T22:29:13Z
---

Expose named heater control, passive two-source range waits and immediate all-off as builtin commands in console and job G-code. Confirmed contract: docs/std-heater-macros-proposal.md.

- [ ] Machine API, queued-target cutoff and virtual-time safety tests (ksk-sm2s)
- [ ] Builtin parsing, dispatch, job and console policy (ksk-3wzc)
- [ ] End-to-end simulator coverage and user guides (ksk-ivoo)
