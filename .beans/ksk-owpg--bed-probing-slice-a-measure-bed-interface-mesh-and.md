---
# ksk-owpg
title: 'Bed probing slice a: measure_bed interface, mesh and Z tilt on it, probe.at with the eddy probe'
status: todo
type: task
created_at: 2026-12-06T22:10:12Z
updated_at: 2026-12-06T22:10:12Z
parent: ksk-k2ic
---

docs/bed-probing-proposal.md, slice a. New crates/kiseki-machine/src/probe.rs: BedProbe enum (Switch, Eddy), Inner::bed_probe (static refusals before motion), Inner::measure_bed (travel at lift, switch descents moved from ztilt.rs, eddy readings moved from mesh.rs, sample checks, abort points, faults, safe lift, one error wording), PointProbe moved there with z = bed surface Z in the homing frame (+ = bed higher) and a kind field; MachineError::Probe. Mesh (grid and zero), Z tilt and Machine::probe_point call it; mesh_switch_point, mesh_eddy_point, mesh_safe_lift removed. probe.at gains kind, z changes meaning for the switch probe (minus homing position); CLI text; web types/fixture. Behaviour of mesh and Z tilt unchanged: existing tests green.

- [ ] probe.rs: BedProbe, bed_probe, measure_bed, PointProbe (kind, bed-surface z)
- [ ] mesh, Z tilt, probe_point on it; old branches deleted
- [ ] MachineError::Probe and its API error-code arm
- [ ] probe.at: kind, z meaning; kiseki-cli text; web types and fixture
- [ ] tests: existing green; switch and eddy agree on the same simulated bed; probe_point with the eddy probe (value, refusals, abort, never below lift)
- [ ] docs: host-architecture 'Probe at a point', eddy-probe 'Bed mesh by static readings', user guide probe-at
- [ ] hwtest 282 bean
