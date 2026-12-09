# Z tilt coarse levelling: a bed tilted beyond one round (proposal)

Status: **DECIDED** (user, 2026-12-07, bean ksk-dscn): all seven
decisions at the end were taken as recommended; the options not chosen
stay recorded there. **Slice 1 is built on the simulator** (ksk-kejx,
both probe kinds; "As built: slice 1" at the end); nothing has run on
hardware (hwtests 313, 314). Details not covered by a decision (the
residual threshold's constants, messages, event names) were settled by
the implementation as listed there. Builds on the eddy travel guard
(`docs/eddy-travel-guard-proposal.md`, slices 1 to 3, built on the
simulator) and the one bed measurement (`docs/bed-probing-proposal.md`).

Older text this changes, each now pointing here:

- `docs/eddy-travel-guard-proposal.md` says ksk-dscn "builds on slice 1's
  `GuardStop`" and fits from the trigger X/Y ("That is the point ksk-dscn
  uses"). This proposal does **not** fit from a guard stop (section 2: on
  every config in the repo such a bed is beyond what Z tilt may correct).
- `docs/bed-probing-proposal.md` and `docs/host-architecture.md` ("A bed
  beyond the window": "level it by hand first"; "more than
  max-correction ... level it by hand first"): a bed needing more than
  `max-correction` but within the run's caps is levelled by the run.

## 1. What it is and is not

**Is.** When the fitted plane needs more than `max-correction` at a screw
but stays within `max-total-correction` and `max-skew`, `Z_TILT_ADJUST`
corrects in **coarse steps** of at most `max-correction` each (the plane's
own direction, scaled), each followed by a normal pass whose heights are
checked against what the step predicted. When the remaining tilt fits one
round, Z is homed again (reference shifted by the predicted bed shift, as
after any correction) and today's procedure runs unchanged. Works for both
probe kinds (decision 7, DECIDED).

**Is not.**

- Not a way past the caps: `max-correction` (per step), `max-total-correction`
  (over the run, coarse and normal together), `max-skew` (racking across
  runs) and the unknown-racking refusal apply unchanged. A bed needing more
  is refused **before any Z motor moves**, now with the turn each screw
  needs.
- Not a fit from bounds or from guard stops (section 2).
- Not a measurement change: points are measured as today (`measure_bed`).
  A bed the pass cannot read is refused as today; a survey that would read
  it is designed in section 9 and not built (decision 1, DECIDED: (a); section 9 stays as a future option).
- No firmware, wire, evaluator or API change; `SCHEMA_HASH` unchanged.

## 2. What the host knows, and what the caps allow (the bean's points 1, 2, 4)

`h(p)`: the bed height under the probe at bed X/Y `p`, in the run's Z
frame (0 = the bed at the Z homing point, + = higher, closer to the
nozzle), as `PointProbe::z`. `S` = `scan-height`, `g` = the guard height of
the move, `[h_lo, h_hi]` the calibration's range, `v` the travel speed,
`T_s` = 4 ms a conversion, `n` = `trigger-samples`.

| source (eddy) | at which X/Y | what it gives | error |
|---|---|---|---|
| homing point | coil `xy-position` | `h = 0` exactly | homing repeatability |
| reading in range | coil at the point | `h = Z - mean reading` | `sample-tolerance / 2` |
| guard stop of a travel | **trigger** coil X/Y (`GuardStop::trigger_coil`, the mirror at the trigger tick) | a **height**, not a bound: `h = Z_trig - g` (`GuardStop::bed_height`) | `-noise .. +s v T_s n` (the bed rose at most that during the samples before the one that tripped): 0.02 mm at 200 mm/s, 2.5 %, `n` 1; X/Y `± v T_s / 2` = 0.4 mm (the sample's stamp is its conversion's middle) |
| reading at the guard stop | **stop** coil X/Y (`stop_coil`, read back) | `GuardReading::Height(r)`: `h = Z_stop - r`; `BelowRange`: bound `h > Z_stop - h_lo` | sample noise |
| the configured point after a stop | not visited | under a plane, extrapolation from the travel's start `a`: `h(a) + (h(t) - h(a)) |p - a| / |t - a|` | the stop's error times `|p - a| / |t - a|` |
| `AboveRange` | coil at the point | **bound only**: `h < Z - h_hi` | |
| `Far` (amplitude-high) | coil at the point | nothing trustworthy: beyond the range **or** off the metal (a hole, a sheet edge) | |
| switch: no trigger to the floor | probe at the point | bound only: `h < -(depth + 0.5)` | |

**What the caps allow.** A bed Z tilt may correct has a plane whose
corrections satisfy `|total_i + c_i| <= max-total-correction` and `max - min
of (zt_skew_i + c_i) <= max-skew`. Over that set of planes (a polygon of
gradients, as `max_probe_depth` walks for `max-correction`) the bed at a
coil point lies within `D_cap` of the homing point's. Computed for the
Trident pivots and points, coil homing X150 Y100 (fresh motors):

| config | `D` (`m`, the window) | `D_cap` (`T`, `max-skew`) | `D_cap` (`T` alone) | the pass reads up to (near / far) |
|---|---|---|---|---|
| `configs/sim/trident-eddy.kdl` (`m` 1, `T` 2, skew 2, `S` 3, cal 5) | 0.69 | **0.85** | 1.39 | `S - g` = 2.0 / `h_hi - S` = 2.0 |
| the same with the real limits (`m` 2, `T` 4, skew 4) | 1.39 | **1.70** | 2.78 | 2.2 (g 0.8) / 2.0 |

`max-skew` binds: the racking slope is at most `max-skew / w` (`w` the
pivots' narrowest width, 355.5 mm: 1.125 % for 4 mm), and the coil points
lie at most 160 mm from the homing point. So **on every config in the
repo, every bed within the caps is read by today's pass**: a guard stop or
an out-of-range reading means a bed beyond the caps, which is a refusal
whatever the host knows. The feature's value is the band `D < |h| <=
D_cap`, and more generally the need `max-correction < |c| <= caps`, today
refused with "more than max-correction ... level it by hand first" although
every height was measured.

A config can still allow a bed beyond the reading range within the caps
(a low `scan-height`, a large `max-skew`, a homing point far from the
points). Slice 1 says so at load (one line in the config's description of
Z tilt, no refusal); such a bed is refused at run time as today. Section 9
is the design for it.

Too few heights for a plane (the bean's point 4): the pass measures every
point or fails; the config already requires at least three points spanning
`MIN_SPAN_AREA`, so a plane always exists when the pass succeeds.

## 3. Coarse steps

In `z_tilt_rounds`, where today a correction over `max-correction` is
refused:

1. **Up-front caps, before any Z motor moves:** with `c` in full,
   `|total_i + c_i| <= max-total-correction` and the racking `max-skew`
   (`zt_skew` + `c`). Else refusal naming the screw, the full need, the cap,
   and the turn by hand that removes it ("z-rear needs +3.10 mm, more than
   max-skew 4 allows: turn its screw to lower the bed there by about 3.1 mm
   with the motors released, then G28 and run again"); nothing corrected,
   Z stays homed. A run whose need is within the caps is never stopped part
   way by a cap.
2. **Step:** `c' = alpha c`, `alpha = min(1, m / max_i |c_i|)`: the plane's
   own direction scaled, so no point is driven past level.
3. **Park and correct** (section 4); fold into `offset_mm`, `total`,
   `zt_skew` as `apply_corrections` does. Event `CoarseCorrected`.
4. **Measure again** (a normal pass, `measure_bed` at every point) and run
   the **prediction check**: at every point the measured change
   `h_after(p) - h_before(p)` against the change the applied whole
   microsteps predict, `-home_shift(pivots, moved, p)` (the plane through
   the declared pivots' moves). The Z frame is the same before and after
   (moves are folded into `offset_mm`, logical Z unchanged), so the passes
   compare directly with no re-homing. A residual over `0.25 max_i |c'_i| +
   2 sample-tolerance` at any point means **mis-declared pivots or a motor
   running the wrong way**: undo every correction of the run (section 4's
   parking), refuse with the pivot message, Z stays homed (as today's
   divergence undo). Threshold: pivots 25 mm off give about 12 % of the
   move at a far point (`docs/bed-probing-proposal.md`, the table under
   "Re-homing after corrections"); a swapped pair about 100 %.
   A pass that fails after a step (out of range, guard stop) is today's
   "the tilt grew" path: undo, pivot hint.
5. **Repeat** from 1 on the new heights (each step re-planned: errors do
   not accumulate) until `max_i |c_i| <= m`; at most `ceil(T / m) + 1`
   steps (fixture 3, real limits 3). Over the cap: refusal "the bed still
   needs .. after N coarse steps (not a plane?)", and the steps are
   undone with the toolhead parked, Z homed, like every other cap of the
   coarse phase (**DECIDED**, user 2026-12-07, after the delta review's
   D4; first proposed: the corrections stay applied, Z unhomed) (the
   bean's point 3).
6. **Hand-over:** shift Z's reference by `home_shift` of the run's totals
   and home Z (eddy: homed, the approach floor bounds it; switch: ordinary
   Z homing), exactly as at the end of a run today; then today's procedure
   from a fresh round 0. Every rule it relies on holds again: Z 0 is the
   bed at the homing point, and the remaining tilt needs at most `m` at a
   screw (checked by the last pass and again by round 0), so the reading
   window, the switch descent floor and the correction-move bound `H` hold.
   `total` carries over (`max-total-correction` is per run, coarse
   included); `zt_skew` by itself; `max-iterations` counts the normal
   rounds only.

Why re-home first (decision 6, DECIDED): the corrections sum to zero, so the
bed over the pivots' centre `G` never changes in a run; a coarse start
leaves the levelled bed at `b0(G)`, whose bound is `D_cap`-sized, not
`D`-sized. Re-homing puts the frame back on the bed, so the existing rules
apply as derived. On the Trident `G` lies 7 mm from the coil's homing
point and `b0(G)` stays under 0.14 mm, so the re-homing corrects little;
the reason is the general case.

## 4. The coarse correction move (the parked toolhead)

Today's bound for the eddy path, `scan-height >= H + 1`, assumes a
first-round tilt within `max-correction`; a coarse start is outside it (and
the switch path has no such bound, ksk-yieg). So coarse steps and their
undo park differently, for both probe kinds:

- **Where:** the nozzle over the pivots' centre `G` (fixture X149.9
  Y92.9). Inside the pivots' hull the bed's change under the nozzle is a
  convex combination of the motors' moves, whether the pivots are declared
  right or a few cm off (a plane's value inside a hull lies between its
  values at the vertices): it rises by at most `max(0, -min_i c'_i)` (+
  motor move = the bed lower at that screw), so at most `m`. For an undo
  of totals `t`: at most `max(0, max_i t_i)`.
- **Height:** `Z_park = max(travel height, b(G) + rise + LIFT_MARGIN)`,
  `b(G)` the last pass's plane at `G` (exact for a plane; the 1 mm is for
  the fit's noise and a bed that is not flat). Fixture with the real
  limits: `b(G)` at most 0.14, rise at most 2: `Z_park` at most 3.14, about
  `scan-height`.
- The travel to `G` is the procedure's travel (guarded with the eddy probe;
  a guard stop there is handled as a stop between points); the Z motors
  still move together in one move (`apply_corrections`' comment).
- Load: the nozzle over `G` within the X/Y limits, else coarse steps are
  off for that config and the refusal that needs them says why. Every repo
  Z tilt config has `G` on the bed.

The normal rounds after the hand-over keep today's parking and `H` rule.

## 5. Fault, abort, host loss, restart

| event | when | result |
|---|---|---|
| a measurement fails after a coarse step (out of range, guard stop, no trigger) | | today's "the tilt grew": undo the run with section 4's parking, pivot hint, Z homed |
| prediction check fails | after a step | undo, pivot message, Z homed; the undo failing: today's "FAILED" text, Z unhomed |
| any other measurement failure (sensor error, spread) | after a step | undo, no pivot hint (today) |
| eddy error, stale stream, keepalive lost on a travel | any | machine fault (every guarded move); the message lists the corrections that stay applied, Z unhomed |
| fault or abort **during** a correction or undo move | | `zt_skew = None` (today): every later run refused until the motors are released; Z unhomed; the message lists what was applied and that the last move stopped part way |
| `Machine::abort` between stages | | fault path, `"z-tilt: aborted"`, corrections listed (`zt_abort_point`) |
| host process dies mid-step | | the move is queued whole: it runs to its end or the device host-loss timer stops it; on reconnect `enable` finds the Z motors enabled, racking unknown, Z tilt refused until they are released (existing) |
| re-homing at the hand-over fails | | as today's final re-homing: levelled so far, corrections listed, Z unhomed |
| restart | | nothing persisted; coarse state is per run |

## 6. Config and output

- No new number: everything derives from `max-correction`,
  `max-total-correction`, `max-skew`, the pivots, the points and the travel
  height.
- Switch `z-tilt { coarse #false }` (decision 3, DECIDED): a need over `max-correction`
  is then today's refusal (its text and order unchanged), plus the screw
  turns (confirmed by the user 2026-12-07 after the delta review).
  Default on.
- Load: a config where a bed within the caps can lie beyond what a pass
  reads (eddy: `D_cap > min(S - g, h_hi - S)` at a coil point; switch:
  `D_cap > m + 0.5`, below the descent floor) is described in the config
  check's output, not refused. No repo config is.
- Console (`kiseki-gcode` prints `ZTiltEvent`): `CoarseCorrected { step,
  corrections, alpha }` and the prediction residual per pass.

## 7. Costs

| | figure |
|---|---|
| flash, device RAM, wire | 0 |
| time per coarse step (estimate; slice 1 measures it in virtual time) | the travel to `G` and back (about 1.5 s at the fixture's 200 mm/s), the correction, one pass as today; plus one hand-over re-homing per run that stepped |
| host CPU | negligible |
| host code | slice 1 about 300 lines plus about as much in tests |

## 8. Tests (virtual time, `crates/kiseki-machine/tests/integration/ztilt_coarse.rs`)

Both kinds: the eddy fixture `configs/sim/trident-eddy.kdl` and the switch
Trident `configs/printers/trident-manta-ebb36.kdl` under `--sim`, each also
with the real Trident's limits (`m` 2, `T` 4, `max-skew` 4; for the eddy
fixture a 5 mm calibration, `S` 3). Beds set with `SimPrinter::set_bed_tilt`
after `G28`. Every test asserts `min_nozzle_gap()` (eddy) or the switch's
lowest nozzle Z against the bed, the machine state, Z homed or not, the
message.

| test | bed | asserts |
|---|---|---|
| `need_over_max_correction_converges` (eddy, switch) | 1.5x `m` at a screw, within the caps | two coarse steps, residuals < 0.01 mm, hand-over re-homing correction < 0.01 mm, then normal rounds to `tolerance`; today a refusal |
| `near_side_band` (eddy, real limits) | a coil point 1.6 mm higher (beyond `D` 1.39, within `D_cap` 1.70) | read in range, coarse step, converges; no guard stop |
| `far_side_band` | 1.6 mm lower | as above |
| `both_sides` | front-left up, front-right down, within the caps | as above |
| `beyond_caps_refused_before_moving` | the existing 1.5 % racking (`a_racking_beyond_the_config_stops_cleanly...`, a guard stop), and a readable plane needing 1.2x `max-skew` | refusal, screw turns where every point was read, no Z motor step, Z homed, Ready |
| `swapped_pivots_in_a_coarse_step` | 1.5x `m`, two pivots swapped | first step, prediction check fails, undone exactly (whole microsteps), Z homed, pivot message; the nozzle never below `Z_park - b(G) - m` during the wrong step |
| `pivots_25mm_off_converge` | pivots shifted 25 mm | check passes, converges |
| `guard_false_stop_after_a_step` | a narrow raised feature (`BedSurface` bump) on a travel, tall enough to trip the guard | before a step: refusal, nothing corrected; after a step: undo, pivot hint, Z homed |
| `fault_mid_coarse_move`, `abort_mid_coarse_move` | device fault, `Machine::abort` | `zt_skew` unknown, the next run refused until release, corrections listed, Z unhomed |
| `step_cap_reached` | a bed that is not a plane (a twist larger than `tolerance`) | refusal after `ceil(T/m)+1` steps, corrections listed |
| `coarse_off` | `coarse #false` | today's refusal (text and order unchanged) plus the screw turns |
| config (`kiseki-config`) | | `D_cap` against a brute force over the gradient (three and four pivots, with and without `max-skew`); `G` off the bed: coarse off with the reason; every repo config loads unchanged |

## 9. Beds beyond the reading range within the caps (future option; not chosen, decision 1)

Only for configs section 2's load note flags; none in the repo. Two ways,
for decision 1:

**(b) A survey pass** (recommended of the two). `D_cap` as above;
traverse at `Z_survey = S + D_cap` (over a plane the bed along a straight
travel lies between its ends, so the coil stays `S` above every bed within
the caps and the guard does not trip); at each point a guarded descent
(`GuardedTravel::Descent`) toward `max(position-min, S - D_cap(p))` whose
trip height is **`S`** (the bed within `S` under the coil; `S >= g` meets
the descent's slope need), then a stationary reading there: a height at the
configured point, as precise as a normal reading. A trip at the arm or no
trip by the floor: the bed is beyond the caps, refusal. Real limits:
`Z_survey` 4.70, floor 1.30. About +2 s per pass over a normal pass on the
fixture (estimate). It replaces the pass only where the normal pass failed
to read a point and kept X/Y homed (on the Trident a stop at 200 mm/s
unhomes X/Y: then a refusal naming `Z_TILT_ADJUST COARSE=1`, which surveys
first).

**(c) The bean's bound fit.** Fit `h = a + b x + c y` by least squares over
every height (homing point, readings, trigger heights, stop readings) with
every bound as a linear inequality, ties broken toward the least tilt
`|(b, c)|` (a two-variable constrained least squares: try the 0, 1 and 2
active-constraint sets); an active bound sits at the window's edge, so the
step does not overshoot there ("correct by the bound"), and each step
brings a bound point at least the window's half-width toward level; at
least three non-collinear locations, homing point included, else refuse;
each step capped and followed by a pass. Weaker than (b): a stop ends the
pass (the later points unvisited), stop heights are not at the points and
extrapolation amplifies their error, `Far` gives no bound at all, and a
stop at speed unhomes X/Y.

**Switch:** the analogue is a deeper descent floor, `trigger - D_cap - 0.5`
instead of `- m - 0.5`: a dead probe would press the bed into the nozzle by
up to `D_cap + 0.5` (about 2.2 mm on the real Trident with `max-skew`
binding). Today's floor `m + 0.5` already reads every bed down to 2.5 mm
there, more than its `D_cap` of about 1.7 (the switch's probe offset moves
the points a little), so nothing is gained on that printer.

## 10. Switch probe (the bean's point 5)

Slice 1's coarse steps work unchanged for the switch: it measures heights
(the trigger Z) down to `m + 0.5` below the homing point, more than the
caps allow at any point on the Trident (`D_cap` 1.70 against 2.5), and has
no near-side limit (a descent from `lift` triggers wherever the bed is,
below `lift`). The parking of section 4 also gives the switch path a
bound on the coarse correction move it does not have today (ksk-yieg).
And the only Z tilt printer we target, the Trident, uses a switch: the
switch path is the one hardware can test. DECIDED: both kinds in slice 1
(decision 7). The deeper switch descent of section 9: not built.

## 11. Hardware tests (beans the implementer creates under ksk-jnvq, next free numbers)

1. **Coarse levelling on the Trident (switch):** motors released, one
   screw turned by hand so the plane needs about 1.5x `max-correction`,
   `G28`, `Z_TILT_ADJUST`: coarse steps, residuals of the prediction check
   (expect under 0.05 mm with measured pivots), converges, the bed level by
   a paper test at the three points.
2. **Pivots deliberately wrong (Trident):** two pivots swapped in the
   config, the same bed: one step, the check fails, the undo restores the
   start (probe the three points before and after: within 0.02 mm).
3. **Eddy:** needs a printer with several Z motors and an eddy coil; none
   exists (as hwtests 290, 291).

## 12. Staged build plan

| slice | what | crates | size |
|---|---|---|---|
| **1** (ksk-dscn child, todo) | `D_cap` (`ZTiltConfig::cap_depth`) and the load note; coarse steps in `z_tilt_rounds` (up-front caps with screw turns, scaled step, parking over `G` for steps and their undo, prediction check, step cap, hand-over re-homing), both probe kinds; `coarse #false`; `CoarseCorrected` and its console line; tests of section 8; docs (host-architecture "Z tilt", config.md "Z tilt", user guide chapters 3 and 6, dev 12-status); hwtest beans | kiseki-config, kiseki-machine, kiseki-gcode | about 300 lines + tests |
| 2 (draft, only with decision 1 (b)) | the eddy survey pass of section 9 | kiseki-config, kiseki-machine | about 250 lines + tests |

## Decisions (user, 2026-12-07: every one as recommended)

1. **Scope.** (a) coarse steps from today's pass for a need over
   `max-correction` within the caps; a bed the pass cannot read stays a
   refusal (none within the caps on any repo config); (b) also the eddy
   survey of section 9 (slice 2), so a config whose caps reach past the
   reading range levels those beds too; (c) the bean's bound fit instead
   of (b). **DECIDED (a)** (user, 2026-12-07; recommended: with `max-skew` the caps stay inside the
   reading range on our configs, so (b) and (c) add code no config uses.)
2. **Step size and count.** (a) steps of at most `max-correction` in the
   plane's direction, at most `ceil(T/m) + 1`, the whole need checked
   against `max-total-correction` and `max-skew` before the first; a need
   over `max-correction`, today a refusal (also read as a hint of a
   geometry error), becomes steps, each verified by decision 5's check;
   (b) a separate `max-coarse-correction`. **DECIDED (a)** (user, 2026-12-07; recommended: the caps the
   user already set mean the same thing, and decision 5 replaces the hint.)
3. **On by default.** (a) on, `z-tilt { coarse #false }` to turn it off;
   (b) always on; (c) opt-in. **DECIDED (a)** (user, 2026-12-07; recommended: it acts only within the
   existing caps; the off switch is one line.)
4. **Parking during a coarse correction or its undo.** (a) nozzle over the
   pivots' centre at `max(travel height, b(G) + rise + 1)`; (b) in place
   over the last point, lifted by a bound that holds outside the pivots'
   hull. **DECIDED (a)** (user, 2026-12-07; recommended: its bound holds even with pivots declared a few
   cm off, and gives the switch path a bound it lacks.)
5. **Mis-declared pivots.** (a) prediction check after each coarse step
   (residual over 25 % of the step plus 2 `sample-tolerance` at any point:
   undo, pivot message); (b) today's spread-divergence rule only.
   **DECIDED (a)** (user, 2026-12-07; recommended: a coarse step is large; the check catches a swapped
   pair after one step, before the tilt doubles.)
6. **After the coarse steps.** (a) re-home Z (shifted reference), then
   today's procedure from a fresh round 0; (b) go on with the rounds
   without re-homing. **DECIDED (a)** (user, 2026-12-07; recommended: the window and `H` rules were
   derived for a run that starts homed on a bed within `max-correction`.)
7. **Probe kinds.** (a) both, in slice 1; (b) eddy only. **DECIDED (a)** (user,
   2026-12-07; recommended: the same code, the switch reads every bed the
   caps allow, and the Trident (switch) is the only printer that can test
   it.)

The options not chosen above stay recorded; (b) and (c) of decision 1
are written up in section 9 as future options (bean ksk-zfc3, deferred).

## As built: slice 1 (ksk-kejx)

Built as sections 2 to 8 describe, in `crates/kiseki-machine/src/ztilt.rs`
(`z_tilt_rounds`, `zt_caps`, `zt_park`, `zt_undo_run`, `zt_rehome`),
`crates/kiseki-config/src/ztilt.rs` (`cap_depth`, `coarse`, the load
note) and `crates/kiseki-gcode` (the console lines). What the
implementation settled or changed:

- **Phases.** The run keeps `total` (every correction: the caps) and
  `phase` (since Z was last homed: undo and re-homing). Before the
  hand-over an undo restores the start (parked over `G`, as section 4);
  after it an undo restores the hand-over's state only, in place as
  before coarse steps existed, and the message lists the coarse steps'
  corrections that stay applied; Z stays homed either way (the reference
  of the last homing is valid again). Coarse steps are taken only while
  no normal round has run and before the hand-over; a need over
  `max-correction` after that is the old refusal.
- **Parking** goes up first (never down) to `max(travel height, b(G) +
  rise + 1)`, then across at that height (guarded with the eddy probe):
  after a guard stop Z was lifted, and the undo parks from there without
  descending first. `b(G)` is the last pass's plane at `G` plus the rise
  of a step applied since.
- **Eddy travels after a step at 50 mm/s** (`KEEP_HOMED_SPEED`), until
  the hand-over (not in the proposal). With the eddy fixture at the real
  limits and two pivots swapped, the first step tilts the bed so far that
  the next pass's first travel meets the guard; at 200 mm/s that stop
  unhomes X and Y and the undo could not park, leaving the step applied
  and Z unhomed. At 50 mm/s X and Y stay homed and the undo restores the
  start. Cost: about 12 s per coarse step on the fixture (a step with its
  pass about 16 s of virtual time; the switch Trident about 18 s).
- **The caps' refusal** names the turn by hand at every screw (`c_i > 0`:
  "lower the bed there by about c_i mm", else raise) when nothing of the
  run has moved. A cap reached after a coarse step (the bed did not
  follow the steps exactly: each check passes up to a quarter of the step
  plus twice `sample-tolerance`, and the caps are checked again on every
  pass) undoes the steps with the toolhead parked, Z homed (fix round 1,
  review finding 1), so section 3.1's "never stopped part way by a cap"
  holds. Its message says what the steps would have done ("the steps
  would take `z-rear` to .. mm in total" or "the Z motors .. mm apart,
  more than max-skew"), not the advice of a refusal before moving (no
  M84: the undo leaves the racking where the run found it; fix round 2,
  D1). With coarse steps off (`coarse #false`, the pivots' centre out of
  reach) and after the hand-over the checks and messages are those of a
  run without coarse steps, in their old order (per stepper
  `max-correction` then the total, then `max-skew`; "level it by hand
  first"), the out-of-reach reason added where that is why; with coarse
  steps off and nothing of the run moved, the `max-correction` refusal
  also names the turn by hand at each screw (sections 6 and 8, user
  2026-12-07).
- **Changed texts with coarse steps on** (the default): before anything
  moved, a need beyond `max-skew` or `max-total-correction` is refused as
  "refused before moving ... turn the screws by hand", also when it is
  within `max-correction` (fresh motors where `max-skew` is below twice
  `max-correction`), in place of the old accumulated-racking text; the
  motion is the same. The failed-undo texts of every run (coarse steps or
  not) list the corrections: "(at most the corrections listed: <list>)"
  and "the undo did not move: the corrections (<list>) stay applied",
  where the old ones said "the corrections listed" without the list.
- **The undo's park** is retried once after a guard stop on the way (Z
  was lifted, X and Y stay homed at the speed after a step).
- **The prediction check** compares, at every point, the measured change
  against `-home_shift(pivots, moved, probe point)`; the limit is `0.25
  max|moved| + 2 sample-tolerance`. Measured on the simulator: residuals
  under 0.01 mm with true pivots (0.0004 on the switch Trident), about
  0.16 mm with the rear pivot 25 mm off on a 2 mm step (passes, limit
  0.52 to 0.54), 1.0 to 2.0 mm with left and right swapped (fails).
- **Three pivots** cannot need 1.5 `max-correction` at a screw within the
  caps when `max-skew` is twice `max-correction` (the corrections sum to
  zero, so the largest need is at most two thirds of `max-skew`), so the
  tests use about 1.3 `max-correction` (one step), and `max-correction
  0.5` on the eddy fixture for two steps.
- **The step cap** is a backstop: while the steps point the same way
  the worst screw's total grows by `max-correction` per step, so
  `max-total-correction` (checked with the whole need on every pass) ends
  the coarse phase first, with the undo above; only steps that change
  direction reach `ceil(T/m)+1`. Reaching it undoes the steps with the
  toolhead parked, Z homed (user decision 2026-12-07). Test
  `the_step_cap_undoes_steps_that_change_direction` (the switch Trident,
  `m` 0.5, `T` 1.5, cap 4, the bed moved after each step so the rear
  screw needs 0.6 mm the other way; `sample-tolerance 0.3` so each check
  passes at 0.41 mm). The narrow raised feature on a travel
  (`guard_false_stop_after_a_step`) is replaced by a bed knocked out of
  the reading window after a step (the same failure path).
- **Events:** `ZTiltEvent::Probed` gained `coarse_step` (the pass after
  step `n`), new `CoarseCorrected { step, alpha, corrections }`,
  `CoarseChecked { step, residual, limit }`, `CoarseHandover { steps,
  rehome_correction }`; `ZTiltReport::coarse_steps`. Console: "coarse
  step N (P % of the need, more than max-correction)", "probe pass after
  coarse step N", "coarse step N check: ... within R mm (limit L mm)" or
  "coarse step N check FAILED: the bed moved unlike the pivots'
  prediction, off by R mm (limit L mm)",
  "within max-correction after N coarse step(s); Z homed again ...",
  "done after N coarse step(s) and M round(s)".
- **Config:** `z-tilt { coarse #false }` (default on); coarse steps off
  with the reason when the nozzle cannot reach `G`; the config's
  description has a "coarse steps" line and, where a bed within the caps
  can lie beyond one pass's reach, a note (none of the repo configs).
  `D_cap` matches the brute force within 5e-4 relative, and the table of
  section 2 (0.85 and 1.70) is a test.
- **Tests:** `crates/kiseki-machine/tests/integration/ztilt_coarse.rs` (both probe
  kinds, plain and real limits: convergence with the nozzle at least
  0.95 mm clear during every step, the near and far bands at 1.6 mm, both
  sides, the caps refused before moving, swapped pivots caught by the
  check or by the guard and undone, pivots 25 mm off converging, a pass
  failing after a step undone, an undo after the hand-over, abort and
  device halt mid coarse move, `coarse #false` with the old messages and
  order, a cap reached after drifting steps undone, a fault in the
  hand-over re-homing reported once, the nozzle's clearance through the
  undo),
  `crates/kiseki-config/tests/ztilt_coarse.rs`,
  `crates/kiseki-gcode/tests/integration/mesh.rs`
  `trident_z_tilt_coarse_step_on_the_console`; the two older
  "beyond max-correction" tests now run with `coarse #false`.
