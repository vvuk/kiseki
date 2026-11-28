---
# ksk-qp36
title: 'Eddy probe: detect no metal under the coil during the approach'
status: todo
type: feature
created_at: 2026-11-28T03:01:16Z
updated_at: 2026-11-28T03:01:16Z
parent: ksk-ppoi
---

Deferred from the ksk-g84e fix round. With no metal under the coil (wrong xy-position/offset, sheet removed, coil fallen off) probe homing never triggers and the nozzle is driven into the bed until the approach bound (travel + 2 x retract) ends it; the machine then faults (no retry). Cheap mitigation: stream during the approach and require the probe frequency to change by a minimum (from the calibration's slope) over the first N mm, else stop early. Needs the stream on during a triggered move (host CPU and link budget) and a threshold that a real coil far from the bed still passes (amplitude-high 'far' samples have no value). docs/eddy-probe.md 'No metal under the coil'.
