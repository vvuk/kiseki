---
# ksk-nzv1
title: Bring docs/dev and docs/user up to date with main (2026-12-02)
status: completed
type: task
created_at: 2026-12-02T19:01:52Z
updated_at: 2026-12-02T19:01:52Z
---

The developer and user guides had fallen behind: daemon slices 2b-3b, device ownership locks, host liveness, cargo build-fw and --flash (probe-rs, Katapult, RP2040 ROM), RP2040 firmware, the 2026-11-30 hardware session, nextest check levels, bound fans and sensors, probe approach bounds.

## Summary of Changes

- dev 01/02: daemon and RP2040 in the overview and glossary; repo map gains kiseki-fwbuild, kiseki-fw-rp, the daemon/build/flash crates in the graph, build options in the build hash, configs/sim, start-reading rows.
- dev 03: missing endpoints and topics (host/alive, eddy-probe/stats, led/info, led/write).
- dev 05/07/08: the RP2040 crate, new source files; bound fans, temperature sensors, single-colour LEDs; probe approach bounds and the probe on its own device.
- dev 09: two front ends, bring-up failure makes boards safe, one owner per device, liveness lifeline, slices 1-3b, new invariants.
- dev 10: timed sim step output, motorless RP2040 boards, real-time test list, daemon and fwbuild tests, Miri filters and gate, everyday checks vs landing gate.
- dev 11: cargo build-fw as the main path, cargo build-rp, full KISEKI_* list, RP2040 family, a proper build tool and --flash section.
- dev 12: the 2026-11-30 hardware session, new not-run rows (daemon, ownership, liveness, flash, Eddy USB), simulator-only features, open problems refreshed.
- user README/01/04-09: hardware status after the 2026-11-30 session, daemon built, cargo build-fw/--flash prerequisites, nextest, hwtest configs and the Eddy USB board, liveness row, bootloader note.
