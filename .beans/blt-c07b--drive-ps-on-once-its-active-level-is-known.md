---
# blt-c07b
title: Drive PS-ON once its active level is known
status: todo
type: task
priority: low
created_at: 2026-11-26T19:28:55Z
updated_at: 2026-11-27T07:19:55Z
parent: blt-ekw6
---

The SKR's `output "PS-ON"` (PC13, header J6) has an UNVERIFIED active level that depends on the attached relay/PSU module. The firmware leaves every `output` hi-Z (input, no pull) and never exposes it. Before PS-ON can be driven: the user names the module and its level, the printer config states it, and the firmware/protocol get a safe way to drive it (default off). Hardware check: docs/hardware-test-queue.md #21.


## Correction from the user (2026-11-26)

PS-ON does not work the way this bean assumed. It is just PC13, a generic output that happens to be labelled PS-ON; it is intended to drive an EXTERNAL PSU. There is no board-defined active level to verify. Treat it as a generic named output: polarity and use come from the printer config; leave it undriven until a config assigns it. Fix the board file comment ('active level UNVERIFIED') and docs accordingly.
