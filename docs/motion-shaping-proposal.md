# Pressure advance and input shaping: where they live

Status: **implemented on the simulator** (bean ksk-flk6, 2026-11-30;
nothing run on hardware). The description of what is built is
[host-architecture.md](host-architecture.md), "Input shaping and pressure
advance"; this document stays as the design history. What was built
differs from the recommendation below in these points:

1. **Option A only, not the hybrid D.** Every shaped piece is emitted
   exactly as an order-2 segment; dense stretches are reduced by the
   existing per-device merge tolerance (a bounded-error quadratic merge),
   not by a cubic refit with its own error budget. Measured on the
   simulator's test prints the segment count rises 22 % (cartesian) to
   44 % (CoreXY, CAN toolhead) with shapers on both axes and advance on,
   and the 100 ms queued-time guarantee holds, so the refit was left as an
   optimisation (bean ksk-g79n). The recommendation's item 3 ("before PA on
   a CAN toolhead: longer E segments and deeper queues") was likewise not
   needed on the simulator; it stays open for real CAN hardware
   (hwtest 176).
   **Update 2026-11-30 (user decision, ksk-s9ay / ksk-g79n): the cubic
   half is now built**, differently from D: not a per-batch refit with a
   rate trigger and its own 0.05 µstep budget, but a cubic tried inside the
   existing merge wherever no quadratic covers the stretch, under the same
   bound as merging (merge tolerance + 0.01 µstep; `docs/motion.md`,
   "Cubic fit of dense stretches"), after shaping. Together with the
   corner tolerance tied to the merge tolerance it was needed on a fast
   CoreXY model, not on the example printers (`docs/host-architecture.md`,
   "Queue-time guarantee").
2. **Smoothed pressure advance is piecewise quadratic, not cubic.** Fact 1
   below says a box window makes the advance piecewise cubic. The box
   average of `de/dt` is the finite difference
   `(e(t + w/2) - e(t - w/2)) / w`, a difference of two shifted piecewise
   quadratics: order 2. So the advance is three more impulses on E and
   needs no order-3 segments.
3. **A common delay instead of history behind the commit point.** The
   impulse sets are aligned on one common delay, so the stage needs only
   committed motion and a run ends one shaper length late; the window and
   horizon are unchanged.
4. **Advance only on filament fed during X/Y/Z moves** (retractions are
   not advanced); the proposal did not say.
5. `MotorGen::add` did not need a third coefficient; it gained
   `add_with`, which takes any quadratic over a sample range.
6. **Limits are proven and enforced in planning** (fix round after the
   review, 2026-11-30). The proposal did not treat limits. A shaper is a
   weighted mean (positive amplitudes summing to 1), so a motor whose axes
   share one impulse set keeps every planned limit with no margin. CoreXY
   belts under two different shapers are planned within per-axis velocity
   (and acceleration) caps whose weighted sum is the belt limit; the first
   build's 5 % margin was defeated by a zig-zag about a diagonal and is
   gone. The advance term of the extruder is bounded through the filament
   acceleration of advanced moves and a junction rule that scales the
   allowed filament speed step into moves shorter than the smoothing
   window; every move that turns the extruder is planned that much below
   its limit. Proofs, costs and tests:
   [host-architecture.md](host-architecture.md), "Limits: the proofs".

The original proposal (bean blt-8pad) follows. Numbers from `cargo run --release -p kiseki-machine --example
shaping_experiment` (offline, no devices) and from the continuous-motion
runs of the planner (`docs/motion.md`, "Continuous motion").

## What the two features do

* **Input shaping** (Singer and Seering 1990, "Preshaping command inputs to
  reduce system vibration", ASME J. Dyn. Sys. Meas. Control 112(1); see
  [prior-art.md](prior-art.md)): the commanded position is replaced by a
  weighted sum of time-shifted copies of itself, `x_s(t) = Σ A_i x(t - t_i)`,
  with amplitudes and delays chosen from the machine's resonance `f` and
  damping `ζ`. ZV: two impulses, `K = exp(-ζπ/√(1-ζ²))`, amplitudes
  `1/(1+K)`, `K/(1+K)`, delays 0 and half the damped period. ZVD: three
  impulses `1, 2K, K²` over `(1+K)²` at 0, half and one damped period.
  Applied per axis (X and Y have their own resonances).
* **Pressure advance** (own model, the usual linear one): the extruder is
  driven ahead of the nominal flow by `K` times the filament speed,
  `e_pa(t) = e(t) + K de/dt`, usually with the advance term smoothed over a
  short window so the extruder does not step its speed.

Both change motor trajectories away from "travel times the same
normalised profile", so they act between velocity planning and segment
generation.

## Facts that decide it

1. **Both stay polynomial for the linear kinematics** (cartesian, CoreXY,
   E). A sum of shifted piecewise quadratics is piecewise quadratic, with
   every phase boundary repeated once per impulse; pressure advance of a
   piecewise quadratic `e(t)` is piecewise quadratic (its speed steps by
   `r K a` at each phase boundary); smoothing that with a box window makes
   it piecewise cubic. The wire already carries order-3 segments
   (`MAX_CUBIC_DURATION` 2^18 ticks). So both can be represented **exactly**
   on the wire, at the price of more pieces.
