# Bed probing: one "bed height at a point" for every levelling procedure (proposal)

Status: PROPOSED 2026-12-06 (feature ksk-k2ic; slices ksk-owpg, ksk-61mc). Slice a
(ksk-owpg) is built on the simulator, on the recommended option of every
decision below (still unconfirmed by the user): "As built (slice a)" at the
end. Slice b (eddy Z tilt) is not built. Everything marked PROPOSED is the designer's choice; OPEN items wait
for the user ("Decisions needed from the user" at the end). No firmware and
no wire change: everything is host code in `kiseki-machine`, plus config
checks in `kiseki-config`, one API field and the simulator printer config.

## What it is and is not

**Is.** One internal measurement, "the bed's height at this point", that
both probe kinds implement and that `probe_point` (`kiseki-cli probe-at`,
API `probe.at`), the bed mesh and Z tilt call, shaped so quad gantry
levelling (ksk-olj4) can call it unchanged. On top of it, `Z_TILT_ADJUST`
with the eddy probe as the Z endstop, and a simulated three-Z printer with
an eddy probe that converges for real.

**Is not.** Quad gantry levelling itself, two-motor Z, choosing a levelling
probe other than the Z endstop (ksk-a23a, see "Probe selection"), a
continuous eddy scan while moving (ksk-3is6), temperature compensation,
the web front end beyond the generated API types. No plugin system: two
probe kinds, one enum.

## What exists today (checked against the code, 2026-12-06)

| piece | where | what it does |
|---|---|---|
| `Inner::probe_point(x, y, depth)` | `kiseki-machine/src/ztilt.rs` | switch probe only: lift, travel, open check, `samples` triggered descents (`probe_descent`), floor `position - depth - 0.5`, spread check, safe lift; returns `PointProbe { nozzle, probe, z, samples, spread }` with `z` = **logical Z at the trigger** |
| `Inner::mesh_switch_point` | `mesh.rs` | `probe_point(..).z - homing position`, error re-prefixed (trims `"z-tilt: "`) |
| `Inner::mesh_eddy_point` | `mesh.rs` | eddy: lift, travel, `settle-ms`, `samples` x `eddy_probe_measure(dwell-ms)`, error/far/range/spread checks; returns `Z - mean height` |
| eddy readiness checks | `mesh.rs` `mesh_calibrate` | not ready, not calibrated, calibration session open |
| `probe_point` with an eddy Z endstop | `probe_descent` | fails late with "the Z axis has no endstop (probe)" after travelling: **today `probe.at` does not work with the eddy probe** |
| Z tilt refuses eddy | `kiseki-config/src/ztilt.rs` line ~309 | config error "not supported yet" |
| simulator eddy height | `kiseki-machine/src/sim.rs` `Bed::gap` | **already follows the bed model**: the plane through the Z motors' own positions at the `z-tilt` pivots, plus `bed_tilt` and `bed_surface`, at the coil X/Y (`probe_xy_offset`, the eddy `offset` when Z homes on it), minus `bed_z` |

Two older texts disagree with the code and with this proposal; they are
not edited here (pointers added):

- ksk-1aom says the simulator's eddy height ignores the bed tilt model.
  That was true when the bean was written (2026-11-28); since the bed mesh
  (ksk-lddy) the simulated coil reads `Bed::gap`, which includes the tilt
  and the Z motors' individual positions at the pivots. The only reason a
  simulated three-Z eddy printer cannot level today is the config refusal
  above (pivots are only built from a `z-tilt` node). Slice b proves it
  with a test rather than changing the model.
- `docs/eddy-probe.md` "Simulator" says the probe's height is "the
  toolhead Z minus `bed_z`"; the code uses the bed model ("Bed mesh by
  static readings" in the same doc has it right). Slice b fixes the
  sentence.

## The interface (PROPOSED)

### Shape: an enum, resolved once per run

