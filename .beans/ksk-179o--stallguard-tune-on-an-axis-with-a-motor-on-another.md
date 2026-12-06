---
# ksk-179o
title: STALLGUARD_TUNE on an axis with a motor on another device than the DIAG
status: todo
type: feature
created_at: 2026-12-06T23:46:54Z
updated_at: 2026-12-06T23:46:54Z
---

Split from ksk-jl3z (2026-12-06). The tuning helper refuses an axis with a motor on another device than its DIAG input (`stall.rs` `stall_tune_run`): its SG_RESULT/TSTEP reads block the trigger wait loop, which would delay the host's stop relay and keepalives to the remote motor devices, and each socket-line read holds the DIAG device's thread mode for 0.46 ms (its Triggered report and relay wait that long; docs/triggered-stops.md, docs/tmc2209.md "Socket lines"). Lifting it needs non-blocking reads in the wait loop (send the read, take the reply as an event) or a bound on what the relay may wait, and a test with the relay path. No printer needs it today: the Trident's X/Y motors and DIAGs are all on the Manta.
