---
# ksk-owpg
title: 'Bed probing slice a: measure_bed interface, mesh and Z tilt on it, probe.at with the eddy probe'
status: completed
type: task
priority: normal
created_at: 2026-12-06T22:10:12Z
updated_at: 2026-12-06T22:39:52Z
parent: ksk-k2ic
---

docs/bed-probing-proposal.md, slice a. New crates/kiseki-machine/src/probe.rs: BedProbe enum (Switch, Eddy), Inner::bed_probe (static refusals before motion), Inner::measure_bed (travel at lift, switch descents moved from ztilt.rs, eddy readings moved from mesh.rs, sample checks, abort points, faults, safe lift, one error wording), PointProbe moved there with z = bed surface Z in the homing frame (+ = bed higher) and a kind field; MachineError::Probe. Mesh (grid and zero), Z tilt and Machine::probe_point call it; mesh_switch_point, mesh_eddy_point, mesh_safe_lift removed. probe.at gains kind, z changes meaning for the switch probe (minus homing position); CLI text; web types/fixture. Behaviour of mesh and Z tilt unchanged: existing tests green.

- [x] probe.rs: BedProbe, bed_probe, measure_bed, PointProbe (kind, bed-surface z)
- [x] mesh, Z tilt, probe_point on it; old branches deleted
- [x] MachineError::Probe and its API error-code arm
- [x] probe.at: kind, z meaning; kiseki-cli text; web types and fixture
- [x] tests: existing green; switch and eddy agree on the same simulated bed; probe_point with the eddy probe (value, refusals, abort, never below lift)
- [x] docs: host-architecture 'Probe at a point', eddy-probe 'Bed mesh by static readings', user guide probe-at
- [x] hwtest 282 bean

## Summary of Changes

- New crates/kiseki-machine/src/probe.rs: ProbeKind (public), PointProbe (moved from ztilt.rs, new field kind; z = bed surface Z in the homing frame, + = bed higher, both kinds), BedProbe { Switch, Eddy }, Inner::bed_probe (refusals before motion: no Z homing, not toward min or no xy-position, sensorless/no Z endstop, eddy not working / not calibrated / session open), Inner::measure_bed (Z up to lift, travel, switch descents moved from ztilt.rs with every outcome and the halted-mid-descent detection, eddy readings moved from mesh.rs, spread check, abort points with fault reason '<op>: aborted', safe lift within half a Z microstep, one error wording 'probing at X.. Y.. (<kind> probe at X.. Y..): why').
- MachineError::Probe (bare text); Z tilt wraps it in ZTilt, the mesh in Mesh with '; no mesh applied'. No API error-code arm needed: kiseki-printer maps errors by machine state, not by variant.
- Z tilt and the bed mesh (grid and zero) call measure_bed; mesh_switch_point, mesh_eddy_point, mesh_safe_lift and the mesh's eddy readiness checks deleted. Z tilt also refuses an eddy BedProbe in the machine (guard; the config refuses first).
- Machine::probe_point (probe.at, kiseki-cli probe-at) works with the eddy probe; ProbeAtResult gains kind ('switch'/'eddy'); output line names the kind and 'bed z'; web types.ts and fixture.json.
- Tests: existing Z tilt, mesh, eddy, halt, G-code and daemon tests unchanged and green (no test asserted a raw trigger Z with a non-zero homing position; the Trident homes at position 0). New tests/probe.rs: switch and eddy agree on the same bed; eddy value with an offset coil over a non-planar bed, never below lift; refusals before motion; failures after travel; abort mid-reading.
- Docs: host-architecture 'Probe at a point', 'Measuring'; eddy-probe 'Bed mesh by static readings'; dev/08; user guide 06 probe-at; daemon-proposal probe.at row; 12-status row; proposal 'As built (slice a)'.
- Hardware: hwtest 282 (ksk-obj2). Flaky test seen during the run: ksk-3mqo.

## Fix round (review findings)

- Eddy reading window, one rule (`kiseki_config::probing::eddy_window_problem`, `probe_at_depth`, `EDDY_MIN_CLEARANCE` moved there): the mesh's config check uses it; without a mesh, an eddy Z endstop homing at an `xy-position` is checked at config load with the probe-at depth; `bed_probe` checks it again before motion. `configs/printers/ender3-skr-mini-eddy.kdl` gains `probing { speed 50; lift 2.5 }`; hwtest 282 compares against a feeler gauge instead of a mesh (no `bed-mesh` on the real printer).
- Tests: the window refusal (config, both directions, not applied when homing in place; machine, no motion); the switch probe at Z homing `position` 0.8 and -0.4 (probe_point, Z tilt, mesh; slow list); the abort test proves the abort landed inside a reading.
- Docs: host-architecture (eddy pump/link error is a refusal; Geometry in bed-surface Z; the window), config.md "Probing", user guide 06, proposal as-built. Follow-up ksk-mbvk (probe.at for in-place eddy homing, draft).
