---
# ksk-enc8
title: Builtin heater commands (SET_HEATER_TEMPERATURE, TEMPERATURE_WAIT, TURN_OFF_HEATERS)
status: completed
type: feature
priority: normal
created_at: 2026-12-04T21:27:01Z
updated_at: 2026-12-04T23:30:55Z
---

Expose named heater control, passive two-source range waits and immediate all-off as builtin commands in console and job G-code. Confirmed contract: docs/std-heater-macros-proposal.md.

- [x] Machine API, queued-target cutoff and virtual-time safety tests (ksk-sm2s)
- [x] Builtin parsing, dispatch, job and console policy (ksk-3wzc)
- [x] End-to-end simulator coverage and user guides (ksk-ivoo)

Hardware tests: ksk-x8ig (hwtest 259), ksk-7gi8 (hwtest 260), ksk-ypbb (hwtest 261).

## Summary of Changes

Built on the simulator in three slices: machine API (passive two-source range wait over a pollable drain ticket, checked all-off with a queued-target cutoff; ksk-sm2s), G-code builtins with one argument checker, job and console policy (ksk-3wzc), and end-to-end job and daemon tests, the status text, user guides and docs (ksk-ivoo). Contract and as-built record: docs/std-heater-macros-proposal.md. Only the hardware tests 259 to 261 remain.
