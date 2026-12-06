---
# ksk-3ngi
title: 'hwtest 144: Z tilt: a deliberately mis-declared pivot'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:10:41Z
parent: ksk-jnvq
---

Hardware test 144 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 144" or "#144" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** the divergence detection and the undo on real hardware.
- **Equipment:** the Trident, homed, with a deliberate bed tilt that has a
  left/right component: the FRONT-LEFT screw turned a quarter turn by
  hand, motors released, then homed (a rear-screw tilt is along Y only,
  which swapped front pivots correct anyway, so the undo would not be
  exercised).
- **Do:** swap the X of `z-front-left` and `z-front-right` in a scratch
  copy of the config; with the daemon on that copy, in `kiseki-cli
  console`: `enable`, `home`, `Z_TILT_ADJUST`; then `probe-at` the three points.
- **Expected:** the run stops after the second probing pass with
  "diverging ... pivots are probably mis-declared ... undone", Z still
  homed; the three `probe-at` heights match the ones before the run within
  the probe repeatability (the undo restored the bed).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.


Note (2026-12-06): after ksk-owpg the measurement runs through Inner::measure_bed (docs/bed-probing-proposal.md); the procedure is unchanged.
