# Handoff: ksk-hmok, eddy travel guard slice 2

Bean ksk-hmok (child of ksk-qu3e). Design: `docs/eddy-travel-guard-proposal.md`
(PROPOSED; this slice is its "As built: slice 2"; slice 1 handoff
`docs/handoff/ksk-3mdo.md`, remedy option B of its "Fix round 1").
Workspace `../kiseki-ws-eddy-guard-s2`, bookmark `eddy-guard-s2`, on `main`
9393620a.

## What is built

No firmware, wire, evaluator, API or web change; `SCHEMA_HASH` unchanged.

**kiseki-config** (`probing.rs`, call sites in `lib.rs`, `ztilt.rs`,
`mesh.rs`):

- `probing { guard-height <mm> | "off"; guard-slope <percent> }`, parsed
  into `ProbingConfig::guard: TravelGuard`. Eddy Z endstop only.
- Each setting has a default; setting one replaces only its own default:
  distance `min(1.0, (scan-height - D) / 2)` (`default_guard_height`,
  moved here from `guard.rs`), slope `DEFAULT_GUARD_SLOPE_PCT` = 2.5.
- `TravelGuard::height_for(scan, D, GuardNeed)`: the larger of the
  distance and `slope x lead + drop + 0.1`; `GuardNeed::xy_travel(offset,
  u, v)` (lead `max(0, -offset . u) + v x 11 ms`; **corrected in Fix
  round 1**: `xy_travel(offset, v)`, lead `|offset| + v x 11 ms`),
  `GuardNeed::z_descent
  (offset, v_z)` (lead `|offset|`, drop `v_z x 11 ms`). Constants
  `GUARD_LATENCY_S` 0.011, `GUARD_CLEARANCE` 0.1, `GUARD_MARGIN` 0.25.
- `guard_problem`: guard height at most `scan-height - D - 0.25` for a
  given `guard-height` and for the slope's worst case (the X/Y travel
  with the nozzle leading by `|offset|` at the probing speed, or the Z
  descent at the Z travel speed); message names the `scan-height` that
  covers it (or the `calibrate { height }` needed) and the most slope the
  current `scan-height` covers. Skipped when off or when the reading
  window itself fails (its own error).
- Load: Z tilt (its own depth), bed mesh (`max-range`), and `probe-at`
  (depth 1) only when no Z tilt or mesh is configured (as the window,
  whose `probe-at` check is run time only; this keeps the existing test
  `eddy_window_depth_is_per_procedure`'s "no probe-at error at load").
  `check_guard_settings`: either setting with a non-eddy Z endstop,
  `guard-slope` with `"off"`, `guard-slope` with `offset 0 0`.

**kiseki-machine**:

- `guard.rs`: `GuardedTravel { Travel, Descent, Homing }`, `GuardLift {
  by, z_known }`; `guarded_travel(op, kind, to: [f64; 3], speed, offset,
  g, lift)`; `plan_guarded` plans any straight 3-D move (Z's upper limit
  checked); `travel_guard_height(need, depth)`; the stop handler measures
  the stop speed along the 3-D path, lifts with `probe_move_z` (Z homed)
  or a blind `axis_move` (Z not homed), and words the message per kind.
  `GuardStop` gains `travel`, `trigger_z`, `stop_z`; `bed_height` is an
  `Option` (`None` when Z was not homed). `guard_stopped` also matches
  `MachineError::Homing`.
- `probe.rs` (`measure_bed_run`): the Z descent to `scan-height` (only
  when Z is above it) is a guarded travel at the Z travel speed; the X/Y
  travel uses the per-direction `g` (Fix round 1: one `g` for every
  direction); guard off: plain moves. `bed_probe`
  refuses `guard_problem` for its depth before any motion.
- `eddy_probe.rs`: `eddy_homing_travel` for the move to `xy-position` at
  the kinematics' `max-velocity`: a reading first; within `g + 0.25` (or
  below the calibration) Z lifts by homing's lift (blind unless Z is
  homed), then must read farther ("still reads near the bed (within the
  travel guard height ...)"); the guarded travel with the `probe-at`
  depth's distance; a guard stop becomes a `Homing` error. The lift sets
  the report's `backed_off`.
