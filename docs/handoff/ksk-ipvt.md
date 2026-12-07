# Handoff: eddy travel guard slice 3 (ksk-ipvt) and the slice 2 delta-review minors

Branch `eddy-guard-s3` (workspace `../kiseki-ws-eddy-guard-s3`), on `main`
a71cddf9. Simulator only; nothing ran on hardware.

## What is built

### Part 1: the four minors of the slice 2 delta review (ksk-hmok follow-up)

`crates/kiseki-machine` only.

1. **Advice when Z was not lifted** (`guard.rs`). Where a guard stop did not
   lift Z (the one blind lift already used, Z at `position-max`, or the lift
   failed), every piece of advice that homes now raises Z first:
   - X/Y unhomed by a stop at speed: "... no longer homed: raise Z first (Z was
     not lifted) until `eddy probe` reads well above the bed, then home X Y."
     (`xy_unhomed_text`);
   - a guard stop that failed `Machine::home`:
     `GUARD_HOMING_UNHOMED_Z_LOW` "Homing failed after it had moved, so X, Y
     and Z are not homed, and Z was not lifted: raise Z first (`FORCE_MOVE
     Z=<mm>`, or by hand with the motors released) until `eddy probe` reads
     well above the bed, then home all axes (G28) once the bed is level."
     (`homing_unhomed_text`, chosen from `GuardStop::z_lifted_to`).
   With Z lifted the wording is unchanged.
2. **Blind lift counted before it runs** (`eddy_probe.rs`
   `eddy_homing_travel`): `guard_blind_lift` is set before
   `eddy_probe_lift`, so an abort or fault part way uses it up, as the lift
   after a stop already did.
3. **The refusal of a second blind lift** is now `MachineError::Refused`
   with "...; Z did not move." In `G28 Z` it is returned as is (Z keeps its
   unhomed state); in a bare `G28` after X and Y homed, `Machine::home`'s
   existing conversion turns it into a homing failure with "(after an
   earlier axis of this homing had moved: every axis is unhomed)".
4. **Docs**: the false-stop margin (general rule in `docs/config.md`
   "False stops" and user guide chapter 6; the Ender's 0.355 mm / 0.314 mm
   under the proposal's coverage table), the descent speed worded as "the Z
   homing `speed`, else Z's `max-velocity`" (config.md and the proposal's
   table), and the blind-lift count not surviving a daemon restart or a new
   connection (user 06, proposal, host-architecture, eddy-probe).

### Part 2: slice 3