```rust
// crates/kiseki-machine/src/probe.rs (new; the switch descent moves here
// from ztilt.rs, the eddy point from mesh.rs)

/// The probe that measures the bed: the Z endstop's probe (format 1).
pub(crate) enum BedProbe {
    /// Switch-type probe as the Z endstop: triggered descents.
    Switch { trigger: f64 /* Z homing `position` */, offset: (f64, f64) },
    /// Eddy probe as the Z endstop: stationary readings at `lift`.
    Eddy { offset: (f64, f64) },
}

impl Inner {
    /// Which probe, and every refusal that does not need motion: no Z
    /// probe, Z homing not toward min or without `xy-position`; eddy not
    /// ready, not calibrated, calibration session open. Called before a
    /// run moves anything.
    pub(crate) fn bed_probe(&self, op: &str) -> Result<BedProbe, MachineError>;

    /// Measure the bed with the nozzle at `nozzle` (the probe at nozzle +
    /// offset). `depth`: switch only, how far below the trigger position
    /// a descent may go (plus PROBE_DEPTH_MARGIN); eddy ignores it.
    pub(crate) fn measure_bed(
        &mut self, p: &BedProbe, op: &str, nozzle: (f64, f64), depth: f64,
    ) -> Result<PointProbe, MachineError>;
}
```

Why an enum and not a trait: there are two closed kinds, both need `&mut
Inner` for the whole measurement (motion, device pumps, abort flag,
faults), so a trait object would only pass `Inner` back into itself; the
enum keeps both paths in one module behind one `match`, which is what
removes the mesh's two branches. A third kind (a load-cell nozzle probe,
say) adds a variant. Resolving once per run (`bed_probe`) puts every
static refusal before the first move, as the mesh does today.

### What it returns

`PointProbe` keeps its name (it is re-exported and used by the daemon and
tests) and moves to `probe.rs`:

| field | switch | eddy |
|---|---|---|
| `nozzle` | nozzle X/Y asked for | same |
| `probe` | where the bed was measured: nozzle + `probe-offset` | nozzle + eddy `offset` (the coil centre) |
| `z` | **bed surface Z**: mean over samples of (logical Z at the trigger tick - Z homing `position`) | **bed surface Z**: Z of the toolhead during the readings - mean calibrated height |
| `samples` | per descent, the same bed-surface Z | per reading, the same bed-surface Z |
| `spread` | max - min of `samples` | same |
| `kind` (new) | `Switch` | `Eddy` |

Meaning of `z`, both kinds (PROPOSED, decision 2): the Z of the bed
surface at `probe`, in the Z frame the last Z homing set, compensation
off (motor frame). 0 = the bed where Z homing measured it (the nozzle's
homing point for the switch probe, the coil's for the eddy probe); **+ =
the bed is higher there (closer to the nozzle)**; the nozzle at logical Z
`z` would touch it. For the switch probe this assumes the probe triggers
at the same gap everywhere (as Z tilt and the mesh already do); for the
eddy probe that the calibration holds everywhere on the bed (same
assumption as the mesh; temperature drift as in `docs/eddy-probe.md`).

This is today's mesh value for both kinds (`mesh_switch_point` subtracts
`position`; `mesh_eddy_point` returns `Z - height`), so the mesh code
loses its subtraction and nothing else. Z tilt fits a plane and subtracts
the mean: a constant shift changes nothing. `probe.at` changes: for the
switch probe its `z` was the trigger Z, now it is that minus the homing
`position` (on the Trident examples `position` is the measured trigger
height; on a printer with `position 0` nothing changes).

### What it owns and what stays with the caller

