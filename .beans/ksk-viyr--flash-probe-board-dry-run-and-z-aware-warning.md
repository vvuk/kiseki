---
# ksk-viyr
title: 'flash: --probe-board dry run and Z-aware warning'
status: todo
type: task
created_at: 2026-12-02T06:49:09Z
updated_at: 2026-12-02T06:49:09Z
parent: ksk-qec4
---

Deferred from flash slice 1 (ksk-nku4). (1) `--print --probe-board`: run Identify and the state reads in the dry run, still no reset (proposal section 5). (2) Print the Z-drop warning only when the device drives a motor the config maps to Z (proposal 4.3; slice 1 always prints it, PROPOSED). (3) Consider whether a probe-rs flash with --force-release should first ask the firmware to switch heaters off instead of refusing (slice 1 refuses a heater that is on, PROPOSED).
