# Review: Z tilt coarse steps, slice 1 (ksk-kejx)

Branch `kejx` at 9d688512 (code 42767f2d), reviewed in a throwaway
workspace. Spec: `docs/ztilt-coarse-level-proposal.md`, `docs/decisions.md`
"Probing" (coarse entry), `docs/handoff/ksk-kejx.md`.

Verdict: **no blocker, no major.** The safety claims held under
experiment: the nozzle stays clear during every coarse step and every
undo, a wrong step is undone exactly, X/Y stay homed after a guard stop at
50 mm/s, the racking is marked unknown on an abort or halt mid move.
A small fix round for findings 1 and 3 is worth it; the rest are notes.

Experiments: `rv-experiments.diff` (three tests appended to
`crates/kiseki-machine/tests/ztilt_coarse.rs`: `rv_swapped_gap_through_undo`,
`rv_drift_ends_in_a_mid_run_cap`, `rv_switch_swapped_highest_bed`), kept in
the reviewer's scratch directory
`/tmp/claude-1000/-home-vladimir-proj-bullet/9eb727b2-e37b-48ac-ac13-0c983ddc48af/scratchpad/rv-experiments.diff`
(the scratch directory can be cleared; the source of each test is
summarised below so it can be rewritten).

## Findings

### 1. minor: a cap refusal mid coarse phase leaves the steps applied, Z unhomed; the step cap is effectively dead

`crates/kiseki-machine/src/ztilt.rs:808` (`zt_caps` on every pass) with
`zt_fail` at :809, against the step cap at :837.

The proposal (section 3.1) and `docs/decisions.md` say "a run whose need
is within the caps is never stopped part way by a cap". That holds only
when every step lands as predicted. The check passes anything within
`0.25 step + 2 sample-tolerance`, and the caps are checked again on every
pass with `total + c`. A bed that moves a little against the step (or
noise when the first need is near a cap) trips `max-total-correction`
part way. That path is `zt_fail`: no undo, the coarse corrections stay
applied, Z is unhomed, and the old "would reach ... in total" message
appears in a phase where the bed can still be `D_cap` off.

Repro `rv_drift_ends_in_a_mid_run_cap`: eddy fixture with
`max-correction 0.3`, `max-total-correction 1.3` (step cap 6). The bed
needs 1.2 at the rear screw, and after each `CoarseCorrected` the test
adds 0.06 mm of need with `set_bed_tilt`. Both checks pass (0.062 against
a limit of 0.095). After two steps:

```
z-tilt: stepper `z-rear` would reach +1.3205 mm in total, more than max-total-correction 1.3;
corrections applied so far stay applied (z-front-left -0.3000, z-rear +0.6000, z-front-right -0.3000);
Z is no longer homed
homed [true, true, false]
```

The same reasoning shows why the step cap (`ceil(T/m)+1`) is not
reached: while the steps point the same way, the worst pivot's total
grows by `m` per step, so `|total + c| > T` fires first. The handoff
blames planarity ("a planar bed converges"); the real reason is that the
per-pass total cap pre-empts it. Only steps that change direction could
reach the step cap.

Fix direction: in the coarse phase (`!handed_over && coarse > 0`), handle
a cap refusal after a step like a pass failing after a step: undo parked
(`zt_undo_run`), with a message that the bed did not follow the
prediction. Alternatively allow `2 sample-tolerance` of slack on the
whole-need check after a step. Either way, document the step cap as a
backstop behind `max-total-correction`. Add the drift test as a
regression test.

### 2. minor: `coarse #false` is not exactly the old behaviour in its messages

`ztilt.rs:808-836`. The motion is unchanged: every refusal still comes
before anything moves. The text changed in three ways:

- Order: before this branch, `max-correction` was checked first (per
  stepper, before the total), then `max-skew`. Now the caps come first, so
  with coarse off, a bed beyond both `max-correction` and
  `max-total-correction` (or `max-skew`) is refused with "refused before
  moving: ... max-total-correction / max-skew" instead of "more than
  max-correction".
- With `coarse #false`, a normal round ≥ 1 needing more than
  `max-correction` gives "(coarse steps are taken only before the normal
  rounds)". That reason is wrong for a user who turned coarse off, and the
  old "(level it by hand first)" is gone.