| owned by `measure_bed` | stays with the caller |
|---|---|
| X, Y, Z homed (refuses `NotHomed`) | which points, in which order |
| Z up to `lift` first, then X/Y at `speed` (the probe never travels low) | `depth` (switch floor): Z tilt `max-correction`, mesh `max-range`, `probe.at` the existing default |
| switch: "reads triggered before the descent", `samples` descents at `probe-speed`, `sample-retract`, floor, clock-quality retries, trigger outcomes | interpreting `z`: mesh `max-range` and the zero shift, Z tilt plane fit, corrections, divergence, undo |
| eddy: `settle-ms`, `samples` readings of `dwell-ms`, refusal on any error sample, any far sample, below/above the calibrated range, no samples | prefixing the op (`z-tilt: `, `bed-mesh: `) and the suffix (`; no mesh applied`) |
| spread over `sample-tolerance` | what a failure means for the procedure (Z tilt: undo after a correction; mesh: nothing applied) |
| abort points between stages (fault path: `"<op>: aborted"`) | progress events |
| fault mapping (device fault, unconfirmed stop, link loss: `Faulted`) | |
| best-effort lift back to `lift` after a non-fault error, said in the message | |
| one error wording: `probing at X<n> Y<n> (<kind> at X<p> Y<p>): <why>` | |

Errors come back as a new `MachineError::Probe(String)` (PROPOSED), not as
`ZTilt`, so the mesh stops trimming `"z-tilt: "` off the text; `Faulted`
passes through untouched. The API error-code mapping in `kiseki-printer`
gets one arm (refusal class, as `ZTilt`).

Unused settings per kind are as today (`probe-speed` and `sample-retract`
switch only, `settle-ms` and `dwell-ms` eddy only).

### Callers after the change

| caller | today | after |
|---|---|---|
| `Machine::probe_point` (`probe.at`, `probe-at`) | switch only | `bed_probe` + `measure_bed`: works with both; `kind` in the result |
| bed mesh grid and zero | `if eddy { mesh_eddy_point } else { mesh_switch_point }` (twice) | `measure_bed` (twice); `mesh_switch_point`, `mesh_eddy_point`, `mesh_safe_lift` deleted |
| Z tilt | `probe_point(x, y, max_correction)` | `measure_bed(&p, "z-tilt", .., max_correction)` |
| quad gantry levelling (ksk-olj4, not built) | | `measure_bed` per corner point, unchanged: the probe rides the gantry, so `z` is the bed relative to the gantry's Z frame at that point, which is exactly the input its own geometry needs (the sign derivation stays QGL's) |

### Probe selection (ksk-a23a)

Out of scope (PROPOSED, decision 6). The interface makes it cheaper, not
free: `bed_probe` is the one place that decides which probe measures, so
a `probing { probe "..." }` choice would only change that function. What
is not free is the height reference: a probe that is not the Z endstop has
no homing-set zero, so its `z` needs a measured Z offset to the endstop's
frame (a switch probe needs its trigger height; an eddy probe needs its
calibration made against the current Z reference). That is the real work
of ksk-a23a and is left to it.

## Z tilt with the eddy probe (PROPOSED)

### Measurement: stationary readings at `lift` (decision 1)

As the mesh does: no descent, no device trigger, the toolhead at rest at
`lift` while `samples` averaged readings are taken. Against a triggered
descent per point: no motion toward the bed at all during measurement (a
dead or stale probe can not drive the nozzle into the bed), one code path
with the mesh, faster (no descents), and the reading is a stationary
average (the same quantity Z homing sets Z from), not a trigger instant.
The cost: readings are taken at `lift`, higher than the trigger height, so
each reading's resolution is lower (simulator model: about 5 kHz/mm at
4 mm against ±5 Hz noise, about 1 µm; on hardware unmeasured, hwtest 283).

### What changes in the procedure

Nothing in the rounds, the plane fit, the corrections, the divergence
rule, `max-skew` or the undo: they see `PointProbe::z`. Differences:

| topic | switch | eddy |
|---|---|---|
| depth | descent floor `position - max-correction - 0.5` | no meaning; the calibrated range bounds the reading instead (config window below) |
| bed too far off level | "did not trigger within ..." | "below/above the calibrated range at X Y: the bed there is more than <D> mm from the homing point: level it by hand first" |
| failure after a correction | undo the run (pivots mentioned) | the same; the pivots are mentioned only for an out-of-range reading (a sensor error is a sensor error) |
| re-homing on success | ordinary Z homing at `xy-position` | **Z is marked unhomed first**, then ordinary eddy Z homing at `xy-position` (decision 3) |

