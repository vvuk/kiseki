---
# ksk-03vg
title: "hwtest 132: Trident: bring-up of the two-device example config"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 132 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 132" or "#132" mean this bean).

Implementation: ksk-ximf

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** `configs/printers/trident-octopus-ebb36.kdl` on a real Trident (ksk-ximf).
- **Equipment:** Voron Trident with Octopus V1.1 H723 (USB) and EBB36 CAN V1.2
  on a USB-CAN adapter (`can0`, 1 Mbit/s), motor power on, heaters unplugged.
- **Do:** fill in both device ids; `kiseki-printer --config ... check`,
  then the bring-up as a one-shot, `kiseki-printer --config ... exec M114`
  (brings both devices up once, exit 0, then shuts down; or start the
  daemon, `kiseki-cli status`, and stop it with Ctrl-C). With no
  `kiseki-printer` running (it owns the devices), one device at a time:
  `kiseki-device --serial <octopus> driver read MOTOR0` .. `MOTOR4`, and
  `kiseki-device --can can0 --id <ebb36> driver read E` (single-device
  commands; `kiseki-device` with no command prints its usage).
- **Expected:** both devices found; five socket TMC2209s attach and verify;
  the EBB36 TMC2209 answers; no config errors.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
