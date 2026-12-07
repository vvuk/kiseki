---
# ksk-qtza
title: 'Resonance slice 4: suggestion_reduces_ringing reaches 0.27 of unshaped, not the 0.2 of section 5'
status: completed
type: bug
priority: normal
created_at: 2026-12-07T06:49:00Z
updated_at: 2026-12-07T17:17:14Z
parent: ksk-2xzs
---

crates/kiseki-machine/tests/resonance.rs suggestion_reduces_ringing (ignored): after a narrowed 20-70 Hz measurement on corexy-accel-ebb36 (plant X 48 Hz zeta 0.08) the suggested zv 47.9/0.08 (predicted remaining 0.002, worst 0.071) leaves 0.27 of the unshaped post-stop ringing (sensor acceleration rms over 400 ms after the commanded motion's last change, 20 mm move at 200 mm/s). Suspected: the plant is driven by the 12.5 um microstep staircase (proposal 13.3 N3), whose last steps ring the mode by themselves; setting the belts to 64 microsteps in the test's config copy changed nothing (the figures were identical), so either the change does not reach the sim or the cause is elsewhere (the metric's window, the shaper's tail). Find the cause; then make the test hold section 5's criterion (5x lower, within the score's margin) and un-ignore it.



Also seen (slice 4): a_measurement_is_exclusive runs the same narrowed 20-70 Hz X sweep as a_narrowed_sweep_finds_the_x_mode, but from a spawned virtual-time thread, and its analysis refuses with "measured scale is 1.26" (limit 1.25), with or without the refused calls made meanwhile. The orientation band 20-23 Hz is close to the 48 Hz mode (r = 0.45); check whether g1 is marginal for narrowed bands starting near a mode, and why the threaded run differs.

## Summary of Changes

(a) Cause: the simulated plant is driven by the microstep staircase; at 16 microsteps each 12.5 um toolhead step rings the 48 Hz mode by itself, about 1.5 um rms whatever the shaper (0.27 of the test move's unshaped ringing). Shown offline (slice 3's SimPlant, analytic trapezoid, true-parameter zv: continuous command 0.0000, steps 12.5/6.25/0.78 um: 0.271/0.142/0.018) and through the machine (16/64/256 microsteps: 0.270/0.074/0.018, identical to the offline staircase), so shaping, analysis and plant mechanics are right. The test now runs its belts at 256 microsteps: suggested zv 47.9/0.08 leaves 0.017 of unshaped (predicted 0.002, worst 0.070); un-ignored, asserts <= 0.2 and <= worst + 0.02.

(b) Cause: the test swept 20 to 40 Hz, which excludes the 48 Hz mode; the thread changes nothing (bit-identical results). Slice 2's no-mode scale refusal fires on g0 1.26, the plant's real transmissibility at 20 to 23 Hz: bean ksk-9mu5. The test now sweeps 20 to 70 Hz and asserts the result equals the undisturbed sweep's.

Numbers: docs/handoff/ksk-2xzs-slice4.md part 2.