`crates/kiseki-config/src/ztilt.rs`: with an eddy Z endstop, the guard on,
and `racking_slope_pct <= guard-slope`, Z tilt's travel clearance
`scan-height >= max(max-skew, max-total-correction) + 1` is not checked.
The reading window, the guard rule and `scan-height + max-skew <=
position-max` stay. Otherwise the clearance is checked as before, and its
message adds why ("the travel guard is off", or "the travel guard covers a
bed sloped up to guard-slope 2.5 %, less than the 2.81 % this racking can
tilt it: 10 mm over 355.5 mm, the narrowest width of the pivots") and the
ways out: the `scan-height` the rule needs, the `guard-slope` that covers the
racking, the racking `guard-slope` covers (or turning the guard on). The
switch probe is unchanged.

New public items: `ztilt::pivot_width(pivots)` (narrowest width: the least
width over the normals of every pivot pair), `ztilt::racking_slope_pct(pivots,
rack)`, `ZTiltConfig::racking_slope_pct()`.

## Racking versus covered slope (the analysis)

Racking is a plane: the Z motors' accumulated corrections differ by at most
`max-skew` at any time (checked before each correction move; travel only
happens between moves), and the corrections of every round are one plane
through the pivots. A plane whose heights at the pivots differ by at most
`R` has slope at most `R / w`, where `w` is the pivots' narrowest width. The
slope is the same at every point of the bed, inside or outside the pivot
triangle. Only the height relative to the homing point grows outside the
triangle (ksk-yieg's amplification), and the guard does not depend on that
height. So the worst point of the travel has the same `R / w`. The check
uses `R = max(max-skew, max-total-correction)`, the racking the old rule
used.

| three-Z config in the repo | `w` | `R` | `R / w` | guard | covered |
|---|---|---|---|---|---|
| `configs/sim/trident-eddy.kdl` | 355.53 mm (altitude onto front-left to rear, 427.38 mm) | 2 | 0.563 % | 2.5 % | yes |
| the same with the real Trident's limits `2/4/4` | 355.53 | 4 | 1.125 % | 2.5 % | yes |
| `configs/printers/trident-manta-ebb36.kdl` (switch) | 355.53 | 4 | 1.125 % | none | rule unchanged |

The doubled tilt after a diverging first correction (ksk-yieg) is the
first-round bed slope (at most 0.50 % with `max-correction 1`, 0.99 % with
2) plus the racking. That gives 1.06 % and 2.12 %, both inside 2.5 %.

The guard does not cover every racking a config allows: `max-skew 10` on
these pivots is 2.81 %, and narrower pivots make it worse. Hence the
conservative form. The comparison uses the configured `guard-slope`, not
the larger cover that the distance default gives on some moves (3.86 % on
the fixture at `scan-height 3`, exactly 2.5 % at 2).

A legitimately racked bed in Z tilt does not trip the guard (after Fix
round 1, with `D` including the level a correction leaves). Every travel
starts at the homing point or at a point already measured inside the
window, and ends at a point accepted only inside the window. Over a plane
the bed under the coil lies between the two ends, so the coil stays at least
`scan-height - D` above it, which is at least `g + 0.25`. What the user sees
when the guard does stop:

- a bed racked by hand beyond the config: a first-round stop, nothing
  corrected, the machine Ready, "Level the bed by hand first". Z tilt cannot
  correct from points it could not measure, exactly as for a reading outside
  the window. Levelled by hand (motors released) and homed, it converges
  (tested);
- after a diverging correction: handled as "the tilt grew" (slice 1), so the
  run is undone and the message points at the pivots;
- a start from a bed corner outside the window: a stop before anything is
  corrected; `G28` first.

No finding: this is a refusal within the cover, and no new way for Z tilt to
fail to converge. **Wrong for the correction move** (review finding 1): see
"Fix round 1".

The lowest `scan-height` on the fixture is now 1.94. Its bed mesh
(`max-range 1`) and the homing move's guard need of 0.68 mm set it; Z tilt
alone would allow 1.63. Checked with `kiseki-printer check`: 1.94 loads, 1.9
is refused and the message names 1.94. With the real Trident's limits,
`scan-height 3` and the 5 mm calibration fit (before: `scan-height 5` and a
6.4 to 7 mm calibration).

## Deviations

- **ksk-qu3e is not completed.** All its checklist items are done, but two
  todo children besides the hwtests and ksk-rzdb remain: ksk-od7d (per-travel
  overhead) and ksk-rych (naming the device fault). Completing the parent
  would mark them implicitly completed and hide them. I left it in progress
  with a note. ksk-dscn and hwtests 290 and 291 stay blocked by it. To
  close it, move those two children (for example to ksk-ppoi), complete
  it with a "Summary of Changes" of slices 1 to 3, and remove its block on
  ksk-dscn and hwtests 290 and 291.
- The brief's second machine test asked for one "where the racking exceeds
  what is covered and the guard stops it cleanly". I read "covered" as what
  the config, and so the old clearance, covers: a bed racked by hand beyond
  the config, 2.4 mm at the rear point, more than `scan-height`, but inside
  the guard's 2.5 %. Beyond the guard's slope cover nothing is promised;
  slice 2's oblique tests show contact just past it. The config check keeps
  the firmware's own racking inside the cover.
- I edited a comment in `configs/sim/trident-eddy.kdl`. Its comment stated
  the clearance rule as unconditional. The config text is otherwise
  unchanged and loads as before.

## Choices for the user

1. **The conservative form**: drop the clearance only where `guard-slope`
   covers the racking, compared against the configured `guard-slope`, not
   the larger cover of the distance default. Decision 8 was (a), "drop it";
   it is built as (a) with this guard condition.
2. **The racking figure** is `max(max-skew, max-total-correction)`, the
   same as the old rule. The tighter `max-skew` alone would also be correct,
   since the spread is bounded by it.
3. **The message wording** of the not-covered and off cases, and of the
   raise-Z-first advice. The `G28` refusal of a second blind lift is now a
   `Refused` instead of a `Homing` error.
4. **The blind-lift count resets on a daemon restart or reconnect** (kept as
   it was; now documented).

## Tests

New or changed:

- `kiseki-machine` `guard::tests::advice_raises_z_first_when_z_was_not_lifted`
  (each wording case: lifted, not lifted, one axis, none, `G28`).
- `kiseki-machine/tests/eddy_guard.rs`:
  `guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once`
  (step 2 asserts that the raise-Z advice comes before `G28`; step 3 asserts
  `Refused` and "Z did not move"; new step 3b: a bare `G28` gives "Z did not
  move" and "every axis is unhomed");
  `an_aborted_blind_lift_before_the_homing_move_still_counts` (I checked
  that it fails with the old order).
- `kiseki-config/tests/travel_guard.rs`:
  `the_racking_slope_is_the_racking_over_the_narrowest_width_of_the_pivots`,
  `z_tilt_clearance_is_dropped_where_the_guard_covers_the_racking`,
  `z_tilt_clearance_stays_where_the_guard_does_not_cover_the_racking` (each
  remedy then loads), `z_tilt_clearance_stays_with_the_guard_off`,
  `z_tilt_clearance_unchanged_for_the_switch_probe`,
  `the_real_tridents_limits_fit_a_5_mm_calibration_with_the_guard`;
  `every_repo_printer_config_still_loads` passes unchanged.
- `kiseki-config/tests/config.rs` `z_tilt_with_the_eddy_probe`: `max-skew
  2.5` now loads with the guard on and is refused with it off.
- `kiseki-machine/tests/ztilt_eddy.rs`:
  `a_scan_height_below_the_old_clearance_converges_with_the_nozzle_clear`
  (scan-height 2; the first round 0.944 mm at a screw; one round to 0.0003
  mm; no guard stop; lowest nozzle gap 1.651 mm) and
  `a_racking_beyond_the_config_stops_cleanly_and_z_tilt_converges_after_levelling`
  (1.5 % toward the rear; stopped with the bed 1.34 mm up, 3.7 ms latency,
  nozzle at least 0.941 mm clear, nothing corrected, Ready; after levelling
  it converges with the nozzle more than 1 mm clear).

## Check results (everyday level, once each)

- `cargo fmt --check`: clean.
- `cargo test-quick`: 2193 tests run, 2193 passed, 41 skipped.
- `cargo test --workspace --doc`: 21 crates, 2 passed, 0 failed.
- `cargo clippy --workspace --all-targets`: no warnings.
- Slow tests of the touched areas (`--profile gate`: eddy_probe
  `reading_frozen_...`, ztilt and ztilt_eddy noise, ztilt_eddy stale and
  floor, probe `switch_probe_at_a_nonzero_homing_position`, gcode mesh
  Trident and Trident eddy, config `mutated_configs_never_panic`): 9 run, 9
  passed.
- `cargo build-fw` resolve lines (both blocks) and the flash-plan line: all
  OK.
- Not run (not my level or not touched): Miri, `cargo test-gate`, `cargo
  test-realtime`, firmware, web, thumbv6m build.

## Untested

- Anything on hardware: hwtest 300 (ksk-37yz, blocked by hwtest 290 and
  ksk-ipvt), together with the existing 290 and 291.
- A racking past the guard's slope cover: no promise, and no test.
- The "already within g at the start" and the descent stop when Z tilt
  starts from a bed corner outside the window: argued, not tested.

## What remains

- ksk-qu3e: two todo children (ksk-od7d, ksk-rych) keep it open; see
  Deviations.
- ksk-yieg: narrowed to the switch path (draft); the eddy probe with the
  guard off keeps the old rule and its amplification gap.
- The user's confirmation of the slice 3 form (Choices 1 and 2).

## Commits

- 4da0a2dd machine (ksk-hmok follow-up)
- 7e94f043 config (ksk-ipvt): slice 3, with its tests
- 7798e6b4 machine tests (ksk-ipvt)
- docs and beans: the commit after these (see `jj log -r main..eddy-guard-s3`)

## Fix round 1

Review: `review-ksk-ipvt.md` (1 blocker, 2 should-fix, 2 minor, 4 notes).
Base: `main` a71cddf9 (not moved since the branch was cut: no rebase
needed, no hwtest renumbering). Every change squashed into the commit it
corrects; no conflicted commit.

### Per finding

1. **Blocker, correction move: reproduced and fixed.** Reproduced: the
   new config test refuses the review's layout and failed on the unfixed
   rule (the layout loaded); the machine run on the unfixed rule (the
   review's layout with `max-correction 1`, `scan-height 2`, 97 % of the
   worst allowed first-round tilt) put the nozzle 0.295 mm into the
   simulated bed during the correction, then undid a correct geometry
   with a message blaming the pivots. Fix, a load-time bound (the brief's
   option; no Z lift):
   - Analysis (proposal "As built: slice 3", "The correction move"):
     corrections are the plane at each pivot minus the mean, so they sum
     to zero and the bed over the pivots' centre `G` never moves during a
     run; with the pivots as declared every correction leaves the bed
     level at `L = b0(G)`. Under the parked nozzle the bed goes linearly
     from where it was to `L` (one profile for all motors); an undo takes
     it back to `b0`. Only the first round bounds `b0` (corrections within
     `max-correction` `m`: `|g . (P_i - G)| <= m`); `max-total-correction`
     and `max-skew` change neither `L` nor `b0` (Z is re-homed after every
     run that corrected), so they add nothing. Hence
     `H = max over the m-polygon of g . (x - home)` for `x` in `G`, every
     nozzle point and the homing point's nozzle position (a stop between
     two points lies between them), and the rule `scan-height >= H + 1`
     (the old `LIFT_MARGIN`: `H` is exact for a plane, the margin covers
     fit noise and a bed that is not flat).
   - Applied to the whole eddy path, guard on or off (with the old rule
     kept it is the stricter of the two where `H > R`): a choice below.
   - The level `L` also enters `D` of the reading window and the guard
     rule (`ZTiltConfig::probe_depth` is now the larger of the points'
     depth and `corrected_level`; the run-time depth too, which sets the
     guard distance's default), so the passes after a correction read and
     travel inside the window: the "correct geometry undone with a message
     blaming the pivots" path is not reachable from a loaded config with
     the pivots as declared and a planar bed (beyond noise and bed
     flatness inside the 0.25 / 0.5 mm margins). Shown by the machine
     test below: no undo, no guard stop, converged in one round.
   - Every place the Z motors move one by one with the head low: the
     corrections (`apply_corrections` from `z_tilt_rounds`: bounded by
     `H`); the undo (`zt_undo_run`, after a divergence or a failed
     measurement, at a point or on a travel between two: back to `b0`,
     bounded by `H`); nothing else (`grep` of `apply_corrections` and
     `offset_mm`). The re-homing after a correction moves the Z motors
     together; its travel to the homing point is guarded over the bed at
     `L` (inside `D` now); its descents keep the homed approach floor.
   - Message (`ztilt::correction_clearance_problem`, load time and in
     `zt_depth` at run time): "z-tilt: probing scan-height 2 does not clear
     the correction move: the toolhead stays parked at scan-height while
     the Z motors move one by one (the travel guard does not watch it),
     and with a first-round tilt of up to max-correction 2 at every screw
     the bed can stand 4.75 mm above the homing point's the level every
     correction leaves the bed at: its height over the pivots' centre
     X150.0 Y66.7; the nozzle must clear it by 1 mm" | "raise `probing {
     scan-height }` to at least 5.75 mm and `calibrate { height }` to at
     least 10.5 mm (recalibrate), or lower `max-correction` to at most
     0.42, or move the Z homing `xy-position` (and the points) nearer the
     pivots' centre X150.0 Y66.7". Both named values load (tested); the
     move names no value.
   - Numbers (minimum `scan-height`, this rule / overall): the fixture
     1.70 / 1.94 (unchanged, set by its mesh; `H` 0.695 at a probe point);
     the real Trident's limits on the fixture's coil 2.40 / 2.40 (was 1.94
     before this round, 5 with the old rule); the review's layout 5.75 with
     a 10.5 mm calibration (the old rule's 3 did not clear its worst case
     either: `L` up to 4.75, a pre-existing gap of `main`, ksk-yieg). The
     bound is never smaller than the old rule only where `H > R`, so slice 3
     keeps its relaxation for layouts with the homing point near the
     pivots' centre (both repo three-Z configs).
2. **Should-fix, ksk-yieg narrowed too far: fixed.** ksk-yieg now says the
   eddy path is bounded for pivots as declared (travels by the window with
   `D` including `L` and by the guard; the correction move by the new rule,
   tests cited), and what stays open: the switch path (travels and
   correction move, old rule only; `correction_height` is the bound to
   reuse) and mis-declared pivots on either path (the guard covers travels
   over them with the guard on only). Proposal section 6 corrected.
3. **Should-fix, docs and hwtest 300: fixed.** Proposal: "The correction
   move" added; "When a legitimately racked bed meets the guard" no longer
   claims the first travel after a correction starts inside the window
   (it starts over the bed at `L`, inside the widened `D`); the "a refusal,
   never a crash ... no finding" passage now says it held for the travels
   only and why it failed for the correction move; lower bound, code,
   tests and decision 8 updated. `docs/config.md` "Clearance" no longer
   says "that is all"; a new "The correction move" bullet. User guide 03,
   dev 12-status, bed-probing-proposal (table row and the untested-reading
   note), AGENTS.md map line. hwtest 300: (A) watches the nozzle during
   each correction too (predicted lowest gap `scan-height -
   correction_height`, at least 1 mm); new (A2) with the homing point in
   a far corner and the gap over the last point measured after the
   corrections (simulator 1.08 mm). Handoff claims above marked where Fix
   round 1 corrects them.
4. **Minor, bare `G28` advice: fixed.** `Machine::home`, converting the
   refusal of a second blind lift after an earlier axis moved, replaces
   its closing "then home Z" by "then home all axes (G28)"
   (`guard::GUARD_RAISE_Z_ADVICE_ALL`). `G28 Z` keeps "then home Z".
   Tested per case in `eddy_guard.rs`
   `guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once`
   (step 3: "then home Z", no "home all axes"; step 3b: "then home all axes
   (G28)", no "then home Z", and following it `G28 Z` alone is refused with
   "home X and Y first").
5. **Minor, `guard-slope` remedies: fixed.** The not-covered and guard-off
   messages name a `guard-slope` remedy with what the slope rule then also
   needs at this `scan-height` (the `scan-height`, or the calibration, from
   `guard_problem`), only when it needs more. Test
   `a_guard_slope_remedy_names_what_the_slope_rule_also_needs`
   (`max-skew 40`: 11.26 % needs `scan-height` 3.67; `max-skew 10`: no
   extra; guard off: the same). The extra `scan-height` is the Z tilt
   procedure's; the bed mesh may then name its own.
6. Note, slope geometry: nothing to do.
7. Note, the two machine tests: the new machine test exercises the homing
   point far from the pivots' centre.
8. **Note, "Z not lifted (already at position-max)" advises raising Z: not
   changed.** Telling it apart needs another `GuardStop` field and new
   wording for a case the review calls physically implausible.
9. Note, part 1: nothing to do.

"Not checked" by the review: the blind-lift count's reset. Verified by
reading, no test (it would need a second `Machine` on one simulated
printer): the count is a field of `Inner`, initialised `false` at
`Machine::start` (`machine.rs` `connect_inner`); the daemon's
`session.reconnect` ends the session (motors released) and brings up a
new `Machine` (`kiseki-printer` `core.rs` `reconnect` -> `bring_up` ->
`Machine::start_with`), and a daemon restart starts one too.

### Choices for the user

1. **Load-time bound, not a Z lift.** The alternative: lift Z by the bound
   before correcting (known Z, clamped to `position-max`) and come back
   down by the guarded descent; no config refusal, a little time per
   round. Not built.
2. **The bound applies to the whole eddy path**, also where the old
   travel clearance is kept (guard off or not covering), not only where it
   is skipped: the hazard is the same. Every repo config loads unchanged.
3. **Margin 1 mm** (the old rule's) for the nozzle over the bed during the
   correction; 0.5 mm (the reading window's floor) would also be
   defensible since `H` is exact for a plane.
4. **The bound assumes the pivots as declared** (as the divergence check
   does); mis-declared pivots stay with ksk-yieg.
5. A real Trident with the eddy coil and its limits now needs `scan-height`
   at least 2.4 (not 1.94).

### Tests (new or changed in this round)

- `kiseki-config/tests/travel_guard.rs`:
  `z_tilt_correction_move_must_clear_the_bed_under_the_parked_nozzle`,
  `the_correction_bound_peaks_where_the_bed_under_the_nozzle_is_highest`,
  `a_guard_slope_remedy_names_what_the_slope_rule_also_needs`;
  `every_repo_printer_config_still_loads` unchanged and passing.
- `kiseki-machine/tests/ztilt_eddy.rs`:
  `the_correction_move_clears_the_bed_where_the_homing_point_is_far_from_the_pivots`
  (lowest nozzle gap 1.083 mm, predicted 1.076; first round 0.97 mm at a
  screw; one round; no guard stop; re-homed). The sim's model calibration
  does not fit a 10.5 mm range, hence `max-correction 1` here.
- `kiseki-machine/tests/eddy_guard.rs`: steps 3 and 3b (finding 4).

### Check results (once each, on the final state)

- `cargo fmt --check`: clean.
- `cargo clippy --workspace --all-targets`: no warnings, exit 0.
- `cargo test-quick`: 2197 tests run, 2197 passed, 41 skipped.
- `cargo test --workspace --doc`: 21 result lines, 2 passed, 0 failed.
- Slow tests of the touched areas (`--profile gate`: eddy_probe
  `reading_frozen_...`, ztilt and ztilt_eddy noise, ztilt_eddy stale and
  floor, probe `switch_probe_at_a_nonzero_homing_position`, gcode mesh
  Trident and Trident eddy, config `mutated_configs_never_panic`): 9 run,
  9 passed.
- `cargo build-fw` resolve lines (boards, configs) and the flash-plan
  line: all exit 0.
- Not run: Miri, `cargo test-gate`, `cargo test-realtime`, firmware, web,
  thumbv6m (not this round's level; no device crate touched).

### Beans

ksk-ipvt completed (fix round summary added); ksk-qu3e completed with a
Summary of Changes (slices 1-3, the user's direction of 2026-12-06,
hwtests not run, names and the 2.5 % default to confirm); ksk-od7d and
ksk-rych (todo) and ksk-rzdb (draft) moved to ksk-ppoi; ksk-yieg
rewritten (finding 2); ksk-37yz (hwtest 300) updated. ksk-dscn is ready.
hwtests 290 (ksk-oxkf) and 291 (ksk-2q32) are no longer blocked by
ksk-qu3e but still wait on hwtest 289 (ksk-obj2, todo) and on 290.

## Fix round 2

From the delta review of fix round 1 (0 blocker, 0 should-fix, 3 minor,
4 notes). Wording, one comment, the correction rule's message, tests and
beans; no change to motion, and the rule accepts and refuses exactly what
it did (only its message changed). Each change squashed into the commit it
corrects.

1. **"One by one" (minor 1): fixed.** The Z motors move together (one
   move, one profile); corrected in the config message, the doc comments
   of `correction_height` and `correction_clearance_problem`,
   `docs/config.md`, user 03, the proposal ("The correction move", which
   now also gives the sequential counterexample), dev 12-status, hwtest
   300 (ksk-37yz), the ksk-ipvt summary and the `ztilt_eddy.rs` comment.
   The fix round 1 text above is left as written (it quotes the old
   message). New comment on `apply_corrections` (kiseki-machine): the
   load-time bound relies on the shared move; moved one at a time, the
   bed outside the pivots' triangle can pass above both ends, and the
   bound would not hold.
2. **The message (minor 2, note 4): fixed.** Now "... the bed can stand H
   mm above the bed at the Z homing point: <place>", the place being the
   level after a correction (its height over the pivots' centre), the
   nozzle over a probe point, or the nozzle over the Z homing point. The
   move remedy follows the place: the homing `xy-position` toward the
   pivots' centre for the level; the probe point toward the homing point
   for a point; none for the homing point's nozzle position. Every value
   named loads on its own: the `scan-height` is the largest of this rule's,
   the reading window's (`0.5 + D`), the guard rule's (new
   `TravelGuard::floor` + `D` + `GUARD_MARGIN`) and, where the guard does
   not cover the racking, the travel clearance's; the calibration is that
   plus `D`. The `max-correction` is the largest share that keeps this
   rule, the window and the guard rule at the current `scan-height`, and is
   not named where another rule needs a higher `scan-height` anyway.
   `correction_clearance_problem` takes two more arguments for this (the
   guard and its speeds, a minimum `scan-height`); `zt_depth` passes the
   guard and 0. Far-points layout: named 3.14 / 5.34 (was 3.05 / 5.25),
   "move the probe point X10 Y250 nearer the Z homing `xy-position` X150
   Y70".
3. **Independent check of the maximisation (note 5): added.**
   `the_correction_bound_matches_a_brute_force_over_the_tilts`: a grid
   (1201 x 1201) over the bed's gradient, filtered by the
   `max-correction` constraint at every pivot, evaluated at every parked
   place and the pivots' centre. The fixture, the corner and far-points
   layouts (three pivots) and a four-pivot layout at two homing points:
   the grid never exceeds `correction_height` and comes within one cell of
   it (fixture 0.6945 / 0.6951, corner 4.7419 / 4.75, far 2.0469 / 2.05,
   four pivots 1.9714 / 1.9714 and 2.0564 / 2.0571).
4. **hwtest 300 (A2) (minor 3): rewritten.** Two screws against each
   other (the one nearest the homing corner down, the farthest up, each
   about 0.8 x `max-correction`); the gap measured before and after the
   corrections, predicted from the console (`scan-height` minus pass 1's z,
   the level L, and minus the last point's pass 0 z). States plainly that
   it shows the bed ends at the level the bound assumes and the gap that
   level predicts, not that the bound is tight (only the worst vertex at a
   full `max-correction` reaches it; the simulator ran those).
5. **ksk-yieg (note 6): done.** Retitled to name the correction move;
   section with the review's layout: 4.75 mm level against the old rule's
   3, about 1.6 mm (97 % of the worst tilt) to 1.75 mm into the bed, by
   calculation, not run; checklist item "bound the switch path's
   correction move (`lift >= H + 1`, `correction_height`)"; draft -> todo.
6. **Notes 4, 5, 6: covered above. Note 7: nothing to change** (it
   confirms claim 3). Fix round 1's "Both named values load (tested)" held
   only for the corner layout; it now holds in general and is tested for
   both layouts.

### New tests

- `travel_guard.rs` `every_value_the_correction_rule_names_loads`: the
  far-points layout at `scan-height` 1 and 2.5, the corner layout at 2 and
  4; each named `scan-height` (with the named calibration) and each named
  `max-correction` fed back in loads; the far layout's message names the
  probe point and not the pivots' centre, 3.05 / 5.25 is still refused
  (the slope rule), and moving the point clears this rule.
- `travel_guard.rs` `the_correction_bound_matches_a_brute_force_over_the_tilts`.
- Existing assertions of the corner test updated to the new message.

### Check results (once each, on the final state)

- `cargo fmt --check`: clean.
- `cargo clippy --workspace --all-targets`: no warnings, exit 0.
- `cargo test-quick`: 2199 tests run, 2199 passed, 41 skipped.
- `cargo test --workspace --doc`: 21 result lines, 2 passed, 0 failed.
- Slow tests of the touched areas (`--profile gate`, config
  `mutated_configs_never_panic` and the whole `ztilt_eddy` binary): 25
  run, 25 passed.
- Not run: Miri, `cargo test-gate`, `cargo test-realtime`, firmware, web,
  `build-fw` lines (not asked; no device crate or config file touched).
