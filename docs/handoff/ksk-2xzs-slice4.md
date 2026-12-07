# Handoff: resonance slice 4 (ksk-wrp4), part 1 of 2: the machine layer

Status: **the machine layer is built and tested on the simulator.** The
API, daemon and CLI surfaces, the docs (proposal "As built", host
architecture, user guide, status) and the hwtest beans are **not done**.
I stopped there because my context ran out; the next agent picks up from
the list under "What remains". Nothing here has run on hardware. Nothing
can, until slice 5 (the chip firmware) exists.

Workspace `../kiseki-ws-resonance-run`, bookmark `resonance-run`, on `main`
63a12cbaa73c.

## What is built

* `crates/kiseki-machine/src/excite.rs` (pure). It holds the schedule, the
  bounds and the emission.
  * **The schedule.** Knots sit at the half periods of a linear chirp
    (phase `f_min t + r t²/2 = k/2`, `r` = 2 Hz/s). The acceleration is
    linear between knots. Even knots carry `env · a(f)`; each odd knot is
    the τ-weighted mean of its neighbours (see "Deviations").
  * **The closing.** Four pieces `A1, 0, A2, 0` end at exactly zero
    velocity and zero displacement (`close_pieces`).
  * **The stop.** `stop_after(k)` ramps M to 0 over one period from knot
    k, then two pieces `A, 0` zero the velocity.
  * **Exact figures.** `extent`, `peak_velocity`, `peak_accel` and
    `segment_rate` (the most pieces in any 100 ms window) are computed
    exactly from the schedule.
  * `preflight(Plan)` gives every refusal with its message.
  * `emit_interval` sends a moving motor one cubic per piece through the
    new `MotorGen::add_cubic`. A standing motor gets a constant through
    the ordinary merging path.
* `trajectory.rs` has `MotorGen::add_cubic` (merging off, anchored like
  every segment; the last chunk is left open).
* `queue.rs` makes the excitation the queue's exclusive source.
  * `Engine::excite` holds it; `Engine::active()` counts it.
  * `step()` branches to `step_excite`, which uses the same start, send,
    pump, probe, measure and `run_done` as any run, with `commit_excite`
    in place of the window commit.
  * `commit_excite` commits whole knot intervals that start within the
    250 ms horizon. A stop request is applied at the next commit, from the
    first uncommitted knot.
  * The last interval closes at rest. Normally it lands on the start
    position; after a stop, on the whole microsteps nearest the end.
  * An abort with no halt pending becomes the excitation's stop (no
    fault). A halt faults as for any motion, and `drop_queue` clears the
    excitation.
  * A move found in the window during the excitation is a fault (a bug
    guard).
* `machine.rs` has `Inner::measuring`. `require_ready` refuses every
  motion command while it is set; `MachineError::Resonance` is new.
* `measure.rs` has `Machine::resonance_check` and
  `Machine::resonance_measure`, with `MeasureRequest`, `MeasureCheck`,
  `MeasureProgress` and `MeasureResult`. The run goes:
  1. Pre-flight under the lock.
  2. Configure the accelerometer and start the stream for sweep + 1 s +
     5 s, at most 120 s.
  3. Set `measuring`, held by a guard that on every exit sends
     `accel_stop` (best effort), asks the excitation to stop and clears
     the flag.
  4. 1 s settle at rest.
  5. Install the excitation.
  6. Poll every 50 ms. The excitation stops on: the stream ending (bus
     error, time limit, trigger armed, not configured, new stream), the
     sensor silent for 500 ms, or lost samples above 1 % of the sweep. A
     machine fault ends the run.
  7. Take the last batches and stop the stream.
  8. Build the recording. There is one timing fit per stretch between
     FIFO overflows (`AccelStream::fit_range`, new in `kiseki-host`); the
     flagged batch is dropped, which leaves a gap. Times are the run's
     print time; the commanded value is `Schedule::accel_at(t)`.
  9. `resonance::analyse`. On CAN above the known-fit share, the
     lost-sample and fault messages get the decision 11 remedy.

## Waveform and its error bound

* The commanded acceleration is piecewise linear and continuous.
  Velocity and position are continuous (C2).
* `|a| ≤ a_cap` by construction: the knots are ≤ a_cap, odd knots are
  means of even ones, and the closing and stop pieces are ≤ a_lo/2.
* The sweep ends at rest exactly at the start. The schedule's residue is
  float noise, set to 0. On the device the end is the closing segment's
  d1 rounding, under 1e-3 µstep (tested).
* **The device position against the ideal: < 3·10⁻⁴ µstep**, derived from
  the fixed-point format. Bitlen `b` of `n` gives `f1 = b+12`,
  `f2 = 2b+12`, `f3 = 3b+12`.
  * The d1 rounding at the end is below `n·2^-(f1+1) < 2^-13`.
  * The carry-in from the previous segment's end is below `2^-13`.
  * The interior d2 term is below `n²/8·2^-(2b+13) < 2^-16`.
  * The interior d3 term is below `2^-17`.
  * This replaces the proposal's 8.3·10⁻⁴. Tested at < 3e-4 through the
    evaluator over a 20 to 50 Hz sweep with a drifting grid.
* The host mirror is the queue's own: the same integers, and `run_done`
  checks the device position against the mirror.

## Bounds, figures and the tests that hold them

