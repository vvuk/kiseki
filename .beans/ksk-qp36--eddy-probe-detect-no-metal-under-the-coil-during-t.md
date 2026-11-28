---
# ksk-qp36
title: 'Eddy probe: detect no metal under the coil during the approach'
status: todo
type: feature
priority: normal
created_at: 2026-11-28T03:01:16Z
updated_at: 2026-11-28T03:16:47Z
parent: ksk-ppoi
---

Deferred from the ksk-g84e fix round. With no metal under the coil (wrong xy-position/offset, sheet removed, coil fallen off) probe homing never triggers and the nozzle is driven into the bed until the approach bound (travel + 2 x retract) ends it; the machine then faults (no retry). Cheap mitigation: stream during the approach and require the probe frequency to change by a minimum (from the calibration's slope) over the first N mm, else stop early. Needs the stream on during a triggered move (host CPU and link budget) and a threshold that a real coil far from the bed still passes (amplitude-high 'far' samples have no value). docs/eddy-probe.md 'No metal under the coil'.



Delta review addition: a far-run check. Every sample during the approach being amplitude-high (far) for more than N mm of travel after the start is suspicious (too much drive current, another sheet, hot bed, moved coil can keep AHE set down to the bed). With the stream on during the approach, stop when far persists past (start Z - expected far region) or past N mm. Partly covered now when Z is homed (approach floor trigger - 1.5 mm, min 0.3 mm); the unhomed case still runs the full bound.
