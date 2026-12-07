# Handoff: ksk-3mdo, eddy travel guard slice 1

Bean ksk-3mdo (child of ksk-qu3e). Design: `docs/eddy-travel-guard-proposal.md`
(PROPOSED; this slice is its "As built: slice 1" section). Workspace
`../kiseki-ws-eddy-guard-s1`, bookmark `eddy-guard-s1`, on top of
`eddy-travel-guard` (20188e88, the design commit, not landed).

## What is built

`kiseki-machine` only. No firmware, wire, evaluator or config change;
`SCHEMA_HASH` unchanged.

- **`crates/kiseki-machine/src/guard.rs`** (new):
  - `Inner::guarded_travel(op, to, speed, offset, scan_height, g)`: the eddy
    trigger at the guard height (`EddyProbe { above: true, threshold:
    data_of_freq(map.freq_at(g)), count: trigger-samples }` on the probe's
    device, as eddy Z homing builds it); `plan_guarded` plans the straight X/Y
    move as `move_toolhead` does (limits, trapezoid, exact `target_for`
    targets, segments of `target - raw`, mirror end checked on target,
    queue-depth check), leaving motors that do not change microstep out of
    the group; the run goes through `Inner::run_triggered` (homing's group
    run, factored out of `triggered_sampled`); clock-quality refusals
    retried 3 times.
  - Outcome mapping: `Triggered`, `AlreadyTriggered`, and `StopUnconfirmed`
    with every motor finished = guard stop; `NotTriggered` at the planned
    end = done; ended early = halted-device fault; `Fault` (eddy error,
    stale, keepalive), other `StopUnconfirmed`, `StoppedAtDeadline`, abort,
    any host error after arming = machine fault; `EddyProbeNotReady` at arm
    = refusal, nothing moved. A member whose device position at the start
    differs from the host's = fault.
  - `guard_stop_handle`: record, stationary reading (`settle-ms` + one
    `dwell-ms`), Z up by `scan-height - g + GUARD_LIFT_MARGIN` (1 mm)
    clamped to `position-max`, axes driven by the stopped motors unhomed if
    the planned profile's speed where they stopped exceeds
    `KEEP_HOMED_SPEED` (50 mm/s), refusal `MachineError::Probe` containing
    `GUARD_STOPPED` ("travel stopped by the eddy travel guard").
  - Public: `GuardStop`, `GuardReading`, `guard_height`, the three
    constants; `Machine::guard_stop()`.
- **`probe.rs`**: `measure_bed`'s X/Y leg for `BedProbe::Eddy` calls the
  guard with `g = guard_height(scan-height, depth)`; `bed_probe` (now
  `&mut self`) clears the record when a procedure starts.
- **`ztilt.rs`**: a guard stop counts as "the tilt grew" (undo and pivot
  hint after a correction).
- **`sim.rs`**: `SimPrinter::nozzle_gap`, `min_nozzle_gap`,
  `reset_min_nozzle_gap` (gap under the nozzle, tracked in the eddy height
  closure at every simulated sample).

## Deviations from the proposal

1. Lift always `scan-height - g + 1` from the travel Z (the proposal's
   step 3); its example "Z lifted to 5.04" is "Z lifted to 6" on the fixture.
2. Only the axes the stopped motors drive are unhomed (CoreXY: X and Y;
   cartesian: the travelling ones).
3. Bed already within `g` at arm: handled as a guard stop at the start
   (record, reading, lift), message "the bed was already within ...
   nothing moved in X/Y".
4. The message adds the stop latency "(N ms after the trigger)" (for the
   hwtests); `GuardStop` carries more fields than listed.
5. `no_false_stop_on_a_normal_bed` compares the mesh with the simulated bed
   (worst 1.1 µm), not with an unguarded run (no off switch in slice 1).
   `local_guard_stop` runs at the fixture's 100 mm/s, so X is unhomed
   there; "position kept" is checked as host motor positions vs the
   simulator's. Its stop latency is 2.6 ms, not one motion tick: the
   trigger tick is the sample's mid-conversion stamp.
