---
# ksk-oxkf
title: 'hwtest 283: Z tilt with an eddy probe on a three-Z printer (ksk-61mc)'
status: todo
type: task
created_at: 2026-12-06T22:10:31Z
updated_at: 2026-12-06T22:10:31Z
parent: ksk-jnvq
blocked_by:
    - ksk-61mc
    - ksk-obj2
---

Closes: eddy Z tilt on hardware (ksk-61mc, docs/bed-probing-proposal.md). Needs a three-Z printer with an eddy coil (not on the bench as of 2026-12-06).
Equipment: three-Z printer, eddy coil on the toolhead, calibrated with calibrate height covering lift + D (the config check says).
Setup: Z_TILT config as the sim fixture configs/sim/trident-eddy.kdl with the real pivots; bed at printing temperature.
Do: turn one Z screw by about 0.5 mm by hand with the motors released; G28; Z_TILT_ADJUST; record every pass's spread and the reading noise at lift; run it again; print a first layer.
Expected: converges within max-iterations to tolerance; reading spread per point within sample-tolerance at lift; Z homed again without a fault; the second run corrects nothing (or within tolerance); first layer even by eye.
