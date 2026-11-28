---
# ksk-3is6
title: 'Eddy probe: rapid bed scan while moving'
status: todo
type: feature
created_at: 2026-11-28T01:53:35Z
updated_at: 2026-11-28T01:53:35Z
parent: ksk-ppoi
---

Deferred from ksk-g84e. Rapid scan at a fixed height (eddy-ng rapid_scan, recommends 2 mm) using the probe stream and the calibrated map; needs a bed mesh in the planner first.

## Status after ksk-lddy (2026-11-28)

Done in ksk-lddy: the bed mesh in the planner (grid, bilinear evaluation, Z
compensation with bounded subdivision, fade) and an eddy mesh by STATIC
readings: at each grid point the toolhead stops at the probing lift height,
settles and averages `samples` calibrated readings of `dwell-ms`
(`Inner::mesh_eddy_point`, `docs/eddy-probe.md` "Bed mesh by static
readings").

What remains here (the rapid scan):

- [ ] Stream readings while the toolhead moves along the serpentine at the
  scan height (no stops): timestamp every sample on the device clock and
  attribute it to the toolhead X/Y from the bit-exact mirror at that tick
  (the same tick reference homing uses); account for the conversion time
  (half a conversion behind, `sample_offset_ticks`) and motion blur over
  one conversion.
- [ ] Bin the samples into the grid cells (or fit the grid from scattered
  points: least squares with a smoothness term), with outlier rejection.
- [ ] A scan speed bound from the sample rate and the wanted spatial
  resolution; refuse far/error samples as the static path does.
- [ ] Compare against the static mesh on the simulator and on hardware
  (time saved, agreement within noise).