6. Behaviour change (decision 5 (a)): a coil failure **during the travel**
   faults the machine; before, the same failure surfaced at the reading as
   a refusal. Z tilt after a correction then keeps the corrections applied
   and Z unhomed (as for any fault in a run), where before it undid them.
   Three existing tests were adjusted to keep testing failures **at the
   reading** (inject inside it): `probe.rs`
   `eddy_probe_point_failures_at_the_point`, `ztilt_eddy.rs`
   `eddy_stream_stale_or_erroring_during_a_pass` (expected texts now the
   reading's own: "(first Some(Bus))", "(first Some(Status"); Silent now
   ends at the next point's arm refusal, "no eddy probe sample, or no fresh
   error-free one"), and `no_path_after_a_correction_goes_below_the_homed_approach_floor`
   accepts "Z is no longer homed" (the fault wording) besides "Z is not
   homed". Its safety assertion (coil never below the floor) is unchanged
   and passes.
7. Two extra tests: `far_readings_during_the_travel_are_ignored`,
   `guarded_travel_cost`.

## Choices for the user

- Guard height `min(1.0, (scan-height - D) / 2)` per procedure (decision 3
  (a)); no setting (slice 2). Trident fixture 1.0 mm, Ender 0.75 mm.
- Full probing speed; X/Y keep their homed state only after a stop at or
  below 50 mm/s (`KEEP_HOMED_SPEED`, decision 1 (a)). Ender (50 mm/s)
  keeps them; the Trident (200 mm/s) and the Ender test fixture (100 mm/s)
  must re-home after a stop.
- Only the axes the stopped motors drive are unhomed (deviation 2).
- Z lift after a stop: `scan-height - g + 1` mm (fixture: to Z 6),
  clamped to `position-max`, with a note when it cannot lift.
- Coil error or stale stream, lost keepalive during the travel: machine
  fault, as homing (decision 5 (a)), including mid-Z-tilt after a
  correction (corrections stay, Z unhomed) — deviation 6.
- Device refusing to arm (no fresh coil sample): a refusal with nothing
  moved; Z tilt treats it as a sensor error (no pivot hint).
- Already within `g` at the start: a refusal handled as a guard stop
  (deviation 3).
- The refusal message (example in `docs/user/06-running-kiseki.md`):
  names the point, coil and nozzle X/Y at the trigger, `g`, the bed height
  relative to the homing point, the stop X/Y and latency, the reading at
  the stop, the lift, "Level the bed by hand first", and which axes to home.
- `GuardStop` is kept until the next probing procedure starts and is public
  through `Machine::guard_stop()` (not exposed in the API or CLI).
- Only the X/Y travel of `measure_bed` is guarded; the Z descent to
  `scan-height`, Z tilt's return travel and eddy homing's move stay
  unguarded until slice 2. No switch-probe guard; the travel-clearance
  config rule unchanged.
- **The Ender's +X side is not protected (review finding 1; added in fix
  round 1).** The remedy is open; options and numbers under "Fix round 1",
  finding 1 below. Recommendation: the user's two-form setting (slope or
  distance, larger wins) with a 2.5 % default slope and a load-time
  refusal naming the `scan-height` that would cover the slope.
- No off switch in slice 1: a bed whose clips, screws or magnets read
  closer than `g` can no longer be probed at all until slice 2 (before
  this branch it could).
- The arm decision is taken on the device's latest sample only (one noisy
  sample past `g` at the start is a guard stop at the start; one erroring
  sample a refusal); proposal "Reading validity while moving".
- After a guard stop inside Z tilt the messages say "Z stays homed" while
  X/Y may be unhomed (two statements the user must combine).

## Tests

`crates/kiseki-machine/tests/eddy_guard.rs` (virtual time, 11):
`bed_beyond_scan_height_stops_the_travel` (Trident, nozzle leading on a
3.5 % slope that would crash: lowest nozzle gap 0.277 mm vs bound 0.173),
`ender_guard_stop_keeps_xy_homed` (Ender + Eddy USB, 50 mm/s, X/Y homed,
G28 X correction 0.00000 mm), `local_guard_stop`,
`z_tilt_mesh_probe_at_are_guarded` (incl. the undo after a correction),
`no_false_stop_on_a_normal_bed` (bowl + twist + bumps, noise: Z tilt and 5x5
mesh, no stop, mesh vs bed 1.1 µm), `stream_error_or_stale_mid_travel_faults`
(Bus, Amplitude, Silent), `probe_device_lost_mid_travel` (EBB36 muted:
keepalive fault), `already_close_at_the_start_is_refused`,
`guard_stop_record_for_dscn`, `far_readings_during_the_travel_are_ignored`,
`guarded_travel_cost`. Unit tests in `guard.rs`: `default_guard_height`,
`speed_along_a_trapezoid`, `marker`.

## Measured in the simulator

