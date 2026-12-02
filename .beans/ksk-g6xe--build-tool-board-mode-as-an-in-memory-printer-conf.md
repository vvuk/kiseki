---
# ksk-g6xe
title: 'Build tool: board mode as an in-memory printer config (--config-node), board-level eddy-probe with from='
status: completed
type: feature
priority: normal
created_at: 2026-12-02T22:12:40Z
updated_at: 2026-12-02T23:10:59Z
---

Two stages, one design pass (designer, addition to docs/firmware-build-proposal.md).

Stage 1 (--config-node): `cargo build-fw <board> --board` builds an in-memory printer config (one device `main` on that board), takes extra KDL lines with repeatable `--config-node '<kdl>'` (and `@file.kdl`), and runs the same kiseki-config firmware_options derivation and validation as `--device` mode. The generic firmware-option flags (--eddy-probe, --eddy-probe-khz, --eddy-probe-pullups, --link, --can-bitrate, --neopixel, ...) go: one way to say each option. KISEKI_* stay as the build.rs seam only. Proposed: a board-mode image counts as a normal config build for the build hash (designer to confirm what happens to device-id and the generic-board hash case).

Stage 2 (board-level eddy-probe): board files may declare an on-board probe with the same syntax as the printer node: name + wiring on the node line, every setting a child, e.g.
  eddy-probe "LDC" bus="LDC" { chip "ldc1612" address=0x2a channel=0; reference-clock "external" hz=12_000_000; i2c-khz 100; i2c-internal-pull-ups #true }
(btt-eddy-usb first; keep ASSUMED markers). No thermistor in it (stays a plain board thermistor). Printer config: `eddy-probe "eddy" from="eddy:LDC" { offset ...; i2c-khz 400 }`: children start from the board's, each printer child replaces the board child of the same name; printer-only children (offset, calibration, homing) may not appear in the board node; wiring is not overridable (from= plus scl=/sda=/sensor= refused). Board objects are not printer objects until a printer config names them (as thermistors and fans today). Build: board mode compiles a board-declared probe in; config mode only when the printer names it. `from=` meant to be reusable for other board objects later.

User decisions 2026-12-02 (this conversation): one way per option, --config-node first, from= name, i2c-khz/pull-ups default in board, overridable by printer, thermistor out, unnamed board objects not exposed, pin choice stays compile time, ignore EBB36 size for now.

- [x] design proposal + decisions rows (docs/board-mode-config-proposal.md; user decisions 1-6 there pending)
- [x] stage 1 (ksk-zb42)
- [x] stage 2 (ksk-m73k)

## Summary of Changes

Design in docs/board-mode-config-proposal.md; slice 1 ksk-zb42 (--config-node) and slice 2 ksk-m73k (board eddy-probe, from=) landed 2026-12-02. Follow-up: ksk-i5di (run-time bus mode), ksk-ekpa (hash folds 400/external).
