---
# ksk-intw
title: "hwtest 133: Trident: endstops, directions and cross-device X homing"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 133 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 133" or "#133" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the VERIFY items for endstops, `invert-direction` and the A/B
  assignment; X homing on the toolhead switch stopping the Octopus's motors.
- **Do:** in `kiseki-cli --config ... machine`: `endstops` with each switch
  open and pressed (X on EBB36 PB6, Y on DIAG1, probe on Probe.1); `move`
  each axis a few mm (check `status` for the unit syntax) and watch the
  direction; `home x`, `home y` with a hand on the power switch; repeat
  `home x` 10 times, noting the "stop latency" printed by each and the
  position at which the head ends up after each (ruler or dial gauge).
- **Expected:** open reads "open", pressed "TRIGGERED"; + moves the head
  right/back and the bed down; the printed relayed stop latency is within
  the "1 to 3 ms typical" of docs/triggered-stops.md (no hard bound; note
  the maximum); the repeat spread of the end position is below one full
  step (0.2 mm at 200 steps and 40 mm per rotation).
