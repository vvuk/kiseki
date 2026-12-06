---
# ksk-kf9v
title: 'hwtest 143: Z tilt: convergence on the real bed, probe repeatability'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:10:40Z
parent: ksk-jnvq
---

Hardware test 143 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 143" or "#143" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** convergence within `tolerance 0.01` on a real bed and
  the probe's repeatability against `sample-tolerance 0.01`.
- **Equipment:** the Trident with its switch probe on the EBB36, bed at
  printing temperature (heat-soaked 10 min).
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-manta-ebb36.kdl` running, the lines in one
  `kiseki-cli console`: (a) `enable`, `home`, `probe-at 150 150` ten
  times; (b) loosen nothing, `disable`, turn one lead screw by hand about
  a quarter turn with the motors released, then `enable`, `home`,
  `Z_TILT_ADJUST`; (c) `Z_TILT_ADJUST` again right after.
- **Expected:** (a) range of the ten heights at most 0.005 mm (half of
  `sample-tolerance`: two samples then agree within it; record it; if
  larger, raise `sample-tolerance` and `tolerance` together to twice the
  range); (b) "done after" 2 to 4 rounds, final spread at most 0.01 mm, the printed per-iteration
  heights shrinking each round; (c) round 0 already within tolerance
  ("already level, nothing moved") or one small round.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.


Note (2026-12-06): after ksk-owpg the measurement runs through Inner::measure_bed (docs/bed-probing-proposal.md); the procedure is unchanged.
