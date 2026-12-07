# Delta review: Z tilt coarse steps after fix round 1 (ksk-kejx)

Branch `kejx` rebased onto main: code 626b42e5, docs ee37e868. Reviewed
in a throwaway workspace against the first review
(`docs/handoff/ksk-kejx-review.md`) and the handoff's "Fix round 1".
Experiments: `rv-delta-experiments.diff` in the reviewer's scratch
directory
(`/tmp/claude-1000/-home-vladimir-proj-bullet/9eb727b2-e37b-48ac-ac13-0c983ddc48af/scratchpad/`),
the first round's RV1 to RV3 re-run and two new tests, RV4 and RV5.

Verdict: **land.** No blocker, no major; three minor findings and two
notes, all about wording or docs. The fixes do what they claim and broke
nothing the experiments found.

## Earlier findings, re-checked

- **Finding 1 (fixed).** `ztilt.rs`: in the coarse phase, a cap reached
  after a step now goes to `zt_undo_run` (parked).
  - RV2 (drift on `max-total-correction`): undone, "after 2 coarse
    step(s): ...", Z homed, Ready (before: Z unhomed, the steps applied).
  - **RV4, new (drift on `max-skew`):** fixture with `max-correction 0.3`
    and `max-skew 1.55`, the bed needing 1.0 at the rear screw, +0.06 mm
    of need per step. The skew cap fires after step 1 and the step is
    undone exactly. The lowest nozzle gap from the pass to the end of the
    undo is 3.01 mm. Z is homed and the machine Ready. The racking is back
    where it started: a second run on a bed within `max-correction`
    succeeds and is not refused as "unknown".
  - **No loop:** every cap branch returns. A fault in the undo still sets
    `zt_skew = None` (unchanged `apply_corrections`).
- **The step-cap explanation is true.** If every step points the same
  way (same sign), after `K` steps the worst screw has `K m` and the
  whole-need check passes only while `K m + need_K <= T` with
  `need_K > m`. So `K + 1 < T/m`, below `ceil(T/m) + 1`. Only steps that
  change direction reach it.
- **Finding 2 (fixed for `coarse #false`).** The format strings of
  `zt_round_caps` are byte-identical to c3bf136d's for `max-correction`
  (with `why` empty under `coarse #false`), `max-total-correction` and
  `max-skew`. The order is the old one: per stepper `max-correction` then
  the total, then the skew. The `zt_fail` suffixes and the undo's success
  text are the old ones. One exception remains (finding D2).
- **Finding 3 (fixed).** At the hand-over any error from `zt_rehome` sets
  `run.complete`. `z_tilt_run` only reads it in the `Faulted` arm. The
  test `a_fault_in_the_hand_over_rehoming_is_reported_once` covers it.
- **Finding 4 (fixed).** The line now reads "check FAILED: the bed moved
  unlike the pivots' prediction"; unit test.
- **The park retry (note 5).** `zt_undo_run` retries `zt_park` once, and
  only when the error is a guard stop. The retry only raises Z
  (`up_to`), and its travel is guarded again, so it cannot drive into the
  bed: a second stop ends the undo. If X/Y had been unhomed, `zt_park`
  refuses before moving (not a guard stop, so no retry). RV5 (fixture,
  swapped pivots; at `CoarseChecked` the bed is raised by a constant so
  the park meets the guard):
  - bed raised 2.0 / 2.4 mm: the guard stops the first park during travel
    (Z 3.0), the retry parks from the lifted Z, the undo restores exactly,
    Z homed. The lowest gap, 0.99 mm, is the guard stop itself (`g` 1.0).
  - raised 6 mm: the retry is stopped too (Z 6 → 9). "Undoing ...
    FAILED ... the undo did not move", Z unhomed, the corrections listed.
    This is correct.
  - The gaps of the 4 and 6 mm cases (0.06, −1.94) are my experiment's
    artefact: the simulated bed jumps up under the stationary nozzle. They
    are not motion of the code.
