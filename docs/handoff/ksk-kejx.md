# Handoff: Z tilt coarse steps, slice 1 (ksk-kejx)

Branch `kejx` (workspace `../kiseki-ws-kejx`), on `main` at c3bf136d (main
has moved since; not rebased). Design: `docs/ztilt-coarse-level-proposal.md`
(decided 2026-12-07); its new section "As built: slice 1" is the detail.

## What is built

- **Config** (`crates/kiseki-config/src/ztilt.rs`): `z-tilt { coarse #false }`
  (default on); `ZTiltConfig::coarse_off` (`None` = on, else why: the
  setting, or the nozzle cannot reach the pivots' centre); `cap_depth`
  (`D_cap`: the polygon of gradients within `max-total-correction` and
  `max-skew`, vertex search generalised from `max_probe_depth`);
  `cap_note` where a bed within the caps can lie beyond one pass's reach.
  The config description (`summary`) prints a coarse line and the note.
- **Machine** (`crates/kiseki-machine/src/ztilt.rs`): the rounds run on a
  `Run` state with `total` (caps) and `phase` (since Z was last homed).
  Per pass: prediction check of the last coarse step; tolerance;
  divergence over the phase's spreads; `max-iterations` (normal rounds);
  fit; caps with the whole need (`zt_caps`, screw turns when nothing has
  moved); need over `max-correction` → coarse step (or refusal: coarse
  off, after the hand-over, or the step cap); need within → hand-over
  (`zt_rehome`, fresh round 0) if steps were taken, else a normal round.
  Parking `zt_park`: Z up first to `max(travel, b(G) + rise + 1)`, then
  across at that height to the pivots' centre (guarded with eddy).
  `zt_undo_run` parks in the coarse phase, undoes `phase` only.
  `probe.rs`: `probe_travel` factored out of `measure_bed_run` (with
  `up_to`), `measure_bed_with` (travel speed override).
- **G-code**: console lines for `CoarseCorrected`, `CoarseChecked`,
  `CoarseHandover`, "probe pass after coarse step N", the report.

## Deviations from the proposal

1. **Eddy travel at 50 mm/s after a coarse step, until the hand-over.**
   With the eddy fixture at the real limits and two pivots swapped, the
   wrong first step tilts the bed so far that the next pass's first
   travel meets the guard; at 200 mm/s the stop unhomed X/Y, the undo
   could not park and the step stayed applied with Z unhomed. At
   `KEEP_HOMED_SPEED` X/Y stay homed and the undo restores the start.
   Cost: about 12 s per coarse step (bean ksk-xv46, draft, for faster
   options).
2. **Parking goes up first, then across** (the proposal travelled at the
   travel height): after a guard stop Z was lifted; a park that descended
   first would meet the same high bed.
3. **An undo after the hand-over undoes the normal rounds only** (the
   proposal said "undo every correction of the run" for the coarse
   phase; it did not cover after the hand-over). Undoing the coarse steps
   too would make the hand-over's Z reference stale; undoing to the
   hand-over keeps it valid, so Z stays homed. The message lists the
   coarse corrections that stay applied.
4. **Test beds of 1.3x `max-correction`, not 1.5x:** with three pivots
   and `max-skew` = 2 `max-correction` the largest need at one screw
   within the caps is two thirds of `max-skew` (1.33 m).
5. **(Superseded in fix round 2: reached by `the_step_cap_undoes_steps_that_change_direction`.)** The step cap (a planar bed with
   three points converges in `need / m` steps whenever the check passes);
   coded and its count unit-tested only. `guard_false_stop_after_a_step`
   (a narrow bump) was replaced by a bed knocked out of the window after
   a step: the same failure path.

## Choices for the user

- `coarse` defaults on; `coarse #false` turns it off (decided).
- Eddy passes and parks after a coarse step travel at 50 mm/s until the
  hand-over (deviation 1).
- After the hand-over a failing normal round undoes only the normal
  rounds; the coarse steps' corrections stay applied, Z stays homed.
- Screw-turn advice in the refusal: per screw "lower/raise the bed there
  by about X mm" with the motors released, then `G28` and run again; given
  only when nothing of the run has moved; with `coarse #false` after the
  old `max-correction` text, in its old order (user, 2026-12-07; fix
  round 2).
- A cap reached after a coarse step undoes the steps (parked), Z homed
  (fix round 1).
- Prediction check limit `0.25 max|step| + 2 sample-tolerance` at any
  point (the decided constants).
- Coarse steps are off (with the reason in the config description) when
  the nozzle cannot reach the pivots' centre; not a load error.
- The load note is a line in the config description (`z-tilt: note: ...`),
  not a warning or an error.
- Console wording of the new lines (see the proposal's "As built").

## Tests

- `crates/kiseki-machine/tests/ztilt_coarse.rs` (13): eddy fixture with
  `max-correction 0.5` (two steps), eddy real limits (one step), the near
  and far bands at 1.6 mm (beyond `D` 1.39, within `D_cap` 1.70, read
  without a guard stop), both sides, switch Trident real and
  `max-correction 1.2` (one and two steps), caps refused before moving
  (skew and total, screw turns, no Z step, Z homed, Ready), swapped pivots
  (eddy fixture and switch: caught by the check; eddy real limits: by the
  guard at 50 mm/s; all undone exactly, Z homed, nozzle ≥ 0.95 mm clear
  during the step), rear pivot 25 mm off converges (residual about 0.16 mm),
  a pass failing after a step undone, an undo after the hand-over keeps
  the coarse steps, abort and device halt mid coarse move (racking
  unknown, refused until release), `coarse #false`, the step cap count.
  Every converging case asserts the residuals < 0.01 mm, the hand-over
  re-homing correction < 0.01 mm, the lowest nozzle gap during each step
  > 0.95 mm, the true spread at the points within the tolerance.
- `crates/kiseki-config/tests/ztilt_coarse.rs` (6): `D_cap` vs brute force
  (3 and 4 pivots, random layouts, with and without `max-skew`), the
  proposal's table, every repo config (coarse on, no note), `coarse`
  parsing, G out of reach, the note.
- `crates/kiseki-gcode/tests/mesh.rs`
  `trident_z_tilt_coarse_step_on_the_console`.
- Changed: `ztilt.rs` `correction_beyond_the_maximum_is_refused` and
  `ztilt_eddy.rs` `correction_beyond_max_correction_is_refused` now set
  `coarse #false` and check the screw turns.
- Sim: the nozzle-gap tracker (`reset_min_nozzle_gap`) now also runs
  without an eddy probe (virtual time), for the switch assertions.

## Check results

- `cargo fmt --check`: clean. `cargo clippy --workspace --all-targets`:
  no warnings.
- `cargo test-quick`: 2326 passed, 41 skipped.
- `cargo test --workspace --doc`: all ok.
- Slow tests of the area (`--profile gate`: the ztilt, ztilt_eddy,
  probe, eddy_probe slow ones, all of `kiseki-gcode` mesh,
  `mutated_configs_never_panic`): 20 passed.
- Firmware and web blocks: not run (nothing they build changed; no wire,
  evaluator, API or telemetry change).

## Untested / remaining

- Nothing on hardware: hwtest 313 (ksk-er81, Trident switch coarse
  levelling, blocked by 142, 143) and 314 (ksk-ndsg, swapped pivots,
  blocked by 313). Eddy coarse steps need a three-Z printer with a coil
  (none; as hwtests 290, 291).
- The step-cap refusal path is not exercised end to end (deviation 5).
- ksk-xv46 (draft): faster eddy travel after a step.
- The branch needs rebasing onto the current `main` (AGENTS.md rows moved
  there; my change is to the coarse row only).

## Fix round 1 (review `docs/handoff/ksk-kejx-review.md`)

Squashed into the two commits; no new commit.

- **Finding 1 (fixed).** While coarse steps may still be taken, a cap
  (`max-total-correction`, `max-skew`) reached after a step now undoes the
  steps with the toolhead parked ("after N coarse step(s): ...; the bed
  did not follow the steps as the pivots predict ...; every correction of
  this run was undone ..., Z stays homed"). The step cap is documented as
  a backstop behind `max-total-correction` (reachable only by steps that
  change direction) in the proposal's "As built" and host-architecture.
  Regression test `a_cap_reached_during_the_coarse_steps_is_undone` (the
  reviewer's drift repro: `max-correction 0.3`, `max-total-correction
  1.3`, +0.06 mm of need after each step; both checks pass; the steps are
  undone exactly, Z homed, the nozzle > 0.95 mm clear through the undo).
- **Finding 2 (fixed).** With coarse steps off (`coarse #false`, or the
  pivots' centre out of reach) and after the hand-over or a normal round,
  the checks run in the old order with the old words
  (`zt_round_caps`: per stepper `max-correction` then the total, then
  `max-skew`; "... or a bed far off level (level it by hand first)"). The
  out-of-reach reason is added only when that is why coarse steps are
  off; the "coarse steps are taken only before the normal rounds" text is
  gone. Tests: `coarse_off` (plain, and a bed beyond both `max-correction`
  and `max-total-correction`: refused for `max-correction`, exact text, no
  "coarse", no screw turns); the two older beyond-max-correction tests
  assert the exact old text again.
- **Finding 3 (fixed).** A fault in the hand-over re-homing sets
  `run.complete`, so the caller adds nothing. Test
  `a_fault_in_the_hand_over_rehoming_is_reported_once` (device halted
  while Z moves in that homing: faulted, the corrections listed once,
  Z unhomed).
- **Finding 4 (fixed).** A failed check prints "coarse step N check
  FAILED: the bed moved unlike the pivots' prediction, off by R mm (limit
  L mm)"; unit test `coarse_check_lines_say_passed_or_failed`.
- **Note 5 (handled, cheap part).** The undo's park is retried once after
  a guard stop on the way (Z lifted, X/Y homed at 50 mm/s). Not done: a
  park height that also covers the coil's own point with a larger
  `guard-height` (the retry covers the case the note describes).
- **Note 6 (recorded).** Bean ksk-2o7c (draft): re-derive the travel
  clearance for coarse starts (switch, eddy with the guard off) and the
  probe hanging below the nozzle.
- **Note 7 (handled).** `swapped_pivots_in_a_coarse_step` now asserts the
  lowest nozzle gap through the pass after the step and the whole undo:
  > 0.95 mm where the check fails (measured 2.98 eddy, 4.96 switch), > 0.75
  for the eddy real limits whose pass is stopped by the guard at its
  height (0.786). Host loss mid-step: not tested; the move is queued
  whole and the existing host-loss and "motors already enabled" paths
  apply (unchanged code).
- **Note 8.** A user-visible choice, listed above (after the hand-over a
  divergence keeps the coarse corrections).
- **Note 9.** Cost: ksk-xv46 (draft).

## Fix round 2 (delta review `docs/handoff/ksk-kejx-delta-review.md`)

Squashed into the two commits; no new commit.

- **D3 (done, user decision 2026-12-07).** With `coarse #false` and
  nothing of the run moved, the `max-correction` refusal keeps its old
  text and order and adds the turn by hand at each screw ("...(level it
  by hand first); with the motors released (M84) turn the screws by hand:
  ..., then home (G28) and run again; nothing was corrected, Z stays
  homed"). Proposal sections 6 and 8, its "As built", config.md and
  host-architecture agree. Tests updated: `coarse_off`,
  `ztilt_eddy.rs` `correction_beyond_max_correction_is_refused`,
  `ztilt.rs` `correction_beyond_the_maximum_is_refused`.
- **D1 (fixed).** A cap reached after a coarse step is said as what the
  steps would have done (`zt_cap_after_step`: "the steps would take
  `z-rear` to .. mm in total, more than max-total-correction .." or "the
  steps would take the Z motors .. mm apart, more than max-skew .."),
  without "M84" or "walking the motors apart"; then "every correction of
  this run was undone ..., Z stays homed". Test
  `a_skew_cap_reached_after_a_step_says_what_happened` (the reviewer's
  RV4: `max-correction 0.3`, `max-skew 1.55`; also checks a second run
  succeeds without a release).
- **D2 (kept, documented).** The failed-undo texts list the corrections
  for every run; noted in the proposal's "As built".
- **D4 (changed, user decision 2026-12-07; addendum).** Reaching the
  step-count limit in the coarse phase undoes the steps with the toolhead
  parked, Z homed, like every other cap there (`zt_undo_run` in place of
  `zt_fail`). Test `the_step_cap_undoes_steps_that_change_direction`
  (switch Trident, `max-correction 0.5`, `max-total-correction 1.5`, cap
  4 steps, `sample-tolerance 0.3`/`tolerance 0.3`; after each step the
  bed is moved so the rear screw needs 0.6 mm the other way, each check
  passing at 0.41 mm against 0.725; four steps alternating in sign, then
  the refusal "after 4 coarse steps ...", every correction undone, the
  motors as at the start, Z homed, Ready). Proposal section 3.5 marked
  DECIDED, its "As built", host-architecture updated.
- **D5 (note, documented).** With coarse steps on, a fresh need beyond
  `max-skew` or `max-total-correction` is refused with the new "refused
  before moving ... turn the screws" text even when within
  `max-correction`; same motion. In the proposal's "As built".

Rebased onto main after fix round 2: main had taken `hwtest 312` (a
monitor test), so these hwtests are renumbered **313 (ksk-er81)** and
**314 (ksk-ndsg)** in the beans, proposal, status pages and this note (the
two review files keep the numbers they were written with: 312, 313).