Why unhome before re-homing (eddy only): eddy Z homing with Z homed bounds
its approach by a floor of `trigger height - 1.5 mm` of the known Z
(`HOMED_APPROACH_BELOW`, `docs/eddy-probe.md` "Approach bounds"). The
corrections just moved the bed under the homing point by up to about
`max-total-correction` (2 mm by default), so the known Z is stale by that
much and a healthy approach can stop at the floor without triggering,
which faults the machine. Unhomed, the approach starts in range (the coil
at `lift` reads a height), so it runs the checked steps with the progress
checks from the first step; the far move and its long bound are never
used. The switch path keeps today's behaviour (its re-home is not bounded
by the known Z).

### Config rules for `z-tilt` with `endstop eddy-probe=` (kiseki-config)

| rule | why |
|---|---|
| Z homing `direction "min"` with `xy-position` (required, as for the mesh) | the zero of `z` and the re-homing place; homing in place would re-zero wherever the toolhead stopped |
| no `probe-offset` (already refused with an eddy endstop); probe X/Y = point + eddy `offset` everywhere (span check, reachability) | the coil has its own offset (ksk-1aom) |
| every coil point (point + offset) inside the X/Y limits | the only bed geometry known; a coil off the bed reads far and refuses, but not over a clip |
| `lift >= max(max-skew, max-total-correction) + LIFT_MARGIN` above Z 0 | travel clearance over a racked bed, as for the switch (whose reference is the trigger `position`) |
| reading window: `lift - D >= EDDY_MIN_CLEARANCE` (0.5 mm) and `lift + D <= calibrate { height }`, `D` = `max_probe_depth` of the points for `max-correction` (the existing function; the bound is symmetric) | every reading of a bed within one round's `max-correction` lies inside the calibration; a bed beyond it is refused at run time as "level by hand", the eddy analogue of the descent floor check |
| `tolerance >= sample-tolerance`, `max-correction <= max-skew`, `<= max-total-correction` | unchanged |
| the descent-floor check (`max_probe_depth >= max-correction + 0.5`) | switch only |

Example: `max-skew 2`, `max-correction 1`, a Trident-like geometry: `lift
3`, `D` about 1.2 mm, so the calibration must reach 4.2 mm: `calibrate {
height 5 }` fits. The config error names both numbers and the fix (raise
`calibrate { height }` and recalibrate, or lower `max-correction`).

### Refusals (every one before motion unless stated)

| refusal | where |
|---|---|
| no `z-tilt` | run |
| X, Y or Z not homed | run |
| motion queued | `Machine::z_tilt_adjust` (as today) |
| calibration session open (also refuses any X/Y move) | `bed_probe` / `eddy_probe_refuse_xy` |
| eddy not ready (bring-up failed) / not calibrated / calibration mismatched | `bed_probe` |
| racking unknown (`zt_skew` None) | run (as today) |
| any reading error, far, out of range, no samples, spread | `measure_bed`, after travel to the point, with the bed lifted back to `lift` (it is already there: readings do not move Z) |
| correction over `max-correction`, total over `max-total-correction`, skew over `max-skew` | run, before moving (as today) |

## Behaviour on fault, abort, stale stream, halt, host loss, restart

Readings move nothing, so every eddy failure during a reading is a
refusal of the procedure, never a motion hazard.

| event | during travel / a correction | during a switch descent | during an eddy reading |
|---|---|---|---|
| `Machine::abort` | the move's own abort (fault path) | as homing (fault path) | `eddy_probe_measure` returns "aborted"; `measure_bed` takes the fault path `"<op>: aborted"`; Z tilt adds the corrections that stay applied |
| eddy error samples (bus error, amplitude flags not tolerated) | not read | n/a | refusal "the probe reported errors" |
| stale / silent stream | not read | n/a | no samples in the window: refusal "no eddy probe sample ... is the eddy probe sampling?" |
| device fault / halt (any device) | move faults (as today) | trigger outcome `Fault`: machine faults | `service()` inside the reading loop sees it: machine faults, `Faulted` passes through (slice b tests it) |
| host link lost | `fault_lost` (as today) | same | same (`service()`) |
| host process dies | device host-loss timers stop motors and heaters (existing; no new state) | same | same |
| restart with Z motors still enabled | `zt_skew` unknown: Z tilt refused until the motors are released (existing) | | |