- `ztilt.rs`: `zt_depth` refuses `guard_problem` for Z tilt's depth; a
  re-homing failure from a guard stop advises levelling by hand.
- Eddy Z homing approach: `left <= z_half_microstep()` (was `1e-6`) is at
  the bound. See deviation 2 (Fix round 1: replaced on the rebase by
  `main`'s own fix of the same line, one whole microstep).

## Deviations from the brief / proposal

1. **Setting one keeps the other's default** (the brief lists
   "distance-only" and "slope-only"): `guard-height 0.5` alone still has
   the 2.5 % slope where it needs more; `guard-slope 2` alone keeps the
   default distance as its floor. There is no slope-free distance except a
   smaller `guard-slope` (0 is refused). Smaller, one rule ("each has a
   default, the larger wins").
2. **Eddy Z homing approach bound** (outside the guard, found by the
   tests): with less than half a Z microstep left before the approach
   floor, a step moved nothing and was judged a stuck probe (a fault
   with the wrong message). The guard's extra arming shifted the sample
   phase so `ztilt_eddy::rehoming_finds_the_shifted_bed_and_faults_on_an_unpredicted_one`
   hit it. Now that counts as at the floor (same fault class, the floor
   message). One line in `home_eddy_probe_run`.
3. The Z descent's slope need is `s |offset| + v_z x 11 ms + 0.1`, larger
   than the X/Y worst case on the Ender (1.186 vs 1.145 mm at 2.5 %): the
   load check uses the larger. So on the Ender 3 % needs `scan-height`
   2.65, not the 2.65/2.61 the proposal gave for travel alone (proposal
   numbers corrected where they appear).
4. Test changes for new behaviour, not just additions:
   `known_limit_ender_nozzle_leading_meets_the_bed` replaced, deliberately,
   by `ender_nozzle_leading_side_is_protected_at_the_default_slope` (slice
   1's uncovered band is now covered); `ender_nozzle_leading_covered_slope_is_g_over_the_lead`
   moved to g 1.114 (Fix round 1: 1.145; 2.5 % covered, 3 % not; pivot X90 instead of X60 so
   the start is not already within the larger g); `already_close_at_the_start_is_refused`
   probes once first (otherwise the descent stops first);
   `eddy_probe_device_clock_too_poor_is_a_refusal_not_a_fault` now
   expects X/Y still homed (the guarded move is refused before anything
   moves; before, the plain move ran and unhomed everything);
   `mesh::eddy_failures` waits 100 ms after injecting the coil error (the
   descent's arm now comes right away; a first erroring sample after the
   arm is a fault, as slice 1's deviation 6); `planner_golden` and
   `shaping` recorded-stream tests run with the guard off (the guard's
   arming in homing shifts every later time; they pin the planner).

## Choices for the user

- **Names** (proposal decision 2): `probing { guard-height <mm> | "off" }`
  (the proposal's name, the distance) and `probing { guard-slope
  <percent> }`. Off is `guard-height "off"` (no third name).
- **Defaults** (decision 3): distance `min(1.0, (scan-height - D) / 2)`,
  slope **2.5 %** (one constant, `DEFAULT_GUARD_SLOPE_PCT`; not yet
  confirmed). Larger per travel; setting one keeps the other's default.
- **On by default**, `"off"` allowed (decision 4); with it off none of the
  low travels is watched (docs say so plainly: config.md, user 03, 06).
- **Which travels** (decision 6 (a)): the X/Y travel, the Z descent to
  `scan-height`, eddy Z homing's move to `xy-position` (and so Z tilt's
  travel back). Not: going up, G-code moves, the calibration move to
  `calibration-xy`, switch probes.
- **Limits**: `guard-height` (0, 10] mm; `guard-slope` (0, 20] %; the
  guard height at most `scan-height - D - 0.25`; refused at load (Z tilt,
  mesh, `probe-at` when neither exists) and at run time. Errors for
  `guard-slope` with `offset 0 0` and with `"off"`, and either setting
  with a switch probe.
- **Constants** in the slope rule: latency 11 ms (hardware estimate),
  clearance 0.1 mm.
- **Homing move**: the guard height uses the `probe-at` depth's distance
  and the kinematics' `max-velocity`; a reading before the move, and a
  lift by homing's own lift (`max(2 x retract, trigger + safe-start + 1)`,
  4 mm on the Ender) when the coil reads within `g + 0.25`; a guard stop
  fails Z homing (Z not homed), X/Y unhomed after a stop above 50 mm/s
  (the moving axes only on a cartesian printer), the lift after it is
  homing's lift, blind when Z is not homed. (Not true as written: a stop
  in `G28` unhomes every axis; and blind lifts are now bounded. See Fix
  round 1, findings 2 and 3.)
- **Descent**: at the Z homing speed (as before); a stop lifts by
  `scan-height - g + 1` from where it stopped.
- **Messages**: "... while Z went down to the scan height Z3 ..."; "... on
  the way to the Z homing point (nozzle X.. Y..) ..."; load error example:
  `probe-at: probing guard-slope 3 % cannot be covered at scan-height 2.5:
  with the nozzle up to 41.2 mm from the coil (eddy-probe offset), travel
  at probing speed 50 mm/s and the Z descent at 5 mm/s, the travel guard
  must stop at 1.39 mm, above the 1.25 mm ... | raise probing {
  scan-height } to at least 2.65 mm, or lower guard-slope to at most
  2.65 %`.
- Eddy Z homing costs about 0.26 s more with the guard on (the reading
  before the move and the arming).

## Coverage per printer and direction (defaults; design figures, 11 ms)

Superseded by Fix round 1 (finding 1): the per-direction rows below were
wrong for a bed sloped across the travel. The corrected table, per
printer and move, is in Fix round 1 and in the proposal's "The slope
rule and coverage".

| printer, travel | g mm | covered slope | note |
|---|---|---|---|
| Ender +X (nozzle leads 40) | 1.114 | 2.50 % | (superseded) |
| Ender worst diagonal (41.2) | 1.145 | 2.50 % | |
| Ender +Y (lead 10) | 0.75 | 6.2 % | (wrong: 1.6 % for a slope toward +X+Y) |
| Ender -X, -Y | 0.75 | any | (wrong, as above) |
| Ender Z descent (5 mm/s) | 1.186 | 2.50 % | any direction |
| Trident fixture -Y (lead 20, 200 mm/s) | 1.0 | 4.05 % | unchanged from slice 1 |
| Trident fixture Z descent | 1.0 | 4.2 % | |
| Trident fixture homing move (300 mm/s) | 1.0 | 3.9 % | |
| Ender test fixture (offset 0 0) | 0.75 | any | |

## Tests

- `crates/kiseki-config/tests/travel_guard.rs` (7, new):
  `every_repo_printer_config_still_loads`, `defaults_larger_wins_per_direction`,
  `distance_only_slope_only_both_and_off`,
  `a_slope_the_scan_height_cannot_cover_is_refused_naming_the_scan_height`,
  `the_check_runs_per_procedure_with_its_depth`, `bad_values_are_refused`,
  `slope_without_a_coil_offset_and_switch_probes_are_refused`.
- `crates/kiseki-machine/tests/eddy_guard.rs` (22; new):
  `descent_to_the_scan_height_is_guarded` (Trident relayed CoreXY, fixture
  local cartesian), `homing_travel_to_the_xy_position_is_guarded`
  (Trident, Ender relayed, fixture local),
  `z_tilt_travel_back_to_the_homing_point_is_guarded`,
  `guard_off_leaves_the_travels_unwatched`,
  `both_settings_the_larger_wins_per_direction`,
  `probe_at_refuses_a_slope_its_depth_cannot_cover_at_run_time`,
  `guard_cost_of_homing_and_descent`; changed:
  `ender_nozzle_leading_side_is_protected_at_the_default_slope` (replaces
  the known-limit test), `ender_nozzle_leading_covered_slope_is_g_over_the_lead`,
  `already_close_at_the_start_is_refused`, `guard_stop_record_for_dscn`,
  `no_false_stop_on_a_normal_bed` (adds probe-at with a descent at four
  points and an eddy Z homing).

## Checks (final state, once each)

- `cargo test-quick`: 2164 run, 2164 passed, 41 skipped (114 s).
- `cargo test --workspace --doc`: 2 passed, 0 failed.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- `cargo build-fw` resolve lines (boards, configs) and the flash-plan
  lines of `AGENTS.md`: all pass.
- Slow tests of the areas (gate profile): `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height`,
  both `noise_near_the_tolerance_never_reads_as_divergence`,
  `eddy_stream_stale_or_erroring_during_a_pass`,
  `no_path_after_a_correction_goes_below_the_homed_approach_floor`,
  `switch_probe_at_a_nonzero_homing_position`,
  `trident_home_z_tilt_mesh_and_a_heated_print`,
  `trident_eddy_home_z_tilt_mesh_and_a_heated_print`,
  `mutated_configs_never_panic`: 9 passed.
- Not run: Miri, `test-gate`, `test-realtime` (not touched), firmware and
  web blocks (nothing they build changed).

## Re-measured in the simulator

- Guarded X/Y travel: +103 ms over the plain move (was 105). Guarded
  descent: +107 ms per procedure start that descends. Eddy Z homing:
  +256 ms (reading before the move + arming).
- Stop latency relayed 3.7 ms, stop path 0.731 mm at 200 mm/s (unchanged).
- Lowest nozzle gaps: Trident -Y 3.5 % 0.279 mm (bound 0.173); Ender +X
  2.5 % 0.105 mm (predicted 0.109), 2.2 % 0.230, 2.6 % 0.066, 3.0 %
  -0.091 (uncovered, predicted -0.092); descent stop Trident 0.984,
  fixture 0.727; homing move Trident 0.470, fixture 0.719, Ender 3.5 (coil
  leading); Z tilt travel back 0.975; guard off on the 3.5 % bed -0.499
  (into the bed). Mesh vs bed 0.9 µm.

## Untested

- Everything on hardware (hwtests 292 Part B updated to the new default,
  294 (c) added, 299 new (numbered 296 before the rebase): descent and homing move on the Ender; 293, 295
  unchanged).
- The blind lift after a guard stop of the homing move with Z not homed
  is not exercised by a test (every homing test starts after a first Z
  homing); its pre-move lift is exercised (`near_the_bed_lifts_first_and_stuck_near_refuses`).
- Z tilt's travel back on a real three-Z printer (none with an eddy coil).

## What remains

- Slice 3 (ksk-ipvt), ksk-rzdb (switch), ksk-od7d (overhead), ksk-rych,
  ksk-dscn. The user's confirmation of names and the 2.5 % default
  (decisions 2-4).

## Commits

`jj log -r 'main..eddy-guard-s2'`: config (change mvuqqovn), machine
(change mlxnnwlw), docs and beans (this note; the top commit).

## Fix round 1

Review: `review-ksk-hmok.md` (one blocker, four minor, five notes).
Rebased onto `main` 03c74c31 first. One conflict, in
`eddy_probe.rs` at the approach bound: `main` (ksk-k5sd) had fixed the
same line (`left < z_microstep`, a whole microstep), so `main`'s line was
kept and this branch's half-microstep line dropped (deviation 2 is moot;
`z_half_microstep` back to private). No conflicted commit is left.
hwtest 296 collided with `main`'s ksk-glyz: this branch's ksk-r40a is now
**hwtest 299** (bean title and file name, proposal, status, the ksk-hmok
bean, this note).

Per finding:

1. **Blocker, reproduced and fixed.** Reproduced as failing tests first
   (`oblique_slope_ender`, `..._mirrored_offset`: Ender, 2.5 % toward the
   nozzle's side, a travel at 45° to it: guard height 0.84, the nozzle
   0.19 mm into the bed). Re-derived from first principles in the
   proposal, new section "The slope rule and coverage" (replaces
   "Coverage by direction"): with the bed's slope at most `s` in every
   direction, `N = C + h(p + offset) - h(p) >= C - s |offset|` whatever
   the travel direction; after the trigger the stop path adds `s v_h t`
   and `v_z t`. So every move needs

       g >= s (|offset| + v_h x 11 ms) + v_z x 11 ms + 0.1

   Worst slope direction: from the coil toward the nozzle (`-offset`) for
   every move, turned toward the travel by the stop path's share for the
   X/Y moves. Nothing of the per-direction idea is kept: the exact worst
   case `s |offset - v_h t u|` differs from the bound by at most
   `2 s v_h t` (0.03 mm Ender, 0.11 mm Trident fixture). Also no uncovered
   band any more (if the guard never fires, the nozzle stays above `g - s
   |offset| >= 0.1`). Code: `GuardNeed::xy_travel(offset, speed)` (no
   direction), new `GuardSpeeds { travel, descent, homing }` with
   `needs()`; `guard_problem`/`check_guard` take `GuardSpeeds`;
   `TravelGuard::worst_need` removed; `slope_cover` public. Machine:
   `Inner::guard_speeds()`, `measure_bed_run` and `eddy_homing_travel`
   drop the direction. Every repo config still loads unchanged (Ender:
   1.145 on X/Y moves, 1.186 descent, limit 1.25). Regression tests:
   `oblique_slope_ender`, `oblique_slope_ender_mirrored_offset`,
   `oblique_slope_trident`, `oblique_slope_trident_mirrored_offset`
   (cartesian and CoreXY, offset as configured and mirrored; slope along,
   45° and 70° to the travel, the homing move at 70°, all at 2.5 % and
   protected; just over the cover at 70°: Ender 3 %, Trident 5.5 %, the
   nozzle into the bed, the documented limit);
   `defaults_larger_wins_and_the_slope_need_has_no_direction` (config).
   Changed: `ender_g` and the 1.11375 constants (now `ENDER_G` 1.145),
   `both_settings_the_larger_wins` (was `..._per_direction`),
   `probe_at_refuses_..._at_run_time` (its slope now from the homing
   move's lead), `distance_only_slope_only_both_and_off`,
   `bed_beyond_scan_height_stops_the_travel` (the coordinate in the
   message compared as printed: the trigger position moved after the
   rebase). Slice 1's tests and claims re-checked: its "covered up to
   `(g - 0.1)/|offset|`" figure (question 2) was already direction-free
   and right for its `g`; its per-direction coverage table and the
   proposal's "any slope where the coil leads" were wrong and are
   replaced.
2. **Reproduced, fixed.** Also found: a `G28 Z` (X/Y homed) kept X/Y
   homed after a guard stop of the homing move, because the guarded move
   did not set `moved`; `G28` unhomed all. Now a guard stop sets `moved`
   (it is motion), so both follow the existing rule (a homing failure
   after motion unhomes every axis); `Inner::guard_stop_unhomed_every_axis`
   sets the record's `xy_homed` false and appends "Homing failed after it
   had moved, so X, Y and Z are not homed: home all axes (G28) once the
   bed is level." Z tilt's re-homing keeps its own handling (X/Y as the
   stop left them). Tests: `homing_travel_to_the_xy_position_is_guarded`
   (now expects every axis unhomed, `xy_homed` false, the sentence),
   `guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once`
   (step 1).
3. **Reproduced (untested before), bounded.** Rule: with Z not homed the
   travel guard lifts Z blind at most once until Z homes, the lift before
   the homing move and the lift after a stop together
   (`Inner::guard_blind_lift`, set by either, cleared when Z homes in
   `home_axis`). Once used: a later stop leaves Z where it stopped ("Z not
   lifted ... Raise Z yourself (`FORCE_MOVE Z=<mm>`, or by hand with the
   motors released) until `eddy probe` reads well above the bed, then
   home Z"); a later homing whose coil reads within `g + 0.25` before the
   move is refused before anything moves. So repeated attempts add at
   most one homing lift (4 mm on the Ender) to an unhomed Z. Homing's own
   step-2 lift (pre-slice-2, followed by the approach down) is not
   counted. Test: `guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once`
   (first G28 from power-on: stop, every axis unhomed, Z lifted 4 mm; a
   second G28: stopped again, not lifted; G28 X Y then G28 Z with the coil
   near: refused, no motor step; flat bed: G28 Z homes; after a release a
   new stop lifts again; across the three attempts Z rose by one lift).
4. **Fixed.** The load check and the run time use the same speeds
   (`GuardSpeeds::of`: the probing speed, Z's travel speed, the
   kinematics' `max-velocity` for the homing move); every procedure's
   check includes the homing move's need. Tests:
   `the_homing_move_is_checked_at_its_own_speed` (config: Ender at 500
   mm/s refused naming "Z homing's move to its xy-position at 500 mm/s",
   1.27 mm; at 300 it loads), `homing_move_guard_height_uses_the_kinematics_max_velocity`
   (machine: Ender at 100 mm/s, the homing stop's guard height 1.158 =
   the config's need, the nozzle 0.124 mm above a 2.5 % bed).
5. **Test added** for the floor as it now stands (`main`'s
   whole-microstep rule): `homed_approach_just_above_the_floor_never_steps_below_it`
   (`tests/eddy_probe.rs`; 0.4, 1.6, 3.5 microsteps above the floor,
   every reading far): within one microstep a homing error, no motor step;
   above it the floor fault; never a success. Found: the approach can end
   up to **half a microstep below** the floor (1.6 microsteps above: down
   2 microsteps), because a move ends on the nearest microstep; 1.25 µm on
   the Ender with the floor at least 0.3 mm above the bed. Pinned with
   that tolerance; not changed (it is `main`'s planner rounding, not this
   branch's code). Said in the proposal.
6. **Documented** in `config.md` (the guard's rule, like the window, can
   let `probe-at` load and be refused at run time).
7. **Wording fixed** in the error and the doc comment (with the coil at
   the nozzle the slope adds only its rise over the stop path, which the
   distance covers).
8. **Recorded** in hwtest 294 (b): the Ender's guard is 0.355 mm below
   the closest accepted reading; record any stop. Not changed.
9. **Done** (hwtest 299).
10. No change needed.

Not done: nothing of the findings left open. Not built: a hardware check
of an oblique slope (the simulator covers it; hwtest 292 Part B is along
X only).

**Corrected coverage** (defaults, 11 ms, `c` 0.1; any slope direction):

| printer | move | speed | g mm | covered | at the load limit |
|---|---|---|---|---|---|
| Ender + Eddy USB (41.23 mm, S 2.5) | X/Y travel | 50 | 1.145 | 2.50 % | 2.75 % |
| | homing move | 50 | 1.145 | 2.50 % | 2.75 % |
| | Z descent | 5 | 1.186 | 2.50 % | 2.65 % |
| Trident eddy fixture (20 mm, S 3) | X/Y travel | 200 | 1.0 | 4.05 % | 7.43 % |
| | homing move | 300 | 1.0 | 3.86 % | 7.08 % |
| | Z descent | 5 | 1.0 | 4.22 % | 7.97 % |
| Ender test fixture (0 mm) | X/Y travel / homing / descent | 100 / 200 / 5 | 0.75 | 59 % / 29 % / any | |

**Re-measured in the simulator** (after the rebase): oblique 2.5 %:
Ender 0.106 to 0.112 mm, Trident 0.467 to 0.493 mm; just over: Ender 3 %
-0.094, Trident 5.5 % -0.115 to -0.121; Ender +X tied to the homing point
1.5 % no stop 0.738, 2.2 % 0.261, 2.5 % 0.140, 2.6 % 0.098; knocked after
homing 2.5 % 0.141 (predicted 0.140), 3 % -0.061; homing move at 100 mm/s
0.124; Trident -Y 3.5 % 0.259; descent stops 0.977 (Trident), 0.727
(fixture); homing move 0.455 (Trident), 0.719 (fixture); Z tilt travel
back 0.977; guard off -0.499. Costs: guarded X/Y travel +106 ms, descent
+106 ms, eddy Z homing +252 ms (103, 107, 256 before the rebase: `main`'s
homing changes shift the timing). Mesh vs bed 1.0 µm.

**New choices for the user:**

- The slope rule is direction-free: on the Ender every X/Y move's guard
  height is 1.145 mm (was 0.75 except toward +X). The false-stop margin
  below the closest accepted reading shrinks to 0.355 mm on every travel
  (review note 8); a bed accepted near the window edge with a bump over
  0.36 mm between points stops the travel (a refusal).
- A guard stop in `G28`/`G28 Z` unhomes X, Y and Z (the existing rule
  for a homing failed after motion, now also for `G28 Z`). Keeping X/Y
  homed after a stop at or below 50 mm/s would be possible (the guard's
  own keep-homed rule says they did not lose steps) but would weaken
  that rule: not built; the user's call.
- At most one blind lift of an unhomed Z by the travel guard until Z
  homes; once used, the user raises Z (`FORCE_MOVE Z=` or by hand). The
  alternative (a cap on accumulated lift, e.g. 10 mm) was not taken: one
  lift is plainer and enough for the one case it serves.
- Every procedure's load check includes eddy Z homing's move at the
  kinematics' `max-velocity`: a printer with a large offset and a high
  `max-velocity` needs a higher `scan-height` (the Ender at 500 mm/s
  would). The alternative, running the guarded homing move at the
  probing speed, changes homing time and was not built.

**Checks** (final state, once each unless said):

- `cargo test-quick`: 2183 run, 2183 passed, 41 skipped (102 s). Run
  twice: the first run's output was cut by my filter before its summary.
- `cargo test --workspace --doc`: 2 passed, 0 failed.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- `cargo build-fw` resolve lines (boards, configs) and flash-plan lines:
  all pass.
- Slow tests of the areas (gate profile): `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height`,
  both `noise_near_the_tolerance_never_reads_as_divergence`,
  `eddy_stream_stale_or_erroring_during_a_pass`,
  `no_path_after_a_correction_goes_below_the_homed_approach_floor`,
  `switch_probe_at_a_nonzero_homing_position`,
  `trident_home_z_tilt_mesh_and_a_heated_print`,
  `trident_eddy_home_z_tilt_mesh_and_a_heated_print`,
  `mutated_configs_never_panic`: 9 passed.
- Not run: Miri, `test-gate`, `test-realtime`, firmware and web blocks
  (nothing they cover changed).

**Commits** (on `main` 03c74c31, none conflicted): config (change
mvuqqovn), machine (change mlxnnwlw), docs and beans (change lquompur,
this note); bookmark `eddy-guard-s2` on the last. Outside the branch's
area: only `tests/eddy_probe.rs` (finding 5's test) and `homing.rs`
(clearing the blind-lift count when Z homes), both in `kiseki-machine`.