- Cost of a guarded travel over the plain move: **104 ms** (Trident
  fixture, 160 mm at 200 mm/s; estimate was 0.15-0.25 s): readings
  347 ms, plain travel 970 ms, guarded probe 1421 ms. 5x5 mesh about
  +2.6 s; Z tilt about +0.3 s per round.
- Stop latency (trigger tick to stop): relayed 3.7 ms (Trident EBB36 and
  Ender Eddy USB), local 2.6 ms. Stop path 0.73 mm at 200 mm/s, 0.19 mm at
  50 mm/s, 0.26 mm at 100 mm/s.
- Coil faults mid-travel stop X/Y within 1.3 mm (error) and 5.2 mm
  (stale); the EBB36 muted: 9.3 mm (keepalive).

## Check results (in this workspace, final state)

- `cargo test-quick`: 2093 tests run, 2093 passed, 39 skipped (100.5 s).
- `cargo test --workspace --doc`: 2 passed, 0 failed.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- Slow tests of the touched areas (gate profile): `reading_frozen_just_above_the_trigger_stops_above_half_the_trigger_height`,
  both `noise_near_the_tolerance_never_reads_as_divergence`,
  `switch_probe_at_a_nonzero_homing_position`,
  `eddy_stream_stale_or_erroring_during_a_pass`,
  `no_path_after_a_correction_goes_below_the_homed_approach_floor`,
  `trident_home_z_tilt_mesh_and_a_heated_print`,
  `trident_eddy_home_z_tilt_mesh_and_a_heated_print`: 8 passed.
- Not run (not touched): firmware and web blocks, Miri, `test-gate`,
  `test-realtime`.

## Untested

- Everything on hardware (hwtests 292 to 295: the Ender stop, abrupt stops
  at speed keeping steps, readings while moving, the CAN relay).
- The keep-homed speed is a first-principles estimate (hwtest 293).
- Clock-quality retries and `EddyProbeNotReady` in the guard are exercised
  only through the existing paths (the Silent case hits the arm refusal);
  no dedicated test for the clock retries.
- Abort during a guarded travel (maps to the abort fault as homing; no
  dedicated test).

## What remains

- Slice 2 (ksk-hmok), slice 3 (ksk-ipvt), draft ksk-rzdb; ksk-dscn builds
  on `GuardStop`.
- New beans: ksk-od7d (cut the per-travel overhead), ksk-rych (name the
  device fault when a coil fault latches between arm and queue).
- The user's decisions 1-8 of the proposal are still open.

## Commits

`jj log -r 'eddy-travel-guard..eddy-guard-s1'`: the code commit (change
kpysuvzn) and the docs/beans commit on top of it.

## Fix round 1 (review `review-ksk-3mdo.md`)

Workspace `../kiseki-ws-eddy-guard-s1`. The chain was rebased onto `main`
first; every change is squashed into the commit it corrects (code into the
code commit, the proposal's design sections into the design commit, the
rest into the docs commit). No commit of its own.

### Per finding

