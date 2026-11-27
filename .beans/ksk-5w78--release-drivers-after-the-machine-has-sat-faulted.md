---
# ksk-5w78
title: Release drivers after the machine has sat Faulted for a configurable time
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T08:05:33Z
---

User decision 2026-11-26: halt, stop-motion faults and triggered stops keep drivers enabled (as built; releasing destroys position and can drop a belted Z gantry). Add a host-side configurable timeout: after the machine has been in the Faulted state for that long, release all drivers. Printer-config setting with an off value; proposed default 10 minutes (not confirmed). The 130 ms enable-to-first-step settle time stays, to be checked on hardware.


Default confirmed by the user: 10 minutes.


## Summary of Changes

Printer config `machine { faulted-release-timeout 600 }` (seconds 1..86400 or "off"; default 600 s). The machine service releases every driver on every reachable device once the machine has been Faulted that long (once per fault, one log line); `recover` before cancels it. `Status::release_in` / `fault_released`, shown by CLI `status`. Uses the kiseki-time clock. Tests: config machine_settings; machine tests/faulted_release.rs (1 s timeout: released; recover cancels; off).
