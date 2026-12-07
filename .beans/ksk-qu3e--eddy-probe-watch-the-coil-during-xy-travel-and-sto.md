---
# ksk-qu3e
title: 'Eddy probe: watch the coil during X/Y travel and stop before the bed gets too close'
status: completed
type: feature
priority: normal
created_at: 2026-12-07T02:02:41Z
updated_at: 2026-12-07T10:25:52Z
parent: ksk-ppoi
---

Found while landing bed probing (ksk-k2ic); idea from the user, 2026-12-06.

## The gap

Probing at a point (Z tilt, bed mesh, probe-at; `measure_bed` in
`crates/kiseki-machine/src/probe.rs`) travels in X/Y at the probing height
and only learns the bed height once it is at the point. Nothing watches the
probe during the travel. What protects the travel is a config rule: the
height must exceed the largest tilt the firmware itself may have applied
(`max-skew`, `max-total-correction`). That does not cover a bed that starts
badly out (a screw turned by hand with the motors off): if the bed at a
point is more than the travel height above where it is at the homing point,
the nozzle reaches it on the way across. The switch probe has the same
exposure (not in scope here unless nearly free: a switch probe that triggers
during travel says the same thing).

## The idea

Run the eddy sensor while moving to each point and stop if the bed comes
closer to the coil than a configurable threshold.

- The device already stops a group of motors when the eddy reading crosses a
  threshold (`TriggerCondition::Probe`, used by Z homing's approach, relayed
  by the host when the probe is on another device). Run the X/Y travel of a
  point measurement as that kind of move, with the threshold at a configured
  minimum clearance.
- Config: a minimum travel clearance on the eddy probe (name to choose with
  the user; default from the calibration and the nozzle-to-coil height).
- On a stop: the machine stays Ready (a refusal, not a fault), the toolhead
  is where it stopped, Z lifts if it can, and the message says where the bed
  came too close and how close. A stale or erroring stream during a guarded
  travel stops it too.

## To settle in a design pass (not verified)

- [x] Does the triggered stop work over X/Y motors with the sensor on a second device (Trident: coil on the EBB36, X/Y on the Manta) with no firmware or wire change?
  Yes: trigger::run and fw-core's EddyProbe arming are motor-agnostic; only a host-side vector version of plan_triggered is needed (proposal Q1).
- [x] Stopping distance at travel speed against the threshold: relay latency (about 2.7 ms measured in the simulator for the toolhead probe) plus deceleration; the threshold or the travel speed must cover the bed's worst slope. Numbers for the Trident (200 mm/s travel).
  2.2 mm of X/Y at 200 mm/s x 11 ms, 0.02 mm of height on a 1 % slope: the threshold does not bound the speed; the coil offset and step loss in the immediate stop do (keep-homed speed, Q2).
- [x] Position after a triggered X/Y stop (CoreXY: coupled motors; homing references them by a shift along the axis): X/Y must stay homed with the right position.
  Exact from the mirror-checked read-back (A/B stop on one tick); queue idle so nothing to resync; X/Y unhomed only above the keep-homed speed (Q3).
- [x] Reading validity while moving in X/Y (the calibration is stationary; edges, clips, bed holes read as far or as a jump): what is a stop, what is ignored.
  Stop: numeric past g (trigger-samples in a row); fault: error/stale/keepalive; ignored: far; raised metal reads close and stops (Q4).
- [x] The simulator: the simulated coil already follows the bed model along the travel; a test bed that starts beyond the travel height.
  Verified (Bed::gap at the coil per conversion); set_bed_tilt after Z homing; add min_nozzle_gap; test list in Q5.
- [x] Whether the travel-clearance config rule can then be relaxed (and ksk-yieg, its amplification outside the pivot triangle, closed by this).
  Yes for the eddy path with the guard on (slice 3); ksk-yieg's eddy half closed, switch half stays (Q6).

## Then

Coarse pre-levelling builds on this (its own bean, blocked by this one).
hwtests 290 and 291 (eddy Z tilt on a three-Z printer) wait for this.

## Design (2026-12-06)

Proposal: docs/eddy-travel-guard-proposal.md (PROPOSED, decisions open).
Handoff: docs/handoff/ksk-qu3e-design.md.

## Slices

- [x] slice 1: guarded X/Y travel in measure_bed, derived guard height, stop handling, sim tests (ksk-3mdo; built on the simulator, docs/handoff/ksk-3mdo.md)
- [x] slice 2: probing { guard-height | "off"; guard-slope }, guard on the Z descent, Z tilt re-home travel, eddy homing's xy move (ksk-hmok; built on the simulator, docs/handoff/ksk-hmok.md)
- [x] slice 3: drop the racking travel clearance for the eddy path with the guard on; narrow ksk-yieg (ksk-ipvt; built on the simulator in its conservative form, only where guard-slope covers the racking; docs/handoff/ksk-ipvt.md)
- [x] hwtest beans from the proposal created (by slice 1): hwtest 292 to 295 (ksk-9zmt, ksk-zz6r, ksk-84k5, ksk-yo7z)
- optional, draft: switch probe guard (ksk-rzdb)

## Summary of Changes

All three slices are built and run on the simulator only (proposal docs/eddy-travel-guard-proposal.md, "As built: slice 1/2/3"; handoffs docs/handoff/ksk-3mdo.md, ksk-hmok.md, ksk-ipvt.md).

- Slice 1 (ksk-3mdo): every X/Y travel of a bed measurement (Z tilt, bed mesh, probe-at) runs as a triggered move on the eddy reading (host-relayed when the coil is on another device); a bed closer than the guard height stops it, the machine stays Ready, Z lifts if it can, the message says where and how close; an erroring or stale stream faults.
- Slice 2 (ksk-hmok): `probing { guard-height <mm> | "off"; guard-slope <percent> }`, following the user's direction of 2026-12-06 (the guard is settable in two forms, a slope in percent it must cover and a distance; a slope the geometry cannot cover at the configured `scan-height` is refused at load naming the `scan-height` that would; with both, the larger height wins); the guard also on the Z descent to `scan-height`, Z tilt's travel back to the homing point and eddy Z homing's move to its `xy-position`; at most one blind Z lift until Z homes; the delta-review minors (raise-Z-first advice, the blind lift counted before it runs, its refusal).
- Slice 3 (ksk-ipvt): Z tilt's travel clearance `scan-height >= max(max-skew, max-total-correction) + 1` dropped for the eddy path where the guard is on and `guard-slope` covers the racking's slope over the pivots; its review found that the old rule also bounded the unguarded correction move, now bounded by its own eddy rule (`scan-height >= H + 1`, H the highest bed under the parked nozzle; the level a correction leaves widens the reading window). ksk-yieg narrowed to the switch path and mis-declared pivots.

Not run on hardware: hwtests 292 to 295 (ksk-9zmt, ksk-zz6r, ksk-84k5, ksk-yo7z), 299 (ksk-r40a) and 300 (ksk-37yz); hwtests 290 and 291 (ksk-oxkf, ksk-2q32) and coarse pre-levelling (ksk-dscn) were waiting for this bean.

Still the user's to confirm: the names `guard-height` / `guard-slope` and the 2.5 % `guard-slope` default (decisions 2 and 3 of the proposal), and the conservative form of slice 3 with its correction-move rule (decision 8).

Moved to ksk-ppoi (todo, not slices): ksk-od7d (per-travel overhead), ksk-rych (naming the device fault); the draft ksk-rzdb (switch probe guard) too.
