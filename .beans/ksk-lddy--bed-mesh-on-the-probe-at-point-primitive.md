---
# ksk-lddy
title: Bed mesh on the probe-at-point primitive
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-11-28T18:03:55Z
---

Reuse Machine::probe_point / Inner::probe_point (crates/kiseki-machine/src/ztilt.rs: switch probe, homing-style trigger-time reference, samples with spread check, lift-and-travel, failure paths) for bed meshing (ksk-3is6). Needs: its own settings (the probe settings now live in `z-tilt`: lift, speeds, samples, tolerances; split them into a probe-level node shared by both), a grid, mesh storage and application in the planner. Found by ksk-o3tw.