- The `max-correction` refusal no longer ends with "(level it by hand
  first)"; the screw turns replace it only when nothing has moved.

Fix direction: when `t.coarse_off` is `Some`, name it in preference to
the "only before the normal rounds" reason. Either keep the old order
with coarse off or state the new order in config.md and the proposal's
"As built" section. The handoff's "coarse #false: today's refusal" is
true for the motion only.

### 3. minor: a fault during the hand-over re-homing is reported twice

`ztilt.rs:904` (`zt_rehome(...)?` at the hand-over) with `z_tilt_run`
:335-347. `zt_rehome` already returns a complete
`Faulted("z-tilt: coarse steps applied (...), but re-homing Z failed:
...; Z is not homed ...")`. `run.complete` stays false and `run.total`
is nonzero, so `z_tilt_run` appends "; z-tilt corrections applied before
the fault stay applied (...); Z is no longer homed". The same list and
the same state appear twice. (The final re-homing after the rounds is
outside `z_tilt_rounds` and is not affected.) Found by reading; no test.

Fix direction: at the hand-over, map a `Faulted` from `zt_rehome` to set
`run.complete = true` before returning it. Add a test that halts the
device during the hand-over homing.

### 4. minor: the console line of a failed check contradicts itself

`crates/kiseki-gcode/src/lib.rs` (`CoarseChecked`): on failure it prints
"coarse step 1 check: the bed moved as the pivots predict within 1.0020
mm (limit 0.2700 mm): FAILED". Fix direction: a different sentence when
`residual > limit` ("the bed moved unlike the pivots' prediction: off by
R mm, limit L mm").

### 5. note: the park height ignores the guard height and the coil's own point; the undo makes one park attempt

`ztilt.rs:557` (`zt_park_z`) and :593-601. `Z_park = max(travel, b(G) +
rise + 1)` bounds the nozzle over `G`. With the eddy probe the guarded
travel watches the coil at `G + offset` and stops when the bed comes
within the guard height `g`. Where `b(G) + rise + 1 > scan-height`, the
coil's gap on arrival is about `rise + 1 - slope·|offset|`. On the repo
configs that is well over `g` (0.8 / 1.0): RV1's undo parks all succeed
(below). A config with a larger `guard-height` could stop the park
itself. Before a step that is a clean refusal. For the undo it is
`r = Err` → "the undo did not move: the corrections stay applied", Z
unhomed, with no second attempt, although Z has just been lifted by the
guard and a second park from there would clear.

Fix direction: for the eddy probe use `max(..., bed(G + offset) + g +
margin)` (the plane is known), or retry the undo's park once after a
guard stop (X/Y stay homed at 50 mm/s). Optionally check at load that
`g < LIFT_MARGIN` or the equivalent.

### 6. note: the travel clearance rules were derived for a start within `max-correction`

`crates/kiseki-config/src/ztilt.rs:645` (`lift - reference >= rack +
LIFT_MARGIN`, where the guard does not cover the racking: the switch, or
the eddy probe with the guard off). With coarse steps, a run starts from
a bed up to `D_cap` off, and a wrong step (mis-declared pivots) adds to
it before the check can catch it.

Measured with `rv_switch_swapped_highest_bed`: switch Trident (real
limits, lift 5), left/right swapped, six bed directions at 98 % of the
caps. The highest bed at any probe point in any pass was 2.44 mm, so the
nozzle travels at least 2.56 mm clear. That is fine on the Trident, but
the load rule was not re-derived for coarse starts. A switch probe that
hangs below the nozzle (non-zero `trigger`, `probe-offset`) is not
covered by the `Z_park` bound either; the Trident's probe is at the
nozzle.

Fix direction: re-derive the clearance (start `D_cap` plus one wrong step
of `m`) in the proposal and either extend the load check or record why
`max-skew` already bounds it.

### 7. note: tests do not watch the undo; three paths are not exercised

- `swapped_pivots_in_a_coarse_step` asserts `coarse_low[0] > 0.95`: the
  gap during the wrong step's park and move only, not during the pass
  after it, the undo's park or the undo move.
  `rv_swapped_gap_through_undo` measured those (gap from the check pass's
  end to the end of the run):

  | case | lowest gap during the undo |
  |---|---|
  | eddy fixture, check fails | 1.86 to 2.98 mm |
  | switch (m 2 and m 1.2), check fails | 2.71 to 4.96 mm |
  | eddy real limits, guard stop | 0.786 mm (the guard stop at `g` 0.8 itself, by design) |

  Every case restored exactly with Z homed. Fix direction: add the
  undo-phase gap assertion to the test.
- Host loss mid-step is not tested; the proposal relies on the existing
  path. The step-cap refusal is not tested end to end (finding 1). The
  hand-over re-homing failing is not tested (finding 3).

### 8. note: after the hand-over a divergence keeps coarse steps made with the same pivots

`rv_switch_swapped_highest_bed` directions 3 and 9 (a rear-heavy tilt,
where swapping left and right is almost symmetric): the coarse step
passes its check, the hand-over runs, then the normal rounds diverge
(0.027 → 0.11 mm). Only the normal rounds are undone (deviation 3). The
message says the pivots are probably mis-declared, and it keeps
corrections made with those pivots (listed, Z homed). This is consistent
with deviation 3 and the Z reference stays valid. It is a user-visible
choice, already listed in the handoff's choices; it is mentioned here so
the coordinator asks.

### 9. note: cost

About 12 s of extra virtual time per eddy coarse step from the 50 mm/s
travel (handoff; bean ksk-xv46 draft). Acceptable under AGENTS.md
("structure first").

## What held up

- **Clearance during the steps and their undo**, with both probe kinds,
  correct and swapped pivots, and three bed directions each (RV1, RV3): no
  contact apart from the switch's own triggered descents (−0.006 mm
  pretravel at a nozzle switch). The guard stop at `g` is by design.
