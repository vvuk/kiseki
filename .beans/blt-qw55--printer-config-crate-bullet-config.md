---
# blt-qw55
title: Printer config crate (bullet-config)
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:08Z
updated_at: 2026-11-27T02:19:43Z
parent: blt-qxvy
---

KDL v2 printer config: devices, links, steppers, endstops, kinematics, axes, homing; includes; validation against board files; examples.
- [x] parser + model
- [x] includes/replace/remove
- [x] validation against boards, did-you-mean
- [x] example printers
- [x] tests incl. error cases

## Summary of Changes
crates/bullet-config: format-version 1 vocabulary (device/link/jumper/bootloader/flash-kib, stepper with driver settings and endstop, kinematics, axis with homing), include + whole-node replace + remove via bullet-kdl, board files loaded from the config dir, its boards/ and --boards dirs, every reference checked against the board (motor/input indices in firmware order, pin used once, DIAG-jumper conflict as error or warning), did-you-mean on nodes, properties, values, devices, resources, boards and links. Examples printers/ender3-skr-mini.kdl, printers/corexy-4z-ebb36.kdl (+ simulator-only printers/boards/bullet-sim-mainboard.board.kdl). Tests: crates/bullet-config/tests/config.rs.