1. **Ender nozzle-leading side (should-fix): reproduced** (the reviewer's
   2.6 % case: guard stop after the nozzle was 0.294 mm into the
   simulated bed, X/Y homed; 2.2 % at X235: no stop at all, nozzle
   0.085 mm in, the measurement succeeds). No behaviour change (the remedy
   is the user's). Done:
   - test `ender_nozzle_leading_covered_slope_is_g_over_the_lead`: the
     covered slope `g / (L + stop path)` (1.87 % in the simulator) pinned
     from both sides with the bed knocked after homing: 1.75 % stops with
     the nozzle 0.047 mm above the bed (predicted 0.047), 2.0 % lets it
     0.055 mm in (predicted -0.053);
   - test `known_limit_ender_nozzle_leading_meets_the_bed` (named as a
     known limit): the two cases above with the bed tied to Z 0 at the
     homing point; a remedy has to change it;
   - the limit per printer and direction with the formula in the proposal
     ("Coverage by direction", and a pointer from the bounds paragraph:
     the "1.6 %" figure is right as the covered slope toward +X (`(g -
     0.1)/(L + d)` = 0.65/40.55), but toward +X the guard cannot fire
     below 2.26 % with the bed tied to the homing point, so it protects
     nothing there); in the user guide 06 (per printer, per direction,
     the formula; replaces the vague sentence); host-architecture,
     status;
   - hwtest 292 (ksk-9zmt): Part B, the nozzle-leading side (B1 the stop
     with the bed moved after homing at about 1.2 %, nozzle clearance
     expected 0.75 - 40.2 s, about 0.27 mm; B2 the known limit after
     re-homing Z, no stop expected, no contact at that slope).
   - **"X/Y still reported homed after the nozzle touched the bed": not a
     bug on its own.** The host has no signal of the contact; the homed
     state follows the documented stop-speed rule (stopped at 50 mm/s);
     the simulator models no collision, so no step was lost there. On
     hardware a drag could lose steps; that is a consequence of the
     uncovered band, which the remedy removes. Not changed.

   **Remedy options (choice for the user).** Notation: `L` the nozzle's
   lead over the coil along the travel (`-offset . u`), `d = v x 11 ms`
   (stop path, hardware latency estimate), `c` = 0.1 mm clearance, `S`
   = `scan-height`, `D` the procedure's depth (1 on both), `R` the
   coil's reach from the homing point in that direction. Covered slope
   `s_cover = (g - c)/(L + d)`; the guard fires inside the range only for
   `s >= (S - g)/R`; with the bed at Z 0 under the coil's homing point the
   nozzle can meet the bed only from `S / R_nozzle` (Ender +X: 2.5/117.5 =
   2.13 %). A distance `g` must stay `<= S - D - 0.25` (an accepted bed
   is at least `S - D` under the coil), and `S + D` within the
   calibration (`h_hi` 5 on both).

   | | Ender +X (L 40, d 0.55; worst diagonal L 41.2) | Trident fixture -Y (L 20, d 2.2) |
   |---|---|---|
   | today, g = min(1, (S - D)/2) | g 0.75: covers 1.60 %; fires from 2.26 %; contact possible from 2.13 %: **no protection** | g 1.0: covers 4.05 %; fires from 2.0 %: protected up to 4.05 % |
   | (A) g raised to the window limit `S - D - 0.25` | g 1.25: covers 2.84 %, fires from 1.61 %: protected to 2.84 %; margin to an accepted bed only 0.25 mm (more false stops on clips and bumps) | g 1.75: covers 7.4 % |
   | (B) the user's direction: slope `s` -> per travel `g = s (L + d) + c`, distance setting, larger wins, load refusal naming the `S` that covers `s` (`S >= g + D + 0.25`, worst direction) | 2.5 %: g 1.11 (+X) / 1.14 (worst), loads at S 2.5, protected to 2.5 %; 3 %: g 1.32 / 1.35, needs S 2.6 / 2.65; 5 %: g 2.13 / 2.19, needs S 3.4 / 3.45; most at S 4 (window top): 6.3 % | 2.5 %: g 0.66 (the distance default 1.0 wins); 3 %: g 0.77; 5 %: g 1.21; S 3 covers up to 7.4 %; most at S 4: 11.9 % |
   | (B) with the user's example distance 1.5 mm | needs S >= 2.75; covers 3.45 % on +X | covers 6.3 % |
   | (C) travel higher where the nozzle leads (`S + s* L`) with a guarded descent at the point (slice 2's guarded Z move) | any slope within the calibration: 5 % adds 2.06 mm (coil at 4.56 < 5); costs a Z move per point | 5 % adds 1 mm |
   | (D) slower approach | does not help: `d` is 0.55 of 40.55 | |
   | (E) document only (this round) | the limit stays | |

   **How the two settings combine:** per travel the larger distance of
   the two wins (the slope term uses that travel's own `L`, 0 when the
   coil leads, so only nozzle-leading travels pay for it); the load check
   uses the worst direction (`L = |offset|`). **Default:** today's
   distance rule plus a slope of 2.5 %: every config that loads today
   still loads (Ender worst g 1.14 against its 1.25 limit) and the
   Ender's +X side gets cover up to 2.5 % (a 2 % default would protect
   nothing there with the bed tied to the homing point, since contact
   starts at 2.13 %). **Recommendation: (B)** with that default, in slice
   2 (ksk-hmok, where the user's direction is recorded); (C) only if a
   printer needs more than its window allows.

2. **Branch behind `main` (should-fix): done.** Rebased the three
   commits onto `main` 81afe167 with no conflict (the accelerometer
   plant in `sim.rs` and the nozzle tracker merged cleanly); no conflicted
   commit. hwtest numbers 292-295 are still free on `main` (it stops at
   291): unchanged. Re-measured after the rebase and this round's
   changes: cost per travel 105 ms (was 104: 1 ms is the new position
   reads before the arm); stop latency relayed 3.7 ms, local 2.6 ms
   (unchanged); stop path 0.73 mm at 200 mm/s; lowest nozzle gap on the
   3.5 % slope 0.258 mm (was 0.277: finding 7), bound 0.173; mesh
   against the bed 1.0 µm (was 1.1); coil faults mid-travel stop within
   1.1 mm (error, was 1.3) and 5.0 mm (stale, was 5.2), keepalive
   9.3 mm. Docs corrected (proposal "As built", beans ksk-3mdo, ksk-od7d).
   The rebase also moved the `eddy-travel-guard` workspace's empty
   working-copy commit along with the design commit (jj rebases
   descendants); that workspace may need `jj workspace update-stale`.
3. **Coil already erroring when a probe starts (should-fix): covered.**
   Not timing-dependent for a coil already erroring: the device decides
   at the arm from its latest sample (`motion.rs:921-937`): an error, or
   no fresh sample within the stale bound, is `EddyProbeNotReady`. Tests
   `coil_already_erroring_when_a_probe_starts_is_refused` (Bus,
   Amplitude: refusal "refused to arm ... nothing moved", no X/Y step,
   Ready, homed, no guard record) and
   `coil_already_erroring_before_a_z_tilt_pass_is_refused` (Bus,
   Amplitude, before the first pass and after a correction: Z tilt's
   sensor-error path, nothing corrected or every correction undone, no
   pivot hint, Ready, homed). The other side (first erroring sample after
   the arm) is `stream_error_or_stale_mid_travel_faults`; the sub-window
   between arm and queuing (generic message, ksk-rych) has no test (no
   simulator hook at the arm); the proposal states what decides it.
4. **Start-position check after the travel (minor): fixed in code.**
   `guarded_travel` now reads every member's position before arming and
   faults with nothing moved if it differs from the host's or is moving
   (as `prepare`); the check after the run stays. Doc reworded. No
   dedicated test: the simulator has no way to move a motor behind the
   host's back (a device reboot also breaks the session first).
5. **"Any host error after arming" (minor): doc fixed** (proposal "As
   built", host-architecture): every host error from `trigger::run` other
   than the clock refusal and `EddyProbeNotReady` faults, including
   pre-arm ones; conservative, as homing. Behaviour unchanged.
6. **Single-sample decision at arm (minor): documented** (proposal,
   reading-validity table and the paragraph under it; a choice for the
   user above). Behaviour unchanged.
7. **Nozzle-gap tracker only at coil samples (minor): fixed.** In virtual
   time `reset_min_nozzle_gap` starts a 100 µs event chain (one G0 motion
   tick) that samples the nozzle gap whatever the coil does (also while
   it is silent); the coil-sample tracking stays; doc comment says so.
   Re-measured: 0.277 -> 0.258 mm (the old figure was 0.019 mm
   optimistic); the Ender figures are from the new tracker.
8. **User guide sentence (minor): replaced** with the per-printer,
   per-direction limit and the formula (06).
9.-14. **Notes.** 10: comment added in `guard.rs` tying the unhoming
   rule to the two kinematics kinds. 13: the missing choices added
   above. 14 (assert one instant still reaches "Z is not homed"): not
   done (optional; would need counting instants in a slow test). 9, 11,
   12: nothing to do.

Also, from the user (2026-12-06): the guard is to be settable as a covered
slope or a distance. Recorded in ksk-hmok (title and body) and in the
proposal ("Config surface", decisions 2-4: direction given, names still
PROPOSED).

### New tests

`eddy_guard.rs`: `ender_nozzle_leading_covered_slope_is_g_over_the_lead`,
`known_limit_ender_nozzle_leading_meets_the_bed`,
`coil_already_erroring_when_a_probe_starts_is_refused`,
`coil_already_erroring_before_a_z_tilt_pass_is_refused` (15 in the file).

### Checks (final state, once each)

- `cargo test-quick`: 2142 run, 2142 passed, 39 skipped (148.1 s).
- `cargo test --workspace --doc`: 2 passed, 0 failed.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check`: clean.
- Slow tests of the areas (gate profile): the 8 listed above under
  "Check results": 8 passed.
- Not run: Miri, `test-gate`, `test-realtime` (not touched), firmware and
  web blocks (nothing they build changed).

### Commits

On `main` 81afe167 (`eddy-guard-s1` on the tip), none conflicted: design
465e1eea (change lmxnrokk, bookmark `eddy-travel-guard`), code 42d1f004
(change kpysuvzn), docs and beans: change wylyzyrw (this note; its commit
id changes with every squash, see `jj log -r eddy-guard-s1`).
