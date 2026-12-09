---
# ksk-4a5a
title: 'hwtest 351: Sovol Zero LIS2DW12 axis signs and mapping, and a resonance measurement of X and Y'
status: todo
type: task
created_at: 2026-12-09T06:12:33Z
updated_at: 2026-12-09T06:12:33Z
parent: ksk-klkn
blocked_by:
    - ksk-37vn
---

Closes: which sensor axis and sign follows which printer axis on the Zero (the stock setup maps the sensor's axes as x, z, y; Kiseki has no axis mapping: the measurement fits the orientation in its 5 to 8 Hz band, docs/resonance-measurement-proposal.md 3.6), and that a measurement with the LIS2DW12 gives the scale g1 near 1 (the per-range sensitivity, DS11811 Rev 9 Table 3 p. 6, over the left-justified word).
Equipment: Sovol Zero, toolhead image with the LIS2DW12 (ksk-iwoq), a config with the accelerometer and resonance-test (sample-rate 1600 or 800; 3200 is refused for this chip).
Setup: toolhead at rest; then slow single-axis moves.
Do: (1) at rest record the mean per sensor axis (which reads ±1 g); (2) a +X move then a +Y move at a moderate acceleration, record the sign and axis of the response; (3) resonance.check and resonance.measure on X and on Y.
Expected: (1)/(2) record the mapping (expected x, z, y as the stock setup, signs recorded); (3) both measurements succeed, orientation scale g1 within 0.8 to 1.25 (the analysis' bound) and recorded, nothing lost, alignment under 3 ms.
Implementation: ksk-bthe, ksk-iwoq