2. **The price is the piece count** where moves are short. Measured on the
   test files (`configs/printers/test-print.gcode`, 0.05 mm arcs at 150 mm/s):
   without shaping the planner already sends about one segment per move per
   moving motor (1.0 per move on the CoreXY belts plus 1-sample corner
   segments; 1.0 on E at merge tolerance 0, 0.6 at 0.25 µstep), i.e. up to
   ~3000 segments/s per motor in the densest part. Exact ZV triples the
   boundaries there and ZVD makes them five-fold, and the X and Y shapers
   differ, so a CoreXY belt sees both sets: 10 to 20 k segments/s per
   motor, beyond what USB at 12 Mbit/s full speed handles comfortably for
   six motors and far beyond classic CAN.
3. **Refitting is cheap in error.** Sampling the shaped trajectory and
   fitting cubic Hermite pieces (position and velocity matched at the
   ends):

   | trajectory | piece length | pieces/s | max error (µstep) |
   |---|---|---|---|
   | 50 mm move, ZV 40 Hz ζ 0.1, 80 µstep/mm | 1 ms | 1000 | 0.002 |
   | same | 2 ms | 500 | 0.008 |
   | same | 5 ms | 200 | 0.048 |
   | same | 10 ms | 100 | 0.19 |
   | same | 20 ms | 50 | 0.77 |
   | 50 mm move, ZVD | 5 ms | 200 | 0.045 |
   | 2 mm move, ZV | 5 ms | 200 | 0.10 |
   | 2 mm move, ZVD | 5 ms | 200 | 0.08 |
   | E with PA K 0.04 s smoothed 20 ms, 400 µstep/mm | 5 ms | 200 | 0.02 to 0.08 |

   The exact representation of a single long move is tiny (7 pieces for ZV,
   11 for ZVD, 18 to 27 per second of motion); the refit is bounded in rate
   whatever the input density.
4. **Pressure advance raises the E segment rate the most where it already
   is the bottleneck**: E sits on the CAN toolhead on the user's printer,
   and smoothed PA makes every short extrusion move a cubic E piece that
   cannot merge with its neighbours.

## Options

**A. Host, analytic, before segment generation (exact).** A "trajectory
transform" stage turns planned pieces into shaped pieces (sum of shifted
copies per axis; PA as an extra term on E) and the segment generator
consumes those. Bit-exact host mirror unchanged, devices unchanged. Cost:
piece count multiplies by the number of impulses, per axis; the window must
hold the shaper's delay (25 ms for ZVD at 40 Hz) of not-yet-committed
motion behind the commit point, which the horizon (250 ms) already does.

**B. Host, sample and refit (bounded error, bounded rate).** The same
stage evaluates the shaped pose at fixed print times and emits cubic
pieces of `h` ms (2 to 5 ms: 200 to 500 segments/s per motor, error 0.01
to 0.1 µstep). Non-linear kinematics would need the same step anyway.

**C. Device-side convolution.** The device would keep a history of its
own segments and evaluate the weighted sum (or advance E by its own
speed). It breaks two decisions: the host mirror is no longer the
evaluator's input (bit-exactness needs the device's convolution
replicated exactly on the host, in fixed point), and "the device executes,
the host is smart" (the device would need resonance parameters, per axis,
which it cannot even apply: on CoreXY a motor is not an axis). It would
cut wire traffic, but only for shaping, and needs RAM and cycles the
small chips (F072, G0B1) do not have. Rejected.

**D. Hybrid.** Option A per move when the result is sparse, option B over
dense stretches: per motor and commit batch, if the exact pieces exceed a
rate budget (e.g. 500/s), refit that batch with `h` chosen from the error
budget.

## Recommendation

1. Shaping and PA on the **host, in a trajectory-transform stage between
   lookahead and segment generation (D: exact where sparse, cubic refit
   with a stated error budget, 0.05 µstep, where dense)**.
2. Devices stay unchanged; the bit-exact mirror stays as is; the refit is
   the only approximation and its bound is reported like the merge
   tolerance today.
3. Before PA on a CAN toolhead: longer E segments (cubic refit at 5 ms
   gives 200 E segments/s instead of up to 3000) and deeper device queues;
   both beans below.

## Seams left in the planner

* `lookahead::Piece` is the planner's output: constant-acceleration pieces
  of the pose `(x, y, z, e)` in print time. A transform stage maps
  `Vec<Piece>` (per commit batch, plus the history it needs) to a list of
  per-motor pieces; `trajectory::MotorGen::add` already takes one piece and
  its sample range at a time and would take a cubic per-motor piece with a
  third coefficient (the wire's `d3`).
* `queue.rs` `commit_move` is where pieces of committed moves go to the
  device generators; a transform keeps the last `max delay` of pieces and
  commits the shaped result up to `committed_end - max delay`. The horizon
  (250 ms) leaves room for the delay.
* The extruder is the fourth pose coordinate with its own motor map, so PA
  is a per-motor term on that map only.
* The merge tolerance (`QueueOptions::merge_tolerance`) and `KINK_TOLERANCE`
  are the existing error knobs; a refit error budget joins them. (As
  built, 2026-11-30: no separate budget; the cubic fit uses the merge
  tolerance.)

Measuring the resonance the shapers need (not built):
[resonance-measurement-proposal.md](resonance-measurement-proposal.md), bean ksk-2xzs.

Follow-up beans: input shaping ksk-jwq2, pressure advance ksk-l9rq,
cubic refit of dense stretches ksk-g79n, host stall margin and device queues ksk-rnol.
