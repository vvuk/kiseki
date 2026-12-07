# Handoff: Z tilt coarse levelling design (ksk-dscn)

Branch `dscn-design` (workspace `../kiseki-ws-dscn-design`), rebased onto
the latest `main`. Docs and beans only; no code, nothing run.

## What was written

- `docs/ztilt-coarse-level-proposal.md`: the design. The user took every
  recommendation on 2026-12-07 (decisions 1 to 7 all (a)); the proposal
  marks them DECIDED and keeps the options not chosen.
- Pointers from the older text it changes: `docs/eddy-travel-guard-proposal.md`
  (twice: ksk-dscn does not fit from `GuardStop`), `docs/bed-probing-proposal.md`
  (the "bed too far off level" row), `docs/host-architecture.md` ("A bed
  beyond the window").
- `AGENTS.md` docs index row.
- Beans: ksk-dscn (feature, now in-progress, design section, checklist
  settled), ksk-kejx (slice 1, todo), ksk-zfc3 (slice 2, draft).

## The finding that reshaped the bean

The bean assumed beds beyond the eddy reading range that Z tilt could
still level. With the caps that is (almost) empty: `max-skew` bounds the
racking slope by `max-skew / w` (`w` 355.5 mm, the pivots' narrowest
width), and the coil points lie at most 160 mm from the homing point. On
the Trident geometry the bed at a coil point can then lie at most `D_cap`
0.85 mm (fixture limits 1/2/2) or 1.70 mm (real limits 2/4/4) from the
homing point's, while the pass reads up to 2.0 mm (`S - g` and `h_hi - S`
at `scan-height` 3, calibration 5). So a guard stop or an out-of-range
reading means a bed beyond the caps on every repo config: a refusal
whatever the host knows. The useful feature is the band between one
round (`max-correction`, the window `D` 0.69 / 1.39) and the caps: today
refused as "more than max-correction" although every height was read.
(Numbers by a direct sweep over the gradient direction; slice 1's config
test checks `D_cap` against a brute force.)

So the proposal recommends coarse steps from the normal pass's heights,
for both probe kinds, and keeps the survey (high traverse, guarded descent
tripping at `scan-height`) and the bean's bound fit as written-down
options for a config whose caps reach past the reading range (section 9,
slice 2 draft).

ksk-dscn is retitled to the decided scope; ksk-zfc3 (the survey) stays
draft, priority deferred.

## Slice plan

| slice | bean | status | what |
|---|---|---|---|
| 1 | ksk-kejx | todo | `D_cap` and load note; coarse steps in `z_tilt_rounds` (up-front caps with screw turns, scaled steps, parking over the pivots' centre, prediction check and undo, step cap, re-homing hand-over); `coarse #false`; event; tests; docs; hwtest beans (Trident switch). About 300 lines + tests. kiseki-config, kiseki-machine, kiseki-gcode |
| 2 | ksk-zfc3 | draft, deferred | eddy survey pass; not chosen (decision 1 (a)), kept as a future option. About 250 lines + tests |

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