In Z tilt, a non-fault measurement failure after a correction undoes the
run's corrections (existing rule, now for both kinds); a fault after a
correction reports what stays applied and leaves Z unhomed (existing).
Reaction times are those of the existing paths (a reading is at most
`dwell-ms` plus a few ms); nothing is added to shorten them.

## Simulator (slice b)

- Model: no change needed (see "What exists today"); the eddy coil sees
  `Bed::gap` at the coil X/Y, which follows the Z motors' own positions at
  the pivots and `bed_tilt`. The first slice-b test pins this down
  (correct a known tilt with an eddy printer; the true gap at the three
  points agrees within 2 µm afterwards).
- Printer: `configs/sim/trident-eddy.kdl` (PROPOSED, decision 7), a
  simulator-only fixture like `trident-manta-extras.kdl`: `include
  "../printers/trident-manta-ebb36.kdl"`, replace `axis "z"` with `endstop
  eddy-probe="probe"` and the same homing `xy-position`, add an
  `eddy-probe "probe"` on the EBB36's I2C header (the
  `KISEKI_EDDY_PROBE=I2C.3,I2C.4` pins the firmware block already builds)
  with an `offset`, `calibrate { height 5 }`, and replace `probing` (`lift
  3`, `samples 2`, `dwell-ms 100`, `settle-ms 50`). The coil is on the
  toolhead device and the Z motors on the Manta, so eddy Z homing also
  exercises the relayed stop. `--sim` uses the model calibration
  (`sim::with_model_calibration`) as the existing eddy config does.
- Its build-fw resolve line joins the "Checks" list in `AGENTS.md` only
  if the file is meant to be built for hardware; as a simulator fixture it
  is not (the Ender eddy and Trident lines already cover both images).

## Tests (virtual time)

Slice a (refactor; behaviour unchanged except `probe.at`):

- Every existing test in `kiseki-machine/tests/{ztilt,mesh,eddy_probe,halt}.rs`,
  `kiseki-gcode/tests/{mesh,gcode_offset,print}.rs`,
  `kiseki-printer/tests/gaps.rs` passes unchanged except the `probe.at`
  `z` values (shifted by `position`, asserted against the simulated gap).
