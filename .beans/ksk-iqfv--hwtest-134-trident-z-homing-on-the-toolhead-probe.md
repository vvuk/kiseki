---
# ksk-iqfv
title: "hwtest 134: Trident: Z homing on the toolhead probe with three Z motors"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 134 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 134" or "#134" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-o3tw

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** three Z motors moving and stopping together on a CAN-side probe.
- **Do:** level the bed by hand first (no Z tilt, ksk-o3tw); with the
  daemon `kiseki-printer --config configs/printers/trident-manta-ebb36.kdl`
  running, in `kiseki-cli console`: `enable`, then `home x`, `home y`,
  `home z` at bed centre, 10 times; mark each lead
  screw's coupler and compare before and after the 10 homes.
- **Expected:** no relative drift of the three couplers across the homes
  (the motors stop on near-identical ticks; the per-motor stop ticks in the
  stop report, when printed, agree within one motion tick); Z repeat spread
  below 0.02 mm; probe polarity as configured.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
