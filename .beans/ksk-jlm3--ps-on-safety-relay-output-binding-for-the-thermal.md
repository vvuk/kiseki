---
# ksk-jlm3
title: PS-ON / safety relay output binding for the thermal power cut-off
status: todo
type: task
priority: normal
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-12-03T07:08:03Z
parent: ksk-q0p2
---

The device calls Thermal::power_cutoff on OverTemp; no board output is bound yet (PS-ON active level unverified, kept hi-Z). Design: printer config binds an output with its active level, firmware drives it on cut-off; machine exposes it; hardware test.


## Merged from blt-c07b
### PS-ON is a generic output (config-named outputs later)

The SKR's `output "PS-ON"` (PC13, header J6) has an UNVERIFIED active level that depends on the attached relay/PSU module. The firmware leaves every `output` hi-Z (input, no pull) and never exposes it. Before PS-ON can be driven: the user names the module and its level, the printer config states it, and the firmware/protocol get a safe way to drive it (default off). Hardware check: hwtest 21.


## Correction from the user (2026-11-26)

PS-ON does not work the way this bean assumed. It is just PC13, a generic output that happens to be labelled PS-ON; it is intended to drive an EXTERNAL PSU. There is no board-defined active level to verify. Treat it as a generic named output: polarity and use come from the printer config; leave it undriven until a config assigns it. Fix the board file comment ('active level UNVERIFIED') and docs accordingly.


## Progress (2026-11-27)

- [x] Board file comment fixed (no board-defined active level; undriven until a config assigns it); fw README, gen.rs docs, decisions.md, hardware test #21 updated
- [ ] Driving it belongs to the config-named outputs work (not done here)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 021 (ksk-pq4p, todo)
