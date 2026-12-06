---
# ksk-arnf
title: G2/G3 arcs in the G-code layer
status: completed
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-12-06T17:49:17Z
parent: ksk-ppoi
---

Not built (ksk-59s5). Linearise arcs (I/J and R forms, XY plane first) into chords bounded by a chord-height tolerance, queue them as moves. Slicers with arc fitting (and Klipper-oriented profiles) emit them.

## Summary of Changes

- `crates/kiseki-gcode/src/arc.rs` (new): `plan()` cuts an XY arc (I/J offsets or signed R; full circle with I/J and the end within `FULL_CIRCLE_SNAP` = 0.0001 mm of the start) into equal-angle chords, the fewest that keep every chord within `CHORD_TOLERANCE` = 0.01 mm of the arc (half-angle step `4 asin(sqrt(tol / 2r))`; one chord when the whole sagitta is within it), capped at `MAX_CHORDS` = 1024; the last chord ends exactly on the commanded point. Points are offsets from the start (never from the centre's coordinates), so any finite radius gives finite, monotone chords. An end up to `RADIUS_TOLERANCE` = 0.05 mm off the circle is met by a linear change of radius along the sweep; R up to 0.05 mm short of half the chord is a half circle. Refusals: zero/non-finite R or I/J, non-finite start or end, R with start = end, R too small, centre on start or end, radius mismatch, non-finite centre.
- `lib.rs`: `Command::Arc`, G2/G3 parsing (words XYZEFIJR; neither or both of I/J and R, and R0, are parse errors; K is an unsupported word); the G1 body moved unchanged into `Interpreter::linear`; `Interpreter::arc_begin` checks X/Y (and Z when given) homed, the geometry and every chord end against the axis limits (live offset taken once for the whole arc) before queueing anything and returns an `ArcRun`; `Interpreter::arc_step` queues one chord through `linear` (absolute logical target, relative E share by 3D chord length, Z linear along the sweep, the arc's offset snapshot), restores F on a first-chord refusal (a later refusal keeps the line's F; E and position are those of the queued chords) and sets the G-code E to the commanded value after the last chord. `execute` steps a whole arc at once (console, `exec`, macros); G17 is accepted as a no-op, G18/G19 are parse errors.
- `job.rs`: the runner steps an arc chord by chord and serves cancel, pause and console lines between chords (a cancel drops the rest; resume runs the rest of the same arc); arcs count for layer detection; console name "an arc (G2/G3)" (refused during a print like any move). `kiseki-config` `BUILTIN_COMMANDS` gains G2, G3, G17, G18, G19 (no macro may take the names).
- Tests: `arc.rs` unit tests (chord-height bound sampled, minimal chord count, CW/CCW, R sign, full circle, spiral end, cap, refusals); `lib.rs` `parses_arcs`; `arc.rs` `any_radius_gives_finite_monotone_chords` (radii 1e-3 to 1e18), `end_near_start_snaps_to_a_full_circle`; `tests/arcs.rs` on the simulator in virtual time: M82/M83/M221/G91/G92/helix totals and end points, every refusal leaving pose/E/F/moves/offset untouched, a later-chord refusal leaving what was queued, cancel mid-arc (0.71 s latency), pause/resume mid-arc ending exact, console lines served mid-arc (the live offset waits for the next line), and `configs/printers/arcs.gcode` (with G17) run with the toolhead sampled every 2 ms (worst 0.018 mm from the true circle, bound 0.01 + step/sqrt 2 + 0.0005; the queued chord count asserted).
- Docs: user guide 07 (G2/G3 row, "Arcs" refusal list, slicer advice: arc fitting may stay on), dev guide 09 ("Arcs" under Layers), status page row. Host geometry only: no hwtest.
- Review fix round: arcs interruptible in jobs, huge-radius precision, full-circle snap, later-chord refusal behaviour documented and tested, tighter end-to-end bound, G17 accepted.
- Deferred: G18/G19 planes (ksk-mnd3).
