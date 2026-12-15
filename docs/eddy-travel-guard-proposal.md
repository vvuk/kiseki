# Eddy travel guard: watch the coil during X/Y travel (proposal)

Status: **PROPOSED** (2026-12-06, bean ksk-qu3e). Slices 1, 2 and 3 are
built on the simulator on the recommendations below and the user's
direction for the setting (beans ksk-3mdo, ksk-hmok and ksk-ipvt, "As
built: slice 1", "As built: slice 2", "As built: slice 3"); nothing has
run on hardware (hwtests 292 to 295, 299, 300).
Every choice below is PROPOSED; points the user decides are listed at the
end and marked OPEN where they appear. Older text this changes:
`docs/bed-probing-proposal.md` (travel protected by the clearance rule
alone) and `docs/triggered-stops.md` ("Decelerating stop" left out, stops
assumed at homing speeds); both now point here.

## What it is and is not

**Is:** every X/Y travel of a bed measurement with the eddy probe as the Z
endstop (`measure_bed`: `probe-at`, Z tilt, bed mesh) runs as a triggered
move. The trigger is the existing device-side eddy threshold
(`TriggerCondition::EddyProbe`) at a **guard height**: the bed under the
coil came closer to the nozzle's level than that. The travel stops, the
machine stays Ready, and the procedure is refused with where it happened and
how close the bed was. Slice 2 extends it to the other low travels (the Z
descent to `scan-height`, Z tilt's travel back to the homing point, eddy
Z homing's move to `xy-position`).

**Is not:**

- Not a collision detector for the nozzle. It sees the bed **under the
  coil**, `offset` away from the nozzle. A clip, a part left on the bed or
  anything non-metal under the nozzle's path is not seen; a tilted bed is
  closer at the nozzle than at the coil by `slope x |offset|` (below).
- Not a firmware, wire or evaluator change: none is needed (question 1).
  `SCHEMA_HASH` and every image are unchanged.
- Not a decelerating stop: the stop is the existing immediate stop.
- Not coarse pre-levelling (ksk-dscn): the guard records what it needs.
  (Its design, `docs/ztilt-coarse-level-proposal.md`, does not fit from
  the record: on every repo config a bed that stops the guard is beyond
  what Z tilt may correct.)
- Not the switch probe (question "Switch probe" below: not recommended now).

## Answers to the design questions (verified in code)

### 1. A triggered stop over X/Y with the coil on a second device: works, no firmware or wire change

- `kiseki_host::trigger::run` takes any member motors on any devices and a
  trigger on any device (`MotorMove { device, motor, segments }`,
  `crates/kiseki-host/src/trigger.rs:170-178`); a group whose motors are
  not on the sensor's device goes through the hub with the keepalive
  (`trigger.rs:396-408`). Nothing in it knows which axis the motors drive.
- fw-core arms `EddyProbe` with no condition on the device's motors
  (`crates/kiseki-fw-core/src/motion.rs:910-946`) and checks it every motion
  tick (`motion.rs:1309-1349`); the Trident eddy fixture already arms it on
  the EBB36 with no local members while the Manta's Z motors are the group
  (`configs/sim/trident-eddy.kdl`, `docs/eddy-probe.md` "Probe on another
  device"; the Ender's Eddy USB the same, `docs/rp2040.md:157-164`).
  X/Y motors on the Manta in place of Z motors is the same case.
- What is missing is host-only: `Inner::plan_triggered` plans one axis
  (`crates/kiseki-machine/src/homing.rs:720-758`). The guard needs a
  vector move: per moving motor its exact-target segments, built as
  `Inner::prepare` builds them (`machine.rs:5046-5091`: delta from
  `target_for`, end-on-target check), then queued whole. Motors whose
  microstep does not change (CoreXY B on a pure X+Y diagonal, cartesian Y
  on a pure X travel) stay out of the group, as `execute` leaves them
  idle (`machine.rs:4991-4998`); `trigger::run` refuses an empty stream
  (`trigger.rs:433`).
- Queue: one trapezoid is 3 segments plus cruise chunks of at most 2^24
  motion ticks (`planner.rs:159-190`, `kiseki-motion-eval` `MAX_DURATION`),
  so 3 for any probing travel; STM32 `QUEUE_DEPTH` 64
  (`fw/kiseki-fw-stm32/src/motion.rs:92`). The RP2040's depth 2 does not
  matter: the Eddy USB holds no member motors.
- Group slots: one arming per device (`MAX_GROUPS` 2), `HOMING_GROUP`, as
  every homing and probe descent; procedures are serialised.

No alternative is needed. (A host-side watch of the sample stream with a
`group/stop` would add the stream's batch latency on top of the relay and
gain nothing.)

### 2. Stopping distance against the threshold

Latency from the bed crossing the guard height to the motors stopping
(count 1; each extra `trigger-samples` adds one conversion, 4 ms):

| path | figure | source |
|---|---|---|
| local (coil on the motor device: Ender test fixture) | about 8 ms | `docs/eddy-probe.md` "Latency budget" (559) |
| relayed, 400 kHz bus (Ender + Eddy USB) | 5-7 ms typical, 11 ms worst (estimate) | `docs/rp2040.md:214-215` |
| relayed over CAN (Trident EBB36 -> host -> Manta) | not measured; taken as the same 11 ms | hwtests 32-34 cover the relay |
| simulator, relayed | 2.5-4.2 ms | `docs/triggered-stops.md:552`, `docs/rp2040.md:234` |
| slow I2C bus (each read near the 4 ms timeout) | about 25 ms | `docs/eddy-probe.md:509-515` |
| relay or probe device lost | 50 ms keepalive, then fault | `trigger::Keepalive` |

X/Y travel after the crossing is `v x latency`. The bed's height under the
coil changes during it by `slope x v x latency`. Worst slope taken: a bed
screw turned by hand with the motors off.

| printer | travel speed | slope (assumed) | travel after crossing: 11 / 25 / 50 ms | height lost: 11 / 50 ms |
|---|---|---|---|---|
| Trident (sim eddy fixture) | 200 mm/s (`probing speed`) | 1.05 %: one 4 mm turn of a lead screw (`rotation-distance 4`) over about 380 mm between pivots | 2.2 / 5 / 10 mm | 0.023 / 0.105 mm |
| Ender 3 + Eddy USB | 50 mm/s | 1.3 %: 3 mm over the 235 mm bed | 0.55 / 1.25 / 2.5 mm | 0.007 / 0.032 mm |

**The speed is not bounded by the threshold.** Against a guard height of
0.75 to 1 mm the latency term is a few hundredths of a millimetre even at
the keepalive bound. Two other terms decide:

1. **The coil offset** (independent of speed): at the moment the coil
   reads the guard height `g`, the bed under the nozzle can be closer by
   `slope x |offset|`. Nozzle clearance at the stop is at least
   `g - slope x |offset| - slope x v x latency`. Trident fixture
   (`offset 0 20`, g 1.0): 1.0 - 0.21 - 0.02 = **0.77 mm**. Ender
   (`offset -40 -10`, |r| 41.2 mm, g 0.75 by the default rule below):
   0.75 - 0.53 - 0.01 = **0.21 mm**. The guard keeps the nozzle off the
   bed for slopes up to `(g - 0.1) / |offset|`: 4.5 % on the Trident
   fixture, **1.6 %** (3.7 mm across the bed) on the Ender. A bigger
   `scan-height` raises the Ender's default `g` and that limit. This
   bound holds for every travel, whatever its direction: the slope can
   run from the coil toward the nozzle whichever way the toolhead moves
   (see "The slope rule and coverage" below, which replaced slice 1's
   per-direction reading of it).
2. **The immediate stop itself.** The motors stop with no deceleration
   (DECIDED 2026-11-26, `docs/triggered-stops.md` "Decided"). Homing does
   this at 2 to 40 mm/s and takes its reference from a slow approach, so
   nothing so far shows that X/Y keep their microstep position through an
   abrupt stop at 200 mm/s. First-principles estimate (unmeasured; motor
   holding torques not from a datasheet): a hybrid stepper held at its last
   microstep stays in step while the moving parts' kinetic energy is below
   the energy needed to push the rotor over the next stable point, about
   `2 x T_hold / 50` per motor (50 pole pairs). With `T_hold` about 0.2
   N m at the Trident's 0.85 A run current that is about 8 mJ per motor;
   a 1.2 kg gantry at 200 mm/s carries 24 mJ plus about 4 mJ per rotor,
   **more than the two motors hold**; at 50 mm/s it is about 2 mJ, a
   factor of 8 below. Energy goes with `v^2`. Belt stretch changes the
   detail, not the order of magnitude.

So guarded travel keeps the configured `probing speed` (no extra cost when
nothing stops), and a stop above a **keep-homed speed** unhomes X and Y
(decision 1, OPEN): PROPOSED 50 mm/s, a constant until the hwtest measures
it. The Ender (50 mm/s) keeps X/Y homed after a stop; the Trident at
200 mm/s must re-home X/Y after one. A guard stop is rare (the bed is
badly out and must be levelled by hand anyway), so throughput wins over
avoiding a re-home.

### The slope rule and coverage (re-derived in the review of slice 2)

**The rule.** Let the bed's height be `h(p)` at bed X/Y `p` (+ = higher,
closer to the nozzle) with slope at most `s` everywhere: `|h(p) - h(q)| <=
s |p - q|` (a plane of slope `s`, or any bed no steeper than that). The
coil sits at nozzle + `offset`. With the toolhead at Z and the nozzle at
`p`, the gap under the nozzle is `N = Z - h(p)` and under the coil `C = Z
- h(p + offset)`, so

    N = C + h(p + offset) - h(p) >= C - s |offset|

with equality for a plane rising from the coil toward the nozzle (its
gradient along `-offset`). **The travel's direction does not enter**: the
toolhead's motion changes where `p` is, not how the bed under the nozzle
relates to the bed under the coil. The guard keeps `C > g` until its
trigger, so up to the trigger `N > g - s |offset|`. After the trigger the
motors run on for the stop path, the latency `t` (11 ms, the relayed
hardware estimate) times the speed: a horizontal path `v_h t`, over which
the bed under the nozzle can rise by `s v_h t`, and a vertical one `v_z
t`, lost directly. At the stop

    N >= g - s (|offset| + v_h t) - v_z t

so a move is protected with clearance `c` (0.1 mm) when

    g >= s (|offset| + v_h t) + v_z t + c

(`GuardNeed`: lead `|offset| + v_h t`, drop `v_z t`). Per move:

| move | `v_h` | `v_z` | worst slope direction |
|---|---|---|---|
| X/Y travel of a bed measurement | probing `speed` | 0 | rising from the coil toward the nozzle (`-offset`), turned toward the travel by the stop path's share |
| eddy Z homing's move to `xy-position` (also Z tilt's travel back) | kinematics `max-velocity` | 0 | as the X/Y travel |
| Z descent to `scan-height` | 0 | Z travel speed (the Z homing `speed`, else Z's `max-velocity`) | rising from the coil toward the nozzle |

Two consequences:

- **Nothing of slice 1's per-direction idea remains.** Slice 1 (and
  slice 2 as first built) took the lead as the nozzle's lead along the
  travel, `max(0, -offset . u)`. That is the case of a slope running along
  the travel only; a slope across the travel, toward the nozzle's side,
  puts the nozzle `s |offset|` closer to the bed than the coil whichever
  way it moves (review finding 1 of slice 2: on the Ender, a 2.2 % bed
  toward +X+Y and a straight +Y travel, guard height 0.75, the nozzle
  0.158 mm into the bed). The exact worst case over slope directions,
  `s |offset - v_h t u|`, does depend on the direction `u`, but it is
  below `s (|offset| + v_h t)` by at most `2 s v_h t` (0.03 mm on the
  Ender at 50 mm/s, 0.11 mm on the Trident fixture at 200 mm/s): not kept,
  one figure per kind of move.
- **No uncovered band.** If the guard never fires, `C > g` all the way
  and the nozzle stays above `g - s |offset| >= c`; if it fires, the stop
  leaves at least `c`. Whether the guard fires inside the travel range
  (slice 1's "firing slope", the empty band on the Ender's +X side) no
  longer matters for safety: the guard either stops before contact or
  contact cannot happen. (Slice 1's analysis, on its guard height of
  0.75 mm: the Ender's +X side had no protection, the nozzle met a bed
  tied to Z 0 at the homing point from 2.13 %, before the guard could
  fire.)

**Coverage with the slice 2 defaults** (`guard-slope` 2.5 %, the distance
`min(1, (S - D)/2)` with `D` 1, the larger per move; 11 ms; `c` 0.1):
`covered = (g - c - v_z t) / (|offset| + v_h t)`, for a slope in any
direction. The last column is the most slope the configured `scan-height`
covers (with `g` at the limit `S - D - 0.25`), what the load error names.

| printer | move | speed | g mm | covered | at the limit |
|---|---|---|---|---|---|
| Ender + Eddy USB (`offset -40 -10`, 41.23 mm; S 2.5) | X/Y travel | 50 mm/s | 1.145 (slope) | 2.50 % | 2.75 % |
| | homing move | 50 mm/s (`max-velocity`) | 1.145 (slope) | 2.50 % | 2.75 % |
| | Z descent | 5 mm/s | 1.186 (slope) | 2.50 % | **2.65 %** |
| Trident eddy fixture (`offset 0 20`; S 3) | X/Y travel | 200 mm/s | 1.0 (distance) | 4.05 % | 7.43 % |
| | homing move | 300 mm/s (`max-velocity`) | 1.0 (distance) | **3.86 %** | 7.08 % |
| | Z descent | 5 mm/s | 1.0 (distance) | 4.22 % | 7.97 % |
| Ender test fixture (`offset 0 0`; S 2.5) | X/Y travel | 100 mm/s | 0.75 (distance) | 59 % | |
| | homing move | 200 mm/s | 0.75 (distance) | 29 % | |
| | Z descent | 5 mm/s | 0.75 (distance) | any | |

So the Ender is covered up to 2.5 % on every move and in every direction
(its load limit 2.65 % comes from the descent), the Trident fixture up to
3.86 % (its homing move at 300 mm/s), the fixture with the coil at the
nozzle against any realistic slope. On the Ender the guard height of
every X/Y move went from 0.75 mm (slice 1; and slice 2 as first built,
except toward +X: 1.114) to 1.145 mm.

**The false-stop margin** is the other side of the guard height: the
closest a measurement accepts the bed under the coil is `scan-height -
D`, so a bed accepted at the window's edge trips the guard only where it
rises a further `scan-height - D - g` (at least 0.25 mm, `GUARD_MARGIN`)
between two points. On the Ender (`scan-height 2.5`, `D` 1) that is
1.5 - 1.145 = **0.355 mm** on the X/Y travels and 1.5 - 1.186 = 0.314 mm
on the descent (hwtest 294 checks the Ender's bed features against it);
on the Trident fixture (`D` 0.69 for Z tilt) 3 - 0.69 - 1.0 = 1.31 mm.
Such a stop names a bed about `scan-height - g` above the homing point
(more than `D`) at a coil X/Y between points; `docs/config.md` "False
stops" and user guide chapter 6 say what to change.

**In the simulator** (`tests/eddy_guard.rs`; the simulator's relayed stop
latency is 3.7 ms, so its stop path is shorter than the rule assumes):

- A bed sloped at 2.5 % toward the nozzle's side, travelled along it, at
  45° and at 70° to it, and the homing move at 70°
  (`oblique_slope_*`, both kinematics, each offset as configured and
  mirrored): every move stopped, the lowest nozzle gap Ender 0.106 to
  0.112 mm, Trident fixture 0.467 to 0.493 mm (each within 0.03 mm of
  `g - s |offset| - s cos(phi) x stop path`). Just over what is covered,
  at 70°: Ender 3 % -0.094 mm, Trident fixture 5.5 % -0.115 to -0.121 mm
  (into the bed: the documented limit). Before the fix the Ender at 2.5 %
  and 45° went 0.19 mm into the bed (guard height 0.84 mm).
- Ender, a bed tied to Z 0 at the homing point, rising toward +X, probed
  at X230 to X235 (`ender_nozzle_leading_side_is_protected_at_the_default_slope`):
  1.5 % does not fire and the nozzle stays 0.74 mm above; 2.2 % stops at
  0.261 mm, 2.5 % 0.140 mm, 2.6 % 0.098 mm. (Slice 1: 2.2 % went 0.085 mm
  into the bed with no stop, 2.6 % stopped after 0.29 mm in.) A bed
  knocked after homing, slope along X
  (`ender_nozzle_leading_covered_slope_is_g_over_the_lead`): 2.5 % 0.141
  mm, 3 % -0.061 mm.
- The homing move at the Ender's `max-velocity` raised to 100 mm/s:
  guard height 1.158 mm (the travel's 1.145), 2.5 % at 70° 0.124 mm.

The remedy was the user's direction of 2026-12-06 under "Config surface"
below (the guard distance settable by slope or distance), built in slice
2 as option B of the slice 1 fix round, and made direction-free in the
review of slice 2.

### 3. Position after a triggered X/Y stop

- Members on one device stop on the same motion tick, all in one loop
  (`docs/triggered-stops.md` "Device"; fw-core `stop_group`). CoreXY A and
  B are both on the Manta, so both stop at the same sample of one profile
  and the toolhead stays on the commanded line. (A CoreXY with A and B on
  two devices would leave the line by the difference in stop paths; still
  known exactly, below. Not a printer we target.)
- `trigger::run` reads every member's final position and checks it
  bit-exactly against the mirror (`docs/triggered-stops.md` step 9). The
  guard sets `motors[i].raw = final_position`, as `probe_descent` does
  (`probe.rs:509-511`). `toolhead()` is forward kinematics from those raw
  positions (`machine.rs:3795-3798`), so for CoreXY and cartesian alike the
  toolhead is exact and X/Y stay homed with the right position, **provided
  no step was lost** (question 2, item 2; hence the keep-homed speed).
  Homing's "reference by a shift along the axis" is a homing-time
  operation: nothing re-references after a guard stop.
- Queue, lookahead, shaper: every caller runs with the print-time queue
  flushed (`wait_idle` in the G-code layer before `Z_TILT_ADJUST`,
  `BED_MESH_CALIBRATE`, `crates/kiseki-gcode/src/lib.rs:2051,2071`;
  `Machine::probe_point` refuses while moving, then `forget_tail()` and
  `last_dir = None`, `machine.rs:3012-3019`), and probing travel bypasses
  the queue (`move_toolhead` -> `execute`, unshaped, decisions.md:82). With
  the queue idle `queued_pose` is the motors' pose (`machine.rs:3814-3816`),
  so the next G-code move starts from where the guard stopped, exactly as
  after any `probe-at` today (which also ends at a point the G-code never
  commanded). Nothing to resynchronise.
- The X/Y at the **trigger tick** (the crossing) comes from the mirror
  (`MotorResult::at_trigger`) and is exact whatever happens after it,
  including a later step loss. That is the point ksk-dscn uses.

### 4. Reading validity while moving

What the device does, unchanged (`motion.rs:1636-1665`):

| reading during the guarded travel | device | guard result |
|---|---|---|
| numeric, past the threshold for `trigger-samples` consecutive samples | trigger: stop | **guard stop** (refusal) |
| numeric, not past | nothing | travel goes on |
| `Far` (amplitude-high tolerated: off the metal, a hole, past the sheet edge) | counted as not past | ignored: no bed near is the safe direction |
| error data, `STATUS` error, bus error | stop, `EddyProbeError` `StopMotion` fault latched | **machine fault** (as in homing) |
| no fresh sample within `stale_ticks` (26 ms) | stop, `EddyProbeStale` fault latched | **machine fault** |
| already past at arm, or past after the arm before any motor ran a sample (K-798) | arm refused, or trigger and stop before the stream starts: `AlreadyTriggered`, nothing moves | refusal "the bed is already within g at the start" |
| no fresh sample at arm, or the latest sample at arm an error | `EddyProbeNotReady`, nothing moves | refusal (as homing, `eddy_probe.rs:1287-1294`) |

At arm the device looks at its **latest sample only**
(`kiseki-fw-core` `motion.rs:921-937`): `trigger-samples` is not applied
there, so one noisy sample past `g` at the start gives a guard stop "at the
start" (a refusal, Z lifted), and one erroring sample a refusal. The margin
is large (the bed at the start was just accepted at least `scan-height - D
>= 2 g` away under the coil, so a false stop needs noise of about `g`).
If it matters on hardware: retry the arm once after a fresh stationary
reading (not built).

Moving vs stationary calibration: a sample is the mean over its conversion
(4 ms: 0.8 mm of travel at 200 mm/s, 0.2 mm at 50 mm/s), stamped at its
mid-point; on a slope of 1 % the averaging error is under 1 µm.
Toolhead pitch under acceleration and any velocity effect on the coil are
expected to be negligible at MHz coil frequencies and 0.2 m/s, **not
measured** (hwtest). Edges and holes read far (ignored). A clip, a screw
head or a magnet under the sheet reads closer and can stop the travel: a
correct stop when it is raised, a false one when it is flush; `trigger-
samples` filters single-sample spikes only. Hence decision 4 (an `"off"`).

What stops a travel, in one line: a numeric reading at or past the guard
height (`trigger-samples` in a row), an error or stale stream (fault), or
a lost keepalive (fault). Nothing else.

### 5. Simulator

The simulated coil follows the bed along the travel: the eddy chip's height
source is `Bed::gap` at toolhead X/Y + `offset` from the motors' actual
steps (`crates/kiseki-machine/src/sim.rs:834-846, 367-382`), averaged over
each conversion (`crates/kiseki-sim/src/eddy_probe.rs:248-266`). Nothing in
the model changes.

A bed beyond the travel height: home Z at the homing point (gap there 0 by
the homing), then `SimPrinter::set_bed_tilt([c, bx, by])` (`sim.rs:920`,
already used by `ztilt_eddy.rs`) with the plane through 0 at the coil's
homing point and rising toward a probe point by more than
`scan-height - g` (Trident fixture: `by = -0.02`/mm gives 3.2 mm closer at
the rear point's coil, Y 260). Without the guard that travel drives the
nozzle into the bed; the test shows it does not.

Test addition (slice 1): the sim records the **nozzle's** gap (the same
plane at toolhead X/Y, no offset) and its minimum over a run:
`SimPrinter::min_nozzle_gap()` and a reset. Today's `min_height` is the
coil's. (As built, after the review: sampled at every simulated coil
sample and, in virtual time, every 100 µs once the reset has been called,
so the figure no longer misses the lowest point between two coil samples
or while the coil is silent.)

Tests (virtual time, `crates/kiseki-machine/tests/integration/eddy_guard.rs`):

| test | printer | asserts |
|---|---|---|
| `bed_beyond_scan_height_stops_the_travel` | trident-eddy (CoreXY, coil on the EBB36: relayed) | stop before contact: min nozzle gap > 0 and >= g - slope x offset - 0.05; machine Ready; X/Y not homed (stop at 200 mm/s > 50); Z homed and lifted; message names the point, the coil X/Y at the trigger, g, the reading at the stop |
| `ender_guard_stop_keeps_xy_homed` | ender3-skr-mini-eddy (cartesian, Eddy USB: relayed) | as above at 50 mm/s; X/Y stay homed; toolhead == forward kinematics of the motors; a `G1` to a known point then `G28 X` in the sim finds the endstop at the same microstep as before (position kept) |
| `local_guard_stop` | ender3-skr-mini-test-fixture (coil on the SKR: local) | stop latency one motion tick + conversion; position kept |
| `z_tilt_mesh_probe_at_are_guarded` | trident-eddy | each of the three stops at the raised region; Z tilt after a correction takes the undo path; mesh "no mesh applied" |
| `no_false_stop_on_a_normal_bed` | trident-eddy, `BedSurface` bowl + twist + bumps within `max-range`, probe noise on | full 5x5 mesh and Z tilt at 200 mm/s: no stop, same result as unguarded within 1 µm |
| `stream_error_or_stale_mid_travel_faults` | trident-eddy | injected while moving: machine faults, motors stop within `stale_ticks` |
| `probe_device_lost_mid_travel` | trident-eddy, EBB36 muted | Manta stops X/Y on its keepalive, fault |
| `already_close_at_the_start_is_refused` | trident-eddy | no motor step |
| `guard_stop_record_for_dscn` | trident-eddy | `GuardStop` fields: trigger X/Y (nozzle and coil), bed height there, stop X/Y, reading at the stop |

### 6. The travel-clearance rule and ksk-yieg

The rule `scan-height >= max(max-skew, max-total-correction) + 1` above
Z 0 (`crates/kiseki-config/src/ztilt.rs:381-402`) exists so a racked bed
cannot reach the probe while travelling. With the guard on, a bed beyond
it ends in a refusal, not a crash, for the eddy probe: the rule can go for
the eddy path (slice 3, decision 8, OPEN); the reading-window rule
(`eddy_window_problem`) stays. Racking slopes are small (2 mm over 380 mm:
0.5 %, `slope x offset` 0.1 mm on the Trident fixture), inside what the
guard covers. **ksk-yieg**: on its eddy half the travels (amplification
outside the pivot triangle, the doubled tilt after a divergence) become a
guard stop; its switch half stays open (a switch triggers on contact or on
its pin, not before). As built (slice 3): the rule goes only where
`guard-slope` covers the racking's slope; the analysis is in "As built:
slice 3". The review of slice 3 found that the old rule also bounded Z
tilt's **correction move**, which is not a travel and which the guard does
not watch, and that the amplification outside the pivot triangle matters
there; the eddy path now has its own load-time rule for it ("As built:
slice 3", "The correction move"), so ksk-yieg is narrowed to the switch
path and to mis-declared pivots.

## Config surface (slice 2; slice 1 has no new setting)

Built in slice 2 as `probing { guard-height <mm> | "off"; guard-slope
<percent> }` ("As built: slice 2"); the text below is the design.

**User direction (2026-12-06):** the guard amount is settable in two
forms: (a) a **slope** in percent that the guard must cover, and (b) a
**distance** (the travel stops when the eddy reading comes closer than,
say, 1.5 mm). This replaces the single `guard-height` idea below; names
and defaults stay PROPOSED (decisions 2-4). Worked through with numbers
in the handoff note `docs/handoff/ksk-3mdo.md` ("Fix round 1", finding 1);
in short:

- A slope `s` needs, per move, `g = s (|offset| + v_h x 11 ms) + v_z x
  11 ms + c` with `c = 0.1 mm` ("The slope rule and coverage": the same
  in every direction; as first designed the X/Y travel used the nozzle's
  lead along the travel, corrected in the review of slice 2); at load
  every move (the X/Y travel at the probing speed, eddy Z homing's move
  at the kinematics' `max-velocity`, the Z descent) must fit
  `g <= scan-height - D - 0.25`, else the config is refused naming the
  `scan-height` that would cover `s`.
- Both given: the larger distance wins (per move).
- Ender (`|offset|` 41.2 mm, 50 mm/s, descent 5 mm/s): 3 % needs g 1.35
  (travel), 1.39 (descent) and `scan-height` 2.65 (today 2.5); 5 % needs
  g 2.19 and 2.22, `scan-height` 3.47. Trident fixture (`|offset|` 20,
  200 mm/s, homing move 300 mm/s): 3 % g 0.80, 5 % g 1.27; its
  `scan-height` 3 covers both.

Earlier text: PROPOSED (decisions 2-4, OPEN): `probing { guard-height <mm> }`, eddy only
(like `scan-height`; with a switch Z endstop: error), `"off"` allowed.

- Unit: mm, a calibrated height (nozzle tip above the bed under the coil,
  the map's own frame: the calibration is made with the nozzle on the bed,
  so the nozzle-to-coil height is already inside it; no separate setting).
- Default, per procedure with its own depth `D` (mesh `max-range`, Z
  tilt's window half-width, `probe-at` the default depth, as the window
  rule): `g = min(1.0, (scan-height - D) / 2)`. The window rule keeps
  `scan-height - D >= 0.5`, so `g >= 0.25` and an accepted bed (never
  closer than `scan-height - D`) is at least `g` away from tripping it.
  Trident fixture (3, D 1): 1.0. Ender (2.5, D 1): 0.75.
- Validation: at load for each configured procedure and at run time for
  `probe-at` (as the window rule): `0 < g <= scan-height - D - 0.25`
  ("would stop on a bed the procedure accepts"). At run time, before
  motion: `g` inside the calibration's range (`h_lo..h_hi`, `freq_at`
  refuses outside), else refusal naming both.
- Trigger: `above: true`, threshold `data_of_freq(map.freq_at(g))`, count
  the probe's `trigger-samples`, `eddy_probe: 0`, sensor device
  `p.cfg.device`: exactly how homing builds it (`eddy_probe.rs:1175-1183`).

## Behaviour

### On a guard stop

1. The travel stopped (`Outcome::Triggered`, or `StopUnconfirmed` with
   every motor at rest at the planned end, the ksk-94fx predicate
   `every_motor_finished_before_the_trigger`: the bed is within `g` at the
   destination). Motors' raw positions from the read-back.
2. Stationary reading at the stop (`settle-ms` + one `dwell-ms`): the
   height at the stop's coil X/Y (`Height`, `BelowRange` "closer than
   h_lo", or far).
3. Z lifts by `scan-height - g + 1 mm`, clamped to `position-max` (Z is
   homed and its motors were not in the group; skipped with a note if it
   cannot).
4. Stop speed (planned profile at the stop tick) above the keep-homed speed:
   X and Y unhomed. Z stays homed.
5. `Inner::guard_stop` holds a `GuardStop` record (cleared at the start of
   each procedure): trigger X/Y of nozzle and coil, bed height there in the
   homing frame (`scan-height - g`, + = higher), stop X/Y, the reading at
   the stop, stop speed, whether X/Y stayed homed. ksk-dscn reads it.
6. Refusal `MachineError::Probe` (machine Ready), with a marker constant
   like `OUT_OF_WINDOW` and a predicate `guard_stopped(&e)`. Message:

   `probing at X150 Y240 (eddy probe at X150 Y260): travel stopped: the
   bed came within 1.00 mm of the nozzle's level under the coil at X150
   Y207.5 (nozzle X150 Y187.5), 2.00 mm higher than at the homing point;
   stopped at X150 Y189.6, reading 0.96 mm there; Z lifted to 5.04. Level
   the bed by hand first. X and Y stopped abruptly at 200 mm/s and are no
   longer homed: home X Y.`

Callers: Z tilt treats it like a reading outside the window ("the tilt
grew": undo after a correction, pivot hint); the mesh adds "no mesh
applied"; `probe-at` passes it on.

### Fault, stop, host loss, restart

| event during a guarded travel | what happens | machine |
|---|---|---|
| eddy error or stale stream | device stops X/Y, latches a `StopMotion` fault | Faulted (as homing; a refusal would need the device fault cleared) |
| probe device or relay lost (EBB36 off the bus, Eddy USB unplugged) | motor device stops on its keepalive within 50 ms, `KeepaliveLost` | Faulted; at most 10 mm more at 200 mm/s |
| motor device link lost | the wait sees the link error, stop queued, disarm | Faulted (`trigger::run` error) |
| host process stalls | travel queued whole: the device trigger still stops it; spanning group: keepalive stops it in 50 ms; local group: the planned end or the 5 s host-loss timer | as today for homing |
| `Machine::abort` (cancel, estop) | `TriggeredMove::abort`: stop, disarm | fault path, as `probe_abort_point` |
| heater alarm or periodic task error | idle hook error ends the move | Faulted |
| clock model too poor | refused before arming, 3 retries, then refusal "try again" | Ready |
| restart | nothing persisted; leftover armings are disarmed by the next `trigger::run` | |

## Interaction with `scan-height` (ksk-yrhe)

The guard sits below the travel at `scan-height` and is derived from it and
the procedure's depth; lowering `scan-height` lowers the default guard.
`scan-height` stays the coil Z of travel and readings. The reading window
rule is unchanged. Slice 3 removes the racking clearance as a floor on
`scan-height` for the eddy probe where the guard covers the racking, so
`scan-height` can go down to what the window rule (`0.5 + D`) and the
guard rule (`g + D + 0.25`) allow (closer readings, better resolution;
1.94 on the Trident fixture, was 3).

## Switch probe

The same helper takes a `Digital` condition, so in code it is nearly free.
Its value is low: a nozzle switch (the real Trident's) triggers only on
contact, and stops a drag 2 mm later at 200 mm/s instead of at the end of
the travel; a pin probe triggers before the nozzle. Its risk is unmeasured
(false triggers from accelerations at 200 mm/s on the real Trident).
PROPOSED: not built now; a draft bean (decision 7, OPEN).

## Costs

| | figure |
|---|---|
| flash, device RAM | 0: no firmware change |
| wire | per travel: `group/list` x2, `group/join`, `trigger/arm`, alives every 10 ms (5 B) while moving, `group/disarm` x2, position reads, 8 post-move clock samples per device; nothing on the relay path when no trigger |
| time per travel (estimate, slice 1 measures in virtual time) | about 0.15-0.25 s over today: `lead` 100 ms (more on a slow up-link), `settle` 50 ms after the planned end, 8 clock samples per involved device at 2 ms gaps; Trident 5x5 mesh +4 to 6 s, Z tilt (3 points x up to 5 rounds) +2 to 4 s. Skipping post-move samples when nothing triggered would save about 30 ms per travel (optimisation bean) |
| host CPU | the hub threads that already run; negligible |
| host code | slice 1 about 400-600 lines plus about 500 of tests |

## Hardware tests (beans the implementer creates under ksk-jnvq, next free numbers)

1. **Guard stop on the Ender (Eddy USB, relayed):** bed knocked out by
   hand at one corner, `probe-at` across it: stops before contact, message
   numbers plausible, stop latency from the report; X/Y stay homed (re-home
   X/Y: reference unchanged within one microstep).
2. **Abrupt stop at speed keeps steps (both printers; no coil needed):**
   `kiseki/halt` mid-travel at 50, 100, 150, 200 mm/s (Ender to its 50
   limit), then home X/Y and compare the trigger reference with the last
   homing; sets the keep-homed speed.
3. **Readings while moving vs stationary (Ender):** stream the coil during
   travel at the probing speed over the mesh area; deviation from
   stationary readings; no false stop across the bed's features (sheet
   edge, clips, magnets).
4. **Relay latency over CAN with an eddy coil on a toolhead** (when a
   printer with one exists; hwtests 290 and 291 wait for this feature).

## Staged build plan

| slice | what | crates | size |
|---|---|---|---|
| **1** | `guard.rs` in kiseki-machine: `Inner::guarded_travel(to, speed, cond)` (vector triggered move with exact targets, idle motors left out, `trigger::run_with_idle`, outcome mapping, clock retries); measure_bed's X/Y leg for `BedProbe::Eddy` uses it with the derived default `g` (no config knob); stop handling (reading, lift, keep-homed rule with a 50 mm/s constant, `GuardStop`, message, `guard_stopped`); Z tilt treats it as "grown", mesh and probe-at messages; sim `min_nozzle_gap`; the tests of question 5; docs (host-architecture "Probe at a point", eddy-probe, user 06, dev 08, 12-status) | kiseki-machine (src, sim.rs, tests) | one session |
| 2 | `probing { guard-height <mm> \| "off" }` with load/run-time validation; guard on the Z descent to `scan-height` (triggered Z move, as homing), Z tilt's re-home travel and eddy homing's move to `xy-position` (Z unhomed is fine: the reading is absolute; `Far` ignored); config.md, user 03 | kiseki-config, kiseki-machine | about 300 lines + tests |
| 3 (built) | drop the racking travel clearance for the eddy path while the guard is on and covers the racking; narrow ksk-yieg to the switch path | kiseki-config (`ztilt.rs`), docs | about 100 lines |
| (4) | switch probe guard, only if decision 7 says so | kiseki-machine | small |

ksk-dscn builds on slice 1's `GuardStop`. (Superseded in part: the
ksk-dscn design, `docs/ztilt-coarse-level-proposal.md` section 2, uses the
record only in messages.)

## As built: slice 1 (ksk-3mdo, simulator only)

Built in `kiseki-machine` only; no firmware, wire, evaluator or config
change (`SCHEMA_HASH` unchanged).

- **`guard.rs`.** `Inner::guarded_travel(op, to, speed, offset,
  scan_height, g)`: the threshold `data_of_freq(map.freq_at(g))`, `above`,
  the probe's `trigger-samples`, sensor the probe's device (exactly as eddy
  Z homing builds it; `g` outside the calibration refused before motion).
  `plan_guarded`: the straight move from the toolhead to `to` at Z
  unchanged, `limits` and `planner::plan` as `move_toolhead`; per motor
  whose whole microstep changes, the exact target (`target_for`), the
  segments of `target - raw`, the mirror's end checked on target, the
  stream within the device queue; motors that do not move stay out of the
  group (nothing to move: no arming). The run is `Inner::run_triggered`,
  the homing group-run factored out of `triggered_sampled` (homing
  unchanged). Clock-quality refusals retried 3 times.
- **Outcome mapping.** `Triggered`, `AlreadyTriggered` (a guard stop at
  the start: nothing moved; at arm, or after the arm before any motor ran
  a sample, K-798) and `StopUnconfirmed` with every motor already
  finished (`every_motor_finished_before_the_trigger`) are guard stops;
  `NotTriggered` at the planned end is the travel done; ended early with
  no trigger is the halted-device fault; `Fault` (eddy error, stale,
  keepalive), any other `StopUnconfirmed`, `StoppedAtDeadline`, an abort
  and every host error from `trigger::run` other than the clock-quality
  refusal and `EddyProbeNotReady` fault the machine, including the ones
  before anything was armed or moved (a `group/list` or `group/disarm`
  timeout in the recovery of a leftover arming, a failed position read,
  "motor is moving", keepalive validation): conservative, as eddy Z
  homing. The device refusing to arm (`EddyProbeNotReady`: no fresh sample,
  or the latest sample an error) is a refusal with nothing moved in X/Y.
  Before anything is armed, every member's device position is read and
  must equal the host's and stand still, else the machine faults with
  nothing moved (as `prepare` checks before a plain move); after the run
  every member's `raw` is the read-back, and a start position that still
  differs (moved between the check and the arm) faults too.
- **On a guard stop** (`guard_stop_handle`): the record first, then the
  stationary reading (`settle-ms` + one `dwell-ms`), then Z up by
  `scan-height - g + 1` (`GUARD_LIFT_MARGIN`) clamped to `position-max`,
  then the refusal (marker `GUARD_STOPPED`, `guard_stopped()`). The stop
  speed is the planned trapezoid's speed at the distance where the
  motors stopped (`profile_speed_at`; 0 at the start or at the end); above
  `KEEP_HOMED_SPEED` (50 mm/s) the axes the group's motors drive are no
  longer homed. `Inner::guard_stop: Option<GuardStop>`, cleared by
  `bed_probe` (once per procedure), public as `Machine::guard_stop()`.
- **Callers.** `measure_bed`'s X/Y leg for `BedProbe::Eddy` with `g =
  guard_height(scan-height, depth)` (`depth`: the procedure's window
  depth, already passed); Z tilt counts a guard stop as "the tilt grew"
  (undo and pivot hint after a correction); the mesh's "no mesh applied"
  and `probe.at`'s pass-through needed no change.
- **Simulator.** `SimPrinter::nozzle_gap`, `min_nozzle_gap`,
  `reset_min_nozzle_gap`: the gap under the nozzle, tracked at every
  simulated coil sample and, in virtual time once the reset has been
  called, every 100 µs (one G0 motion tick) by its own event chain.
- **Tests** (`tests/eddy_guard.rs`, virtual time): the nine of question 5
  plus `far_readings_during_the_travel_are_ignored` and
  `guarded_travel_cost`; after the review
  `ender_nozzle_leading_covered_slope_is_g_over_the_lead`,
  `known_limit_ender_nozzle_leading_meets_the_bed` (pins today's
  behaviour in the uncovered band: a remedy must change it),
  `coil_already_erroring_when_a_probe_starts_is_refused`,
  `coil_already_erroring_before_a_z_tilt_pass_is_refused`; `guard.rs`
  unit tests (default `g`, profile speed, marker).
- **Measured in the simulator.** A guarded travel costs **105 ms** more
  than the plain move (Trident fixture, 160 mm at 200 mm/s; mostly the
  100 ms `lead`; 1 ms of it the members' position reads before the arm): a 5x5 mesh about +2.6 s, Z tilt +0.3 s per round. Stop
  latency (trigger tick to stop): relayed 3.7 ms (Trident's EBB36 and the
  Ender's Eddy USB), local 2.6 ms (the trigger tick is the sample's
  stamp, the middle of its conversion: half a conversion, the chip read
  and a motion tick follow); stop path 0.73 mm at 200 mm/s, 0.19 mm at
  50 mm/s. Lowest nozzle gap with the nozzle leading on a 3.5 % slope:
  0.258 mm (bound `g - slope (|offset| + v 11 ms) - 0.05` = 0.173; it read
  0.277 before the review, when the tracker sampled only at coil samples).
  Coil faults during the travel stop X/Y within 1.1 mm (error) and 5.0 mm
  (stale); the EBB36 muted: 9.3 mm (keepalive).

**Deviations from the text above.**

1. The lift is always `scan-height - g + 1` from the travel Z (step 3);
   the example message's "Z lifted to 5.04" reads "Z lifted to 6" on the
   fixture.
2. Only the axes the stopped motors drive are unhomed: on CoreXY both,
   on a cartesian printer the travelling ones (a pure X travel keeps Y
   homed).
3. Already within `g` at arm is handled as a guard stop at the start
   (record with `at_start`, reading, lift, message "the bed was already
   within ... nothing moved in X/Y"), not a bare refusal.
4. The message also gives the stop latency, "(N ms after the trigger)",
   for the hardware tests; `GuardStop` has more fields than listed
   (target, guard height, `at_start`, stop coil X/Y, stop latency, Z after
   the lift).
5. `no_false_stop_on_a_normal_bed` checks the mesh against the simulated
   bed (worst 1.0 µm) instead of "the same as unguarded": slice 1 has no
   way to turn the guard off. `local_guard_stop` runs at the fixture's
   100 mm/s, so X is unhomed; "position kept" is checked as the host's
   motor positions against the simulator's.
6. Behaviour change for coil failures **during the travel** (decision 5
   (a)): the machine faults. Before, the same failure surfaced only at
   the point's reading, a refusal (Z tilt after a correction: undone,
   Ready). Now Z tilt after a correction faults with the corrections
   applied and Z unhomed, as for any fault in a run. Failures during a
   reading are unchanged; the existing tests that injected before the
   travel now inject inside the reading (`probe.rs`
   `eddy_probe_point_failures_at_the_point`, `ztilt_eddy.rs`
   `eddy_stream_stale_or_erroring_during_a_pass`), and
   `no_path_after_a_correction_goes_below_the_homed_approach_floor`
   accepts that fault's wording. What decides refusal or fault is the
   latest coil sample the device holds when the arm request arrives
   (`motion.rs:921-937`): an erroring one (Bus, Amplitude, any error
   data), or none fresh within the stale bound (Silent for longer than
   26 ms), is a refusal with nothing moved in X/Y, the machine Ready and
   homed (`coil_already_erroring_when_a_probe_starts_is_refused`, and
   before a Z tilt pass with and without a correction before it:
   `coil_already_erroring_before_a_z_tilt_pass_is_refused`, the sensor-error
   path, no pivot hint). A coil whose first erroring sample reaches the
   device after the arm is a failure during the travel: a machine fault
   (`stream_error_or_stale_mid_travel_faults`). If that first erroring
   sample lands between the arm and the queuing of the segments, the fault
   message is the generic "guarded travel failed: enqueue rejected:
   Faulted" (bean ksk-rych); the outcome, a machine fault, is the same.
   That window is not hit by a test (the simulator has no hook at the
   arm).

Not built in slice 1 (built in slice 2, below): the setting, the guard on
the Z descent, Z tilt's return travel and eddy homing's move to
`xy-position`. The travel-clearance rule is unchanged (slice 3).

## As built: slice 2 (ksk-hmok, simulator only)

Built in `kiseki-config` and `kiseki-machine`; no firmware, wire,
evaluator or API change (`SCHEMA_HASH` unchanged).

- **Setting** (`kiseki-config` `probing.rs`, `TravelGuard`): `probing {
  guard-height <mm> | "off"; guard-slope <percent> }`, only with an eddy
  probe as the Z endstop. Each has a default: the distance
  `min(1.0, (scan-height - D) / 2)` per procedure (`D` its reading-window
  half-width), the slope `DEFAULT_GUARD_SLOPE_PCT` 2.5 % (PROPOSED, not
  yet confirmed by the user). Per move the guard height is the larger
  of the distance and what the slope needs for that kind of move at its
  speed, in every direction ("The slope rule and coverage"):
  `s (|offset| + v x 11 ms) + 0.1` for an X/Y move (a bed measurement's
  travel at the probing speed, eddy Z homing's move at the kinematics'
  `max-velocity`), `s |offset| + v_z x 11 ms + 0.1` for the Z descent
  (`GuardNeed`, `GuardSpeeds`). As first built the X/Y travel's lead was
  the nozzle's lead along the travel, `max(0, -offset . u)`: corrected
  in the review (finding 1). Setting one replaces only its own default. `guard-height "off"`: every travel is a plain
  move again, as before slice 1.
- **Checks.** `guard_problem`: the guard height must stay at or below
  `scan-height - D - 0.25` (an accepted bed must not trip it), for a
  given `guard-height` and for the slope's need of every guarded move at
  the speed it runs at (the X/Y travel at the probing speed, eddy Z
  homing's move at the kinematics' `max-velocity`, the Z descent at the Z
  travel speed: `GuardSpeeds`, the same the machine uses);
  else the config is refused with the `scan-height` that would cover it
  (`g + D + 0.25`, or the `calibrate { height }` it would need) and the
  most slope this `scan-height` covers. At load for Z tilt (its own `D`)
  and the bed mesh (`max-range`), and for `probe-at` (`D` 1) when neither
  is configured; at run time before any motion in `bed_probe` (bed mesh,
  `probe-at`) and `zt_depth` (Z tilt), as the reading window. Strict KDL:
  `guard-height` in (0, 10] or `"off"`, `guard-slope` in (0, 20];
  `guard-slope` with `"off"`, `guard-slope` with the coil at the nozzle
  (`offset 0 0`) and either setting with a switch Z endstop are errors.
  Every config in the repo loads unchanged
  (`every_repo_printer_config_still_loads`).
- **Travels** (`GuardedTravel`): `guarded_travel` now takes any straight
  toolhead move (`plan_guarded` in 3-D; Z's upper limit checked) and a
  `GuardLift`. Guarded with the guard on:
  1. `measure_bed`'s X/Y travel (slice 1), with the X/Y move's `g`;
  2. `measure_bed`'s **Z descent** to `scan-height` (only when Z is above
     it), at the Z travel speed; the message says "while Z went down to
     the scan height", the stop is at a Z, X/Y never move;
  3. **eddy Z homing's move to `xy-position`** at the kinematics'
     `max-velocity`, with the `probe-at` depth's distance. Before it a
     reading: within `g + 0.25` (or below the calibration) Z lifts first
     by homing's own lift (blind when Z is not homed, as homing's step 2)
     and must then read farther, else a homing refusal "still reads near
     the bed". A guard stop is a homing failure after motion (`Homing`)
     containing the guard's message ("on the way to the Z homing point"):
     in `G28` (`Machine::home`, any axes) every axis is then unhomed, as
     for any homing that fails after moving, and the record
     (`xy_homed` false) and the message ("Homing failed after it had
     moved, so X, Y and Z are not homed: home all axes (G28) once the bed
     is level.") say so (review finding 2; as first built a `G28 Z` kept
     X/Y homed because the guarded move did not count as motion). The
     lift after it is homing's lift, blind when Z is not homed;
     `GuardStop::bed_height` is `None` then.
     **At most one blind lift** (review finding 3): with Z not homed the
     guard lifts Z blind (no check against the top: its height is
     unknown) at most once until Z homes, the lift before the move and
     the one after a stop together (`Inner::guard_blind_lift`, cleared
     when Z homes). Once used, a later stop leaves Z where it stopped,
     and a later homing whose coil reads within `g + 0.25` before the
     move is refused before anything moves; both say "Raise Z yourself
     (`FORCE_MOVE Z=<mm>`, or by hand with the motors released) until
     `eddy probe` reads well above the bed, then home Z". So repeated
     homing attempts add at most one homing lift (4 mm on the Ender) to
     an unhomed Z, however many there are. (Before slice 2 a homing
     lifted blind at most once too, in its step 2, and then went down;
     that lift is unchanged and not counted.)
  4. **Z tilt's travel back to the homing point** is (3): Z tilt homes Z
     again through eddy Z homing. A guard stop there ends Z tilt with
     "re-homing Z failed ... level the bed by hand first", Z not homed;
     X/Y as the stop left them (Z tilt keeps its own failure handling,
     not `Machine::home`'s).
- Still **not** guarded: going up (nothing to meet), every move outside
  probing and eddy Z homing (G-code moves, the calibration's move to
  `calibration-xy`, eddy Z homing without `xy-position`, which does not
  travel), the switch probe (ksk-rzdb).
- **`GuardStop`** gains `travel`, `trigger_z`, `stop_z`;
  `bed_height` is an `Option`.
- **Eddy Z homing approach** (found by the tests): less than half a Z
  microstep left before the approach bound counted as at the bound
  (before: `1e-6`); a shorter step moved nothing and read as a stuck
  probe once the guard's extra arming shifted the sample phase. On the
  rebase onto `main` this gave way to `main`'s own fix of the same spot
  (ksk-k5sd: less than one whole microstep counts as none; ksk-j6xs open
  for its message). Pinned by
  `homed_approach_just_above_the_floor_never_steps_below_it`
  (`tests/eddy_probe.rs`): never a success, never below the floor by
  more than half a microstep (a move ends on the nearest microstep: 1.25
  µm on the Ender).
- **Tests** (`kiseki-config/tests/travel_guard.rs`: settings, defaults,
  the slope need without a direction, the homing move at its own speed,
  refusals, every repo config loads; `kiseki-machine/tests/integration/eddy_guard.rs`:
  the descent (Trident relayed, fixture local), the homing move (Trident,
  Ender, fixture), Z tilt's travel back, off, both settings, `probe-at`'s
  run-time refusal, no false stop on a normal bed in Z tilt, the mesh,
  `probe-at` with a descent and homing, costs, the Ender nozzle-leading
  tests at the new default; after the review the oblique-slope tests
  (along, 45°, 70°, the homing move, just over the cover; Ender and
  Trident fixture, each offset as configured and mirrored), the homing
  move at the kinematics' `max-velocity`, and `G28` after a guard stop
  with Z unhomed (every axis unhomed, at most one blind lift over
  repeated attempts, the refusal, the count reset once Z homes)).
- **Measured in the simulator.** Per guarded X/Y travel 106 ms (103
  before the rebase onto `main`); guarded descent +106 ms per procedure
  start that descends; eddy Z homing +252 ms (the reading before the move
  and the guarded move). Lowest nozzle gaps: Trident -Y 3.5 % 0.259 mm;
  the oblique and Ender +X figures in "The slope rule and coverage"; the
  descent stops with the coil at `g` (Trident 0.977 mm, fixture 0.727 mm
  of nozzle gap); the homing move 0.455 mm (Trident), 0.719 mm (fixture);
  Z tilt's travel back 0.977 mm; guard off on the 3.5 % bed -0.499 mm;
  stop latency relayed 3.7 ms, stop path 0.73 mm at 200 mm/s
  (unchanged).
- **Follow-up to the delta review** (built with slice 3, ksk-ipvt):
  where a stop did not lift Z (the blind lift already used, Z at its
  `position-max`, the lift failed) the advice raises Z before it homes:
  "... home X Y" becomes "raise Z first (Z was not lifted) until `eddy
  probe` reads well above the bed, then home X Y", and the sentence a
  failed `G28` gets says "... and Z was not lifted: raise Z first
  (`FORCE_MOVE Z=<mm>`, or by hand ...) ..., then home all axes (G28)"
  (`GUARD_HOMING_UNHOMED_Z_LOW`): homing X/Y is not guarded and the
  nozzle may be about 0.1 mm over the bed. The blind lift before the
  homing move is counted before it runs, so an abort or fault part way
  uses it up (as the lift after a stop already was). Its refusal is a
  `Refused` saying "Z did not move": in a bare `G28` after X and Y homed,
  `Machine::home` turns it into a homing failure that says every axis is
  unhomed. The count lives in the daemon (`Inner`): a fault and `M999`
  keep it; a daemon restart or a new connection (a new `Machine`) starts
  it afresh and so allows one more blind lift, which takes a deliberate
  restart. Tests: `guard::tests::advice_raises_z_first_when_z_was_not_lifted`,
  `an_aborted_blind_lift_before_the_homing_move_still_counts` (fails with
  the old order), steps 2, 3 and 3b of
  `guard_stop_in_g28_unhomes_every_axis_and_lifts_an_unhomed_z_blind_once`.

## As built: slice 3 (ksk-ipvt, simulator only)

Built in `kiseki-config` (`ztilt.rs`), with the correction-move rule
also checked at run time in `kiseki-machine` (`ztilt.rs` `zt_depth`, for a
config built in code); no firmware, wire or API change.

**The question.** Z tilt's travel clearance, `scan-height >= max(max-skew,
max-total-correction) + 1` above Z 0, exists so the travel at
`scan-height` clears the largest tilt the firmware itself may have
applied. The guard covers a bed sloped up to `guard-slope` (2.5 % by
default) in any direction ("The slope rule and coverage"). Does it cover
every racking the config allows?

**Racking as a slope.** The Z motors' accumulated corrections differ by
at most `max-skew` at any time (checked before every correction move,
`kiseki-machine` `ztilt.rs`; the travel happens only between moves), and
the corrections of every round are one plane through the pivots, so their
sum is one plane too. A plane whose heights at the pivots differ by at
most `R` has slope at most `R / w`, `w` the pivots' narrowest width (for
three pivots the triangle's smallest altitude), reached when it rises
across that width. A plane's slope is the same everywhere: at the probe
points, the coil points, the bed's corners, inside or outside the pivot
triangle. What grows outside the triangle is the **height** relative to
the homing point (ksk-yieg's amplification), and the guard does not
depend on it: it trips on the coil's reading and protects the nozzle for
any bed within its slope. So "at the worst point of the travel" the slope
is the same `R / w`; the check uses `R = max(max-skew,
max-total-correction)`, the same racking the old rule used (conservative
when `max-total-correction` is larger).

| config (three Z) | pivots' narrowest width | racking `R` | slope `R / w` | `guard-slope` | covered |
|---|---|---|---|---|---|
| `configs/sim/trident-eddy.kdl` (eddy) | 355.53 mm (onto front-left to rear, 427.38 mm) | 2 mm | **0.563 %** | 2.5 % (default) | yes, 4.4x |
| the same pivots with the real Trident's limits (`2 / 4 / 4`) | 355.53 mm | 4 mm | **1.125 %** | 2.5 % | yes, 2.2x |
| `configs/printers/trident-manta-ebb36.kdl` (switch probe) | 355.53 mm | 4 mm | 1.125 % | no guard | rule unchanged |

A diverging first correction (swapped pivots) about doubles the tilt
(ksk-yieg): the bed's own slope before it (at most 0.50 % on the
fixture for a first round within `max-correction 1`, 0.99 % with the real
limits) plus the racking applied, at most 0.56 % or 1.13 %: 1.06 % and
2.12 %, both inside 2.5 %. In general the guard does **not** always
cover: `max-skew 10` on the fixture's pivots is 2.81 %, and narrower
pivots or larger limits load today. Hence the conservative form.

**The rule as built.** With an eddy probe as the Z endstop, the guard on
and `racking_slope_pct = R / w x 100 <= guard-slope`, the clearance is
not checked; the reading window, the guard rule (`g <= scan-height - D -
0.25` for every guarded move) and `scan-height + max-skew <=
position-max` stay. Otherwise the old rule applies unchanged, and its
message adds why (the guard off; or "the travel guard covers a bed sloped
up to guard-slope 2.5 %, less than the 2.81 % this racking can tilt it:
10 mm over 355.5 mm, the narrowest width of the pivots") and every way
out: the `scan-height` the old rule needs, the `guard-slope` that covers
the racking, the racking `guard-slope` covers. The comparison uses the
configured `guard-slope`, not the larger slope the distance default may
cover on some moves (the Trident fixture covers 3.86 % at `scan-height
3`, exactly 2.5 % at 2): the setting is what the user states, and it is
the lower bound on every move. The switch probe is unchanged (ksk-yieg,
narrowed to it).

What the guard's cover means here: the guard protects the nozzle for a
bed whose **total** slope (what the hand left plus what the firmware
racked) is within its cover. The check makes sure the firmware's own
share alone never exceeds it; the rest of the cover (2.5 - 0.56 = 1.94
points on the fixture) is for the bed's own out-of-level, as for every
guarded travel. Before slice 3 neither rule covered a hand-tilted bed.

**The correction move** (fix round 1, review finding 1). Between two
probing passes the toolhead stays parked at `scan-height` over the last
point while the Z motors move together (one move, one profile); the
guard watches travels, not this. The corrections of a round are the fitted plane at each pivot minus
their mean: they sum to zero, so the bed's height over the pivots' centre
`G` never changes during a run, and with the pivots as declared every
correction leaves the bed level at that height, `L = b0(G)` above the
homing point's bed (`b0` the bed before the run, in the run's Z frame:
Z 0 at the homing point). The motors move with one profile, so under the
parked nozzle at `q` the bed goes linearly from where it stood to `L`;
an undo takes it back to `b0(q)`. The bound relies on that shared move
(a comment on `apply_corrections` says so): moved one at a time, the bed
outside the pivots' triangle can pass above both its start and its end
(barycentric weights (2, -0.5, -0.5) with corrections (1, -2, 1) times
`m` give partial sums 2m, 3m, then 2.5m), and sequencing the motors
would need a different bound. Only the first round constrains `b0`:
its corrections must be within `max-correction` `m` at every screw, i.e.
the bed's gradient `g` satisfies `|g . (P_i - G)| <= m` for every pivot
`P_i` (the polygon `max_probe_depth` already walks). `max-total-correction`
and `max-skew` bound the later rounds' corrections and the racking across
runs, but neither changes `L` (every correction ends at it) nor `b0`
(Z is homed again after every run that corrected), so they add nothing
here. The highest bed under the parked nozzle is therefore

    H = max over g in the polygon, over x in {G} + {every nozzle point}
        + {the homing point's nozzle position} of g . (x - home)

(`home` the coil's homing point; a stop between two points lies between
their heights; `ZTiltConfig::correction_height`). The rule:
`scan-height >= H + 1` (the old rule's `LIFT_MARGIN`: `H` is exact for a
plane, the margin is for the fit's noise and a bed that is not flat). It
applies on the whole eddy path, the guard on, covering or not (with the
travel clearance kept it is the stricter of the two where `H > R`). The
later rounds read the bed at `L` and travel over it: the Z tilt depth `D`
of the reading window and the guard rule is now the larger of `D` and the
most `|L|` can be (`ZTiltConfig::probe_depth`, also at run time, where it
sets the guard distance's default), so a correct geometry is not undone
for a reading outside the window or a guard stop "already within g" at
the next travel.

On the fixture `G` (149.9, 92.9) is next to the homing point (150, 100):
`L` at most 0.03 mm and `H` 0.695 mm at a probe point, `scan-height` at
least 1.70 for this rule (its lowest 1.94 is unchanged, set by the mesh);
with the real Trident's limits `H` 1.39, at least 2.40. The review's
layout (pivots (50,0) (150,200) (250,0), homing and points in the far
corner, `max-correction 2`) has `L` up to 4.75 mm: refused below
`scan-height` 5.75 (with a 10.5 mm calibration). At its `scan-height 2`
the nozzle went 0.43 mm into the simulated bed; the old rule's 3 would
not have cleared the worst case either (a pre-existing gap of main,
ksk-yieg's amplification). The message names the `scan-height` (and the
calibration it needs), the `max-correction` that fits (every term is
linear in it) and what to move: the homing point toward `G` where `H` is
the level `L`, the probe point toward the homing point where `H` peaks
under a point. Each value named loads on its own (fix round 2, review 2
finding 4): the named `scan-height` is the largest of this rule's, the
reading window's, the guard rule's (`TravelGuard::floor` + `D` +
`GUARD_MARGIN`) and, where the guard does not cover the racking, the
travel clearance's; the named `max-correction` also keeps the window and
the guard rule at the current `scan-height`. Homing near `G` with the
points far (pivots (50,0) (150,200) (250,0), coil homing X150 Y70, nozzle
points X10 Y250, X290 Y250, X290 Y10, `max-correction 1`): `H` 2.05 at
X10 Y250, this rule alone 3.05 / 5.25, named 3.14 / 5.34 (the slope
rule's). Tests: `every_value_the_correction_rule_names_loads`, and
`the_correction_bound_matches_a_brute_force_over_the_tilts` (a grid over
the gradient, three and four pivots).
Mis-declared pivots move the real bed by another plane; no config rule
bounds that (ksk-yieg), the divergence check undoes it.

Every place the Z motors move with the head low: the
corrections (bounded by `H`); the undo after a divergence or a failed
measurement (back to `b0` at a parked point or on a travel between two:
bounded by `H`); nothing else (the re-homing moves the Z motors together,
its travel to the homing point is guarded over the bed at `L`, its
descents bounded by the homed approach floor).

**When a legitimately racked bed meets the guard in Z tilt.** It does
not, by the window: every travel of Z tilt starts at the homing point
(after `G28`, the bed there is Z 0), at the last measured point of the
first pass (its bed inside the window, `D`) or, after a correction, over
the level bed at `L`, and ends at a point whose bed the procedure accepts
only inside the window. The bed under the coil along a straight travel
over a plane lies between its ends, so the coil stays at least
`scan-height` less the larger of `D` and `|L|` over the bed, and the guard
height is at most that less 0.25: no stop. A stop therefore means a bed
outside what the config lets Z tilt correct:

- **in the first round** (a bed racked by hand beyond the config): the
  travel stops, nothing is corrected, the machine stays Ready, X/Y are
  unhomed after a stop above 50 mm/s, and the message ("travel stopped by
  the eddy travel guard: the bed came within 0.66 mm ... 1.34 mm higher
  than at the homing point ... Level the bed by hand first ...; nothing
  was corrected, Z stays homed") says to level by hand. Z tilt cannot
  converge from there by itself, exactly as for a reading outside the
  window: it does not correct from points it could not measure. Levelled
  by hand (motors released) and homed, it converges (tested);
- **after a correction** (a diverging one: wrong pivots or motor
  direction): the stop is handled as "the tilt grew" (slice 1): the run's
  corrections are undone and the message points at the pivots;
- **a start far from the points** (the toolhead moved to a bed corner
  before `Z_TILT_ADJUST`, the bed there outside the window): the
  descent or the first travel can stop before anything is corrected;
  `G28` first and run again.

For the travels this is a refusal, never a crash, for any slope within
the cover. It was not for the correction move: slice 3 as first built
dropped the only bound on it, and the review found a config that loaded
and drove the nozzle into the bed (review finding 1, fixed by the rule
above).

**Lower bound of `scan-height` now** (eddy, guard on and covering): the
reading window `0.5 + D` and the guard rule `g + D + 0.25` per procedure,
and Z tilt's correction move `H + 1`.
Trident fixture: 1.94 (was 3), set by its bed mesh (`max-range 1`: guard
need 0.68 mm for the homing move at 300 mm/s, + 1 + 0.25); Z tilt alone
(`D` 0.69) would allow 1.63. Checked with `ks-printer check`: 1.94
loads, 1.9 is refused naming 1.94. With the real Trident's limits and the 5 mm
calibration: `scan-height 3` fits Z tilt (`D` 1.39; `H` 1.39, so at
least 2.40) and `probe-at` without a mesh (`D` 2, guard 0.68 below 0.75),
where the old rule wanted `scan-height 5` and a 6.4 to 7 mm calibration.

**Code.** `kiseki_config::ztilt::pivot_width` (least width over the
normals of every pivot pair; the minimum lies across a hull side),
`racking_slope_pct(pivots, rack)`, `ZTiltConfig::racking_slope_pct()`; the
check in `ztilt::resolve`. `LIFT_MARGIN` and `DEFAULT_SCAN_HEIGHT` doc
comments say where the clearance still applies. The correction move:
`ZTiltConfig::{pivot_centre, corrected_level, correction_height}`,
`ztilt::correction_clearance_problem` (load time, and at run time in
`zt_depth`), and `probe_depth` the larger of the points' depth and
`corrected_level`. A not-covered message's `guard-slope` remedy says what
the slope rule then also needs at this `scan-height` (review finding 5).

**Tests.** `kiseki-config/tests/travel_guard.rs`: the width and slope
(Trident pivots 355.53 mm and 0.5625 %, a rectangle, a right triangle);
covered: `scan-height 2` loads, up to `max-skew 8.88` (2.498 %), the
window still refuses 1.1; not covered (`max-skew 10`): refused with the
three remedies, each of which then loads (`guard-slope 2.82`, `max-skew
8.88`, `scan-height 11` with a 15 mm calibration), and `guard-slope 0.5`
at `scan-height 2` refused; off: the old rule with its hint, and
`scan-height 3` loads; the switch Trident unchanged; the real Trident's
limits load at `scan-height 3` with the 5 mm calibration and `probe-at`'s
run-time window and guard hold, and need 5 with the guard off.
`kiseki-config/tests/config.rs` `z_tilt_with_the_eddy_probe`: `max-skew
2.5` now loads with the guard on and is refused with it off. Every repo
config loads unchanged. `kiseki-machine/tests/integration/ztilt_eddy.rs` (virtual
time, the fixture at `scan-height 2`):
`a_scan_height_below_the_old_clearance_converges_with_the_nozzle_clear`
(first round 0.944 mm at a screw, near `max-correction 1`; one round to
0.0003 mm; no guard stop; lowest nozzle gap 1.651 mm);
`a_racking_beyond_the_config_stops_cleanly_and_z_tilt_converges_after_levelling`
(1.5 % toward the rear, the rear coil point 2.4 mm higher than the homing
point, more than `scan-height`: stopped at coil Y190 with the bed 1.34 mm
up, stop latency 3.7 ms, lowest nozzle gap 0.941 mm, nothing corrected,
Ready; after levelling it converges with the nozzle over 1 mm clear).
Fix round 1: `travel_guard.rs`
`z_tilt_correction_move_must_clear_the_bed_under_the_parked_nozzle` (the
review's layout refused; the named `scan-height` 5.75 with a 10.5 mm
calibration loads and 5.74 does not; the named `max-correction 0.42`
loads), `the_correction_bound_peaks_where_the_bed_under_the_nozzle_is_highest`
(fixture: 0.695 at a probe point, 1.94 loads, 1.68 refused naming 1.7;
the real limits 1.39), `a_guard_slope_remedy_names_what_the_slope_rule_also_needs`;
`ztilt_eddy.rs`
`the_correction_move_clears_the_bed_where_the_homing_point_is_far_from_the_pivots`
(the review's layout with `max-correction 1`: `scan-height 2` refused
naming 3.38 and a 5.76 mm calibration; there 97 % of the worst allowed
first-round tilt, 0.97 mm at a screw, converges in one round, no guard
stop, lowest nozzle gap 1.083 mm against the predicted 3.38 - 0.97 x 2.375
= 1.076; at `scan-height 2` without the rule the same tilt put the nozzle
0.295 mm into the bed and the correct geometry was undone with a message
blaming the pivots).

Not covered by a test: a racking past the guard's cover. Beyond the
cover nothing is promised (slice 2's oblique tests show the nozzle going
into the bed just past it); the config check keeps the firmware's own
racking inside it, and a bed tilted by hand beyond it is the guard's
documented limit. Hardware: hwtest 300.


## Decisions needed from the user

1. **After a guard stop at speed (no decelerating stop exists).**
   (a) full `probing speed`; X/Y stay homed only when the stop speed is at
   most a keep-homed speed (50 mm/s until hwtest 2 measures it), else X/Y
   are unhomed; (b) cap guarded travel at that speed so a stop always keeps
   X/Y; (c) always keep X/Y homed; (d) a decelerating stop in firmware (wire
   change, `SCHEMA_HASH`, later bean). **Recommend (a):** no cost when
   nothing stops, and a stop means hand levelling anyway. *Does not block:*
   built as a constant, changed cheaply.
As built in slice 2 (names and default still to confirm): `probing {
guard-height <mm> | "off"; guard-slope <percent> }`, default the distance
rule (a) and 2.5 %, on by default with `"off"` (4 (a)).
User direction for 2-4 (2026-12-06): the guard is settable in two forms,
a slope in percent the guard must cover and a distance (stop when the
reading comes closer than it); a slope the geometry cannot cover at the
configured `scan-height` is refused at load with the `scan-height` that
would cover it; with both given the larger distance wins (proposed; see
"Config surface"). The names, units and defaults below are still
PROPOSED; options that assumed a single `guard-height` are kept for the
record.

2. **Name and place of the setting.** (a) `probing { guard-height }`;
   (b) `eddy-probe { travel-clearance }`; (c) `probing { min-clearance }`.
   **Recommend (a):** a calibrated height beside `scan-height`, the other
   eddy probing height. *Does not block slice 1* (no knob); blocks slice 2.
3. **Default guard height.** (a) `min(1.0, (scan-height - D) / 2)` per
   procedure; (b) a fixed 1.0 mm, refusing configs where it does not fit
   below `scan-height - D - 0.25`; (c) a fraction of the calibration range.
   **Recommend (a):** every config that loads today keeps loading and no
   accepted bed trips it. *Does not block:* a constant.
   With the user's direction (handoff "Fix round 1"): **recommend** the
   distance default (a) together with a slope default of 2.5 %, the
   larger per move: every config that loads today still loads (the
   Ender's X/Y moves need g 1.145 at 2.5 %, its descent 1.186, below its
   1.25 limit), and the Ender gets real cover in every direction (contact
   on its +X side is possible from 2.13 % with the bed tied to Z 0 at the
   homing point, so a 2 % default would leave a band of slopes there that
   the nozzle can reach).
4. **On by default, and can it be turned off?** (a) on, `"off"` allowed;
   (b) always on; (c) opt-in. **Recommend (a):** protection by default, a
   way out for beds with magnets or screws that read as close. *Does not
   block slice 1* (always on there).
5. **An erroring or stale coil stream during guarded travel.** (a) machine
   fault, as in homing (the device latches it); (b) a refusal (needs the
   host to clear a latched device fault itself). **Recommend (a):** existing
   behaviour, no new fault-clearing path. *Does not block.*
6. **Which travels are guarded.** (a) all low travels: measure_bed's X/Y
   (slice 1), the Z descent, Z tilt's re-home travel, eddy homing's move to
   `xy-position` (slice 2); (b) only measure_bed's X/Y. **Recommend (a):**
   same helper, each one a place a badly-out bed meets the nozzle. *Does
   not block slice 1.*
7. **Switch probe.** (a) not now, draft bean; (b) slice 4, opt-in;
   (c) slice 4, on by default. **Recommend (a):** a nozzle switch only sees
   contact, and false triggers at 200 mm/s are unmeasured. *Does not
   block.*
8. **Travel clearance rule with the guard on.** (a) drop it for the eddy
   path (slice 3), close ksk-yieg's eddy half; (b) keep it as a second line
   of defence. **Recommend (a):** the guard covers what it protected, and
   lower scan heights read better. *Does not block slices 1-2.*
   As built in slice 3: (a) in its conservative form, dropped only where
   `guard-slope` covers the racking's slope over the pivots (the guard
   does not cover every racking a config can allow); the user confirms
   the form ("As built: slice 3"). Fix round 1 adds a load-time bound on
   Z tilt's correction move for the whole eddy path ("The correction
   move"); the alternative, a Z lift before correcting, is not built.

None blocks slice 1: it is built on recommendations 1, 3, 5 and 6 as
constants and fixed behaviour that later slices or a one-line change
adjust.