- **Undo exactness:** relative motor steps equal the start in every
  check-failure and guard-stop case; Z stays homed and the machine Ready.
- **Deviation 1:** after a guard stop at 50 mm/s X/Y stay homed
  (`guard.rs:618`, the profile speed at the stop). The undo parks from the
  lifted Z (6.195), across above the calibration top, and restores the
  start (RV1 eddy-real). Only the first pass and the first park run at
  full speed, before anything moved.
- **Deviation 2:** up first, never down (`probe.rs` `up_to`), then across
  at `max(z_now, Z_park)`.
- **Deviation 3:** after the hand-over, `phase` holds only the normal
  rounds, the Z reference of the hand-over is valid after undoing them,
  and the message lists what stays applied (`ztilt.rs:584-616`); `zt_fail`
  after the hand-over with an empty `phase` correctly keeps Z homed.
- **Frames:** offsets are folded, so passes before and after a step
  compare directly; the prediction is `-home_shift(moved, probe point)`.
  `rise` is `max(0, -min step)` for a step and `max(0, max phase)` for an
  undo, matching host-architecture.md. `bed_g` is updated from the
  measured plane, plus the rise when the pass failed.
- **The pivots' centre** is the centroid (inside the hull for any pivot
  count); a swapped set has the same centre; the load disables coarse
  steps when the nozzle cannot reach it.
- **Abort and halt mid coarse move:** `zt_skew = None`, the message
  lists the corrections, the next run is refused until M84 (existing
  test).
- **Up-front caps** with screw turns, before any motor step (existing
  test). `D_cap` matches a brute force in the config tests.
- Docs (proposal "As built", host-architecture, config.md, user 03/06/11,
  12-status) match the code, apart from findings 1 and 2. DECIDED is used
  only for the user's decisions. Hardware claims have hwtests 312 and 313.

## Checks (review workspace at 9d688512, run once)

- `cargo test-quick`: 2326 passed, 41 skipped.
- Slow ztilt area: `cargo nextest run --profile gate -p kiseki-machine
  --features sim -E 'binary(ztilt) | binary(ztilt_eddy) |
  binary(ztilt_coarse)'`: 57 passed.
- `cargo fmt --check`: clean. `cargo clippy -p kiseki-machine -p
  kiseki-config -p kiseki-gcode --all-targets --all-features`: no
  warnings.

## Not checked

Doc-tests, workspace-wide clippy, the firmware and web blocks (nothing
they build changed), Miri and the gate. Four or more pivots end to end.
The eddy probe with `guard-height "off"` end to end. Host loss mid-step.
Anything on hardware.
