---
# ksk-autx
title: 'machine.skip_dwell: end the dwell in progress'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T19:24:17Z
updated_at: 2026-12-03T19:26:44Z
parent: ksk-jlr9
---

Immediate API request (user decision 2026-12-03): end the G4 being waited out (console, batch, job), nothing dropped, no fault; not heat waits; no-op with no dwell. No kiseki-cli command (slice 5, ksk-mtl4), no web button.

## Summary of Changes

`Machine::skip_dwell() -> bool` and the immediate API method `machine.skip_dwell` -> `{skipped}` (`kiseki-api` `Call::MachineSkipDwell`, `SkipDwellResult`; fixture and web types). Idle dwell: ended at once (queue state `dwelling`/`skip_dwell`, taken by the motion thread). Dwell inside a run (the usual job case): long dwells are now committed in 250 ms parts (`DWELL_PIECE`) as print time reaches them; skip turns the uncommitted rest into a zero dwell (ends within about 0.5 s); a dwell not yet reached is not touched. Allowed while printing/paused; heat waits untouched; no arming. Tests in `crates/kiseki-printer/tests/control.rs`: console, batch (next line runs), job (continues, done, position, line count), no dwell (false, next dwell runs full time), during M109 (false, wait goes on). Also in this commit (user decisions 2026-12-03 on slice 3): `SET_FAN` on the console allow-list during a print (`job.rs`, test `daemon.rs` `set_fan_during_a_print`), slice 3 PROPOSED rows flipped to DECIDED. No hardware-dependent claim: no hwtest bean. CLI command deferred to ksk-mtl4.