- New: the same simulated tilted bed measured by `probe_point` on the
  switch fixture and on the Ender eddy config gives the same `z` at the
  same bed X/Y relative to the homing point (within the probes' noise):
  pins the shared meaning and sign.
- New: `probe_point` with the eddy probe: value, refusals (uncalibrated,
  session open, far, out of range, errors, stale), abort mid-reading (fault
  path), the toolhead never below `lift`.

Slice b (eddy Z tilt, on `configs/sim/trident-eddy.kdl`):

| test | checks |
|---|---|
| converges from a tilted bed | rounds, final spread <= tolerance, true gaps at the points agree, Z homed again, mesh zero consistent afterwards |
| converges with noise and samples | `SimEddyProbeSpec` noise, `samples 3` |
| already level moves nothing | no correction, no re-home |
| swapped pivots diverge and are undone | undo exact (motor microsteps back), Z stays homed |
| bed beyond the reading window | refused before any correction with "level by hand"; after a correction: undone |
| stale stream / bus error mid-run | refusal; corrections undone; no Z motion during readings (motor steps unchanged across the reading) |
| abort during a reading | fault path, message lists applied corrections |
| device halted mid-reading | faults, says so (mirrors `a_device_halted_mid_descent_faults_and_says_so`) |
| re-home after corrections larger than 1.5 mm at the homing point | succeeds (the unhome rule) |
| refusals before motion | session open, uncalibrated, not ready, unhomed, no `xy-position` (config) |
| config | window check, coil outside limits, lift clearance, the error texts |
| G-code | `G28` + `Z_TILT_ADJUST` + a short heated print on the eddy Trident (`kiseki-gcode/tests/print.rs`) |

Slow-test list: each Z tilt run is a few seconds of virtual time; any new
test over 10 s in the parallel run goes on the list (`docs/development.md`).

## Hardware tests (beans under `hwtest: probes, stops, homing, levelling`)

| number | what | slice | needs |
|---|---|---|---|
| hwtest 282 | `probe-at` with the eddy probe on the Ender 3 (SKR + Eddy): repeatability at three points, agreement with the mesh values there and with a feeler gauge at the homing point | a | Ender 3 with the Eddy |
| hwtest 283 | Z tilt with an eddy probe on a three-Z printer: reading noise at `lift`, convergence, re-homing after corrections, a print's first layer | b | a three-Z printer with an eddy coil (not on the bench today) |
| hwtest 284 | Eddy Z tilt refusals on hardware: one screw turned out of the reading window refuses before moving; coil unplugged mid-run refuses and undoes | b | as 283 |

The switch Z tilt tests 142 to 144 and the mesh tests 145, 146 are
unchanged and cover the refactored path (their beans get a note that the
measurement now goes through `measure_bed`).

## Costs

| | |
|---|---|
| flash, RAM (devices) | none: no firmware change |
| wire | none: `eddy_probe_stream` and triggered moves as today; `SCHEMA_HASH` unchanged |
| API | `probe.at` result gains `kind` (`"switch"`/`"eddy"`); `z` changes meaning for the switch probe (decision 2); web `types.ts` and the fixture regenerate |
| host CPU | negligible (a few readings per point) |
| time per point (estimate, unmeasured) | switch, Trident example (lift 5, trigger ~1, 5 mm/s, 3 samples): about 4 x 0.8 s of descents and retracts; eddy (settle 50 ms, 3 x 100 ms readings): about 0.4 s. Travel the same |
| code (estimate) | slice a: +350 / -300 lines in `kiseki-machine` (new `probe.rs`), +30 in `kiseki-printer`/`kiseki-api`; slice b: +150 config, +60 machine, +500 tests, one sim config |

## Staged build plan

| slice | content | crates | size |
|---|---|---|---|
| a | `probe.rs`: `BedProbe`, `bed_probe`, `measure_bed`, `PointProbe` with `kind` and the bed-surface `z`; switch descent moved from `ztilt.rs`, eddy point from `mesh.rs`; mesh, Z tilt, `probe_point` on it; `MachineError::Probe`; `probe.at` works with the eddy probe; API `kind`, CLI text; docs (host-architecture "Probe at a point", eddy-probe "Bed mesh by static readings", user guide probe-at); hwtest 282 | kiseki-machine, kiseki-printer, kiseki-api, kiseki-cli (text), web types/fixture | medium (~700 lines moved or changed) |
| b | config rules for eddy Z tilt; unhome-before-re-home; error wording for out-of-range; `configs/sim/trident-eddy.kdl`; the slice-b tests; docs (config.md "Z tilt", host-architecture "Z tilt", eddy-probe "Simulator" fix); hwtests 283, 284; ksk-1aom completed by it | kiseki-config, kiseki-machine, configs/sim, docs | medium (~700 lines, most tests) |

Slice a lands first: it touches the same crates as b and is a pure
refactor plus `probe.at`. Two slices is honest: a is reviewable alone
(existing tests prove the behaviour unchanged), b is the feature.

## Decisions needed from the user

1. **Eddy measurement for Z tilt and probe-at.** (a) stationary averaged
   readings at `lift`, as the mesh; (b) a triggered descent to the trigger
   height per sample. Recommend (a): no motion toward the bed while
   measuring, one path with the mesh, faster.
2. **Meaning of the height (`PointProbe::z`, `probe.at` `z`).** (a) bed
   surface Z in the homing frame for both kinds (switch: trigger Z minus
   `position`); (b) keep the switch's raw trigger Z in `z` and add a
   separate `bed_z`. Recommend (a): one meaning for every caller and for
   QGL; the API is not released yet.
3. **Re-homing after eddy corrections.** (a) mark Z unhomed, then ordinary
   eddy Z homing at `xy-position`; (b) stay homed and lower the homed
   approach floor by the bed shift predicted from the corrections; (c) set
   Z from one stationary reading at the homing point, no approach.
   Recommend (a): smallest change, uses the checked-step approach that
   already exists, no new bound to argue.
4. **Eddy reading height.** (a) the shared `probing { lift }`, with the
   config window check against the calibration; (b) a separate
   `read-height` for Z tilt. Recommend (a): one setting, as the mesh;
   the window check tells the user when the calibration is too short.
5. **A bed beyond the eddy reading window.** (a) refuse ("level by hand
   first"), undoing the run's corrections if any; (b) retry at a raised or
   lowered height. Recommend (a): the switch path refuses the same case;
   a retry adds a second bound to prove.
6. **Probe selection (ksk-a23a) in this work.** (a) leave it out, the
   interface keeps it to one function later; (b) add `probing { probe
   "..." }` now. Recommend (a): the real work there is the height
   reference of a non-endstop probe, not the plumbing.
7. **The simulated eddy Trident.** (a) `configs/sim/trident-eddy.kdl`
   including the real Trident config and replacing Z, `probing`, adding
   the eddy probe; (b) a standalone config. Recommend (a): follows
   `trident-manta-extras.kdl`, stays in step with the real Trident.
8. **Slicing.** (a) two slices: refactor (plus `probe.at` with eddy), then
   eddy Z tilt; (b) one branch. Recommend (a): the refactor is proven by
   the existing tests before the feature lands on it.

## Beans

| bean | what |
|---|---|
| ksk-k2ic | feature (under ksk-ppoi) |
| ksk-owpg | slice a: interface, mesh and Z tilt on it, `probe.at` with the eddy probe |
| ksk-61mc | slice b: eddy Z tilt, sim printer (blocked by slice a) |
| ksk-obj2, ksk-oxkf, ksk-2q32 | hwtests 282, 283, 284 |
| ksk-1aom | completed by slice b (its simulator point is already true, see above) |
| ksk-olj4 | QGL: calls `measure_bed` unchanged |
| ksk-a23a | probe selection: separate; `bed_probe` is where it plugs in |

## As built (slice a, ksk-owpg, simulator only)

Built on the recommended option of decisions 1, 2, 6 and 8 (3, 4, 5, 7
belong to slice b); all still PROPOSED.

| piece | as built |
|---|---|
| `crates/kiseki-machine/src/probe.rs` | `ProbeKind { Switch, Eddy }` (public), `PointProbe` (moved from `ztilt.rs`, re-exported, new field `kind`), `BedProbe { Switch { trigger, offset }, Eddy { offset } }`, `Inner::bed_probe()`, `Inner::measure_bed(&probe, op, nozzle, depth)`; the switch descent (`probe_descent`, the floor, the clock-quality retries, every trigger outcome, the halted-mid-descent detection) moved from `ztilt.rs`, the eddy readings from `mesh.rs`; `default_probe_depth`, the Z-only move and the safe lift moved with them |
| `bed_probe` | takes no `op` (its messages need none). A switch probe is any switch endstop on Z, `probe-offset` defaulting to 0, 0 (Z tilt's config does not require `probe-offset`; requiring it would have refused valid Z tilt configs). Refuses: no Z homing, Z homing not toward min or without `xy-position`, sensorless or no Z endstop, eddy not working / not calibrated / session open / `lift` outside the reading window. An eddy printer that homes Z in place (no `xy-position`, user decision 2026-12-02) therefore cannot use `probe.at` (as the mesh and Z tilt): `z` has no zero there (bean ksk-mbvk) |
| reading window (fix round, decision 4 option a) | one rule, `kiseki_config::probing::eddy_window_problem(lift, D, .., calibrate height)`: `lift - D >= 0.5` and `lift + D <= height`, `D` = `probing::probe_at_depth` (mesh `max-range`, else Z tilt `max-correction`, else 1). Config load: the mesh's check calls it with `max-range`; without a mesh, an eddy Z endstop homing at an `xy-position` is checked with the probe-at depth (`probe-at with the eddy probe: probing lift ...`). `bed_probe` calls it again before motion (for a config built in code). Slice b's Z tilt window uses the same function with its own `D` |
| `measure_bed` | as the table above. Abort fault reason `"<op>: aborted"` with op `probe`, `z-tilt` or `bed-mesh` (the mesh with the switch probe said `z-tilt: aborted` before). The safe lift is skipped when Z is within half a Z microstep of `lift` (a move to `lift` ends on whole microsteps; the eddy fixture's 2.5 mm is not one, and a 1e-6 tolerance reported a spurious "bed moved back"). Error text `probing at X<n> Y<n> (<kind> probe at X<p> Y<p>): <why>`; the eddy texts lost their own `at X Y` and `; no mesh applied` (the caller adds the latter) |
| `MachineError::Probe(String)` | displayed as the bare text. Z tilt wraps it in `ZTilt` (with its "nothing was corrected" / undo logic as before), the mesh in `Mesh` with `; no mesh applied`; `Faulted` passes through (the mesh appends `; no mesh applied` to the inner text, no longer to the doubled "machine faulted:" display). The API maps errors by machine state, not by variant, so no new arm was needed |
| Z tilt | `bed_probe` once per run (after the homed and racking checks), then `measure_bed(.., "z-tilt", .., max-correction)`; an eddy `BedProbe` is refused by the machine too (guard; the config refuses first) |
| bed mesh | `bed_probe` replaces the eddy readiness checks (same order: before the region and any motion); `mesh_point` calls `measure_bed` for the grid and the zero; `mesh_switch_point`, `mesh_eddy_point`, `mesh_safe_lift` deleted (the safe-lift tail of the max-range messages was always empty: the toolhead is at `lift` after every point) |
| `Machine::probe_point` | `bed_probe` (refusals before motion) + `measure_bed(.., "probe", .., default_probe_depth)`: works with the eddy probe |
| Z tilt progress lines | `z-tilt: probe pass N: X.. Y.. z=..` print `PointProbe::z`, now the bed surface Z: on a printer whose Z homing `position` is not 0 every printed `z` is shifted by `-position` against before (corrections, spreads and the divergence rule are differences and unchanged). The Trident example homes at `position 0`: unchanged |
| API | `ProbeAtResult.kind: String` (`"switch"`/`"eddy"`); `z`/`samples` documented as the bed surface Z; `output` line `probe at X.. Y.. (nozzle X.. Y.., <kind> probe): bed z=<signed> mm, samples .., spread ..`; web `types.ts` (`kind: 'switch' \| 'eddy'`) and `fixture.json` |

Tests: the existing Z tilt, mesh, eddy, halt, G-code and daemon tests
pass unchanged; no test asserted the old raw trigger Z with a non-zero
homing `position` (the Trident example homes at `position 0`, so its
`probe.at` values are numerically unchanged). New
`crates/kiseki-machine/tests/probe.rs`: the switch Trident and the eddy
Ender measure the same planar tilt at the same displacements from their
homing points and agree with the injected bed and each other (sign
included); eddy `probe_point` over a non-planar bed with a 20 mm coil
offset (value, the toolhead never below `lift`, X/Y travel only at
`lift`); refusals before motion (unhomed, session open, uncalibrated, no
chip at bring-up); failures after travel (far, bus errors, stale stream,
above the calibrated range; the machine stays Ready at `lift`); abort
mid-reading (fault path; the test shows the motors still at the lift
and the measurement not returned at the abort, so it lands inside the
first reading); a lift outside the reading window refused before motion
(too low, at the top of the calibration). The switch Trident at Z homing
`position 0.8` and `-0.4` (slow list): `probe_point` z against the
injected bed and 0 at the homing point, Z tilt convergence, the mesh
flat afterwards; dropping or doubling `- position` fails it. Config:
the probe-at window without a mesh in both directions, not applied when
Z homes in place. Not reachable on the simulator without a
descent: a reading below the calibrated range.

Hardware: hwtest 282 (ksk-obj2).

