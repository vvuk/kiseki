---
# ksk-bpbl
title: "hwtest 248: Z homing from 200 mm on the Ender 3 (ksk-k3gr) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 248 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 248" or "#248" mean this bean).

Implementation: ksk-k3gr

- **Energised:** X, Y, Z; Z moves down about 200 mm in one move.
- [ ] **Closes:** ksk-k3gr (user decision 2026-12-02: homing works from
  any height): the continuous far move, its stop at the range entry
  height, the checked steps after it, and every device kept alive over a
  40 s triggered move (with the Eddy USB the relay keepalive too).
- **Config:** `configs/printers/ender3-eddy-usb-hwtest.kdl` (probe on the
  Eddy USB, no `home-max-approach`, `position-max 250`, homing `speed
  5`, `xy-position 117.5 117.5`: the coil goes to the bed centre for
  Z homing, user decision 2026-12-02), images as in 245/247.
- **Do:** one daemon session (Z session rule: `kiseki-printer --config
  configs/printers/ender3-eddy-usb-hwtest.kdl` running, the lines below in
  `kiseki-cli console`), `enable`, `home x y`,
  `home z` (no manual move: the config's `xy-position` puts the coil over
  the bed centre first), then `G1 Z200` and `home z` (the homed path from 200 mm).
  For the unhomed path the session must forget Z: with the carriage held
  at about 200 mm, stop the daemon (Ctrl-C in its terminal) and start it
  again (the belted Z drops on release: hold or support the carriage),
  `enable`, `home x y`, `home z` with a hand on the power switch. Three
  unhomed runs and one homed run.
- **Expected:** one smooth Z motion from 200 mm (no stepping, no pauses)
  down to about 4 mm above the bed, a short stop, then three or four
  short steps and the retract; total about 42 s at 5 mm/s (simulator:
  42.5 s with the probe on the Eddy USB); homed Z within the usual
  tolerance (paper test); no `KeepaliveLost`, no host-loss fault, no
  clock refusal during the long move. Report the time and the homing
  report (stop latency, overshoot).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
