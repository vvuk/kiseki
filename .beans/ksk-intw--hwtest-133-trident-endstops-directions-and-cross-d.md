---
# ksk-intw
title: 'hwtest 133: Trident: endstops, directions and cross-device X homing'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-08T21:08:18Z
parent: ksk-ucrl
---

Hardware test 133 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 133" or "#133" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the VERIFY items for endstops, `invert-direction` and the A/B
  assignment; X and Y homing (in the current config sensorless, StallGuard on M1-DIAG for X
  and M2-DIAG for Y, both on the Manta; the cross-device stop is Z on the
  EBB36 probe, hwtest 134).
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-manta-ebb36.kdl` running, these lines in one
  `kiseki-cli console`: `endstops` with each switch
  open and pressed (X on M1-DIAG and Y on M2-DIAG, read as stall inputs, probe on EBB36
  ENDSTOP-PB6);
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

**Note 2026-12-05 (hwtest 132):** at rest, `kiseki-cli endstops` read X (M1-STOP) and Y (M2-STOP) low -> open, and Z (tool:ENDSTOP-PB6, trigger high, board pull-up) **high -> TRIGGERED**. Check whether the probe is plugged in and its polarity before any Z homing (hwtest 134).

**Note 2026-12-05 (ksk-9dz8):** the Z probe reading TRIGGERED at rest is expected while toolhead 0 is not mounted (owner's statement): the toolhead probe reads triggered without the tool, by its design. Not a fault. With toolhead 0 mounted it must read open at rest; check that before Z homing (hwtest 134).

## Note 2026-12-06

A/B directions and roles checked by the homing session of hwtest 138: the CoreXY roles were mirrored and are swapped in the config; X and Y now home the right way. The endstop/jog parts of this test still stand.

## Note 2026-12-08 (ksk-7q8d)

The Trident config now homes X toward **min** (toolhead 1, 5221d4b0). Sensorless X homing has only run on hardware toward max, with `threshold=100` at 0.4 A tuned there: the `home x` repeats of this test must be run again homing toward min (hand on the power switch).