- **RV1 and RV3 re-run:** identical to the first review. Undo gaps are
  1.86 to 4.96 mm where the check fails and 0.786 at the guard stop of the
  eddy real-limits case. The highest switch bed at a point is 2.44 mm
  against lift 5. Every swapped case restored exactly, Z homed.

## Findings

### D1. minor: the `max-skew` refusal undone after a step tells the user to release the motors

`ztilt.rs` `zt_skew_cap`, non-fresh text, used through the new undo. RV4
prints: "the Z motors would differ by 1.5911 mm in corrections
accumulated since they were last released (...), more than max-skew
1.55: repeated runs are walking the motors apart ...; to reset: release
the motors (M84), level the bed by hand if it is far off, home (G28) and
run again; the bed did not follow the steps ...; every correction of
this run was undone ..., Z stays homed".

After the undo the racking is what it was before the run (the second
run in RV4 succeeds without M84). The `RESET` advice and "repeated runs
are walking the motors apart" are wrong for this case. The figures
listed are hypothetical totals, not the state of the motors.

Fix direction: in the coarse-phase undo branch, build a short cap text
("the steps would take the Z motors N mm apart, more than max-skew S")
in place of the round text with `RESET`. The `max-total-correction`
text reads correctly.

### D2. minor: the undo-failure texts under `coarse #false` are not the old ones

`ztilt.rs:629,632` against c3bf136d :496,498. Old: "(at most the
corrections listed)" and "the undo did not move: the corrections listed
stay applied". New: "(at most the corrections listed: <list>)" and "the
undo did not move: the corrections (<list>) stay applied". This is
shared with coarse-on runs and only adds information. It is still a
difference from "exactly the old messages" (the brief's criterion; the
handoff claims only the checks' texts). Fix direction: accept it and
say so in the handoff, or keep the old words when `run.coarse == 0`.

### D3. minor: the proposal still says `coarse #false` gives the screw turns

`docs/ztilt-coarse-level-proposal.md:203-204` (section 6, "Switch
`z-tilt { coarse #false }` (decision 3, DECIDED): ... today's refusal,
plus the screw turns") and :243 (the section 8 table, `coarse_off` "plus
the screw turns"). These contradict the "As built" section and
config.md, which now say "exactly as without coarse steps". Decision 3
itself only decides on/off and the default, so no user decision changes.
The sentence sits under a DECIDED label, though.

Fix direction: mark both places "superseded by As built (fix round 1):
the old refusal, no screw turns", and list it among the choices for the
coordinator to confirm.

### D4. note: the step cap still fails without undo

The step cap is now consistent with nothing: a cap reached after a step
undoes, but the step-cap backstop is still `zt_fail` (steps applied, Z
unhomed), as the proposal originally said. It is reachable only by
direction-changing steps (above). For consistency it could also undo,
parked. This is a choice, not a defect.

### D5. note: coarse on, a fresh skew refusal within `max-correction` now has the new text

With coarse on (the default), at round 0 with nothing moved, a bed
needing at most `max-correction` is checked by `zt_caps`, not
`zt_round_caps`. Fresh motors whose need spreads beyond `max-skew`
(possible where `max-skew < 2 max-correction`) now get "refused before
moving ... turn the screws by hand" in place of the old accumulated-racking
text. The motion is the same; the text is better. It is a change for
default configs that the handoff does not mention.

## Checks (review workspace at ee37e868, run once)

- `cargo test-quick`: 2352 passed, 41 skipped.
- Slow tests of the area (`--profile gate`, `binary(ztilt) |
  binary(ztilt_eddy) | binary(ztilt_coarse)`): 59 passed.
- `cargo fmt --check`: clean.
- `cargo clippy -p kiseki-machine -p kiseki-config -p kiseki-gcode
  --all-targets --all-features`: no warnings.

## Not checked

Doc-tests, workspace-wide clippy, firmware and web blocks, Miri and the
gate. A retry case where the guard stops the park during travel close to
the bed without the jump artefact, at the real limits (RV5 used the
fixture). Host loss mid-step. Hardware.