| bound | figure | test |
|---|---|---|
| acceleration law | `min(max(75 f, min(1000, a_cap)), a_cap)` | `the_acceleration_law_is_defined_for_every_cap` |
| \|a\| ≤ a_cap | peak 6000 in the 5 to 130 Hz sweep; device-executed peak ≤ 6000.6 | `the_sweep_is_continuous...`, `excitation_runs_at_its_frequency` |
| lobe, peak velocity | `M/(24f²)` (14.8 µm at 130 Hz), `M/(8f)`, within 2 % / 5 % | `steady_lobes_have_the_designed_size` |
| minimum amplitude | Ender (500, 80/mm): refused, "above 40.8 Hz ... at least 5070 mm/s² ... or measure up to 40 Hz"; 6000 gives 1.18 µstep; Trident (3000, 160/mm) 1.18 µstep | `the_minimum_amplitude_refuses_the_ender_defaults`; end to end with `max_accel` 500 in `excitation_limits_checked_before_moving` |
| band | `5 ≤ f_min < f_max ≤ min(150, rate/4)`; a run only narrows the config | unit + e2e |
| travel | the exact extent plus a 3 mm margin within the axis limits; the ramp drift is about 2.5 mm at 5 Hz and is included | unit + e2e (`x = 1`) |
| velocity, step rate, stepper max-accel | the planner's `STEP_MARGIN` (0.995), not the proposal's 5 % | unit |
| segment rate | ≤ `2f + 50` per second (the proposal's `max(2f, 50)` was wrong for 12.5 to 25 Hz); 260/s at 130 Hz against 384 (`QUEUE_FILL·depth/min_queue_time` from `seg_rate_limits`, with the CAN link model minus the stream's share on the same bus) | unit; e2e: `min_buffered[main] ≥ 0.1`, `below_guarantee == 0` over the full sweep |
| frequency | local frequency of the executed acceleration within 0.5 % at 10, 40, 100 and 130 Hz | `excitation_runs_at_its_frequency` |
| stop | after a stop request: ≤ 0.25 + τ (the interval under way) + 2τ (ramp) + 2·max(τ, 25 ms) (zeroing): **0.75 s at 5 Hz, 0.31 s at 130 Hz** (corrects the proposal's 550/262 ms, which left out the velocity zeroing) | unit `a_stop_ramps_down...`, e2e `abort_mid_sweep_stops_at_rest`, `a_sensor_bus_error_stops_the_sweep` |
| alignment | stream fit error (period + spread) + sensor and motor clock-model uncertainty: 1.45 ms seen; samples shifted ±3 ms leave the mode within 3 % | `the_result_is_insensitive_to_the_alignment_bound` |

## Exit paths as built

| event | motion | stream | result, machine |
|---|---|---|---|
| success | returns exactly to the start | stopped | Ready, homed, position equal to before; shapers untouched |
| `machine.abort` | stop tail, at rest ≤ 0.75 s; position kept | stopped | `Resonance("aborted; ... at rest ±x mm ...")`, Ready, homed, no fault |
| emergency stop (`halt`) | devices halted at once | the device stops it on halt | `Faulted`; the queue and the excitation dropped |
| device fault, or clock model too poor at the run's start | the machine faults | the device stops it | `Faulted("... during the measurement: ...")`, with the CAN rate remedy when the rate is above the known fit |
| bus error, stream ended, sensor silent 500 ms, lost > 1 % | stop tail, at rest | stopped | `Resonance(reason ...)`, Ready |
| garbage (stuck) | runs out | stopped | analysis refusal ("do not follow") |
| client disconnect, host loss, daemon restart | not built here (daemon) / the device's host-loss timeout halts; the stream ends at its own limit (≤ 120 s) | | untested here |

Shapers are never read or written by the measurement, on any path
(grep: no `shaping` access in `measure.rs`, `excite.rs` or the
`commit_excite` path; `Run::shape` stays `None`).

Exclusion: `Inner::measuring` is set from the stream start to the end.
`require_ready` refuses `queue_move`, `queue_dwell`, `queue_action`,
`move_to`, `force_move`, `home`, Z tilt, probe, mesh, eddy calibration and
`stop_motion`. A second measurement is refused ("already running"). Homing
and force-move first wait for the queue to empty, so they block until the
excitation ends and are then refused. `begin_drain` (M400) only adds an
action that fires during the run.

## Real-time `--sim`

Not refused up front. The sensor sees no motion, so the measurement ends
in the analysis's "do not follow the motion" refusal. A stuck sensor
stands in for this case in the tests (`a_stuck_sensor_is_refused`); a
real-time `--sim` run itself is **not tested**.

## Deviations from 3.5, 4 and 5

1. **Odd knots are the τ-weighted mean of the even ones.** The plain
   per-knot `M_k` drifted 48 mm over the full sweep, because the ramp left
   a DC knot velocity. With the mean, every even knot is at velocity 0
   exactly, and the drift is about 2.5 mm, from the ramp at 5 Hz.
2. **Closing.** Four exact pieces bring the axis back to the start
   instead of `close_at_rest` followed by `move_to`.
3. **Stop bound.** 0.75 s at 5 Hz and 0.31 s at 130 Hz, not 550 and
   262 ms: the stop also zeroes the velocity.
4. **Segment rate.** At most `2f + 50`, not `max(2f, 50)`.
5. **Error bound.** < 3e-4 µstep, not 8.3e-4.
6. **Step-rate margin.** 0.995 (the planner's), not "less 5 %".
7. **Settle.** 1 s of stream at rest before the excitation.
8. **Section 5 test shortcuts.** `excitation_limits_checked_before_moving`
   holds the Ender case as a unit test; no simulated Ender carries an
   accelerometer. `rotated_sensor_and_rate_error` is merged into
   `measure_finds_two_axis_modes`. `measure_low_damping`,
   `measure_low_mode`, `bed_slinger_y_on_the_toolhead_is_refused`,
   `dropped_samples`, the random-data case of `garbage_data`, the
   non-white-noise coherence case of 13.3, host loss and daemon restart
   are **not written**.
9. **`suggestion_reduces_ringing` is written but ignored.** The shaped
   result is 0.27 of unshaped, against the required 0.2 (bean ksk-qtza).
10. **No CAN-only check.** No simulated printer drives X/Y over CAN, so
    the queue-floor test runs on the USB mainboard. The CAN link model
    enters the pre-flight's segment capacity through `seg_rate_limits`.

## Choices for the user

* **Names.** `Machine::resonance_check` / `resonance_measure`, and
  `MeasureRequest` with fields `axis`, `accel`, `f_min`, `f_max`,
  `max_accel`.
* **Defaults and limits.**
  * The settle is 1 s.
  * The stream asks for the sweep + 6 s.
  * The sensor counts as silent after 500 ms.
  * The excitation stops early when lost samples exceed 1 % of the
    sweep.
  * The travel margin is 3 mm.
  * The closing and stop pieces stay at or below `min(1000, a_cap)/2`.
* **End position.** After a stop the head is left where the stop put it
  (reported in mm); after success it is back at the start.
* **Messages.**
  * Pre-flight: the minimum-amplitude message (it names the frequency
    reached and the cap needed), "may only narrow", "may only lower",
    "move the toolhead towards the middle first", "lower the frequency
    range" for the segment rate.
  * The run: "... the excitation stopped at N Hz and is at rest ±x mm
    from where it started (position kept, no result)".
  * The CAN remedy: "set resonance-test sample-rate to 1600 or lower
    (1600 Hz at 1 Mbit/s is the rate known to fit)".
* **The decision-11 case in the simulator.** At 3200 Hz on 1 Mbit/s the
  run ends on lost samples (with the remedy) before the clock model
  faults. The fault path carries the same remedy text but is not
  triggered by the test.

## Tests and wall times

* `excite::tests`, 8 unit tests: about 0.3 s together.
* `tests/resonance.rs`, 12 run and 1 ignored. Each takes 0.7 to 4.5 s;
  the full 62.5 s sweeps (`measure_finds_two_axis_modes`, X and Y) take
  about 4.5 s. Nothing reaches the 10 s slow-list threshold, so nothing
  was added to the slow list.
* Results seen:
  * X 47.95 Hz, ζ 0.081; Y 37.00 Hz, ζ 0.122; g1 0.998 and 0.997.
  * Two-mass truth 39.47 / 90.75 Hz; found 39.47 / 90.78 Hz.
  * Narrowed 20 to 70 Hz: 47.96 Hz, suggestion `zv` 47.9 / 0.08.

## Check results (this part)

* `cargo test-quick`: 2170 passed, 42 skipped (262 s).
* `cargo test --workspace --doc`: all ok.
* `cargo clippy --workspace --all-targets`: clean.
* `cargo fmt --check`: clean.
* Not run: the web block (no `kiseki-api` change yet), `test-realtime`
  (area not touched), the firmware block (nothing in `fw/` changed).
* No wire, evaluator, fw-core, link or proto change; `kiseki-host` gained
  `AccelStream::fit_range`, additive.

## What remains (next agent)

1. **`kiseki-api`.** Add `resonance.check` (Queued, short),
   `resonance.measure` (Queued, long, progress events with the
   frequency; daemon-owned) and `resonance.last` (Read: the last result
   per axis with the plot arrays, kept until restart). Follow
   `heater.calibrate`. Add an "apply now" call through
   `set_input_shaper`, refused during a job (decision 6, point 6 of the
   brief). Then run the web block, including the fixtures.
2. **`kiseki-printer`.** Map `MachineError::Resonance` and keep the last
   results. `machine.abort` and `estop` already work at the machine
   level.
3. **`kiseki-cli`.** Add `resonance check|measure X|Y [--from --to
   --max-accel] | last`, with readable output: modes, a candidate table
   (nominal, worst, length), the suggestion and its flag, the config
   line, refusals in full.
4. **Docs.**
   * The proposal needs a new section 15, "As built: slice 4": the
     content above, the bound corrections and the fault table.
   * `docs/host-architecture.md` needs a "Resonance excitation" section.
     `queue.rs` already points at it.
   * `docs/motion.md` should take the add_cubic error bound.
   * The user guide needs a measurement page: CAN rates, the
     clock-model fault, the remedy, not run on hardware.
   * `docs/dev/12-status.md` needs a line for this slice.
   * `docs/config.md` "resonance-test" should now give the behaviour of
     the node.
   * The AGENTS.md docs index row should be updated.
5. **hwtest beans.** Create the four slice-4 rows of section 7 under the
   resonance hwtest epic, with Implementation ksk-wrp4, blocked by slice
   5's hwtests; slice 5's hwtest beans may not exist yet.
6. **Bean ksk-qtza.** Investigate `suggestion_reduces_ringing`, and the
   1.26 scale of the threaded narrowed run.
7. **Tests not written.** See deviation 8.

## Commits

* `a771ef25`: generator and `add_cubic`.
* `2435806b`: queue source, the measurement run, `fit_range`, the first
  end-to-end test.
* The next commit: the end-to-end tests, the beans and this note. Its id
  is in the reply.

# Part 2 (second builder)

## Part 1, problem (a): `suggestion_reduces_ringing` (ksk-qtza)

**Cause found: the microstep staircase that drives the simulated plant.**
The shaping code, the analysis and the plant's mechanics are right; the
test measured a quantity the score does not predict (ringing excited by
the quantisation of the command, which no shaper removes).

Evidence (scratch experiment, the test's move: X 20 mm at 200 mm/s; ringing
= rms of the plant's true X acceleration over 400 ms after the command's
last change; for one mode in free decay that is ω² times the position
ringing, so the metric is the score's quantity on this plant):

* Offline, slice 3's `SimPlant` (48 Hz, ζ 0.08) fed an analytic trapezoid,
  `zv` 48/0.08 from the true parameters by `shaping::impulses`:
  continuous command: shaped 0.000 µm, ratio 0.0000 (residual at the truth
  0.0000). Same command rounded to a step q: q 12.5 µm (16 microsteps on a
  40 mm belt, CoreXY X moving both belts): shaped 1.52 µm rms, ratio 0.271
  (3000 mm/s²); q 6.25 µm: 0.76 µm, 0.142; q 0.78 µm: 0.093 µm, 0.018.
  The shaped floor scales with q and does not depend on the shaper or the
  acceleration (2000 / 3000 / 5000 mm/s²: 1.49 / 1.52 / 1.50 µm at 12.5 µm).
* Through the machine (queue, lookahead, shaping, segments, devices),
  `zv` 48/0.08 set by `set_input_shaper`: 16 microsteps ratio 0.2703
  (unshaped 5.55 µm, shaped 1.50 µm), 64: 0.0736, 256: 0.0183: the same
  figures as the offline staircase, so the shaper is applied, at the right
  frequency, and nothing in the move path adds content at the mode. (The
  first builder's 64-microstep attempt did not reach the simulator; this
  one sets `StepperConfig::microsteps` on the belts of the config copy, and
  the log's smallest command step is 3.125 µm, as expected.)
* The fit is right (X 47.95 Hz ζ 0.081 for 48 / 0.08).

So at 16 microsteps any shaper leaves about 1.5 µm rms of staircase ringing
on this plant, about 0.27 of this move's unshaped ringing. Whether a real
motor rings from its microsteps that way (its rotor and the driver's
interpolation smooth them) is a hardware question, not a shaping one.
Fix (in the test): the ringing comparison runs with 256 microsteps on the
belts (floor 0.09 µm, 0.018 of unshaped), stated in the test.

## Part 1, problem (b): `a_measurement_is_exclusive` scale 1.26

**Cause found: the band, not the thread.** The test swept 20 to 40 Hz
(the bean said 20 to 70), a band that does not contain the 48 Hz mode.
The same sweep gives bit-identical results on the test thread and on a
spawned virtual-time thread (20 to 70 Hz: 47.9567 Hz ζ 0.0810 g0 1.261 g1
0.999 both ways; 20 to 40 Hz: the same refusal both ways). With no mode
in the band, slice 2's analysis applies its "scale also when no mode is
found and g0 is outside 0.8 to 1.25" refusal (section 12, item 6), and
g0 over the orientation band 20 to 23 Hz is the plant's real
transmissibility there (`1/(1 - r²)` about 1.2 to 1.3 at r 0.42 to 0.48),
1.26. So a band below a mode whose bottom sits above about 0.4 of the mode
frequency is refused with "check the accelerometer's range setting", where
"no resonance found between 20 and 40 Hz" would be the true message.

g0 and g1 over narrowed bands that contain the mode (X 48 Hz ζ 0.08):

| band | g0 | g1 | mode |
|---|---|---|---|
| 10-70 | 1.065 | 1.001 | 47.95 / 0.081 |
| 15-70 | 1.137 | 0.999 | 47.95 / 0.082 |
| 20-70 | 1.261 | 0.999 | 47.96 / 0.081 |
| 25-70 | 1.443 | 1.007 | 48.04 / 0.081 |
| 30-70 | 1.752 | 1.012 | 48.03 / 0.081 |
| 35-70 | 2.356 | 0.994 | 47.95 / 0.082 |
| 20-40 | 1.26 | refused (no mode in band) | - |

So the scale check proper (g1) is not near its limit on narrowed bands;
only the no-mode branch, which judges g0 alone, misreads a band below a
mode. That is slice 2's landed code: not changed here, reported, bean
filed. The test now sweeps 20 to 70 Hz and asserts that the refused calls
leave the result identical to the same sweep on an undisturbed rig.

## Part 2: machine-layer tests (done; notes)

Found and fixed in `measure.rs` while writing them:

* **Decision 11 on the simulator.** At 3200 Hz on 1 Mbit/s CAN the queue's
  "clock model too poor" fault is not reached: the excitation is one queue
  run started 1 s into the stream, before the model degrades, and the
  queue checks the model only when a run starts. The ends seen: nominal
  sensor: lost samples stop (with the remedy, as before); sensor 5 % slow:
  lost samples later; **sensor 8 % slow: nothing lost, the sweep completed
  and the analysis refused with "measured scale is 1.86 ... check the
  accelerometer's range setting"** (the toolhead's clock model was off by
  up to 6.6 ms, so the samples were misaligned), no remedy named; 12 %
  slow: "no accelerometer sample could be timed", no remedy. Now: the
  run refuses when its alignment bound exceeds `ALIGN_MAX_MS` = 3 ms
  (normal runs: 0.83 to 1.51 ms; ±3 ms shown harmless by
  `the_result_is_insensitive_to_the_alignment_bound`), and every refusal
  after the sweep (analysis, timing, alignment) carries the CAN remedy
  when the rate is above the known fit.
* **Chip FIFO overflow losses were not counted** in `MeasureResult::lost`
  (they have no index). Now counted from the time between the stretches
  (3 overflows of 60 ms: 237 lost, was 24). The early stop during the
  sweep still counts index gaps and flagged batches only, so overflows
  alone never stop the excitation early: the sweep completes and the
  analysis refuses ("too many lost samples (5.2 %)").
* **Host loss**: the motion ends when the device queues run dry (0.2 s
  seen, at most the 250 ms horizon), not at the 5 s host-loss timeout;
  the stream ends at the timeout.

Tests added (`tests/resonance.rs`, 22 in all, 7.8 s together in parallel,
each 0.5 to 4.6 s): `the_known_can_rate_measures`,
`a_rate_that_fills_the_can_path_ends_with_the_remedy` (now three ends),
`measure_low_damping` (48 Hz ζ 0.03: 47.99 Hz ζ 0.033),
`measure_low_mode` (25 Hz ζ 0.1 full sweep: 24.99 Hz ζ 0.104, g1 0.999),
`a_sensor_that_sees_no_motion_is_refused` (the real-time `--sim` sensor
state: `SimAccel::source` empty, which is what `SimPrinter::spawn` leaves
without a virtual world; the literal real-time run is not tested: it would
take its sweep in wall time and its plant does not exist),
`random_data_is_refused` (1 g noise: "do not follow", residual 92 %),
`lines_in_the_noise_leave_the_mode` (50 mg lines at 31 and 59 Hz, 100 mg
at 150 Hz: 47.96 Hz, 61 of 63 bins used), `dropped_samples`,
`a_silent_sensor_stops_the_sweep`, `host_loss_mid_sweep_halts_the_devices`;
`estop_mid_sweep_halts` now asserts the motors and stream stopped and the
shapers untouched.

Not testable on the simulator: a bed-slinger's Y from a toolhead sensor
(the plant has no attachment: every sensor sees the toolhead frame; no
simulated bed-slinger has an accelerometer). Daemon restart: see part 3.

Deviations reviewed: the extent is exact from the knots (drift included)
and the pre-flight checks it with 3 mm margin; the return to the start is
asserted on the motor positions; the analysis gets `accel_at` of the
schedule as executed (`ExciteEnd::sched`, a stop included); the pre-flight
compares the schedule's exact segment rate (most pieces in any 100 ms) with
the capacity, `2f + 50` being only its bound: at the 150 Hz top a half
period is one piece, 300/s against 384, 38.4 / 300 = 128 ms queued (130 Hz:
260/s, 148 ms).

## Part 3: API, daemon, CLI (done)

* `kiseki-api`: `resonance.check` (Queued) and `resonance.measure`
  (Queued, abortable) take `ResonanceParams {axis, accel?, f_min?, f_max?,
  max_accel?}` (unknown fields refused); `resonance.last` (Read) ->
  `ResonanceLastResult {x, y}` of `ResonanceAxisLast {result, error}`;
  `resonance.apply` (Queued) takes `{axis, shaper?}` (`zv`/`mzv`/`zvd` of
  the last result; default the suggestion). Results: `ResonanceCheckResult`,
  `ResonanceResult` (modes, candidates with remaining, worst, length,
  corner cut and config line, suggested index, flagged, unresolved,
  tolerance, config text, direction/gain/scale, samples/lost/overflows,
  alignment, plot arrays, `output` lines), `ResonanceApplyResult`. Web
  `types.ts` and `fixture.json` updated; no web page.
* Daemon (`core.rs`): measurement on the command thread, daemon-owned;
  progress events (op `resonance`): the pre-flight figures, one line per
  10 Hz, "analysing", "ended: ..."; `machine.abort` and `estop` reach the
  run through the intake and from the progress callback (an abort before
  the run cleared the machine's flag is not lost); measure and apply
  refused (`state`) while a job prints or is paused; `job.start` refused
  while a measurement runs; `resonance.last` kept in memory until the
  daemon stops (a pre-flight refusal is not kept; a run that started and
  gave no result sets the axis's `error`, keeping its earlier result).
  No state-document field (the running command shows in `queue.running`).
  Daemon restart: nothing is persisted, so nothing resumes and
  `resonance.last` starts empty; the "interrupted" log line of section 4 is
  not written (the new daemon cannot know).
* `measure.rs`: `progress` is now called without the machine's lock.
* CLI: `resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel
  MM/S2] [--accel NAME]`, `resonance last [X|Y]`, `resonance apply X|Y
  [zv|mzv|zvd]`; console hint for "resonances"/"shaper".
* Tests: `crates/kiseki-printer/tests/resonance.rs` (5: full X and Y via
  the API 4.8 s, check and refusals, disconnecting client, abort and estop,
  jobs exclusion), `kiseki-cli` `resonance_commands` (2.2 s).

## Choices for the user

* Method names `resonance.check|measure|last|apply`; CLI words as above;
  progress op `resonance`, one line per 10 Hz.
* `resonance.apply` exists as its own method (not `gcode.run
  SET_INPUT_SHAPER`): it picks from the last result; run time only; lost at
  restart or config reload; refused during a job.
* `resonance.last` keeps per axis the last result and the latest run's
  refusal, in memory until the daemon stops; pre-flight refusals not kept.
* A job is refused while a measurement runs (not queued behind it).
* `ALIGN_MAX_MS` 3 ms: above it the result is refused ("cannot be lined
  up with the motion ... clock model of device ... too poor") with the CAN
  remedy when the rate is above the known fit.
* Every refusal after the sweep names the CAN remedy when the rate is above
  1600 Hz at 1 Mbit/s.
* The ringing test runs at 256 microsteps (test only).
* Unchanged from part 1: settle 1 s, stream sweep + 6 s, silent 500 ms,
  lost-samples stop 1 %, travel margin 3 mm, stop 0.75 s at 5 Hz and 0.31 s
  at 130 Hz.

## Check results (final state)

* `cargo test-quick`: 2186 passed, 41 skipped (252.6 s).
* `cargo test --workspace --doc`: all ok.
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: clean.
* Web block (`npm ci`, check, lint, test, build): 0 errors, 100 tests passed,
  built.
* Not run: firmware block, Miri, `test-gate`, `test-realtime` (not my area).
  Wall times of the new tests were measured alone (0.5 to 4.8 s), not in the
  full parallel run; none was added to the slow list.

## Untested

Everything on hardware; a literal real-time `--sim` measurement (stood in
by the sensor without a source); a bed-slinger; the queue's "clock model
too poor" fault inside a measurement (not reachable on the simulator,
part 2); daemon restart mid-sweep beyond "nothing is kept".

## What remains (next agent): part 4, docs

* `docs/resonance-measurement-proposal.md`: "As built: slice 4" (from
  this note: the generator, bounds with figures and tests, exit table,
  API, deviations, part 1 outcome).
* `docs/host-architecture.md` "Resonance excitation" (the exclusive
  source; bypasses lookahead and shaping); `docs/motion.md` the add_cubic
  bound (< 3e-4 µstep); a user-guide section on running a measurement with
  `kiseki-cli` (rates that fit on CAN, the clock-model and alignment
  refusals, the result's numbers, nothing run on hardware);
  `docs/dev/12-status.md`; `docs/config.md` `resonance-test` behaviour;
  AGENTS.md docs-index row for the proposal.
* Then ksk-wrp4 completed (only hwtests 308 to 311 left) and its summary.

## hwtest beans

308 ksk-tea1 (excitation), 309 ksk-1zln (repeat and agreement), 310
ksk-dn5j (print with suggested shapers), 311 ksk-mmd3 (estop, abort,
unplugged sensor), under ksk-ucrl, blocked_by slice 5's hwtests.

## Other beans

ksk-qtza completed; ksk-9mu5 (slice 2's no-mode scale refusal on a band
below the mode) new.

# Part 3 (docs)

## Written

Docs and beans only; no `.rs` file touched.

* `docs/resonance-measurement-proposal.md`: title, status paragraph,
  section 15 "As built: slice 4". Code comments cite it (`excite.rs`,
  `measure.rs`).
* `docs/host-architecture.md` "Resonance excitation"; `docs/motion.md` one
  paragraph; `docs/config.md` "Accelerometer and resonance test" and a line
  in "Input shaping".
* `docs/user/06-running-kiseki.md` "Measuring resonances" (plus the command
  table, the stop table, "Not built yet"); a line in
  `docs/user/03-printer-configuration.md`.
* `docs/dev/12-status.md`, the `AGENTS.md` docs-index row.
* Beans: ksk-wrp4 summary (left in progress), ksk-2xzs slice 4 ticked, new
  ksk-bc92, hwtest bodies 308 to 311.

## For the reviewer: things in the code that are not right

1. **`kiseki-cli resonance ...` does not work** (ksk-bc92, high).
   `"resonance"` is not in `client::COMMANDS`; the binary answers `unknown
   command` (seen against a `--sim` daemon), and the console gates on the
   same list. `resonance_commands` calls `client::command` and misses it.
   Part 3 above ("API, daemon, CLI (done)") is wrong about the CLI.
2. A stop request after the last interval is committed (or in the closing)
   moves nothing differently but still discards the result, with "stopped at
   0 Hz and is at rest +0.000 mm" (`stop_after` returns the schedule
   unchanged, `stopped_at` stays `None`).
3. The CAN remedy says "set sample-rate to 1600 or lower" also where 1600
   is the rate in use (500 kbit/s bus; the right value is 800).
4. With a per-run `max_accel`, the one-microstep refusal says to set
   `resonance-test max-accel`, which may already be high enough.
5. A fault during the 1 s settle carries neither "during the measurement"
   nor the CAN remedy. The `SETTLE` doc comment says the settle lets the
   run's start check catch a spoiled clock model; part 2 found it does not.
6. `disable`/`enable` are not gated by `measuring`; a direct machine caller
   disabling during the settle would still get the sweep started (the
   install check looks only at the queue). Not reachable through the daemon.
7. Stale comments: `tests/resonance.rs` says the full sweeps are on the slow
   list (nothing was added); `kiseki-config/src/accelerometer.rs` says the
   measurement is not built. The config loader's warning for 3200 Hz on CAN
   speaks of queued moves faulting, which a measurement cannot reach.

## Where parts 1 and 2 differed from the code

| earlier text | code, as documented |
|---|---|
| part 1: velocity, step rate and stepper `max-accel` all use 0.995 | only the step rate |
| part 1 exit table: host loss halts at the device timeout | motion ends when the queues run dry (part 2 agrees) |
| part 1: segment rate 260/s as the figure | 300/s at the 150 Hz bound |
| part 1: the fault path always prefixed, with the remedy | not during the settle (item 5) |
| part 1: other motion commands are refused during a measurement | true for direct machine callers; through the daemon they queue and run afterwards, only `job.start` is refused |
| part 2: alignment of normal runs 0.83 to 1.51 ms | 1.45 to 1.7 ms seen here |
| parts 1, 2: drift "about 2.5 mm" | -2.60 to 0 mm on the default sweep |
| part 3: real-time `--sim` untested | one manual run (`--sim --realtime`, 20 to 70 Hz): refused "do not follow the motion"; still no automated test. Plain `--sim` is paced virtual time and measures normally |

Not among the earlier deviations, now in the proposal's table:
`resonance.check` does not talk to the sensor (the design had it report
chip id, rate, noise and gravity); the sweep starts where the toolhead is,
not at the axis centre; only the measured axis must be homed; an abort does
not return to the start.

## hwtests

308 to 311 now have Closes / Equipment / Setup / Do / Expected, are
blocked_by ksk-bc92 (309 also by hwtest 288), and name in words slice 5's
ksk-fs4k (301) and ksk-oaxx (302), and ksk-m3eg (303).

## Other

`aa63adac` also holds bean files, so it was left as its own commit. Checks:
`cargo fmt --check` clean, `cargo test --workspace --doc` ok. Also run, for
figures: the `kiseki-machine` resonance tests (22 passed) and one daemon
test.

# Fix round 1 (review `ksk-wrp4-review.md`)

The chain was folded into five commits by area (generator; queue source,
measurement run and its tests; API and daemon; CLI; docs and beans); the
interim notes commit went into the docs commit. Not rebased (the integrator
does that). `main` has moved meanwhile (its `AGENTS.md` docs-index row for
the resonance proposal now names slice 5 as built): the row edited here
will conflict there; keep both facts (slices 4 and 5 built).

## Per finding

1. **Blocker, `kiseki-cli resonance` (ksk-bc92):** `resonance` added to
   `client::COMMANDS` and `kiseki_config::macros::CLIENT_WORDS`; the binary,
   the console's routing and its tab completion read that list. New tests:
   `the_usage_and_the_command_list_agree` (every word of USAGE in COMMANDS
   and back, and the completion offers it: the test over the list that
   would have caught this), `client_bin::resonance_through_the_binary_and_the_console`
   (the real binary against `kiseki-printer --sim --pace 100`: refusal exit
   1, usage exit 64, check, `measure x --from 30 --to 60` with its live
   progress lines, last, apply; console: `resonance last y` and `resonance
   check y` routed to the client, `RESONANCE MEASURE X` sent as G-code and
   refused, decision 8).
2. **Should-fix, the stop goes past the pre-flight (SAFETY):** see below.
3. **A stop in the last ~0.25 s or the closing:** when the stop came after
   the whole sweep was committed (`stopped_at` stays `None`), the run says
   "<reason>, after the sweep had completed: the excitation ran to its end
   and the head is back where it started (position kept, no result)". The
   recording is not analysed (the simpler choice; the closing is never
   interrupted, so the head really is back at its start).
4. **CAN remedy:** the rate named is the highest of 3200, 1600, 800 whose
   share of the bus fits `KNOWN_CAN_SHARE` (800 on 500 kbit/s; "no sample
   rate is known to fit … faster bus or USB" when none); the text names
   lost or late samples, not refused moves. Test
   `the_can_remedy_names_the_rate_that_fits_the_bus`; `REMEDY` of the
   existing test updated. The config loader's warning no longer speaks of
   queued moves faulting.
5. **`resonance.apply` stale or doubtful:** see "Choices for the user".
   Test `apply_takes_the_latest_run_and_results_end_with_the_machine`
   (with a `test-hooks` hook `DaemonHandle::edit_resonance_last` to mark a
   result unresolved or flagged).
6. **Install without re-check (SAFETY):** see below.
7. **Fault during the rest, `SETTLE` comment, halt order:** one check
   (`Inner::measure_still_ready`) for the rest, the install and the sweep:
   a pending halt first, then the state; the fault message says "during
   the measurement (before the excitation started; nothing moved)" or
   "(during the sweep)" and carries the CAN remedy in both. `SETTLE`'s
   comment corrected.
8. **One-microstep refusal with `--max-accel`:** names the run's value to
   raise and the config's cap ("raise the run's max_accel to at least 5070
   mm/s² (resonance-test max-accel allows up to 8000) or leave it out", or
   both when the config's cap is too low too). Test
   `the_microstep_refusal_names_the_runs_cap`.
9. **`resonance.check` never contacts the sensor:** it now configures it
   (the same request the measurement sends first: the device checks the
   chip id and sets rate and range; no stream, no motion) and reports
   `chip_id` (new optional field of `ResonanceCheckResult`, web type and
   fixture updated; the check line says "(answered, chip id 0xe5)"). A
   missing sensor is refused ("did not answer its configuration …").
10. **Margins:** no margin added. Section 15 "Bounds" says which limits
    have one and why: the figures are exact (the stop now included) and
    the executed error is below 10⁻³ microstep, so velocity, acceleration
    and stepper `max-accel` need none, as ordinary moves have none; the
    step rate keeps 0.995 for the wire rounding and the clock-rate
    estimate, which apply to steps per tick.
11. **Daemon exclusion:** behaviour kept; section 15, host-architecture
    and the user guide say exactly: commands sent during a measurement wait
    and run afterwards from where it left the head; only a `job.start` sent
    while it runs is refused, one queued before it runs after it. Test
    `a_move_sent_during_a_measurement_runs_after_it` (after a complete
    sweep and after an abort 0.3 s into a 5 Hz sweep). **Writing it found
    two real bugs, both fixed:** (a) the daemon left the machine's abort
    flag raised after an aborted measurement (now cleared as after a
    console line; corrected in fix round 2: this did **not** fault the next
    queued move, see there for what it did); (b) the
    planner's tail still held the move queued before the measurement, so
    after a displaced stop the next move's first segment jumped by the
    stop's travel ("segment generation: … TermRange"); the excitation now
    forgets the tail when it is installed and when it ends. Machine test
    `the_next_move_after_a_stop_plans_from_the_motors` (fails without the
    fix, checked). This also clears the stale `last_queued_move` the review
    noted.
12. **Stale comments:** `tests/resonance.rs` header (nothing on the slow
    list), `kiseki-config/src/accelerometer.rs` (module doc, the
    `KNOWN_CAN_SHARE` doc and the CAN warning), the `parse_axis` /
    `machine_error` doc comments, proposal 15 "Bounds".
13. **Note, band below the mode (ksk-9mu5):** no change (slice 2's code;
    the bean stands, the guide's row is the stopgap).
14. **Note, lost-sample counting:** a line in section 15 (the early stop
    counts 8 per overflow, not the time lost, so long chip stalls are
    refused only after the sweep). Not changed.
15. to 18. **Notes:** nothing to do; 17's timings re-measured below.

## Finding 2: the stop, mechanism and bounds

A stop request (abort, stream end, silence, lost samples) is applied at the
queue's next commit from the first knot not yet committed, so every stop
the machine can run is `stop_after(k)` for some knot `k`. The stop from
knot `k` (`stop_tail`): the amplitude to 0 over one period (knots `a_k,
−a_k/2, 0`, velocity change exactly 0), then two pieces `0 → A → 0` of
length `t = max(25 ms, τ, |v_k| / lim)` with `A = −v_k / t` and `lim =
min(1000, a_cap)/2`. Its acceleration is therefore at most `max(|a_k|,
lim) ≤ a_cap` from every knot (the old loop stopped growing `t` at 1 s, so
a cap below about 60 mm/s² could have exceeded `lim`; it now cannot).
Analytically, from a knot with velocity `v_k` the stop travels `2 v_k τ +
a_k τ²/3 + v_k t` and peaks at `|v_k| + |a_k| τ/3`; in the steady part
`v_k = 0` and the peak is 4/3 of the sweep's; in the ramp-up `v_k ≠ 0`.

`Schedule::stop_bounds` computes every tail from its knot (O(1) each) and
the pre-flight checks the union with the sweep: velocity against the axis
and kinematics limits (no margin), step rate (0.995), each stepper's
`max-accel` (no margin), the acceleration cap (by construction, refused as a
bug otherwise), travel (exact + `TRAVEL_MARGIN` 1 mm, was 3 mm), segment
rate. A start too close to a limit is refused with how far to move ("move
X at least 2.01 mm towards its maximum first (to 6.01 or above)") or "the
axis is too short".

| figure (default 5 to 130 Hz, 6000 mm/s²) | sweep alone | worst stop, now checked |
|---|---|---|
| peak velocity | 22.76 mm/s | **30.45 mm/s** |
| peak acceleration | 6000 | ≤ 6000 (cap) |
| travel from the start | −2.602 to 0 mm | **−5.013 to 0 mm** |
| segment rate | 260/s | 260/s |

Executed on the simulator: an abort 0.3 s into the sweep left the head at
−5.012 mm (the computed worst case is −5.013); the review's −3.64 mm case
reproduced (abort at 1.45 s). Stop durations unchanged: after a request at
most 0.25 s (horizon) + τ + 2τ + 2t: **0.75 s at 5 Hz, 0.31 s at 130 Hz**;
the longest tail after its knot is 0.40 s (5 Hz) and the `|v|/lim` term
never decides on the tested bands. After every stop the devices' toolhead,
the machine's position and the planner's start agree (to the closing
segment's rounding), the message's offset is where the head is, and the
next move lands exactly (asserted at every phase).

Tests: `every_stop_stays_inside_the_preflight_figures` (unit: six bands and
caps; the stop from every knot of the first second and the ramps, every
third elsewhere, every knot of the last lobes and the closing; position,
velocity and acceleration sampled every 0.2 ms against the pre-flight's
figures; the review's figures asserted), `a_stop_needs_no_more_segments_than_checked`,
`the_stop_is_checked_against_the_limits` (a velocity limit of 25 mm/s
passed before, now refused; "how far to move"), and end to end
`a_stop_in_the_ramp_up_and_low_band_…`, `a_stop_mid_band_…`,
`a_stop_at_the_top_of_a_band_stays_inside_the_checked_travel` (aborts at the
rest, 0.03 to 0.7 s into the ramp-up, 10 Hz, the start and 30 Hz of a band
from 25 Hz, the start, middle, last lobes and closing of 120 to 130 Hz; the
devices' toolhead sampled every 1 ms).

## Finding 6: leaving Ready during the run, mechanism and bounds

At install, under the lock that installs the excitation: a pending halt,
the state (Ready), the axis' homing and the abort flag are checked; any
change refuses with what happened and "nothing moved". Every 50 ms poll of
the rest and of the sweep calls the same check (`measure_still_ready`):
the run returns within one poll of the change, through the same `Holding`
guard that stops the stream and clears `measuring`. A sweep whose
excitation vanished without an end while the machine stayed Ready ends at
once too ("the excitation was dropped …"), no longer at the `total + 30 s`
cap with "a bug". Every wait of the run is bounded (the polls by the
schedule + 30 s, the device round trips by their own timeouts) and goes
through `kiseki-time`. `Machine::disable` stays ungated (releasing motors is
always allowed); the run notices.

Test `leaving_ready_during_the_rest_ends_the_run_at_once`: disable, a device
fault (tick overrun) and an emergency halt 0.4 s into the rest: ended 2, 5
and 3 ms (virtual) after the event (asserted ≤ 0.1, 0.6, 0.1 s), messages
"the machine left Ready … it is configured (motors released) …", "faulted
during the measurement (before the excitation started; nothing moved):
device `tool` fault TickOverrun …", "… : emergency stop"; no motor step;
`Machine::resonance_running()` (new) false afterwards in all three, and
after the disable a following enable, home and pre-flight pass.

## Point 7

* **Fixed point at the extremes** (`the_extremes_fit_the_wire_and_the_mirror_is_bit_exact`):
  50 000 mm/s², 5 to 150 Hz, 80/mm (16 microsteps, 40 mm), 3200/mm (64
  microsteps, the 4 mm lead: the finest committed combination), Cartesian X
  and CoreXY Y (both signs), the whole sweep and the worst stop: every
  segment valid on the wire, largest d1 3.6 µstep/sample (sweep) and 4.8
  (stop) at 3200/mm, far under the 127 limit; 25 600/mm (256 microsteps,
  400 steps, 4 mm) is refused by the step rate, and the step-rate check
  (≤ 120 per tick) keeps every passed run under the wire's 127. Tracking:
  1.3·10⁻⁴ µstep at 80/mm, **9.2·10⁻⁴ at 3200/mm**: the old "< 3·10⁻⁴" holds
  only at the committed X/Y resolutions; section 15 says so.
* **Mirror against the device evaluator, bit-exact:** the same test runs
  the device's `Evaluator` tick by tick (as the firmware does) against the
  host mirror's `state_after` / `end_state` at every sample of the whole
  sweep (1 454 400 samples per motor) and the worst stop: equal to the bit
  everywhere.
* **Alignment, delay or drift** (`the_alignment_error_is_a_delay_at_the_rates_that_fit`,
  with a test hook `Machine::last_measure_timing`): at 1600 Hz on 1 Mbit/s
  and 800 Hz on 500 kbit/s the error is a constant **delay** (0.42, 0.68
  ms) varying by 0.011 and 0.017 ms across the sweep; at 3200 Hz on 1
  Mbit/s (sensor 8 % slow, fills the path) it **drifts** from 2.3 to 2.8 ms
  while the computed bound is 5.6 ms and refuses it. So the 3 ms limit
  guards the bound the host can vouch for (refusing a clock model that
  cannot vouch for its timing), not a measured error; stated in section 15.

## Point 8

Section 15 and the user guide now say: the predicted remaining vibration
is for the commanded motion and excludes the step-granularity floor; on the
simulated plant 27 % at 16 microsteps, 7 % at 64, 2 % at 256; hwtest 310
measures whether real motors show it. hwtest 311's expected result names
the stop's position. The hwtests are no longer blocked by ksk-bc92.

## Choices for the user

* **`resonance.apply` rules** (coordinator's ruling, as built): results are
  cleared by a reconnect, by a config reload that changes the config (an
  unchanged reload keeps them), by any bring-up of a new machine, and by a
  restart; apply takes the latest run of the axis and is refused if it gave
  no result ("measure again (an older result is not applied)"); an
  unresolved result is refused, the line left to judge and paste by hand;
  a flagged but resolved one is applied with "above the 10 % target: this
  shaper leaves N % … (M % at worst …); no candidate reaches the target,
  this is the best"; refused during a job; never writes the config. A
  pre-flight refusal still does not count as a run.
* **Travel margin 1 mm** (was 3 mm), for the head's own ringing at a
  resonance; the figures it is added to now include a stop.
* **A stop after the whole sweep was committed discards the recording**
  (with the true message) rather than analysing it.
* **`resonance.check` configures the sensor** (one round trip) and reports
  its chip id; gravity and noise are still not measured.
* **Velocity limits now see a stop's 30.45 mm/s:** a printer with an axis
  `max-velocity` below about 31 mm/s is refused on the default sweep (it
  passed before and an early abort would have exceeded the limit).
* Unchanged, for the record: Z is not checked and the sweep ignores the
  bed mesh (the guide says to raise Z); a design question, not changed.

## Tests added or changed

Unit (`excite/tests.rs`): `every_stop_stays_inside_the_preflight_figures`,
`a_stop_needs_no_more_segments_than_checked`,
`the_stop_is_checked_against_the_limits`,
`the_microstep_refusal_names_the_runs_cap`,
`the_extremes_fit_the_wire_and_the_mirror_is_bit_exact`;
`a_stop_ramps_down_and_ends_at_rest` compares with `stop_bounds`.
Machine (`tests/resonance.rs`): `leaving_ready_during_the_rest_ends_the_run_at_once`,
the three `…_stays_inside_the_checked_travel`,
`the_next_move_after_a_stop_plans_from_the_motors`,
`the_alignment_error_is_a_delay_at_the_rates_that_fit`,
`the_can_remedy_names_the_rate_that_fits_the_bus`.
Daemon: `apply_takes_the_latest_run_and_results_end_with_the_machine`,
`a_move_sent_during_a_measurement_runs_after_it`. CLI:
`the_usage_and_the_command_list_agree`,
`client_bin::resonance_through_the_binary_and_the_console`.
Slowest in the machine and daemon areas' gate run: 7.9 s
(`a_stop_in_the_ramp_up…` before it was split; 5.4 s after), 5.8 s
(`measure_x_and_y_through_the_api`); nothing on the slow list. The binary
test took 1.6 s alone and 18 s in a gate run beside the `ownership` tests
(paced wall time under load); it is not on the slow list (see the report).

## Checks (final state) and commits

* `cargo test-quick`: 2202 passed, 41 skipped (104 s).
* Slow tests of the machine area (gate profile: `thermal`, `periph`,
  `accel_share`, `eddy_probe`, `ztilt`, `probe`, `ztilt_eddy` as listed):
  14 passed; daemon and config area (`ownership`, `exclude_object`'s
  listed test, `mutated_configs_never_panic`): 8 passed.
* `cargo test --workspace --doc`: ok. `cargo clippy --workspace
  --all-targets`: clean. `cargo fmt --check`: clean.
* Web block (`npm ci`, check, lint, test, build): 0 errors, 0 warnings,
  100 tests passed, built.
* Not run, as briefed: firmware block, Miri, `test-gate`, `test-realtime`
  (its area not touched).
* Commits on base `main` 63a12cbaa73c (not rebased; `main` is now
  a8d8f8dda355): generator `bc18156c04df`, queue source and measurement
  run `62b4d632afed`, API and daemon `d96af6385c78`, CLI `6afa5be54fa3`,
  then this docs and beans commit (the bookmark's tip). No commit is
  conflicted.

# Fix round 2 (delta review `ksk-wrp4-delta-review.md`)

Squashed into the five commits; not rebased (base `main` 63a12cbaa73c).

* **N1, velocity refusal's advice: fixed.** It names the lowest whole
  starting frequency whose sweep and stops fit (computed; speed and travel
  fall steadily as the start rises, checked 5 to 39 Hz), or the limit the
  band needs when none does. The travel refusal had two flaws of the same
  kind, both fixed: "axis too short" advised lowering the cap (no effect
  from 1000 mm/s² up), and the named position was rounded towards the limit
  ("to 6.01" was still refused; now 6.02). User guide and section 15
  updated. Tests `the_refusals_name_a_remedy_that_works` (unit) and
  `the_velocity_refusal_names_a_frequency_that_passes` (`resonance.check`
  at 25 mm/s: 7 Hz).
* **N2, abort-flag test and story: fixed (no logic change).** With the
  clear removed: the flag stays raised. A move or dwell from rest, batch,
  home, probe.at, enable, heater calibration, M190, a new measurement and a
  job start all drop it and run normally (a `G4 P3000` takes its 3 s);
  M400, M105, `SET_HEATER_TEMPERATURE`, disable, endstops and
  `resonance.check`/`apply` neither use nor drop it. Nothing faulted. The one
  effect found: a console or batch `TEMPERATURE_WAIT` sent before anything
  dropped the flag is refused ("wait for heater `bed` aborted; every heater
  turned off") and turns off the heater just set. The fault seen in fix
  round 1 was the planner-tail bug. New test
  `an_aborted_measurement_leaves_no_abort_behind` asserts the flag is clear
  and that the wait passes with the heater left on; its flag assertion was
  run with the clear removed and fails. The reviewer's second abort that
  ended a queued dwell at once is intended: the intake marks the command
  running when the abort arrives (the dwell) and raises the flag, which
  ends an idle dwell. Stated in section 15.
* **N3, "since the daemon started": fixed.** `resonance.last` has a new
  per-axis `cleared` (set when the machine that held the axis's results
  went away, reset by the next run); `last` and `apply` word each case.
  `last` also no longer prints "no measurement" next to a failed run's
  reason. Tests: unchanged reload keeps the results, changed reload and
  reconnect clear them with the message (daemon), and the CLI text.
* Delta review note: section 15 now says the worst stop is from the knot at
  0.46 s.

**Choices for the user:** a very low velocity limit gets a true but poor
remedy (13 mm/s on X: "start the sweep at 84 Hz", which passes and skips the
usual resonances). New API field `resonance.last` `x|y.cleared` (web type
updated).

## Integration (done)

* Rebased onto `main` 56f5e6969e29.
* This branch's "As built: slice 4" is section 15 of the proposal (slice 5
  holds 14).
* This branch's hwtests are 308 ksk-tea1, 309 ksk-1zln, 310 ksk-dn5j (the
  microstep floor) and 311 ksk-mmd3, blocked_by slice 5's ksk-fs4k, ksk-oaxx
  and ksk-m3eg.
* Slice 5's eddy + accelerometer margin in its docs: 2 136 bytes left
  (114 600 of 116 736) when slice 5 landed.

## Checks and commits (fix round 2)


* `cargo test-quick`: 2205 passed, 41 skipped (130 s). The binary test
  `resonance_through_the_binary_and_the_console` took 2.3 s in it: not put on
  the slow list.
* Every test on the slow list (gate profile, all areas): 29 passed.
* `cargo test --workspace --doc`: 2 passed. `cargo clippy --workspace
  --all-targets`: clean. `cargo fmt --check`: clean.
* Web block (`kiseki-api` types **did** change: `cleared`): check 0 errors, 0
  warnings; lint clean; 100 tests passed; built.
* Not run, as briefed: firmware block, Miri, `test-gate`, `test-realtime`.
* Commits: generator `a5228f6ce40e`, queue source and measurement run
  `e16692cab94b` (rebased only, content unchanged), API and daemon
  `d73cfe580d20`, CLI `3f75813a2325`, then the docs and beans commit (the
  bookmark's tip). Base `main` 63a12cbaa73c. No commit conflicted.
