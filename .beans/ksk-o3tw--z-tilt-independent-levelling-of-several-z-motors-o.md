---
# ksk-o3tw
title: 'Z tilt: independent levelling of several Z motors on one axis'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Several Z steppers map to one role and always move together (kinematics z "a" "b" "c"). A Voron Trident (3 Z) or 2.4 (4 Z) needs a probe-and-correct pass: probe at points near each lead screw, move each Z motor alone by the computed correction (per-motor moves outside the kinematics), then re-home Z. Needs: per-stepper relative moves on one axis, probe points / lead-screw positions in config, a G-code (Z_TILT-like / G34). Found by ksk-ximf (printers/trident-octopus-ebb36.kdl).

## Progress (2026-11-28, branch ztilt)

- [x] Config: `z-tilt` node and `probe-offset` on Z, strict validation
- [x] Probe at a point on the switch probe (triggered descent, samples, failure paths)
- [x] Per-motor corrections folded into motor offsets; plane fit; convergence, divergence undo, maxima
- [x] Re-home Z after success; Z unhomed after a failed run with corrections
- [x] `Z_TILT_ADJUST`, CLI `z-tilt` / `probe-at`, `--sim-bed-tilt`
- [x] Simulated tilted bed and probe noise; tests (machine, gcode, config)
- [x] Trident example pivots/points (VERIFY), docs, decisions, hardware tests 142-144
- [x] Follow-up beans: ksk-lddy (bed mesh), ksk-olj4 (QGL, two-motor Z), ksk-1aom (eddy)
- [ ] Review and fix round; user confirmation of the PROPOSED choices
- [ ] Hardware tests 142-144

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 142 (ksk-l673, todo)
