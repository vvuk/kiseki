---
# ksk-61mc
title: 'Bed probing slice b: Z_TILT_ADJUST with the eddy probe, simulated three-Z eddy printer'
status: todo
type: task
created_at: 2026-12-06T22:10:12Z
updated_at: 2026-12-06T22:10:12Z
parent: ksk-k2ic
blocked_by:
    - ksk-owpg
---

docs/bed-probing-proposal.md, slice b. Config: z-tilt accepts endstop eddy-probe= (xy-position required, coil points inside the X/Y limits, span on coil X/Y, lift clearance above Z0, reading window lift +- max_probe_depth inside 0.5..calibrate height; the descent-floor check switch only). Machine: unhome Z before the re-home after eddy corrections; out-of-range wording ('level by hand'); pivots mentioned only for out-of-range after a correction. Sim: configs/sim/trident-eddy.kdl (includes the Trident, eddy on the EBB36 I2C header, Z on the eddy probe, probing lift 3). Completes ksk-1aom (the sim's eddy height already follows the bed model since ksk-lddy: prove it by test; fix docs/eddy-probe.md 'Simulator').

- [ ] config rules and their tests
- [ ] unhome-before-re-home, wording
- [ ] configs/sim/trident-eddy.kdl
- [ ] tests (proposal 'Tests', slice b table), including G28 + Z_TILT_ADJUST + print in kiseki-gcode
- [ ] docs: config.md 'Z tilt', host-architecture 'Z tilt', eddy-probe 'Simulator', user guide
- [ ] hwtest 283, 284 beans; ksk-1aom completed
