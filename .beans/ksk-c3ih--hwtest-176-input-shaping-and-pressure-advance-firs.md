---
# ksk-c3ih
title: "hwtest 176: Input shaping and pressure advance: first motion on a real printer (ksk-flk6, OPEN)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 176 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 176" or "#176" mean this bean).

Implementation: ksk-flk6

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Nothing of ksk-flk6 has run on hardware. Needs a printer that already
prints unshaped (motors, homing, heaters verified by the earlier entries).
Equipment: the printer, filament, a ruler or calipers. Config: add
`input-shaper "mzv" frequency=40` to axes X and Y and
`pressure-advance 0.04` to `extruder`.

- [ ] Dry run without filament (`allow-cold-extrusion #true`, filament
  unloaded): `(echo M17; cat configs/printers/test-print.gcode) |
  kiseki-printer --config configs/printers/<x>.kdl exec --file - --stats`
  (a one-shot with the end-of-run motion report; `kiseki-printer ... run
  FILE` runs it as a job but prints no queue figures; for the position
  check run it against a daemon instead: `kiseki-cli enable`, `kiseki-cli
  batch configs/printers/test-print.gcode --stats`, `kiseki-cli gcode M114`).
  Expected: the job completes, no fault, the end-of-run report shows every
  device's least queued motion at or above the 100 ms guarantee, the motors
  end on their targets (`M114` equals the last G-code
  position). Record the least queued motion per device and the job time
  with and without the two settings (simulator: 7:23 vs 7:15 cartesian,
  7:08 vs 7:00 CoreXY, with `mzv` 40/35 Hz and advance 0.04 s).
- [ ] The same on the CAN toolhead printer (E advanced over CAN): record
  the toolhead's least queued motion and any "below the guarantee"
  warning. Expected none (simulated bus: 150 ms least queued). If it
  falls below, record the print section; the remedy is the cubic refit
  (bean ksk-g79n).
- [ ] Pause and cancel during the print (`kiseki-printer ... run FILE` on a terminal, keys `p`/`r`/`c`; or `kiseki-cli pause`/`resume`/`cancel` against a daemon job): the
  toolhead stops without a jerk, resume continues on the path.
- [ ] Limits on a real extruder (simulator: proven bounds and wire tests,
  `crates/kiseki-machine/tests/shaping_limits.rs`): during the print no
  skipped extruder steps at retractions right after a printing move and
  at the ends of accelerations. Record the config's extruder limits with
  the result.
- [ ] CoreXY only, different shapers on X and Y (`mzv` 40 Hz on X, `zv`
  55 Hz on Y), `max-velocity` raised to the value bring-up still accepts
  (just below the belt step limit it reports): a file of fast shallow
  zig-zags about a diagonal and fast X/Y-aligned travels. Expected: no
  fault ("segment generation: ... exceeds the limit" must never appear);
  X/Y-aligned travels run at about half the belt step limit, diagonals at
  full speed. Do this only where that speed is mechanically safe.
- [ ] `SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE` and `M900 K0.05` from a
  G-code file between moves: the toolhead stops for each command that
  changes a value and does not stop for one that repeats the value in
  force; the report line prints the new values.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
