---
# ksk-kkee
title: "hwtest 095: Force-move on the real machine (ksk-nbu7)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 95 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 95" or "#95" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** force-move (user decision 2026-12-02; replaces the
  guarded `zjog` and its budget): relative moves of unhomed and homed
  axes, any distance, every moved axis unhomed afterwards.
- **Do:** one daemon session (Z session rule: `kiseki-printer --config
  ...` running, the lines below in `kiseki-cli console` (type these lines, do not pipe them: a piped console script stops at the first refusal, and this test expects refusals); carriage lifted
  to 20 mm, ruler). `enable`, `home x y`, then:
  1. `force-move z=1` (must go up: 21 mm), `force-move z=-10` (11 mm,
     one move), `force-move z=-0.5` (10.5 mm): measure each with the
     ruler or a feeler;
  2. `force-move x=10 y=-5`: the head moves +10 in X and -5 in Y in one
     straight move; `M114` then shows X and Y unhomed;
  3. `G1 X50` is refused (X not homed); `home x y` again;
  4. `eddy start`, `force-move x=1` (refused: X/Y stay
     at the calibration point), `force-move z=-1` (moves), `eddy
     abort`;
  5. from a second terminal, outside the console: `kiseki-cli
     force-move z=2` moves 2 mm up.
- **Speed:** 5 mm/s by default (DECIDED 2026-12-02), capped by the config's axis limits; `speed=` (mm/s, above 0) overrides it on every surface: try `force-move z=2 speed=2` once, and a `speed=0` is refused with nothing moving.
- **Expected:** every accepted move goes exactly the asked distance at
  no more than the config's axis speed (Z `max-velocity`); nothing
  refuses a distance; each moved axis is unhomed afterwards and the
  others keep their homing; the refusals move nothing.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
