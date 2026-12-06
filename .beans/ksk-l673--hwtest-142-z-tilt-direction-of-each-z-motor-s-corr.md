---
# ksk-l673
title: 'hwtest 142: Z tilt: direction of each Z motor''s correction'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:10:40Z
parent: ksk-jnvq
---

Hardware test 142 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 142" or "#142" mean this bean).

Implementation: ksk-o3tw

- [ ] **Closes:** the sign convention of `z-tilt` on a real Trident (+
  correction = the motor's +Z = bed away from the nozzle at its screw) and
  the pivot order (bean ksk-o3tw).
- **Equipment:** the Trident, homed; a feeler gauge or paper; the
  operator at the printer with a hand on the e-stop / power switch (or
  `estop` typed in the console ready), watching the nozzle-to-bed gap throughout.
- **Do:** the daemon `kiseki-printer --config ...` running, the lines in
  one `kiseki-cli console`: `enable`, `home`; `probe-at 30 5`, `probe-at 150 270`, `probe-at 270 5`
  and note the three heights; then in a scratch config set
  `max-iterations 1` and `max-correction 0.5` (the first motion is small
  even if the sign is wrong; first, with the motors released, turn one
  screw by at most 1/16 turn: 0.5 mm of an 8 mm lead screw (T8x8
  assumed, scale it for another lead), which needs about 0.3 mm at that
  screw, well under 0.5; a bigger turn is refused, which is safe but does
  not exercise the correction), start the daemon on the scratch config,
  `enable`, `home` and run `Z_TILT_ADJUST`; read the printed round-1
  corrections and watch which screw turns which way.
- **Expected:** the motor nearest the highest probed point gets the
  largest positive correction and lowers the bed at its corner; the
  second pass's spread is smaller than the first. A wrong direction on one
  motor shows as that corner moving the wrong way (fix `invert-direction`
  first, homing would also be off).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.


Note (2026-12-06): after ksk-owpg the measurement runs through Inner::measure_bed (docs/bed-probing-proposal.md); the procedure is unchanged.
