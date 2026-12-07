---
# ksk-yrhe
title: 'Bed probing: probing { scan-height } for the eddy probe; no load-time height check without z-tilt/bed-mesh'
status: completed
type: task
created_at: 2026-12-07T02:18:10Z
updated_at: 2026-12-07T02:18:10Z
parent: ksk-ppoi
---

User decision 2026-12-06, follow-up to ksk-k2ic.

- [x] scan-height setting (eddy meaning), lift switch only; conflicts and wrong-kind refusals
- [x] default for scan-height that the default calibration accepts
- [x] eddy path uses scan-height everywhere (travel, readings, window rule, clearance, position-max, messages)
- [x] migrate eddy configs and test configs
- [x] remove load-time window check for an eddy printer without z-tilt or bed-mesh
- [x] tests
- [x] docs, beans (qu3e, dscn, yieg, hwtests 289-291, a23a note)

## Summary of Changes

- `probing { scan-height }` (eddy probe as Z endstop: coil Z for travel and readings); `lift` switch only. Both set: error; `lift` with eddy: error (use scan-height); `scan-height` otherwise: error (use lift). Defaults lift 5, scan-height 3.
- `ProbingConfig::height: ProbeHeight { Lift, ScanHeight }` resolved at load from the Z endstop (one value); `BedProbe::{Switch { lift }, Eddy { scan_height }}` carry it into `measure_bed`; every eddy check and message names `scan-height`.
- No load-time probe-at window check (review fix round: also none for z-tilt without a mesh); each procedure checks the reading window with its own depth, the same at load and at run time (mesh `max-range`, Z tilt its own D, probe-at the default depth); `bed_probe` takes the caller's depth and refuses before motion. `scan-height <= position-max` checked at load for every eddy Z endstop.
- Configs migrated (ender3-skr-mini-eddy, ender3 test fixture, sim trident-eddy), same values. Tests for each refusal, defaults, change 2 (no motor step), and coil height through probe-at / Z tilt / mesh.
- Docs: config.md, bed-probing-proposal.md (as built follow-up), host-architecture.md, eddy-probe.md, user 03 and 06, dev 08, 12-status; hwtests 289-291 and ksk-yieg wording; note on ksk-a23a.
- Hardware: the Ender eddy config's behaviour on hardware is covered by hwtest 289 (ksk-obj2); no new hwtest.
