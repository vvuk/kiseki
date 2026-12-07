---
# ksk-oxkf
title: 'hwtest 290: Z tilt with an eddy probe on a three-Z printer (ksk-61mc)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:10:31Z
updated_at: 2026-12-07T09:58:48Z
parent: ksk-jnvq
blocked_by:
    - ksk-61mc
    - ksk-obj2
    - ksk-qu3e
---

Closes: eddy Z tilt on hardware (ksk-61mc, docs/bed-probing-proposal.md 'As built (slice b)'). Needs a three-Z printer with an eddy coil (not on the bench as of 2026-12-06).
Implementation: ksk-61mc
Equipment: three-Z printer, eddy coil on the toolhead, calibrated with calibrate height covering `scan-height` + D (the config check says).
Setup: Z_TILT config as the sim fixture configs/sim/trident-eddy.kdl with the real pivots, their coordinates measured to within a few mm with the eddy probe; bed at printing temperature.
Do: turn one Z screw by about 0.5 mm by hand with the motors released; G28; Z_TILT_ADJUST; record every pass's spread and the reading noise at `scan-height`; run it again; print a first layer.
Expected: converges within max-iterations to tolerance; reading spread per point within sample-tolerance at `scan-height`; Z homed again without a fault (Z stays homed with its reference shifted by the predicted bed shift at the homing point, then an ordinary homed eddy homing: the report shows one approach and a correction at most `max-total-correction x sum |delta w_i|` (docs/bed-probing-proposal.md: about 0.1 mm with the pivots 10 mm off, about 0.05 mm with them 5 mm off at the fixture's homing point, double with the real Trident's limits; a few hundredths with pivots right to a few mm, which the Setup asks for: measure the pivot coordinates with the eddy probe first); check with a feeler gauge at the homing point that Z matches); the second run corrects nothing (or within tolerance); first layer even by eye.
