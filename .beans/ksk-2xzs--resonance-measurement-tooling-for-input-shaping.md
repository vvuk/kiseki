---
# ksk-2xzs
title: Resonance measurement tooling for input shaping
status: in-progress
type: feature
priority: normal
created_at: 2026-11-30T21:16:43Z
updated_at: 2026-12-07T19:47:32Z
parent: ksk-ppoi
---

Out of scope of ksk-flk6. Measure each axis' resonance (accelerometer on the toolhead/bed, or a guided ringing test print with a ruler formula) and suggest shaper type, frequency and damping. Today the frequency comes from hardware-test-queue #177 by hand.

## Design (2026-12-06)

Proposal: docs/resonance-measurement-proposal.md (ACCEPTED, not built). Decisions 1-8 DECIDED by the user 2026-12-06 (option (a) each); decision 9 (job-scoped shaper restore) OPEN after fix round 1. Handoff: docs/handoff/ksk-2xzs.md. Both routes, ringing tower first (DECIDED).

- [x] design proposal
- [x] user decisions 1-8 (section 10)
- [x] design review fix round 1 (dedicated excitation generator, R1 host support)
- [x] user decision 9 (section 10; decided (a) 2026-12-06)
- [x] slice 1a: macro-readable limits and shapers, job-scoped shaper restore (ksk-w4zz)
- [x] slice 1b: tower macros and doc (ksk-di85)
- [x] slice 2: analysis library (ksk-uxk2)
- [x] slice 3: wire, fw-core, simulator (ksk-qrcv, ksk-maqx, ksk-po2c)
- [x] slice 4: excitation generator, measurement run, daemon, CLI (ksk-wrp4; simulator only)
- [x] slice 5: firmware SPI (G0B1) and ADXL345 task (ksk-wwyf; built, never run on hardware)
- [x] slice 6: web section on #/calibration (ksk-qgcu; simulator only)
- [ ] slice 7: H723 SPI or Ender 3 sensor, only if decided later


Slice 4 (ksk-wrp4): built on the simulator and documented (2026-12-07); open: ksk-9mu5, hwtests 308 to 311.
