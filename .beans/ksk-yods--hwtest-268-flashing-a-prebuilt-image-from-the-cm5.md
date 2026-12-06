---
# ksk-yods
title: 'hwtest 268: Flashing a prebuilt image from the CM5 (Octopus over Katapult USB, EBB36 over Katapult CAN)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T01:28:28Z
parent: ksk-wfyf
blocked_by:
    - ksk-sb2l
---

Closes: the --elf flash-only mode on real hardware.
Equipment: Trident, CM5 'bigfoot', Octopus H723 (USB), EBB36 (can0), both with Katapult.
Setup: images built on the dev box for configs/printers/trident-octopus-ebb36.kdl (devices main and tool) and deployed; the user agrees to replacing the firmware on each board.
Do: on bigfoot, flash each device with the deployed ELF through the flash-only mode; then flash the main ELF as the tool device (expected refusal).
Expected: each board comes back under its id with the build hash of the ELF; the mismatched flash is refused before anything is touched.

Implementation: ksk-uxyw
