---
# ksk-stxl
title: "hwtest 250: Probe Z homing in place: no X/Y move, coil bounds check (ksk-k3gr) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 250 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 250" or "#250" mean this bean).

Implementation: ksk-k3gr

- **Energised:** X, Y, Z.
- [ ] **Closes:** ksk-k3gr (user decisions 2026-12-02): with no
  `xy-position` `home z` never moves X or Y; it refuses with the coil
  outside the X/Y limits (simulated: `home_z_in_place_never_moves_x_or_y`).
- **Config:** a COPY of `configs/printers/ender3-eddy-usb-hwtest.kdl`
  with its `xy-position 117.5 117.5` line (Z `homing` block) removed
  (the committed file keeps it until pre-home commands exist, bean
  ksk-omuz, user decision 2026-12-02); coil `offset x=-40 y=-10`,
  `calibration-xy 117.5 117.5`. Never commit the copy.
- **Do:** one daemon session (Z session rule: `kiseki-printer --config
  COPY` running, the lines below in `kiseki-cli console` (type these lines, do not pipe them: a piped console script stops at the first refusal, and this test expects refusals), `enable`
  first). (0) `home` (all axes, as G28): X and Y home,
  then Z is refused at the X/Y home corner. (a) `G1 X140 Y150`, Z a
  few cm up, `home z`. (b) `G1 X20 Y150` (coil at X-20, outside), `home z`. (c)
  `G1 X140 Y150` and `home z` again; then a paper test at that spot and
  at X117.5+40 Y117.5+10 (the calibration spot) after homing there.
- **Expected:** (0) X and Y home, Z refused at once: the coil at
  X-35.00 Y-5.00 outside the limits, "move the toolhead so the coil is
  over the bed first (for example `G1 X157.5 Y127.5`)"; Z does not
  move, the machine stays ready (pinned by the simulator test
  `home_z_in_place_at_the_home_corner_refuses_until_moved`; an automatic
  move will come with bean ksk-omuz). (a) only Z moves (watch X and Y: no motion at all), Z
  homes. (b) refused at once with the coil position X-20.00 and the
  limits, nothing moves, the machine stays ready. (c) homes; the paper
  test agrees at both spots within the bed's flatness (Z 0 follows the
  bed under the coil where it homed).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
