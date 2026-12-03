---
# ksk-3jz7
title: "hwtest 160: EBB36 at the size profile: boot, CAN link, tick cost (ksk-184d)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 160 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 160" or "#160" mean this bean).

Implementation: ksk-184d

- [ ] **Closes:** ksk-184d (128 KiB boards at `s`, device static in
  `.bss`).
- **Equipment:** EBB36 CAN V1.2 with Katapult, CAN adapter as #157, 24 V,
  thermistor fitted, no motor needed; SWD under reset for the log
  (`--config-node 'firmware { status-pin "PB9" }'`).
- **Build:** `cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { status-pin "PB9" }'`
  (and once with an `eddy-probe` `--config-node` on I2C.3/I2C.4 if an
  LDC1612 is fitted).
- **Do:** flash, boot, `$DEVICE --can can0 --id <ID> identify`, read the
  thermistor (`thermal` status), let it run 60 s idle with the host
  connected.
- **Expected:** boot log `... (STM32G0B1CB..., opt-level s) ...`; the
  device answers; temperature plausible; the 10 s tick-cost line stays
  below the period (400) with the host connected, at about the SKR's `s`
  numbers (thermal slot max about 205/276, host-loss action about 500).
- **Notes:** before this the EBB36 image was built at level 2. Not
  measured at any level: cost with motors streaming.
