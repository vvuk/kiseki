---
# ksk-k2ic
title: 'Bed probing: one bed-height measurement for every levelling procedure; Z tilt with the eddy probe'
status: todo
type: feature
created_at: 2026-12-06T22:10:01Z
updated_at: 2026-12-06T22:10:01Z
parent: ksk-ppoi
---

Design: docs/bed-probing-proposal.md (PROPOSED 2026-12-06, decisions open). One internal measurement (BedProbe enum, Inner::measure_bed, PointProbe with the bed-surface z and kind) used by probe_point (probe.at, probe-at), the bed mesh and Z tilt, shaped for quad gantry levelling (ksk-olj4). Z_TILT_ADJUST with the eddy probe as the Z endstop (stationary readings at lift), a simulated three-Z eddy printer. Two slices. Absorbs ksk-1aom; ksk-a23a stays separate (see the proposal, 'Probe selection').
