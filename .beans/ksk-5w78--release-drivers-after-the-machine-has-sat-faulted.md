---
# ksk-5w78
title: Release drivers after the machine has sat Faulted for a configurable time
status: todo
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T07:19:55Z
---

User decision 2026-11-26: halt, stop-motion faults and triggered stops keep drivers enabled (as built; releasing destroys position and can drop a belted Z gantry). Add a host-side configurable timeout: after the machine has been in the Faulted state for that long, release all drivers. Printer-config setting with an off value; proposed default 10 minutes (not confirmed). The 130 ms enable-to-first-step settle time stays, to be checked on hardware.


Default confirmed by the user: 10 minutes.
