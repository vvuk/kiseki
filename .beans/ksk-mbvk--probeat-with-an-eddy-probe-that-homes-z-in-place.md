---
# ksk-mbvk
title: probe.at with an eddy probe that homes Z in place
status: draft
type: feature
created_at: 2026-12-06T22:59:41Z
updated_at: 2026-12-06T22:59:41Z
---

An eddy printer that homes Z in place (no Z homing `xy-position`, user decision 2026-12-02) gets `probe.at` refused by `bed_probe` ("probing needs Z homing toward min on the probe at an `xy-position`"), as the bed mesh and Z tilt already are: the measured heights have no fixed zero when Z is zeroed wherever the toolhead stood. Found in the review of ksk-owpg (finding 7). Options if wanted: zero `z` at the calibration-xy (where the calibration was made), or report the raw coil height. Decide with the user; nothing to do until an in-place eddy printer needs probe.at.
