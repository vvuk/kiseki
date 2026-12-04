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
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-octopus-ebb36.kdl` running, these lines in one
  `kiseki-cli console`: `endstops` with each switch
  open and pressed (X on EBB36 PB6, Y on DIAG1, probe on Probe.1);
  `enable`, `G91`, then `G1 X5`, `G1 Y5`, `G1 Z5` (each axis a few mm,
  relative), `G90`, and watch the
  direction; `home x`, `home y` with a hand on the power switch; repeat
  `home x` 10 times, noting the "stop latency" printed by each and the
  position at which the head ends up after each (ruler or dial gauge).
- **Expected:** open reads "open", pressed "TRIGGERED"; + moves the head
  right/back and the bed down; the printed relayed stop latency is within
  the "1 to 3 ms typical" of docs/triggered-stops.md (no hard bound; note
  the maximum); the repeat spread of the end position is below one full
  step (0.2 mm at 200 steps and 40 mm per rotation).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
